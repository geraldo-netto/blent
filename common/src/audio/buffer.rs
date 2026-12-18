//! Worker-owned bounded queue/resampler. Native callbacks use adapter-owned rings.
use super::{AudioProfile, PcmBlock, BLOCK_FRAMES, MAX_DRIFT_PPM};
use anyhow::{ensure, Result};
use std::collections::VecDeque;

// Preserve the normal 200 ms backlog bound and one jitter block at maximum prefill.
fn block_limit(target: usize) -> usize {
    20.max(target + 1)
}

const SCALE: u64 = 1_000_000;

/// Rejections on the native audio thread carry only static data. Ordinary
/// workers may format or contextualize them after leaving the callback.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct QueueError(&'static str);

impl std::fmt::Display for QueueError {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str(self.0)
    }
}

impl std::error::Error for QueueError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RenderResult {
    pub silence: bool,
    pub discontinuity: bool,
    /// Inclusive deadline in the local capture clock, absent for silence.
    /// A split output block shares its earliest contributing source deadline.
    pub valid_through_ms: Option<u64>,
}

pub struct PcmQueue {
    blocks: VecDeque<(u64, PcmBlock)>,
    drift: super::clock::Drift,
    measured_until_ms: Option<u64>,
    channels: usize,
    target: usize,
    offset: usize,
    phase: u64,
    ppm: i32,
    primed: bool,
    discontinuity: bool,
    last_time: u64,
}

impl PcmQueue {
    pub fn new(profile: AudioProfile) -> Result<Self> {
        profile.validate()?;
        let target = profile.buffer_ms as usize / 10;
        Ok(Self {
            blocks: VecDeque::with_capacity(block_limit(target)),
            drift: Default::default(),
            measured_until_ms: None,
            channels: profile.direction.channels(),
            target,
            offset: 0,
            phase: 0,
            ppm: 0,
            primed: false,
            discontinuity: false,
            last_time: 0,
        })
    }

    pub fn clear(&mut self) {
        self.blocks.clear();
        self.offset = 0;
        self.phase = 0;
        self.ppm = 0;
        self.drift = Default::default();
        self.measured_until_ms = None;
        self.primed = false;
        self.discontinuity = true;
    }

    /// Maximum complete blocks retained by this profile's queue or native handoff.
    pub fn capacity_blocks(&self) -> usize {
        block_limit(self.target)
    }

    fn max_age_ms(&self) -> u64 {
        (self.capacity_blocks() * 10) as u64
    }

    pub fn queued_frames(&self) -> usize {
        self.blocks.len() * BLOCK_FRAMES - self.offset
    }

    /// Transfer complete captured blocks without adding receiver prefill twice.
    /// Do not mix this producer-side operation with partial rendering/resampling.
    pub fn pop(&mut self, now_ms: u64) -> Result<Option<PcmBlock>> {
        ensure!(
            self.offset == 0 && self.phase == 0 && self.ppm == 0,
            "cannot transfer partially rendered or resampled audio"
        );
        self.advance_clock(now_ms)?;
        self.trim_surplus();
        Ok(self.blocks.pop_front().map(|(_, mut block)| {
            block.discontinuity |= self.discontinuity;
            self.discontinuity = false;
            block
        }))
    }

    fn advance_clock(&mut self, now_ms: u64) -> Result<(), QueueError> {
        if now_ms < self.last_time {
            return Err(QueueError("audio clock moved backwards"));
        }
        self.last_time = now_ms;
        let max_age_ms = self.max_age_ms();
        while self
            .blocks
            .front()
            .is_some_and(|(at, _)| now_ms - at > max_age_ms)
        {
            self.drop_oldest();
            self.primed = false;
        }
        Ok(())
    }

    fn drop_oldest(&mut self) {
        self.blocks.pop_front();
        self.offset = 0;
        self.phase = 0;
        self.discontinuity = true;
    }

