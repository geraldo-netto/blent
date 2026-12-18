//! Complete microphone packets move from one IPC reader to one PipeWire listener.
//! A slot keeps its original sequence and capture time until transfer or replacement.
use anyhow::Result;
use blent_config::audio::{MonoPcmBlock, PcmQueue};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc, Mutex,
};
use std::time::Instant;

struct Packet {
    sequence: u64,
    captured: u64,
    block: MonoPcmBlock,
}

struct Slots {
    packets: Box<[Mutex<Option<Packet>>]>,
    published: AtomicU64,
}

impl Slots {
    fn at(&self, sequence: u64) -> &Mutex<Option<Packet>> {
        &self.packets[(sequence % self.packets.len() as u64) as usize]
    }
}

pub(super) struct Input {
    slots: Arc<Slots>,
    next: u64,
}

pub(super) struct Playback {
    slots: Arc<Slots>,
    next: u64,
    gap: bool,
}

pub(super) fn channel(queue: &PcmQueue) -> (Input, Playback) {
    let capacity = queue.capacity_blocks();
    let slots = Arc::new(Slots {
        packets: (0..capacity).map(|_| Mutex::default()).collect(),
        published: AtomicU64::new(0),
    });
    (
        Input {
            slots: slots.clone(),
            next: 0,
        },
        Playback {
            slots,
            next: 0,
            gap: false,
        },
    )
}

impl Input {
    pub(super) fn push(&mut self, block: MonoPcmBlock, captured: u64) -> Result<()> {
        let next = self
            .next
            .checked_add(1)
            .ok_or_else(|| anyhow::anyhow!("audio packet sequence exhausted"))?;
        *self
            .slots
            .at(self.next)
            .lock()
            .map_err(|_| anyhow::anyhow!("audio input slot poisoned"))? = Some(Packet {
            sequence: self.next,
            captured,
            block,
        });
        self.next = next;
        self.slots.published.store(next, Ordering::Release);
        Ok(())
    }
}

impl Playback {
    pub(super) fn transfer(&mut self, queue: &mut PcmQueue, epoch: Instant) {
        let end = self.slots.published.load(Ordering::Acquire);
        let first = end.saturating_sub(self.slots.packets.len() as u64);
        if self.next < first {
            self.next = first;
            self.gap = true;
        }
        let now = epoch.elapsed().as_millis() as u64;
        while self.next < end {
            let Some(mut packet) = self.take_next() else {
                break;
            };
            packet.block.discontinuity |= self.gap;
            self.gap = queue
                .push_captured(packet.block.into_pcm(), packet.captured, now)
                .is_err();
        }
    }

    fn take_next(&mut self) -> Option<Packet> {
        let mut slot = self.slots.at(self.next).try_lock().ok()?;
        if slot.as_ref()?.sequence != self.next {
            return None;
        }
        self.next += 1;
        slot.take()
    }
}

#[cfg(test)]
impl Input {
    pub(super) fn hold_next(&self) -> impl Drop + '_ {
        self.slots.at(self.next).lock().unwrap()
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use blent_config::audio::{AudioProfile, Direction};

    pub(in crate::native) fn mono(samples: &[u8]) -> MonoPcmBlock {
        let mut record = [0; Direction::Microphone.pipe_record_bytes()];
        record[1 + blent_config::audio::CLOCK_BYTES..].copy_from_slice(samples);
        MonoPcmBlock::decode_pipe(&record).unwrap()
    }

    fn block(byte: u8) -> MonoPcmBlock {
        mono(&[byte; 960])
    }

    #[test]
    fn t2558_microphone_slot_uses_only_mono_sample_storage() {
        let generic =
            std::mem::size_of::<Mutex<Option<(u64, u64, blent_config::audio::PcmBlock)>>>();
        let mono = std::mem::size_of::<Mutex<Option<Packet>>>();
        let unused_stereo = std::mem::size_of::<[i16; blent_config::audio::BLOCK_FRAMES]>();
        assert!(
            generic >= mono + unused_stereo,
            "generic={generic} microphone={mono}"
        );
    }

    #[test]
    fn t1587_wrap_retries_original_slot_then_keeps_latest_target_in_order() {
        for target in [20, 40, 190, 200] {
            let mut profile = AudioProfile::new(Direction::Microphone);
            profile.buffer_ms = target;
            let mut queue = PcmQueue::new(profile).unwrap();
            let (mut producer, mut playback) = channel(&queue);
            let capacity = queue.capacity_blocks() as u8;
            let epoch = Instant::now();
            for sequence in 0..capacity {
                producer.push(block(sequence), 0).unwrap();
            }
            let held = producer.hold_next();
            playback.transfer(&mut queue, epoch);
            assert_eq!(queue.queued_frames(), 0);
            drop(held);
            producer.push(block(capacity), 0).unwrap();
            playback.transfer(&mut queue, epoch);
            let mut received = Vec::new();
            while let Some(packet) = queue.pop(epoch.elapsed().as_millis() as u64).unwrap() {
                assert_eq!(packet.discontinuity, received.is_empty());
                received.push(packet.samples()[0] as u16 / 257);
            }
            let first = if u16::from(capacity) > target / 10 + 1 {
                u16::from(capacity) + 1 - target / 10
            } else {
                1
            };
            assert_eq!(received, (first..=u16::from(capacity)).collect::<Vec<_>>());
        }
    }

    #[test]
    fn t2318_stale_microphone_and_drift_reset_do_not_allocate() {
        crate::isolated(|| {
            use blent_config::audio::ClockSample;
            let mut queue = PcmQueue::new(AudioProfile::new(Direction::Microphone)).unwrap();
            let (mut producer, mut playback) = channel(&queue);
            let epoch = Instant::now() - std::time::Duration::from_secs(1);
            producer.push(block(1), 0).unwrap();
            let stale = crate::allocations(|| playback.transfer(&mut queue, epoch));
            assert!(playback.gap);
            let counter = |frames, nanos| {
                Some(ClockSample {
                    epoch: 1,
                    frames,
                    nanos,
                })
            };
            let mut first = block(2).into_pcm();
            first.clock = counter(0, 1);
            queue.push(first, 0).unwrap();
            queue.native_clock(counter(0, 1), 0);
            let mut second = block(3).into_pcm();
            second.clock = counter(97000, 2_000_000_001);
            queue.push(second, 2000).unwrap();
            let drift = crate::allocations(|| {
                queue.native_clock(counter(96000, 2_000_000_001), 2000);
            });
            assert_eq!(queue.queued_frames(), 0);
            let mut out = [1; 480];
            let result = queue.render(2000, &mut out).unwrap();
            assert!(result.silence && result.discontinuity);
            assert_eq!(out, [0; 480]);
            assert_eq!((stale, drift), (0, 0));
        });
    }

    #[test]
    fn t1587_stale_capture_and_exhausted_publication_cannot_replace_new_audio() {
        let mut queue = PcmQueue::new(AudioProfile::new(Direction::Microphone)).unwrap();
        let (mut producer, mut playback) = channel(&queue);
        let epoch = Instant::now() - std::time::Duration::from_secs(1);
        producer.push(block(1), 0).unwrap();
        producer.push(block(2), 1000).unwrap();
        producer.next = u64::MAX;
        assert!(producer.push(block(3), 1000).is_err());
        playback.transfer(&mut queue, epoch);
        let now = epoch.elapsed().as_millis() as u64;
        let packet = queue.pop(now).unwrap().unwrap();
        assert!(packet.discontinuity);
        assert_eq!(packet.samples()[0], 0x0202);
        assert!(queue.pop(now).unwrap().is_none());
    }
}
