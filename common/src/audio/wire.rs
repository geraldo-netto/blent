//! Current bounded PCM framing on a session-authenticated connection, not encryption.
use super::{
    AudioCapabilities, AudioProfile, Direction, Processing, BLOCK_FRAMES, MAX_SAMPLES, SAMPLE_RATE,
};
use crate::credentials::{random_token_using, Entropy};
use anyhow::{ensure, Result};
use std::sync::atomic::{AtomicU64, Ordering};

pub const HELLO_BYTES: usize = 92;
pub const FRAME_HEADER_BYTES: usize = 28;
pub const REQUEST_MAGIC: &[u8; 8] = b"BLAUREQ2";
const MAGIC: &[u8; 8] = b"BLAUD002";

/// Fixed consent frame. Decoding borrows the credential only for the authentication
/// callback. No credential or reference to the frame is retained in the result.
pub struct Request {
    pub capabilities: AudioCapabilities,
    pub processing: Processing,
    pub echo_cancelled: bool,
}

impl Request {
    pub const BYTES: usize = 76;

    pub fn decode(
        bytes: &[u8; Self::BYTES],
        direction: Direction,
        authenticate: impl FnOnce(&str) -> Result<()>,
    ) -> Result<Self> {
        ensure!(&bytes[..8] == REQUEST_MAGIC, "Unknown audio request");
        authenticate(std::str::from_utf8(&bytes[8..72])?)?;
        let flags = bytes[72];
        ensure!(
            flags <= 7 && bytes[73] <= 1 && bytes[74] == direction as u8,
            "Invalid audio capabilities"
        );
        let processing = match bytes[75] {
            1 => Processing::Speech,
            2 => Processing::Raw,
            _ => anyhow::bail!("Invalid audio capabilities"),
        };
        Ok(Self {
            capabilities: AudioCapabilities {
                microphone: flags != 0 && direction == Direction::Microphone,
                speakers: flags != 0 && direction == Direction::Speakers,
                speech: flags & 1 != 0,
                raw: flags & 2 != 0,
                background: flags & 4 != 0,
            },
            processing,
            echo_cancelled: bytes[73] != 0,
        })
    }
}

/// Secret-bearing grant. Never log, serialize into configuration or reuse it.
pub struct AudioGrant {
    pub(super) profile: AudioProfile,
    pub(super) generation: u64,
    token: String,
}

impl AudioGrant {
    /// Issue only after the connection authenticated the invitation. Process-local
    /// generations are never reused; every successful grant owns fresh entropy.
    pub fn issue(profile: AudioProfile, capabilities: super::AudioCapabilities) -> Result<Self> {
        static LAST_GENERATION: AtomicU64 = AtomicU64::new(0);
        Self::issue_with(
            profile,
            capabilities,
            &LAST_GENERATION,
            crate::credentials::system_entropy,
        )
    }