    /// Allow one 10 ms jitter block above target. On consumer recovery, discard
    /// surplus once instead of carrying stall latency through the whole session.
    fn trim_surplus(&mut self) {
        if self.queued_frames() > (self.target + 1) * BLOCK_FRAMES {
            while self.blocks.len() > self.target {
                self.drop_oldest();
            }
        }
    }

    pub fn push(&mut self, block: PcmBlock, now_ms: u64) -> Result<(), QueueError> {
        self.push_captured(block, now_ms, now_ms)
    }

    /// Preserve capture age when a native callback retries a delayed handoff.
    pub fn push_captured(
        &mut self,
        block: PcmBlock,
        captured_ms: u64,
        now_ms: u64,
    ) -> Result<(), QueueError> {
        if now_ms
            .checked_sub(captured_ms)
            .is_none_or(|age| age > self.max_age_ms())
        {
            return Err(QueueError("expired or future audio capture"));
        }
        if block.channels != self.channels {
            return Err(QueueError("audio queue channel mismatch"));
        }
        if self.blocks.back().is_some_and(|(at, _)| *at > captured_ms) {
            return Err(QueueError("audio capture out of order"));
        }
        self.advance_clock(now_ms)?;
        if block.discontinuity {
            self.clear();
        }
        if self.drift.source.observe(block.clock, captured_ms) {
            self.clear();
            self.drift.source.observe(block.clock, captured_ms);
        }
        if self.blocks.len() == self.capacity_blocks() {
            self.drop_oldest();
        }
        self.blocks.push_back((captured_ms, block));
        Ok(())
    }

    pub fn native_clock(&mut self, sample: Option<super::ClockSample>, now_ms: u64) {
        if now_ms < self.last_time {
            self.clear();
            return;
        }
        if self.drift.destination.observe(sample, now_ms) {
            self.clear();
        }
        self.measured_until_ms = None;
        self.ppm = 0;
        if let Some((source, destination)) = self.drift.ratio(now_ms) {
            if self.adjust_drift(source, destination).is_ok() {
                self.measured_until_ms = Some(self.drift.valid_through_ms());
            }
        }
    }

    /// None means unavailable, warming up, reset, stale or rejected counters.
    pub fn measured_drift(&self) -> Option<super::DriftMeasurement> {
        self.measured_until_ms
            .map(|valid_through_ms| super::DriftMeasurement {
                ppm: self.ppm,
                valid_through_ms,
            })
    }

    /// Ratio of native source/destination frame-counter deltas over the same
    /// observation window. Never subtract clocks belonging to different devices.
    /// Excess drift flushes audio; callers report/re-prime instead of hiding it.
    pub fn adjust_drift(
        &mut self,
        source_frames: u64,
        destination_frames: u64,
    ) -> Result<i32, QueueError> {
        if source_frames == 0 || destination_frames == 0 {
            return Err(QueueError("empty audio drift window"));
        }
        let difference = (source_frames as i128 - destination_frames as i128) * SCALE as i128;
        if difference.abs() > MAX_DRIFT_PPM as i128 * destination_frames as i128 {
            self.clear();
            return Err(QueueError("audio clock drift exceeds 1000 ppm"));
        }
        self.measured_until_ms = None;
        self.ppm = (difference / destination_frames as i128) as i32;
        Ok(self.ppm)
    }

    /// Exactly one output block, including stereo channel-aligned interpolation.
    /// No allocations, waits or IO. Partial underflow emits a whole silent block.
    pub fn render(&mut self, now_ms: u64, output: &mut [i16]) -> Result<RenderResult, QueueError> {
        if output.len() != BLOCK_FRAMES * self.channels {
            output.fill(0);
            return Err(QueueError("invalid audio output buffer"));
        }
        self.render_block(now_ms, |queue, step| match step {
            Some(step) => queue.interpolate(output, step),
            None => output.fill(0),
        })
    }

