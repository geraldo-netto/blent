//! Sink graph callback and worker transfer. Only the worker performs pipe IO.
use anyhow::{Context, Result};
use blent_config::audio::{Direction, PcmBlock, PcmQueue};
use std::{
    fs::File,
    io::{Read, Write},
    os::fd::{AsFd, BorrowedFd},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

const BYTES: usize =
    blent_config::audio::BLOCK_FRAMES * Direction::Speakers.channels() * size_of::<i16>();
pub(super) struct Capture {
    queue: Arc<Mutex<PcmQueue>>,
    epoch: Instant,
    bytes: [u8; BYTES],
    filled: usize,
    staged_at: Instant,
    pending: Option<(u64, PcmBlock)>,
    discontinuity: bool,
    clock: super::clock::Clock,
}
impl Capture {
    pub(super) fn new(queue: Arc<Mutex<PcmQueue>>, epoch: Instant) -> Self {
        Self {
            queue,
            epoch,
            bytes: [0; BYTES],
            filled: 0,
            staged_at: epoch,
            pending: None,
            discontinuity: false,
            clock: Default::default(),
        }
    }
    pub(super) fn position(&mut self, id: u32, pointer: *mut std::ffi::c_void, size: u32) {
        self.clock.position(id, pointer, size);
    }
    pub(super) fn chunk(&mut self, data: &[u8], offset: u32, size: u32, stride: i32) {
        let range = (offset as usize)
            .checked_add(size as usize)
            .and_then(|end| data.get(offset as usize..end));
        if !matches!(stride, 0 | 4)
            || !size.is_multiple_of(4)
            || size > 38400
            || !offset.is_multiple_of(4)
        {
            self.discard();
            return;
        }
        let Some(bytes) = range else {
            self.discard();
            return;
        };
        self.feed(bytes, Instant::now());
    }
    pub(super) fn discard(&mut self) {
        self.filled = 0;
        self.discontinuity = true;
    }
    pub(super) fn silence(&mut self, size: u32) {
        if size > 38400 || !size.is_multiple_of(4) {
            self.discard();
            return;
        }
        let mut remaining = size as usize;
        while remaining != 0 {
            let count = remaining.min(BYTES);
            self.feed(&[0; BYTES][..count], Instant::now());
            remaining -= count;
        }
    }
    fn feed(&mut self, mut bytes: &[u8], observed: Instant) {
        if self.filled != 0 && observed.duration_since(self.staged_at) > Duration::from_millis(200)
        {
            self.filled = 0;
            self.discontinuity = true;
        }
        self.retry_pending(Instant::now);
        while !bytes.is_empty() {
            if self.filled == 0 {
                self.staged_at = observed;
                if let Some((whole, rest)) = bytes.split_at_checked(BYTES) {
                    let block = PcmBlock::from_le_bytes(Direction::Speakers, whole).unwrap();
                    self.publish(block);
                    bytes = rest;
                    continue;
                }
            }
            let count = bytes.len().min(BYTES - self.filled);
            self.bytes[self.filled..self.filled + count].copy_from_slice(&bytes[..count]);
            #[cfg(test)]
            tests::STAGED_BYTES.set(tests::STAGED_BYTES.get() + count);
            self.filled += count;
            bytes = &bytes[count..];
            if self.filled == BYTES {
                let block = PcmBlock::from_le_bytes(Direction::Speakers, &self.bytes).unwrap();
                self.publish(block);
                self.filled = 0;
            }
        }
    }
    fn publish(&mut self, mut block: PcmBlock) {
        block.discontinuity = std::mem::take(&mut self.discontinuity) || self.pending.is_some();
        block.clock = self.clock.sample();
        let captured_ms = self.staged_at.duration_since(self.epoch).as_millis() as u64;
        self.pending = Some((captured_ms, block));
        self.retry_pending(Instant::now);
    }

    fn retry_pending(&mut self, clock: impl FnOnce() -> Instant) {
        if self.pending.is_none() {
            return;
        }
        if let Ok(mut queue) = self.queue.try_lock() {
            let (captured, block) = self.pending.take().unwrap();
            let now = clock().duration_since(self.epoch).as_millis() as u64;
            self.discontinuity |= queue.push_captured(block, captured, now).is_err();
        }
    }
}

pub(super) fn workers(
    queue: Arc<Mutex<PcmQueue>>,
    epoch: Instant,
    stop: Arc<super::stop::Signal>,
    ready: Arc<AtomicBool>,
) -> Result<()> {
    let writer = binary_output(std::io::stdout().as_fd())?;
    let stdin_stop = stop.clone();
    std::thread::spawn(move || {
        let _ = std::io::stdin().read_exact(&mut [0; 1]);
        stdin_stop.request();
    });
    std::thread::spawn(move || {
        let _ = output_when_ready(writer, &queue, epoch, &stop.running, &ready);
        stop.request();
    });
    Ok(())
}

fn binary_output(stdout: BorrowedFd<'_>) -> Result<File> {
    let writer = stdout
        .try_clone_to_owned()
        .context("Duplicate speaker audio output")?;
    Ok(File::from(writer))
}

fn output_when_ready(
    mut writer: File,
    queue: &Mutex<PcmQueue>,
    epoch: Instant,
    running: &AtomicBool,
    ready: &AtomicBool,
) -> Result<()> {
    while running.load(Ordering::Acquire) && !ready.load(Ordering::Acquire) {
        std::thread::sleep(Duration::from_millis(2));
    }
    // READY has been flushed by the native stream before binary output is admitted.
    output(&mut writer, queue, epoch, running)
}

fn output(
    writer: &mut impl Write,
    queue: &Mutex<PcmQueue>,
    epoch: Instant,
    running: &AtomicBool,
) -> Result<()> {
    static SILENCE: [u8; Direction::Speakers.pipe_record_bytes()] =
        [0; Direction::Speakers.pipe_record_bytes()];
    let mut packet = [0; Direction::Speakers.pipe_record_bytes()];
    let mut due = Instant::now();
    while running.load(Ordering::Acquire) {
        let block = queue
            .lock()
            .map_err(|_| anyhow::anyhow!("audio queue poisoned"))?
            .pop(epoch.elapsed().as_millis() as u64)?;
        let record = if let Some(block) = block {
            #[cfg(test)]
            tests::observe_encoding_queue(queue);
            block.encode_pipe(&mut packet)?;
            &packet
        } else {
            &SILENCE
        };
        writer.write_all(record)?;
        writer.flush()?;
        due += Duration::from_millis(10);
        // Slow readers cannot accumulate a burst of old pacing deadlines.
        due = due.max(Instant::now());
        std::thread::sleep(due.saturating_duration_since(Instant::now()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use blent_config::audio::AudioProfile;
    thread_local! {
        pub(super) static STAGED_BYTES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    thread_local! {
        static ENCODING_QUEUE_AVAILABLE: std::cell::Cell<Option<bool>> =
            const { std::cell::Cell::new(None) };
    }

    pub(super) fn observe_encoding_queue(queue: &Mutex<PcmQueue>) {
        if ENCODING_QUEUE_AVAILABLE.get().is_some() {
            ENCODING_QUEUE_AVAILABLE.set(Some(queue.try_lock().is_ok()));
        }
    }

    #[test]
    fn t2556_pipe_encoding_starts_after_releasing_the_capture_queue() {
        let queue = Mutex::new(PcmQueue::new(AudioProfile::new(Direction::Speakers)).unwrap());
        let block = PcmBlock::from_le_bytes(Direction::Speakers, &[7; BYTES]).unwrap();
        queue.lock().unwrap().push(block, 0).unwrap();
        let running = AtomicBool::new(true);
        let mut writer = FirstPacket {
            running: &running,
            received: Vec::new(),
        };
        ENCODING_QUEUE_AVAILABLE.set(Some(false));
        output(&mut writer, &queue, Instant::now(), &running).unwrap();
        assert_eq!(ENCODING_QUEUE_AVAILABLE.replace(None), Some(true));
        assert_eq!(
            &writer.received[writer.received.len() - BYTES..],
            &[7; BYTES]
        );
    }

    #[test]
    fn t2556_poisoned_queue_reports_failure_only_while_running() {
        let queue = Mutex::new(PcmQueue::new(AudioProfile::new(Direction::Speakers)).unwrap());
        let poisoned = std::panic::catch_unwind(|| {
            let _guard = queue.lock().unwrap();
            panic!("owned queue poison fixture");
        });
        assert!(poisoned.is_err());
        let running = AtomicBool::new(true);
        let mut writer = Vec::new();
        let epoch = Instant::now();
        let error = output(&mut writer, &queue, epoch, &running).unwrap_err();
        assert_eq!(error.to_string(), "audio queue poisoned");
        running.store(false, Ordering::Release);
        output(&mut writer, &queue, epoch, &running).unwrap();
        assert!(writer.is_empty());
    }

    #[test]
    fn t2556_expired_queue_block_produces_an_empty_wire_record() {
        let queue = Mutex::new(PcmQueue::new(AudioProfile::new(Direction::Speakers)).unwrap());
        let block = PcmBlock::from_le_bytes(Direction::Speakers, &[7; BYTES]).unwrap();
        queue.lock().unwrap().push(block, 0).unwrap();
        let running = AtomicBool::new(true);
        let mut writer = FirstPacket {
            running: &running,
            received: Vec::new(),
        };
        let epoch = Instant::now() - Duration::from_secs(1);
        output(&mut writer, &queue, epoch, &running).unwrap();
        assert_eq!(
            writer.received,
            vec![0; Direction::Speakers.pipe_record_bytes()]
        );
    }

    struct PipeRecords<'a> {
        running: &'a AtomicBool,
        records: Vec<Vec<u8>>,
        stop_after: usize,
    }

    impl Write for PipeRecords<'_> {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.records.push(bytes.to_vec());
            if self.records.len() == self.stop_after {
                self.running.store(false, Ordering::Release);
            }
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn clocked_block(clock_epoch: u64) -> PcmBlock {
        let mut block = PcmBlock::from_le_bytes(Direction::Speakers, &[7; BYTES]).unwrap();
        block.clock = Some(blent_config::audio::ClockSample {
            epoch: clock_epoch,
            frames: 123,
            nanos: 987_654,
        });
        block
    }

    #[test]
    fn t2557_silence_after_clocked_audio_has_no_pcm_or_clock_bytes() {
        let queue = Mutex::new(PcmQueue::new(AudioProfile::new(Direction::Speakers)).unwrap());
        queue.lock().unwrap().push(clocked_block(77), 0).unwrap();
        let running = AtomicBool::new(true);
        let mut writer = PipeRecords {
            running: &running,
            records: Vec::new(),
            stop_after: 2,
        };
        output(&mut writer, &queue, Instant::now(), &running).unwrap();
        let [audio, silence] = writer.records.as_slice() else {
            panic!("expected two records")
        };
        assert_eq!(audio[0], 0);
        assert_eq!(&audio[1..9], &77u64.to_be_bytes());
        assert_eq!(&audio[9..17], &123u64.to_be_bytes());
        assert_eq!(&audio[17..25], &987_654u64.to_be_bytes());
        assert_eq!(&audio[25..], &[7; BYTES]);
        assert_eq!(silence, &vec![0; Direction::Speakers.pipe_record_bytes()]);
    }

    #[test]
    fn t2557_bad_clock_cannot_write_previously_encoded_audio() {
        let queue = Mutex::new(PcmQueue::new(AudioProfile::new(Direction::Speakers)).unwrap());
        {
            let mut queue = queue.lock().unwrap();
            queue.push(clocked_block(77), 0).unwrap();
            queue.push(clocked_block(0), 0).unwrap();
        }
        let running = AtomicBool::new(true);
        let mut writer = PipeRecords {
            running: &running,
            records: Vec::new(),
            stop_after: 2,
        };
        let fault = output(&mut writer, &queue, Instant::now(), &running).unwrap_err();
        assert_eq!(fault.to_string(), "invalid native audio clock");
        assert_eq!(writer.records.len(), 1);
        assert_eq!(&writer.records[0][25..], &[7; BYTES]);
    }

    #[test]
    fn t2555_only_split_blocks_cross_staging_and_keep_exact_pcm_order() {
        let queue = Arc::new(Mutex::new(
            PcmQueue::new(AudioProfile::new(Direction::Speakers)).unwrap(),
        ));
        let epoch = Instant::now();
        let mut capture = Capture::new(queue.clone(), epoch);
        let chunk = BYTES + BYTES / 2;
        STAGED_BYTES.set(0);
        for value in [1, 2] {
            capture.chunk(&vec![value; chunk], 0, chunk as u32, 4);
        }
        let mut queue = queue.lock().unwrap();
        for (left, right) in [(0x0101, 0x0101), (0x0101, 0x0202), (0x0202, 0x0202)] {
            let block = queue
                .pop(epoch.elapsed().as_millis() as u64)
                .unwrap()
                .unwrap();
            let samples = block.samples();
            let (start, end) = samples.split_at(samples.len() / 2);
            assert!(start.iter().all(|sample| *sample == left));
            assert!(end.iter().all(|sample| *sample == right));
            assert!(!block.discontinuity);
        }
        assert!(queue
            .pop(epoch.elapsed().as_millis() as u64)
            .unwrap()
            .is_none());
        assert_eq!(STAGED_BYTES.get(), BYTES);
    }

    struct FirstPacket<'a> {
        running: &'a AtomicBool,
        received: Vec<u8>,
    }

    impl Write for FirstPacket<'_> {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.received.extend_from_slice(bytes);
            self.running.store(false, Ordering::Release);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn t1586_speaker_packet_tail_reaches_the_pipe_in_its_own_tick() {
        let queue = Mutex::new(PcmQueue::new(AudioProfile::new(Direction::Speakers)).unwrap());
        let mut pcm = [1; BYTES];
        pcm[BYTES - 64] = b'\n';
        let block = PcmBlock::from_le_bytes(Direction::Speakers, &pcm).unwrap();
        queue.lock().unwrap().push(block, 0).unwrap();
        let running = AtomicBool::new(true);
        let sink = FirstPacket {
            running: &running,
            received: Vec::new(),
        };
        let mut pipe = std::io::LineWriter::with_capacity(1024, sink);
        output(&mut pipe, &queue, Instant::now(), &running).unwrap();
        let received = &pipe.get_ref().received;
        assert_eq!(received.len(), 1 + blent_config::audio::CLOCK_BYTES + BYTES);
        assert_eq!(&received[received.len() - BYTES..], pcm);
    }

    #[test]
    fn t1872_one_contended_block_reaches_output_in_order() {
        let queue = Arc::new(Mutex::new(
            PcmQueue::new(AudioProfile::new(Direction::Speakers)).unwrap(),
        ));
        let epoch = Instant::now();
        let mut capture = Capture::new(queue.clone(), epoch);
        let held = queue.lock().unwrap();
        capture.chunk(&[1; BYTES], 0, BYTES as u32, 4);
        drop(held);
        capture.chunk(&[2; BYTES], 0, BYTES as u32, 4);
        let mut queue = queue.lock().unwrap();
        for sample in [0x0101, 0x0202] {
            let packet = queue
                .pop(epoch.elapsed().as_millis() as u64)
                .unwrap()
                .unwrap();
            assert_eq!(packet.samples()[0], sample);
            assert!(!packet.discontinuity);
        }
    }

    #[test]
    fn t1872_repeated_contention_retains_the_latest_block_and_marks_the_gap() {
        let queue = Arc::new(Mutex::new(
            PcmQueue::new(AudioProfile::new(Direction::Speakers)).unwrap(),
        ));
        let epoch = Instant::now();
        let mut capture = Capture::new(queue.clone(), epoch);
        let held = queue.lock().unwrap();
        for byte in [1, 2] {
            capture.chunk(&[byte; BYTES], 0, BYTES as u32, 4);
        }
        drop(held);
        capture.chunk(&[3; BYTES], 0, BYTES as u32, 4);
        let mut queue = queue.lock().unwrap();
        for (sample, gap) in [(0x0202, true), (0x0303, false)] {
            let block = queue
                .pop(epoch.elapsed().as_millis() as u64)
                .unwrap()
                .unwrap();
            assert_eq!((block.samples()[0], block.discontinuity), (sample, gap));
        }
    }

    #[test]
    fn t2027_split_capture_retains_first_sample_age_across_contention() {
        for (start_ms, should_survive) in [(0, false), (100, true)] {
            let epoch = Instant::now() - Duration::from_millis(190);
            let queue = Arc::new(Mutex::new(
                PcmQueue::new(AudioProfile::new(Direction::Speakers)).unwrap(),
            ));
            let mut capture = Capture::new(queue.clone(), epoch);
            let held = queue.lock().unwrap();
            capture.feed(&[1; BYTES / 2], epoch + Duration::from_millis(start_ms));
            capture.feed(&[2; BYTES / 2], epoch + Duration::from_millis(190));
            drop(held);
            capture.retry_pending(|| epoch + Duration::from_millis(220));
            let block = queue.lock().unwrap().pop(220).unwrap();
            assert_eq!(block.is_some(), should_survive, "T2027 start={start_ms}");
            if let Some(block) = block {
                assert_eq!(block.samples()[0], 0x0101);
                assert_eq!(block.samples()[959], 0x0202);
            }
        }
    }

    #[test]
    fn t2318_expired_capture_retry_and_contention_do_not_allocate() {
        crate::isolated(|| {
            let queue = Arc::new(Mutex::new(
                PcmQueue::new(AudioProfile::new(Direction::Speakers)).unwrap(),
            ));
            let mut capture = Capture::new(queue.clone(), Instant::now());
            let held = queue.lock().unwrap();
            let counts = crate::allocations(|| {
                capture.chunk(&[1; BYTES], 0, BYTES as u32, 4);
                drop(held);
                capture.epoch -= Duration::from_secs(1);
                capture.retry_pending(Instant::now);
            });
            assert!(capture.discontinuity);
            assert!(capture.pending.is_none());
            assert_eq!(counts, 0);
        });
    }

    #[test]
    fn t1872_expired_pending_capture_cannot_reenter_the_queue() {
        let queue = Arc::new(Mutex::new(
            PcmQueue::new(AudioProfile::new(Direction::Speakers)).unwrap(),
        ));
        let mut capture = Capture::new(queue.clone(), Instant::now());
        let held = queue.lock().unwrap();
        capture.chunk(&[1; BYTES], 0, BYTES as u32, 4);
        drop(held);
        capture.epoch -= Duration::from_secs(1);
        capture.chunk(&[2; BYTES], 0, BYTES as u32, 4);
        let mut queue = queue.lock().unwrap();
        let now = capture.epoch.elapsed().as_millis() as u64;
        let block = queue.pop(now).unwrap().unwrap();
        assert_eq!((block.samples()[0], block.discontinuity), (0x0202, true));
        assert!(queue.pop(now).unwrap().is_none());
    }

    #[test]
    fn t719_partial_native_frames_expire_across_capture_stalls() {
        let queue = Arc::new(Mutex::new(
            PcmQueue::new(AudioProfile::new(Direction::Speakers)).unwrap(),
        ));
        let epoch = Instant::now();
        let mut capture = Capture::new(queue.clone(), epoch);
        capture.chunk(&[1; 960], 0, 960, 4);
        std::thread::sleep(Duration::from_millis(210));
        capture.chunk(&[2; 1920], 0, 1920, 4);
        let block = queue
            .lock()
            .unwrap()
            .pop(epoch.elapsed().as_millis() as u64)
            .unwrap()
            .unwrap();
        assert!(
            block.samples().iter().all(|value| *value == 0x0202),
            "T719 stale partial native frame replayed"
        );
        assert!(block.discontinuity);
    }
    #[test]
    fn t719_capture_handles_partial_chunks_bounds_contention_and_retirement() {
        let queue = Arc::new(Mutex::new(
            PcmQueue::new(AudioProfile::new(Direction::Speakers)).unwrap(),
        ));
        let epoch = Instant::now();
        let mut capture = Capture::new(queue.clone(), epoch);
        let bytes = [123u8; BYTES];
        capture.chunk(&bytes, 0, 960, 4);
        assert_eq!(queue.lock().unwrap().queued_frames(), 0);
        capture.chunk(&bytes, 960, 960, 4);
        assert_eq!(
            queue
                .lock()
                .unwrap()
                .pop(epoch.elapsed().as_millis() as u64)
                .unwrap()
                .unwrap()
                .samples()[0],
            0x7b7b
        );
        for (offset, size, stride) in [
            (0, 1, 4),
            (0, 1920, 2),
            (1, 960, 4),
            (1920, 4, 4),
            (u32::MAX, u32::MAX, 4),
            (0, 38404, 4),
        ] {
            capture.chunk(&bytes, offset, size, stride);
            assert_eq!(capture.filled, 0);
            assert!(capture.discontinuity);
        }
        let held = queue.lock().unwrap();
        capture.chunk(&bytes, 0, 1920, 0);
        drop(held);
        assert!(capture.pending.as_ref().unwrap().1.discontinuity);
        for size in [1, 1919, 38401, u32::MAX] {
            capture.silence(size);
            assert_eq!(capture.filled, 0);
        }
        capture.chunk(&bytes, 0, 1920, 4);
        assert!(
            queue
                .lock()
                .unwrap()
                .pop(epoch.elapsed().as_millis() as u64)
                .unwrap()
                .unwrap()
                .discontinuity
        );
        assert!(output(&mut std::io::sink(), &queue, epoch, &AtomicBool::new(false)).is_ok());
        assert!(output(
            &mut &mut [0u8; 2][..],
            &queue,
            epoch,
            &AtomicBool::new(true)
        )
        .is_err());
    }
}

#[cfg(test)]
mod clock_tests {
    use super::*;
    #[test]
    fn t720_capture_attaches_native_graph_clock_and_clocked_ipc_preserves_it() {
        let queue = Arc::new(Mutex::new(
            PcmQueue::new(blent_config::audio::AudioProfile::new(Direction::Speakers)).unwrap(),
        ));
        let epoch = Instant::now();
        let mut capture = Capture::new(queue.clone(), epoch);
        let mut clock: pipewire::spa::sys::spa_io_clock = unsafe { std::mem::zeroed() };
        clock.rate.num = 1;
        clock.rate.denom = 48000;
        clock.position = 96000;
        clock.nsec = 2_000_000_001;
        capture.position(
            pipewire::spa::sys::SPA_IO_Position,
            std::ptr::from_mut(&mut clock).cast(),
            std::mem::size_of_val(&clock) as u32,
        );
        capture.chunk(&[1; BYTES], 0, BYTES as u32, 4);
        let block = queue
            .lock()
            .unwrap()
            .pop(epoch.elapsed().as_millis() as u64)
            .unwrap()
            .unwrap();
        assert_eq!(block.clock.unwrap().frames, 96000);
        queue
            .lock()
            .unwrap()
            .push(block, epoch.elapsed().as_millis() as u64)
            .unwrap();
        let mut buffer = [0; 1945];
        assert!(output(&mut &mut buffer[..], &queue, epoch, &AtomicBool::new(true)).is_err());
        let stamp = blent_config::audio::ClockSample::decode(&buffer[1..25])
            .unwrap()
            .unwrap();
        assert_eq!(stamp.frames, 96000);
        assert_eq!(&buffer[25..], &[1; BYTES]);
        assert!(output(&mut std::io::sink(), &queue, epoch, &AtomicBool::new(false)).is_ok());
    }
}

#[cfg(test)]
#[path = "output_test.rs"]
mod output_test;