    pub(super) fn issue_with(
        profile: AudioProfile,
        capabilities: super::AudioCapabilities,
        last_generation: &AtomicU64,
        entropy: Entropy,
    ) -> Result<Self> {
        capabilities.validate(profile)?;
        let token = random_token_using(entropy)?;
        let previous = last_generation
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |value| {
                value.checked_add(1)
            })
            .map_err(|_| anyhow::anyhow!("audio generation exhausted"))?;
        Ok(Self {
            profile,
            generation: previous + 1,
            token,
        })
    }

    pub fn profile(&self) -> AudioProfile {
        self.profile
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Deliver only through the already-authenticated control connection.
    pub fn hello(&self) -> [u8; HELLO_BYTES] {
        let mut bytes = [0; HELLO_BYTES];
        bytes[..8].copy_from_slice(MAGIC);
        bytes[8..72].copy_from_slice(self.token.as_bytes());
        bytes[72..80].copy_from_slice(&self.generation.to_be_bytes());
        bytes[80] = self.profile.direction as u8;
        bytes[81] = self.profile.direction.channels() as u8;
        bytes[82..86].copy_from_slice(&SAMPLE_RATE.to_be_bytes());
        bytes[86..88].copy_from_slice(&(BLOCK_FRAMES as u16).to_be_bytes());
        bytes[88] = self.profile.processing as u8;
        bytes[89] = u8::from(self.profile.background);
        bytes[90..92].copy_from_slice(&self.profile.buffer_ms.to_be_bytes());
        bytes
    }

    /// Frame validation belongs to this already-admitted transport; no peer
    /// sends an echo of the host's grant.
    pub fn reader(&self) -> FrameReader {
        FrameReader {
            generation: self.generation,
            direction: self.profile.direction,
            previous: None,
        }
    }

    /// Sequence starts at zero and cannot wrap. Timestamp is sender monotonic µs.
    pub fn encode(&self, sequence: u64, timestamp_us: u64, samples: &[i16]) -> Result<Vec<u8>> {
        self.encode_with_clock(sequence, timestamp_us, samples, None)
    }

    pub fn encode_with_clock(
        &self,
        sequence: u64,
        timestamp_us: u64,
        samples: &[i16],
        clock: Option<super::ClockSample>,
    ) -> Result<Vec<u8>> {
        let mut bytes = Vec::new();
        self.encode_into(sequence, timestamp_us, samples, clock, &mut bytes)?;
        Ok(bytes)
    }

    pub fn encode_into(
        &self,
        sequence: u64,
        timestamp_us: u64,
        samples: &[i16],
        clock: Option<super::ClockSample>,
        bytes: &mut Vec<u8>,
    ) -> Result<()> {
        ensure!(sequence < u64::MAX, "audio sequence exhausted");
        ensure!(
            samples.len() == BLOCK_FRAMES * self.profile.direction.channels(),
            "invalid PCM block size"
        );
        let size = samples.len() * 2 + super::CLOCK_BYTES;
        let encoded_clock = super::ClockSample::encode(clock)?;
        bytes.resize(FRAME_HEADER_BYTES + size, 0);
        self.write_header(sequence, timestamp_us, bytes);
        bytes[FRAME_HEADER_BYTES..FRAME_HEADER_BYTES + super::CLOCK_BYTES]
            .copy_from_slice(&encoded_clock);
        for (sample, output) in samples.iter().zip(
            bytes[28 + super::CLOCK_BYTES..]
                .as_chunks_mut::<2>()
                .0
                .iter_mut(),
        ) {
            output.copy_from_slice(&sample.to_le_bytes());
        }
        Ok(())
    }
    fn write_header(&self, sequence: u64, timestamp_us: u64, bytes: &mut [u8]) {
        let size = bytes.len() - FRAME_HEADER_BYTES;
        bytes[..8].copy_from_slice(&self.generation.to_be_bytes());
        bytes[8..16].copy_from_slice(&sequence.to_be_bytes());
        bytes[16..24].copy_from_slice(&timestamp_us.to_be_bytes());
        bytes[24..26].copy_from_slice(&(size as u16).to_be_bytes());
        bytes[26] = self.profile.direction as u8;
        bytes[27] = 0;
    }
}

#[derive(Clone, Debug)]
pub struct PcmBlock {
    pub(super) samples: [i16; MAX_SAMPLES],
    pub(super) channels: usize,
    pub discontinuity: bool,
    pub clock: Option<super::ClockSample>,
}

const PIPE_PREFIX: usize = 1 + super::CLOCK_BYTES;

impl Direction {
    pub const fn pipe_record_bytes(self) -> usize {
        PIPE_PREFIX + self.channels() * BLOCK_FRAMES * size_of::<i16>()
    }
}

/// One connection keeps this storage until the original native write finishes.
pub struct PipeStaging([u8; Direction::Speakers.pipe_record_bytes()]);

impl Default for PipeStaging {
    fn default() -> Self {
        Self([0; Direction::Speakers.pipe_record_bytes()])
    }
}

struct ValidatedHeader {
    size: usize,
    sequence: u64,
    timestamp: u64,
    discontinuity: bool,
}

/// Exclusive until completion or cancellation. Dropping this loan leaves
/// reader state unchanged. The transport must retire after partial receipt.
pub struct StagedFrame<'a, 'r> {
    record: &'a mut [u8],
    frames: &'r mut FrameReader,
    header: ValidatedHeader,
}

impl PipeStaging {
    pub fn begin<'a, 'r>(
        &'a mut self,
        frames: &'r mut FrameReader,
        header: &[u8],
    ) -> Result<StagedFrame<'a, 'r>> {
        let header = frames.parse_header(header)?;
        Ok(StagedFrame {
            record: &mut self.0[..1 + header.size],
            frames,
            header,
        })
    }
}

impl<'a> StagedFrame<'a, '_> {
    pub fn payload(&mut self) -> &mut [u8] {
        &mut self.record[1..]
    }

    pub fn finish(self) -> Result<&'a [u8]> {
        let view = self.frames.commit_payload(self.header, &self.record[1..])?;
        self.record[0] = u8::from(view.discontinuity);
        Ok(self.record)
    }
}