    /// One complete microphone quantum. The caller lends scratch for drift
    /// correction. Aligned input writes directly to little-endian pairs.
    pub fn render_mono_le(
        &mut self,
        now_ms: u64,
        output: &mut [[u8; 2]; BLOCK_FRAMES],
        scratch: &mut [i16; BLOCK_FRAMES],
    ) -> Result<RenderResult, QueueError> {
        if self.channels != 1 {
            output.fill([0; 2]);
            return Err(QueueError("invalid mono audio output"));
        }
        self.render_block(now_ms, |queue, step| match step {
            Some(SCALE) if queue.phase == 0 => queue.write_identity_le(output),
            Some(step) => {
                queue.interpolate(scratch, step);
                Self::write_le(output, scratch);
            }
            None => output.fill([0; 2]),
        })
    }

    fn write_identity_le(&self, output: &mut [[u8; 2]; BLOCK_FRAMES]) {
        let spans = self.identity_spans();
        let (first, second) = output.split_at_mut(spans[0].len());
        Self::write_le(first, spans[0]);
        Self::write_le(second, spans[1]);
    }

    fn write_le(bytes: &mut [[u8; 2]], samples: &[i16]) {
        for (out, sample) in bytes.iter_mut().zip(samples) {
            *out = sample.to_le_bytes();
        }
    }

    fn render_block(
        &mut self,
        now_ms: u64,
        write: impl FnOnce(&Self, Option<u64>),
    ) -> Result<RenderResult, QueueError> {
        if let Err(error) = self.advance_clock(now_ms) {
            write(self, None);
            return Err(error);
        }
        self.trim_surplus();
        if !self.primed {
            self.primed = self.blocks.len() >= self.target;
        }
        let step = (SCALE as i64 + self.ppm as i64) as u64;
        let end = self.phase + BLOCK_FRAMES as u64 * step;
        let last = self.phase + (BLOCK_FRAMES - 1) as u64 * step;
        let needed = last.div_ceil(SCALE) as usize + 1;
        let silence = !self.primed || self.queued_frames() < needed.max((end / SCALE) as usize);
        let valid_through_ms = if silence {
            write(self, None);
            self.underflow();
            None
        } else {
            // Ordered timestamps and phase < SCALE make the queue front
            // the first contributor even when interpolation crosses blocks.
            let deadline = self.blocks[0].0.saturating_add(self.max_age_ms());
            write(self, Some(step));
            self.consume((end / SCALE) as usize);
            self.phase = end % SCALE;
            Some(deadline)
        };
        Ok(RenderResult {
            valid_through_ms,
            silence,
            discontinuity: std::mem::take(&mut self.discontinuity),
        })
    }

    fn underflow(&mut self) {
        if self.primed {
            self.clear();
        }
    }

    fn interpolate(&self, output: &mut [i16], step: u64) {
        if self.phase == 0 && step == SCALE {
            self.copy_identity(output);
            return;
        }
        for (frame, channels) in output.chunks_exact_mut(self.channels).enumerate() {
            let position = self.phase + frame as u64 * step;
            let index = (position / SCALE) as usize;
            let fraction = (position % SCALE) as i64;
            let source = self.offset + index;
            let block = source / BLOCK_FRAMES;
            let start = (source % BLOCK_FRAMES) * self.channels;
            let end = start + self.channels;
            let samples = &self.blocks[block].1.samples;
            let first = &samples[start..end];
            if fraction == 0 {
                channels.copy_from_slice(first);
                continue;
            }
            let next = if end < BLOCK_FRAMES * self.channels {
                &samples[end..end + self.channels]
            } else {
                &self.blocks[block + 1].1.samples[..self.channels]
            };
            for ((value, &first), &next) in channels.iter_mut().zip(first).zip(next) {
                let first = i64::from(first);
                let next = i64::from(next);
                *value = (first + (next - first) * fraction / SCALE as i64) as i16;
            }
        }
    }

    // At identity rate a block spans at most two queue entries, including a
    // nonzero integer offset left by previous drift. Slice copies permit the
    // compiler/libc's native bulk-copy path without architecture-specific SIMD.
    fn copy_identity(&self, output: &mut [i16]) {
        let spans = self.identity_spans();
        let (first, second) = output.split_at_mut(spans[0].len());
        first.copy_from_slice(spans[0]);
        second.copy_from_slice(spans[1]);
    }

