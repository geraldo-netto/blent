//! T1865. Measure only the speaker writer in an isolated test process.
use super::*;
use blent_config::audio::{AudioProfile, ClockSample, CLOCK_BYTES};

use crate::counts;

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
    let measurement = counts::Measurement::begin();
    let result = output(&mut writer, &queue, Instant::now(), &running);
    let allocations = measurement.finish().allocations;
    result.unwrap();
    assert_eq!(writer.bytes[0], 1);
    assert_eq!(
        &writer.bytes[1..1 + CLOCK_BYTES],
        &ClockSample::encode(clock).unwrap()
    );
    assert_eq!(&writer.bytes[1 + CLOCK_BYTES..LENGTH], &[123; BYTES]);
    assert_eq!(&writer.bytes[LENGTH..], &[0; LENGTH]);
    assert_eq!(allocations, 0, "two speaker output ticks allocated");
}

#[test]
fn t1865_speaker_writer_uses_no_heap_and_clears_silence() {
    crate::isolated(measure_packets);
}

#[test]
fn t2729_ready_precedes_one_whole_binary_record() {
    use std::{
        io::ErrorKind,
        os::{
            fd::{AsRawFd, OwnedFd},
            unix::net::UnixDatagram,
        },
    };

    let (pipe, transmitter) = UnixDatagram::pair().unwrap();
    let mut control = File::from(OwnedFd::from(transmitter));
    let writer = binary_output(control.as_fd()).unwrap();
    assert_ne!(control.as_raw_fd(), writer.as_raw_fd());
    let mut pcm = [7; BYTES];
    pcm[BYTES - 64] = b'\n';
    let block = PcmBlock::from_le_bytes(Direction::Speakers, &pcm).unwrap();
    let queue = Mutex::new(PcmQueue::new(AudioProfile::new(Direction::Speakers)).unwrap());
    queue.lock().unwrap().push(block, 0).unwrap();
    let ready = AtomicBool::new(false);
    let running = AtomicBool::new(true);
    let mut record = [0; LENGTH];

    pipe.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let (early, announcement, length) = std::thread::scope(|scope| {
        let worker =
            scope.spawn(|| output_when_ready(writer, &queue, Instant::now(), &running, &ready));
        let observed = (|| -> std::io::Result<_> {
            pipe.set_nonblocking(true)?;
            let early = pipe.recv(&mut record);
            pipe.set_nonblocking(false)?;
            super::super::announce(&mut control, &ready)?;
            let mut announcement = [0; 7];
            let announced = pipe.recv(&mut announcement)?;
            let length = pipe.recv(&mut record)?;
            Ok((early, (announced, announcement), length))
        })();
        running.store(false, Ordering::Release);
        if observed.is_err() {
            drop(pipe);
        }
        let written = worker.join().unwrap();
        let observed = observed.unwrap();
        written.unwrap();
        observed
    });
    assert_eq!(early.unwrap_err().kind(), ErrorKind::WouldBlock);
    assert_eq!(announcement, (6, *b"READY\n\0"));
    assert_eq!(length, LENGTH);
    assert_eq!(&record[..1 + CLOCK_BYTES], &[0; 1 + CLOCK_BYTES]);
    assert_eq!(&record[1 + CLOCK_BYTES..], &pcm);
}

#[test]
fn t2729_stopped_writer_releases_its_original_pipe_and_broken_pipe_reports_failure() {
    let queue = Mutex::new(PcmQueue::new(AudioProfile::new(Direction::Speakers)).unwrap());
    let (mut original_read, original_write) = std::io::pipe().unwrap();
    let writer = binary_output(original_write.as_fd()).unwrap();
    drop(original_write);
    output_when_ready(
        writer,
        &queue,
        Instant::now(),
        &AtomicBool::new(false),
        &AtomicBool::new(true),
    )
    .unwrap();
    assert_eq!(original_read.read(&mut [0]).unwrap(), 0);

    let (peer, transmitter) = std::io::pipe().unwrap();
    let writer = binary_output(transmitter.as_fd()).unwrap();
    drop(peer);
    let error = output_when_ready(
        writer,
        &queue,
        Instant::now(),
        &AtomicBool::new(true),
        &AtomicBool::new(true),
    )
    .unwrap_err();
    assert_eq!(
        error.downcast_ref::<std::io::Error>().unwrap().kind(),
        std::io::ErrorKind::BrokenPipe
    );
}

fn refused_binary_output() {
    let output = File::open("/dev/null").unwrap();
    // This test reexecutes in a private process before changing its descriptor grant.
    let mut original = std::mem::MaybeUninit::<libc::rlimit>::uninit();
    assert_eq!(
        unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, original.as_mut_ptr()) },
        0
    );
    let original = unsafe { original.assume_init() };
    let no_new_descriptors = libc::rlimit {
        rlim_cur: 0,
        ..original
    };
    assert_eq!(
        unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &no_new_descriptors) },
        0
    );
    let error = binary_output(output.as_fd()).unwrap_err();
    assert_eq!(
        unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &original) },
        0
    );
    assert_eq!(error.to_string(), "Duplicate speaker audio output");
    assert!(error.downcast_ref::<std::io::Error>().is_some());
}

#[test]
fn t2729_duplication_refusal_is_explicit() {
    crate::isolated(refused_binary_output);
}