fn pipe_metadata(direction: Direction, bytes: &[u8]) -> Result<(bool, Option<super::ClockSample>)> {
    ensure!(
        bytes.len() == direction.pipe_record_bytes(),
        "invalid native audio packet length"
    );
    ensure!(bytes[0] <= 1, "invalid native audio discontinuity");
    Ok((
        bytes[0] != 0,
        super::ClockSample::decode(&bytes[1..PIPE_PREFIX])?,
    ))
}

/// A complete decoded microphone frame owned by the native mono handoff.
pub struct MonoPcmBlock {
    samples: [i16; BLOCK_FRAMES],
    pub discontinuity: bool,
    clock: Option<super::ClockSample>,
}

impl MonoPcmBlock {
    pub fn decode_pipe(bytes: &[u8]) -> Result<Self> {
        let (discontinuity, clock) = pipe_metadata(Direction::Microphone, bytes)?;
        let pcm = &bytes[PIPE_PREFIX..];
        let samples = std::array::from_fn(|i| i16::from_le_bytes([pcm[i * 2], pcm[i * 2 + 1]]));
        Ok(Self {
            samples,
            discontinuity,
            clock,
        })
    }

    /// Expand only when handing the frame to a channel-generic PCM queue.
    pub fn into_pcm(self) -> PcmBlock {
        let mut samples = [0; MAX_SAMPLES];
        samples[..BLOCK_FRAMES].copy_from_slice(&self.samples);
        PcmBlock {
            samples,
            channels: Direction::Microphone.channels(),
            discontinuity: self.discontinuity,
            clock: self.clock,
        }
    }
}

impl PcmBlock {
    pub fn decode_pipe(direction: Direction, bytes: &[u8]) -> Result<Self> {
        let (discontinuity, clock) = pipe_metadata(direction, bytes)?;
        let mut block = Self::from_le_bytes(direction, &bytes[PIPE_PREFIX..])?;
        block.clock = clock;
        block.discontinuity = discontinuity;
        Ok(block)
    }

    pub fn encode_pipe(&self, bytes: &mut [u8]) -> Result<()> {
        ensure!(
            bytes.len() == PIPE_PREFIX + size_of_val(self.samples()),
            "invalid native audio packet length"
        );
        let clock = super::ClockSample::encode(self.clock)?;
        bytes[0] = u8::from(self.discontinuity);
        bytes[1..PIPE_PREFIX].copy_from_slice(&clock);
        for (sample, out) in self
            .samples()
            .iter()
            .zip(bytes[PIPE_PREFIX..].as_chunks_mut::<2>().0)
        {
            *out = sample.to_le_bytes();
        }
        Ok(())
    }

    /// Trusted native PCM still receives exact size/channel validation.
    pub fn from_le_bytes(direction: Direction, bytes: &[u8]) -> Result<Self> {
        ensure!(
            bytes.len() == BLOCK_FRAMES * direction.channels() * 2,
            "invalid PCM block length"
        );
        let mut block = Self {
            samples: [0; MAX_SAMPLES],
            channels: direction.channels(),
            discontinuity: false,
            clock: None,
        };
        for (sample, bytes) in block
            .samples
            .iter_mut()
            .zip(bytes.as_chunks::<2>().0.iter())
        {
            *sample = i16::from_le_bytes([bytes[0], bytes[1]]);
        }
        Ok(block)
    }

    pub fn samples(&self) -> &[i16] {
        &self.samples[..BLOCK_FRAMES * self.channels]
    }
}

/// Borrowed PCM validated together with its clock and sequence. No native types.
pub struct PcmView<'a> {
    pub pcm: &'a [u8],
    pub clock: Option<super::ClockSample>,
    pub discontinuity: bool,
}

pub struct FrameReader {
    generation: u64,
    direction: Direction,
    previous: Option<(u64, u64)>,
}

/// Sender sequence ownership, including capture discontinuities and exhaustion.
pub struct FrameWriter {
    grant: AudioGrant,
    next: u64,
    previous_time: Option<u64>,
}
impl FrameWriter {
    pub fn new(grant: AudioGrant) -> Self {
        Self {
            grant,
            next: 0,
            previous_time: None,
        }
    }
    pub fn encode(&mut self, block: &PcmBlock, timestamp_us: u64) -> Result<Vec<u8>> {
        let mut bytes = Vec::new();
        self.encode_into(block, timestamp_us, &mut bytes)?;
        Ok(bytes)
    }
    pub fn encode_into(
        &mut self,
        block: &PcmBlock,
        timestamp_us: u64,
        bytes: &mut Vec<u8>,
    ) -> Result<()> {
        let sequence = self.sequence(block.discontinuity, timestamp_us)?;
        self.grant
            .encode_into(sequence, timestamp_us, block.samples(), block.clock, bytes)?;
        self.commit(sequence, timestamp_us);
        Ok(())
    }

