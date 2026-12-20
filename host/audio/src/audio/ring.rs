use super::clock::PublishedDrift;
use blent_config::audio::{PcmQueue, BLOCK_FRAMES};
use std::{sync::Arc, time::Instant};

pub(super) struct Render {
    queue: PcmQueue,
    input: super::handoff::Playback,
    drift: Arc<PublishedDrift>,
    epoch: Instant,
    block: [i16; BLOCK_FRAMES],
    cursor: usize,
    valid_through_ms: Option<u64>,
    clock: super::clock::Clock,
}
impl Render {
    pub(super) fn new(
        queue: PcmQueue,
        input: super::handoff::Playback,
        drift: Arc<PublishedDrift>,
        epoch: Instant,
    ) -> Self {
        Self {
            queue,
            input,
            drift,
            epoch,
            block: [0; BLOCK_FRAMES],
            cursor: BLOCK_FRAMES,
            valid_through_ms: None,
            clock: Default::default(),
        }
    }
    pub(super) fn position(&mut self, id: u32, pointer: *mut std::ffi::c_void, size: u32) {
        self.clock.position(id, pointer, size);
    }
    pub(super) fn quantum(&self, maximum: usize) -> usize {
        self.clock.quantum(maximum)
    }
    pub(super) fn fill(&mut self, output: &mut [u8]) {
        self.fill_at(output, self.epoch.elapsed().as_millis() as u64);
    }
    fn fill_at(&mut self, output: &mut [u8], now: u64) {
        let (mut samples, trailing) = output.as_chunks_mut::<2>();
        trailing.fill(0);
        if self.valid_through_ms.is_some_and(|deadline| now > deadline) {
            self.cursor = BLOCK_FRAMES;
        }
        while !samples.is_empty() {
            if self.cursor == BLOCK_FRAMES && samples.len() >= BLOCK_FRAMES {
                let (whole, remaining) = samples
                    .split_first_chunk_mut::<BLOCK_FRAMES>()
                    .expect("checked full microphone quantum");
                self.write_complete(whole);
                samples = remaining;
                continue;
            }
            if self.cursor == BLOCK_FRAMES {
                self.next();
            }
            let count = (BLOCK_FRAMES - self.cursor).min(samples.len());
            let (target, remaining) = samples.split_at_mut(count);
            let source = &self.block[self.cursor..self.cursor + count];
            for (bytes, sample) in target.iter_mut().zip(source) {
                *bytes = sample.to_le_bytes();
            }
            self.cursor += count;
            samples = remaining;
        }
    }
    fn prepare_quantum(&mut self) -> u64 {
        self.input.transfer(&mut self.queue, self.epoch);
        let delivered = self.epoch.elapsed().as_millis() as u64;
        self.queue.native_clock(self.clock.sample(), delivered);
        delivered
    }

    fn write_complete(&mut self, output: &mut [[u8; 2]; BLOCK_FRAMES]) {
        let delivered = self.prepare_quantum();
        let result = self
            .queue
            .render_mono_le(delivered, output, &mut self.block);
        self.finish_quantum(result.ok());
    }

    fn next(&mut self) {
        let delivered = self.prepare_quantum();
        let result = self.queue.render(delivered, &mut self.block);
        self.finish_quantum(result.ok());
        self.cursor = 0;
    }

    fn finish_quantum(&mut self, result: Option<blent_config::audio::RenderResult>) {
        self.valid_through_ms = result.and_then(|result| result.valid_through_ms);
        self.drift.publish(&self.queue);
    }
}

#[cfg(test)]
mod tests {
    use super::super::handoff::tests::mono;
    use super::*;
    use blent_config::audio::{AudioProfile, Direction};
    fn fixture(epoch: Instant) -> (super::super::handoff::Input, Render) {
        let profile = AudioProfile::new(Direction::Microphone);
        let queue = PcmQueue::new(profile).unwrap();
        let (producer, playback) = super::super::handoff::channel(&queue);
        (
            producer,
            Render::new(queue, playback, Arc::new(PublishedDrift::default()), epoch),
        )
    }

    #[test]
    fn t2627_complete_identity_quantum_writes_bytes_without_staging() {
        let (mut producer, mut render) = fixture(Instant::now());
        let samples = [-32768i16, -1001, 257, 32767];
        let signed: Vec<_> = (0..BLOCK_FRAMES)
            .flat_map(|index| samples[index % samples.len()].to_le_bytes())
            .collect();
        for _ in 0..4 {
            producer.push(mono(&signed), 0).unwrap();
        }
        render.block.fill(-3131);
        let mut output = [0x55; BLOCK_FRAMES * 2 + 1];
        render.fill(&mut output);
        assert_eq!(&output[..signed.len()], &signed);
        assert_eq!(output[signed.len()], 0);
        assert_eq!(render.block, [-3131; BLOCK_FRAMES]);
    }