    fn identity_spans(&self) -> [&[i16]; 2] {
        let length = BLOCK_FRAMES * self.channels;
        let first = &self.blocks[0].1.samples[self.offset * self.channels..length];
        let needed = length - first.len();
        let second = if needed == 0 {
            &[][..]
        } else {
            &self.blocks[1].1.samples[..needed]
        };
        [first, second]
    }

    fn consume(&mut self, frames: usize) {
        self.offset += frames;
        while self.offset >= BLOCK_FRAMES {
            self.blocks.pop_front();
            self.offset -= BLOCK_FRAMES;
        }
    }
}

#[cfg(test)]
mod identity_tests {
    use super::*;
    #[test]
    fn t1872_delayed_capture_keeps_original_age_and_rejects_bad_timestamps() {
        let direction = super::super::Direction::Speakers;
        let mut queue = PcmQueue::new(AudioProfile::new(direction)).unwrap();
        let block = || PcmBlock::from_le_bytes(direction, &[1; 1920]).unwrap();
        queue.pop(100).unwrap();
        queue.push_captured(block(), 1, 100).unwrap();
        for (captured, now) in [(0, 100), (101, 100), (1, 202), (5, 99)] {
            assert!(queue.push_captured(block(), captured, now).is_err());
        }
        assert_eq!(queue.queued_frames(), BLOCK_FRAMES);
        assert!(queue.pop(202).unwrap().is_none());
        queue.push_captured(block(), 2, 202).unwrap();
        assert!(queue.pop(202).unwrap().unwrap().discontinuity);
    }

    fn fixture(channels: usize, offset: usize, phase: u64) -> PcmQueue {
        let direction = if channels == 1 {
            super::super::Direction::Microphone
        } else {
            super::super::Direction::Speakers
        };
        let mut queue = PcmQueue::new(AudioProfile::new(direction)).unwrap();
        let mut seed = 71u32;
        for _ in 0..3 {
            let mut samples = [0; super::super::MAX_SAMPLES];
            for sample in &mut samples {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                *sample = seed as i16;
            }
            queue
                .push(
                    PcmBlock {
                        samples,
                        channels,
                        discontinuity: false,
                        clock: None,
                    },
                    0,
                )
                .unwrap();
        }
        queue.offset = offset;
        queue.phase = phase;
        queue
    }
    fn scalar(queue: &PcmQueue, step: u64) -> Vec<i16> {
        let input: Vec<_> = queue
            .blocks
            .iter()
            .flat_map(|(_, block)| block.samples())
            .copied()
            .collect();
        let mut output = Vec::new();
        for frame in 0..BLOCK_FRAMES {
            let position = queue.phase + frame as u64 * step;
            let index = queue.offset + (position / SCALE) as usize;
            let fraction = (position % SCALE) as i64;
            for channel in 0..queue.channels {
                let first = i64::from(input[index * queue.channels + channel]);
                let next_index = index + usize::from(fraction != 0);
                let next = i64::from(input[next_index * queue.channels + channel]);
                output.push((first + (next - first) * fraction / SCALE as i64) as i16);
            }
        }
        output
    }
    #[test]
    fn t2627_complete_wire_quanta_match_scalar_render_receipts() {
        for offset in [0, 1, 479] {
            for (phase, ppm) in [(0, 0), (0, 1000), (750_000, -1000)] {
                let mut reference = fixture(1, offset, phase);
                let mut direct = fixture(1, offset, phase);
                reference.primed = true;
                direct.primed = true;
                reference
                    .adjust_drift((1_000_000 + ppm) as u64, 1_000_000)
                    .unwrap();
                direct
                    .adjust_drift((1_000_000 + ppm) as u64, 1_000_000)
                    .unwrap();
                let mut expected = [0; BLOCK_FRAMES];
                let mut wire = [[0; 2]; BLOCK_FRAMES];
                let mut scratch = [0; BLOCK_FRAMES];
                let baseline = reference.render(0, &mut expected).unwrap();
                let actual = direct.render_mono_le(0, &mut wire, &mut scratch).unwrap();
                assert!(!baseline.silence);
                assert_eq!(actual, baseline);
                assert_eq!(wire, expected.map(i16::to_le_bytes));
                assert_eq!(direct.queued_frames(), reference.queued_frames());
            }
        }
        let mut stereo = fixture(2, 0, 0);
        let mut wire = [[0x55; 2]; BLOCK_FRAMES];
        assert!(stereo
            .render_mono_le(0, &mut wire, &mut [0; BLOCK_FRAMES])
            .is_err());
        assert!(wire.iter().all(|pair| *pair == [0; 2]));
    }

