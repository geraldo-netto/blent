//! T1865. Measure only the speaker writer in an isolated test process.
use super::*;
use blent_config::audio::{AudioProfile, ClockSample, CLOCK_BYTES};

#[path = "../../../tests/support/count_alloc.rs"]
mod counts;

const LENGTH: usize = 1 + CLOCK_BYTES + BYTES;

struct TwoPackets<'a> {
    running: &'a AtomicBool,
    bytes: Vec<u8>,
}

impl Write for TwoPackets<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.bytes.extend_from_slice(bytes);
        if self.bytes.len() >= 2 * LENGTH {
            self.running.store(false, Ordering::Release);
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn measure_packets() {
    let queue = Mutex::new(PcmQueue::new(AudioProfile::new(Direction::Speakers)).unwrap());
    let clock = Some(ClockSample {
        epoch: 1,
        frames: 2,
        nanos: 3,
    });
    let mut block = PcmBlock::from_le_bytes(Direction::Speakers, &[123; BYTES]).unwrap();
    block.clock = clock;
    block.discontinuity = true;
    queue.lock().unwrap().push(block, 0).unwrap();
    let running = AtomicBool::new(true);
    let mut writer = TwoPackets {
        running: &running,
        bytes: Vec::with_capacity(2 * LENGTH),
    };
    counts::ACTIVE.store(true, Ordering::Relaxed);
    let result = output(&mut writer, &queue, Instant::now(), &running);
    counts::ACTIVE.store(false, Ordering::Relaxed);
    result.unwrap();
    assert_eq!(writer.bytes[0], 1);
    assert_eq!(
        &writer.bytes[1..1 + CLOCK_BYTES],
        &ClockSample::encode(clock).unwrap()
    );
    assert_eq!(&writer.bytes[1 + CLOCK_BYTES..LENGTH], &[123; BYTES]);
    assert_eq!(&writer.bytes[LENGTH..], &[0; LENGTH]);
    assert_eq!(
        counts::ALLOCS.load(Ordering::Relaxed),
        0,
        "two speaker output ticks allocated"
    );
}

#[test]
fn t1865_speaker_writer_uses_no_heap_and_clears_silence() {
    const CHILD: &str = "BLENT_T1865_TEST_CHILD";
    if std::env::var_os(CHILD).is_some() {
        measure_packets();
        return;
    }
    let test_name = std::thread::current();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test_name.name().unwrap(), "--nocapture"])
        .env(CHILD, "1")
        .status()
        .unwrap();
    assert!(status.success());
}