    #[test]
    fn t2317_partial_playback_expires_at_the_first_source_deadline() {
        for (target, deadline) in [(20, 200), (40, 200), (190, 200), (200, 210)] {
            for at in [deadline - 1, deadline, deadline + 1, 220] {
                let mut profile = AudioProfile::new(Direction::Microphone);
                profile.buffer_ms = target;
                let queue = PcmQueue::new(profile).unwrap();
                let (mut producer, playback) = super::super::handoff::channel(&queue);
                let epoch = Instant::now() - std::time::Duration::from_millis(30);
                let mut render =
                    Render::new(queue, playback, Arc::new(PublishedDrift::default()), epoch);
                for _ in 0..target / 10 {
                    producer.push(mono(&[42; 960]), 0).unwrap();
                }
                let mut head = [0; 958];
                render.fill_at(&mut head, 30);
                assert_eq!(head, [42; 958]);
                render.epoch = Instant::now() - std::time::Duration::from_millis(at);
                let mut tail = [99; 2];
                render.fill_at(&mut tail, at);
                assert_eq!(
                    tail,
                    if at <= deadline { [42; 2] } else { [0; 2] },
                    "target={target} at={at}"
                );
            }
        }
    }

    #[test]
    fn t1587_buffered_microphone_playback_continues_while_worker_holds_input() {
        let (mut producer, mut render) = fixture(Instant::now());
        for byte in 1..=4 {
            let block = mono(&[byte; 960]);
            producer.push(block, 0).unwrap();
        }
        let mut bytes = [0; 960];
        render.fill(&mut bytes);
        assert_eq!(bytes, [1; 960]);
        let _worker = producer.hold_next();
        render.fill(&mut bytes);
        assert_eq!(bytes, [2; 960]);
    }

    fn verify_pcm_quantum_boundaries() {
        let (mut producer, mut render) = fixture(Instant::now());
        let signed = [-32768i16, -1001, 257, 32767];
        for sample in signed {
            let bytes: Vec<_> = (0..BLOCK_FRAMES)
                .flat_map(|_| sample.to_le_bytes())
                .collect();
            producer.push(mono(&bytes), 0).unwrap();
        }
        let mut frame = 0;
        for length in [1, 127, 829, 7, 1921, 981, 1, 17] {
            let mut output = vec![0xAAu8; length];
            let allocations = crate::allocations(|| render.fill_at(&mut output, 0));
            assert_eq!(allocations, 0);
            let (pairs, trailing) = output.as_chunks::<2>();
            for bytes in pairs {
                let expected = signed.get(frame / BLOCK_FRAMES).copied().unwrap_or(0);
                assert_eq!(*bytes, expected.to_le_bytes());
                frame += 1;
            }
            assert!(trailing.iter().all(|&byte| byte == 0));
        }
    }

    #[test]
    fn t2532_pcm_quantum_preserves_signed_bytes_and_exact_block_boundaries() {
        crate::isolated(verify_pcm_quantum_boundaries);
    }

    #[test]
    fn t718_render_bounds_underflow_lock_contention_and_clock() {
        let (mut producer, mut render) = fixture(Instant::now());
        for size in 0..1024 {
            let mut bytes = vec![99; size];
            render.fill(&mut bytes);
            assert!(bytes.iter().all(|b| *b == 0));
            assert!(render.quantum(size) <= size);
        }
        let guard = producer.hold_next();
        render.fill(&mut [1; 1920]);
        drop(guard);
        for _ in 0..4 {
            producer
                .push(mono(&[1; 960]), render.epoch.elapsed().as_millis() as u64)
                .unwrap();
        }
        render.cursor = BLOCK_FRAMES;
        let mut bytes = [0; 960];
        render.fill(&mut bytes);
        assert!(bytes.iter().any(|b| *b != 0));
        render.epoch = Instant::now() - std::time::Duration::from_secs(1);
        render.fill(&mut bytes);
        assert_eq!(bytes, [0; 960]);
        let mut clock: pipewire::spa::sys::spa_io_clock = unsafe { std::mem::zeroed() };
        clock.duration = 128;
        clock.rate.num = 1;
        clock.rate.denom = 48000;
        render.position(
            pipewire::spa::sys::SPA_IO_Position,
            std::ptr::from_mut(&mut clock).cast(),
            std::mem::size_of_val(&clock) as u32,
        );
        assert_eq!(render.quantum(4096), 256);
        render.position(999, std::ptr::null_mut(), 0);
        assert_eq!(render.quantum(4096), 256);
        render.position(pipewire::spa::sys::SPA_IO_Position, std::ptr::null_mut(), 0);
        assert_eq!(render.quantum(4096), 960);
    }
    #[test]
    fn t718_callback_clock_is_sampled_after_acquiring_queue() {
        let (mut producer, mut render) =
            fixture(Instant::now() - std::time::Duration::from_millis(10));
        for _ in 0..4 {
            producer.push(mono(&[1; 960]), 10).unwrap();
        }
        // The worker can publish after callback entry and before the transfer snapshot.
        render.next();
        assert!(
            render.block.iter().any(|sample| *sample != 0),
            "T718 stale callback timestamp caused false silence"
        );
    }
}