    #[test]
    fn t2533_rejected_and_underflow_renders_clear_prefilled_output() {
        for channels in [1, 2] {
            let mut queue = fixture(channels, 0, 0);
            let width = BLOCK_FRAMES * channels;
            for size in [0, 1, width - 1, width + 1, 2 * width] {
                let mut invalid = vec![32767; size];
                assert_eq!(
                    queue.render(0, &mut invalid),
                    Err(QueueError("invalid audio output buffer"))
                );
                assert!(invalid.iter().all(|&sample| sample == 0));
            }
            let mut output = vec![32767; width];
            queue.last_time = 1;
            assert_eq!(
                queue.render(0, &mut output),
                Err(QueueError("audio clock moved backwards"))
            );
            assert!(output.iter().all(|&sample| sample == 0));
            output.fill(-32768);
            let result = queue.render(1, &mut output).unwrap();
            assert!(result.silence);
            assert!(output.iter().all(|&sample| sample == 0));
            assert_eq!(queue.queued_frames(), 3 * BLOCK_FRAMES);
        }
    }

    #[test]
    fn t2533_completed_block_replaces_every_prefilled_sample() {
        for channels in [1, 2] {
            for (offset, phase, ppm) in [
                (0, 0, 0),
                (1, 0, 0),
                (0, 317_489, -1000),
                (479, 689_347, 1000),
            ] {
                let mut queue = fixture(channels, offset, phase);
                queue.primed = true;
                queue.ppm = ppm;
                let step = (SCALE as i64 + i64::from(ppm)) as u64;
                let expected = scalar(&queue, step);
                let mut output = vec![-22222; BLOCK_FRAMES * channels];
                let result = queue.render(0, &mut output).unwrap();
                assert!(!result.silence);
                assert_eq!(output, expected);
                assert_eq!(queue.phase, (phase + BLOCK_FRAMES as u64 * step) % SCALE);
            }
        }
    }

    #[test]
    fn t2626_integral_frames_on_block_edges_preserve_signed_stereo_and_phase() {
        for channels in [1, 2] {
            for ppm in [-1000, 1000] {
                let offset = BLOCK_FRAMES - 1;
                let mut queue = fixture(channels, offset, 0);
                queue.primed = true;
                queue.ppm = ppm;
                let step = (SCALE as i64 + i64::from(ppm)) as u64;
                let expected = scalar(&queue, step);
                let expected_position = BLOCK_FRAMES as u64 * step;
                let mut output = vec![32767; BLOCK_FRAMES * channels];
                assert!(!queue.render(0, &mut output).unwrap().silence);
                assert_eq!(output, expected);
                assert_eq!(queue.phase, expected_position % SCALE);
                assert_eq!(
                    queue.offset,
                    (offset + (expected_position / SCALE) as usize) % BLOCK_FRAMES
                );
            }
        }
    }

    #[test]
    fn t818_identity_and_fractional_paths_match_signed_scalar_oracle() {
        for channels in [1, 2] {
            for offset in [0, 1, BLOCK_FRAMES - 1] {
                for phase in [0, 1, SCALE / 2, SCALE - 1] {
                    let queue = fixture(channels, offset, phase);
                    for step in [SCALE - 1000, SCALE, SCALE + 1000] {
                        let mut output = vec![0; BLOCK_FRAMES * channels];
                        queue.interpolate(&mut output, step);
                        assert_eq!(output, scalar(&queue, step));
                    }
                }
            }
        }
    }
}
