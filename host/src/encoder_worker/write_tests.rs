//! T1492: packet failures remain terminal and reach the worker exit status.
use super::*;
use std::time::Duration;

#[test]
fn t1492_invalid_packet_permanently_stops_the_original_output() {
    for size in [wire::MAX_PACKET + 1, 0] {
        let file = tempfile::tempfile().unwrap();
        let observed = file.try_clone().unwrap();
        let pipe = Pipe::new(file, crate::encoder_io::StopSignal::new().unwrap());
        assert!(pipe.write(&vec![1; size], true).is_err());
        assert!(pipe.stop.requested());
        let second = pipe.write(&[1; 16], true);
        assert!(
            second.is_err(),
            "T1492 output resumed after its original packet failure"
        );
        assert_eq!(observed.metadata().unwrap().len(), 0);
        assert_eq!(
            format!("{:#}", pipe.finish(Ok(())).unwrap_err()),
            "Encoder packet output failed: Invalid encoded packet size"
        );
    }
}

#[test]
fn t1492_first_io_failure_survives_later_packet_and_encoder_errors() {
    let file = tempfile::NamedTempFile::new().unwrap();
    let pipe = Pipe::new(
        std::fs::File::open(file.path()).unwrap(),
        crate::encoder_io::StopSignal::new().unwrap(),
    );
    assert!(pipe.write(&[1; 16], true).is_err());
    assert!(pipe.stop.requested());
    assert!(pipe.write(&[], true).is_err());
    let error = pipe
        .finish(Err(anyhow::anyhow!("later encoder error")))
        .unwrap_err();
    assert_eq!(error.to_string(), "Encoder packet output failed");
    assert_eq!(
        error
            .downcast_ref::<std::io::Error>()
            .unwrap()
            .raw_os_error(),
        Some(libc::EBADF)
    );
    assert_eq!(file.as_file().metadata().unwrap().len(), 0);
}

#[test]
fn t1492_successful_output_preserves_packet_bytes_and_encoder_result() {
    for failure in [false, true] {
        let file = tempfile::NamedTempFile::new().unwrap();
        let pipe = Pipe::new(
            file.reopen().unwrap(),
            crate::encoder_io::StopSignal::new().unwrap(),
        );
        pipe.write(&[1; 3], true).unwrap();
        assert!(!pipe.stop.requested());
        let result = if failure {
            Err(anyhow::anyhow!("encoder failure"))
        } else {
            Ok(())
        };
        let result = pipe.finish(result);
        assert_eq!(
            std::fs::read(file.path()).unwrap(),
            [0, 0, 0, 3, 1, 1, 1, 1]
        );
        assert_eq!(
            result.err().map(|error| error.to_string()),
            failure.then(|| "encoder failure".to_owned())
        );
    }
}

#[test]
fn t1492_completion_requires_exclusive_unpoisoned_output() {
    let pipe = Pipe::new(
        tempfile::tempfile().unwrap(),
        crate::encoder_io::StopSignal::new().unwrap(),
    );
    let retained = pipe.clone();
    assert_eq!(
        pipe.finish(Ok(())).unwrap_err().to_string(),
        "Encoder packet output still owned"
    );
    retained.finish(Ok(())).unwrap();
    let pipe = Pipe::new(
        tempfile::tempfile().unwrap(),
        crate::encoder_io::StopSignal::new().unwrap(),
    );
    let writer = pipe.clone();
    assert!(std::thread::spawn(move || {
        let _guard = writer.state.lock().unwrap();
        panic!("T1492 deliberate writer poison");
    })
    .join()
    .is_err());
    assert_eq!(
        pipe.finish(Ok(())).unwrap_err().to_string(),
        "Encoder packet output poisoned"
    );
}

#[tokio::test]
async fn t1492_native_worker_reports_packet_write_failure() {
    let mut producer = crate::encoder::raw_tests::Producer::new();
    let generation = producer.command("generation");
    let profile = tests::job();
    let executable = test_executable(std::env::var_os("BLENT_TEST_ENCODER_EXECUTABLE")).unwrap();
    let errors = tempfile::NamedTempFile::new().unwrap();
    let mut command = tokio::process::Command::new(executable);
    command.args([wire::ARGUMENT, &profile.encode().unwrap(), "/unused"]);
    command.stdin(std::process::Stdio::piped());
    command.stdout(
        std::fs::OpenOptions::new()
            .write(true)
            .open("/dev/full")
            .unwrap(),
    );
    command.stderr(errors.reopen().unwrap());
    producer.socket.attach(&mut command).unwrap();
    let mut child = blent_config::commands::OwnedChild::spawn(&mut command).unwrap();
    // T1825: Tokio wait closes attached stdin. Hold control open so the worker
    // finishes on the actual failed write even if capture submission wins the race.
    let control = child.take_stdin().unwrap();
    let completion = child.completion();
    tests::handshake(&mut producer, generation).await;
    assert_eq!(producer.command("frame 96"), 1);
    let status = child.finish(Duration::from_secs(5)).await.unwrap();
    drop(control);
    assert!(completion.is_complete());
    let error = std::fs::read_to_string(errors.path()).unwrap();
    assert!(
        !status.success(),
        "T1492 worker hid its packet write failure: {error}"
    );
    assert!(error.contains("Encoder packet output failed"), "{error}");
    assert!(error.contains("No space left on device"), "{error}");
}

struct ShortWrites(Vec<u8>);

impl Write for ShortWrites {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        let count = data.len().min(3);
        self.0.extend_from_slice(&data[..count]);
        Ok(count)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn t2302_synchronous_worker_borrows_small_packets_through_partial_writes() {
    use crate::allocation_probe::{cpu_ns, measure};
    let mut input = tempfile::NamedTempFile::new().unwrap();
    const FRAMES: usize = 64;
    input
        .write_all(&vec![128; 64 * 64 * 3 / 2 * FRAMES])
        .unwrap();
    let stop = crate::encoder_io::StopSignal::new().unwrap();
    let mut bytes = 0;
    let mut packets = 0;
    let mut output = ShortWrites(Vec::new());
    let start = cpu_ns();
    let (result, counts) = measure(|| {
        crate::encoder::encode_stream(
            input.path(),
            "libx264",
            64,
            64,
            60,
            500,
            20,
            Arc::new(AtomicBool::new(true)),
            stop.clone(),
            None,
            4,
            1,
            "",
            1,
            |data, key| {
                output.0.clear();
                write_packet(&mut output, data, key)?;
                assert_eq!(output.0[..5], wire::packet_header(data.len(), key)?);
                assert_eq!(&output.0[5..], data);
                bytes += data.len();
                packets += 1;
                if packets == FRAMES {
                    stop.request();
                }
                Ok(())
            },
        )
    });
    result.unwrap();
    let cpu = cpu_ns() - start;
    assert_eq!(packets, FRAMES);
    assert!(bytes > 0);
    eprintln!(
        "T2302 packets={packets} payload_bytes={bytes} copied_bytes={} caller_cpu_ns={cpu}",
        counts.explicit_copy_bytes
    );
    assert_eq!(counts.explicit_copy_bytes, 0);
}