    /// The caller fills the entire native record at FRAME_HEADER_BYTES - 1
    /// and holds the packet through its last write. Only the header changes.
    pub fn frame_pipe(&mut self, packet: &mut [u8], timestamp_us: u64) -> Result<()> {
        let record = packet
            .get(FRAME_HEADER_BYTES - 1..)
            .ok_or_else(|| anyhow::anyhow!("missing audio header"))?;
        let (discontinuity, _) = pipe_metadata(self.grant.profile.direction, record)?;
        let sequence = self.sequence(discontinuity, timestamp_us)?;
        self.grant.write_header(sequence, timestamp_us, packet);
        self.commit(sequence, timestamp_us);
        Ok(())
    }

    fn sequence(&self, discontinuity: bool, timestamp_us: u64) -> Result<u64> {
        ensure!(
            self.previous_time.is_none_or(|last| timestamp_us > last),
            "audio clock did not advance"
        );
        let skip = u64::from(discontinuity && self.next != 0);
        ensure!(self.next < u64::MAX - skip, "audio sequence exhausted");
        Ok(self.next + skip)
    }
    fn commit(&mut self, sequence: u64, timestamp_us: u64) {
        self.next = sequence + 1;
        self.previous_time = Some(timestamp_us);
    }
}

impl FrameReader {
    /// Check the entire fixed header before allocating or waiting for payload.
    /// Adapter must use an exact, bounded read and retire the connection on error.
    pub fn payload_bytes(&self, header: &[u8]) -> Result<usize> {
        Ok(self.parse_header(header)?.size)
    }

    fn parse_header(&self, header: &[u8]) -> Result<ValidatedHeader> {
        ensure!(
            header.len() == FRAME_HEADER_BYTES,
            "invalid audio frame header"
        );
        ensure!(
            header[..8] == self.generation.to_be_bytes(),
            "stale audio generation"
        );
        ensure!(
            header[26] == self.direction as u8 && header[27] == 0,
            "invalid audio frame flags/direction"
        );
        let size = u16::from_be_bytes(header[24..26].try_into()?) as usize;
        ensure!(
            size == BLOCK_FRAMES * self.direction.channels() * 2 + super::CLOCK_BYTES,
            "invalid audio payload size"
        );
        let (sequence, timestamp, discontinuity) = self.sequence(header)?;
        Ok(ValidatedHeader {
            size,
            sequence,
            timestamp,
            discontinuity,
        })
    }

    fn sequence(&self, header: &[u8]) -> Result<(u64, u64, bool)> {
        #[cfg(test)]
        CHECKS.with(|count| count.set(count.get() + 1));
        let sequence = u64::from_be_bytes(header[8..16].try_into()?);
        let timestamp = u64::from_be_bytes(header[16..24].try_into()?);
        ensure!(sequence < u64::MAX, "audio sequence exhausted");
        let discontinuity = if let Some((last, time)) = self.previous {
            ensure!(
                sequence > last && timestamp > time,
                "replayed or reordered audio"
            );
            sequence != last + 1
        } else {
            ensure!(sequence == 0, "audio must start at sequence zero");
            false
        };
        Ok((sequence, timestamp, discontinuity))
    }

    /// Validate borrowed storage without materializing native PCM. State advances
    /// only after all header, size and clock checks succeed. Adapter retires a
    /// connection on partial I/O; the view cannot outlive its input storage.
    pub fn validate_parts<'a>(&mut self, header: &[u8], payload: &'a [u8]) -> Result<PcmView<'a>> {
        self.commit_payload(self.parse_header(header)?, payload)
    }

    fn commit_payload<'a>(
        &mut self,
        header: ValidatedHeader,
        payload: &'a [u8],
    ) -> Result<PcmView<'a>> {
        let ValidatedHeader {
            size,
            sequence,
            timestamp,
            discontinuity,
        } = header;
        ensure!(
            payload.len() == size,
            "truncated or oversized audio payload"
        );
        let clock = super::ClockSample::decode(&payload[..super::CLOCK_BYTES])?;
        self.previous = Some((sequence, timestamp));
        Ok(PcmView {
            pcm: &payload[super::CLOCK_BYTES..],
            clock,
            discontinuity,
        })
    }

    /// No state advances until header and complete payload both validate.
    pub fn decode(&mut self, bytes: &[u8]) -> Result<PcmBlock> {
        ensure!(bytes.len() >= FRAME_HEADER_BYTES, "truncated audio frame");
        let view =
            self.validate_parts(&bytes[..FRAME_HEADER_BYTES], &bytes[FRAME_HEADER_BYTES..])?;
        let mut block = PcmBlock {
            samples: [0; MAX_SAMPLES],
            channels: self.direction.channels(),
            discontinuity: view.discontinuity,
            clock: view.clock,
        };
        for (output, input) in block
            .samples
            .iter_mut()
            .zip(view.pcm.as_chunks::<2>().0.iter())
        {
            *output = i16::from_le_bytes([input[0], input[1]]);
        }
        Ok(block)
    }
}

#[cfg(test)]
mod writer_tests {
    use super::*;
    #[test]
    fn t2477_pipe_errors_preserve_record_and_sequence() {
        let mut writer = FrameWriter::new(crate::audio::tests::grant(Direction::Speakers));
        let size = FRAME_HEADER_BYTES - 1 + Direction::Speakers.pipe_record_bytes();
        let mut packet = vec![0; size + 1];
        for len in (0..size).chain([size + 1]) {
            assert!(writer.frame_pipe(&mut packet[..len], 10).is_err());
        }
        packet.truncate(size);
        for bad in [27, 28] {
            packet[bad] = 255;
            let old = packet.clone();
            assert!(writer.frame_pipe(&mut packet, 10).is_err());
            assert_eq!(packet, old);
            packet[bad] = 0;
        }
        writer.next = u64::MAX - 1;
        packet[27] = 1;
        assert!(writer.frame_pipe(&mut packet, 10).is_err());
        assert_eq!(packet[27], 1);
        packet[27] = 0;
        writer.frame_pipe(&mut packet, 10).unwrap();
        assert!(writer.frame_pipe(&mut packet, 11).is_err());
    }

    #[test]
    fn t719_sender_preserves_first_sequence_gaps_and_atomic_rejection() {
        let grant = crate::audio::tests::grant(Direction::Speakers);
        let mut reader = grant.reader();
        let mut writer = FrameWriter::new(grant);
        let mut block = PcmBlock::from_le_bytes(Direction::Speakers, &[0; 1920]).unwrap();
        block.discontinuity = true;
        assert!(
            !reader
                .decode(&writer.encode(&block, 10).unwrap())
                .unwrap()
                .discontinuity
        );
        for time in [0, 9, 10] {
            assert!(writer.encode(&block, time).is_err());
        }
        assert!(
            reader
                .decode(&writer.encode(&block, 11).unwrap())
                .unwrap()
                .discontinuity
        );
        block.discontinuity = false;
        assert!(
            !reader
                .decode(&writer.encode(&block, 12).unwrap())
                .unwrap()
                .discontinuity
        );
        let mono = PcmBlock::from_le_bytes(Direction::Microphone, &[0; 960]).unwrap();
        assert!(writer.encode(&mono, 13).is_err());
        writer.next = u64::MAX - 1;
        assert!(writer.encode(&block, 13).is_ok());
        assert!(writer.encode(&block, 14).is_err());
        block.discontinuity = true;
        assert!(writer.encode(&block, 14).is_err());
        let mut final_clock = FrameWriter::new(crate::audio::tests::grant(Direction::Speakers));
        assert!(final_clock.encode(&block, u64::MAX).is_ok());
        assert!(final_clock.encode(&block, u64::MAX).is_err());
    }
}

#[cfg(test)]
thread_local! { static CHECKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

#[test]
fn t2727_single_parse() {
    let grant = super::tests::grant(Direction::Microphone);
    let mut frames = grant.reader();
    let mut staging = PipeStaging::default();
    CHECKS.with(|count| count.set(0));
    for n in 0..10000 {
        let bytes = grant.encode(n, n, &[0; BLOCK_FRAMES]).unwrap();
        let (header, body) = bytes.split_at(FRAME_HEADER_BYTES);
        let mut staged = staging.begin(&mut frames, header).unwrap();
        staged.payload().copy_from_slice(body);
        assert_eq!(&staged.finish().unwrap()[1..], body);
    }
    assert_eq!(CHECKS.with(|count| count.get()), 10000);
}
