//! T418: actual C producer, exec descriptor handoff, libavcodec retained buffers.
use super::{shared, Backing};
use crate::encoder_io::StopSignal;
use crate::raw_memory::{Mapping, Reader};
use crate::raw_socket::Socket;
use blent_config::raw_frame::*;
use std::io::{BufRead, BufReader, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

pub(crate) struct Producer {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    pub(crate) socket: Socket,
    _directory: tempfile::TempDir,
}

impl Producer {
    pub(crate) fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let binary = directory.path().join("producer");
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let output = Command::new("cc")
            .args([
                "-O1",
                "-g",
                "-fsanitize=address,undefined",
                "-fno-pie",
                "-no-pie",
                "-I",
            ])
            .arg(root.join("evdi"))
            .arg(root.join("tests/raw_producer.c"))
            .arg(root.join("evdi/raw_ring.c"))
            .arg("-o")
            .arg(&binary)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let (socket, endpoint) = Socket::pair().unwrap();
        let mut command = tokio::process::Command::new(binary);
        endpoint.attach(&mut command).unwrap();
        command.stdin(Stdio::piped()).stdout(Stdio::piped());
        let mut child = command.as_std_mut().spawn().unwrap();
        Self {
            input: child.stdin.take().unwrap(),
            output: BufReader::new(child.stdout.take().unwrap()),
            child,
            socket,
            _directory: directory,
        }
    }

    pub(crate) fn command(&mut self, command: &str) -> i32 {
        writeln!(self.input, "{command}").unwrap();
        self.input.flush().unwrap();
        let mut line = String::new();
        self.output.read_line(&mut line).unwrap();
        line.trim().parse().unwrap()
    }

    fn reader(&mut self, dimensions: (u32, u32)) -> Reader {
        let reader = Reader::with_nonce(
            self.socket.clone(),
            dimensions,
            4,
            crate::encoder_worker::nonce().unwrap(),
        )
        .unwrap();
        assert_eq!(self.command("service"), 1);
        reader
    }

    fn frame(&mut self, reader: &mut Reader, value: u8) -> ffmpeg_next::frame::Video {
        assert_eq!(self.command(&format!("frame {value}")), 1);
        let mut frame = ffmpeg_next::frame::Video::empty();
        shared::attach(
            &mut frame,
            reader.next(&StopSignal::new().unwrap()).unwrap().unwrap(),
        )
        .unwrap();
        frame
    }
}

impl Drop for Producer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn t2173_raw_reader_rejects_zero_nonce() {
    let (socket, _peer) = Socket::pair().unwrap();
    assert!(Reader::with_nonce(socket, (64, 64), 4, 0).is_err());
}

#[test]
fn t418_final_codec_reference_owns_slot_full_ring_and_resize() {
    let mut producer = Producer::new();
    let mut reader = producer.reader((64, 64));
    let mut frames = Vec::new();
    for value in 1..=4 {
        frames.push(producer.frame(&mut reader, value));
    }
    assert_eq!(
        producer.command("frame 99"),
        0,
        "T418: held ring must not be overwritten"
    );
    for (index, frame) in frames.iter().enumerate() {
        assert!(frame.data(0).iter().all(|value| *value == index as u8 + 1));
        unsafe {
            assert_eq!(
                ffmpeg_next::ffi::av_buffer_is_writable((*frame.as_ptr()).buf[0]),
                0
            );
        }
    }
    let mut retained = ffmpeg_next::frame::Video::empty();
    unsafe {
        assert_eq!(
            ffmpeg_next::ffi::av_frame_ref(retained.as_mut_ptr(), frames[0].as_ptr()),
            0
        );
    }
    frames.remove(0);
    assert_eq!(
        producer.command("frame 99"),
        0,
        "T418: clone retains original slot"
    );
    drop(retained);
    let replacement = producer.frame(&mut reader, 9);
    assert_eq!(replacement.data(0)[0], 9);
    assert_eq!(producer.command("resize 66 32"), 1);
    // Old mapping stays alive across producer unmap/close and new descriptors.
    assert!(frames[0].data(0).iter().all(|value| *value == 2));
    let mut successor = producer.reader((66, 32));
    let next = producer.frame(&mut successor, 17);
    assert_eq!(next.width(), 66);
    assert_eq!(next.stride(0), 66);
    frames.clear();
    drop(replacement); // Old generation release cannot free successor slots.
    assert!(next.data(0).iter().all(|value| *value == 17));
    for value in 1..=3 {
        frames.push(producer.frame(&mut successor, value));
    }
    assert_eq!(producer.command("frame 99"), 0);
}

fn descriptor() -> Message {
    Message {
        kind: DESCRIPTOR,
        generation: 1,
        nonce: 1,
        layout: Layout::new(64, 64, 4).unwrap(),
        sequence: 0,
        slot: 0,
        captured_us: 0,
    }
}

fn memfd(message: Message, seals: bool) -> OwnedFd {
    let fd = unsafe {
        libc::memfd_create(
            c"t418".as_ptr(),
            libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING,
        )
    };
    assert!(fd >= 0);
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    assert_eq!(
        unsafe { libc::ftruncate(fd.as_raw_fd(), message.layout.total_bytes as i64) },
        0
    );
    if seals {
        assert_eq!(
            unsafe {
                libc::fcntl(
                    fd.as_raw_fd(),
                    libc::F_ADD_SEALS,
                    libc::F_SEAL_GROW | libc::F_SEAL_SHRINK | libc::F_SEAL_SEAL,
                )
            },
            0
        );
    }
    fd
}

fn t2410_offer(peer: &Socket, message: Message) -> std::fs::File {
    use std::os::unix::fs::FileExt;
    let file = std::fs::File::from(memfd(message, true));
    file.write_all_at(&READY.to_ne_bytes(), 0).unwrap();
    file.write_all_at(&1u64.to_ne_bytes(), 8).unwrap();
    file.write_all_at(&[message.generation as u8], CONTROL_BYTES as u64)
        .unwrap();
    let fd = file.as_raw_fd();
    let observer = std::fs::File::open(format!("/proc/self/fd/{fd}")).unwrap();
    file.try_lock().unwrap();
    peer.send(message, Some(fd)).unwrap();
    peer.send(
        Message {
            kind: FRAME,
            sequence: 1,
            ..message
        },
        None,
    )
    .unwrap();
    observer
}

// T2688: unrelated concurrent forks may temporarily hold even CLOEXEC
// descriptors. Check immediate EOF and lock release in a private process.
fn isolated_descriptors() -> bool {
    let thread = std::thread::current();
    let name = thread.name().unwrap();
    if std::env::var("BLENT_T2688_TEST").as_deref() == Ok(name) {
        return false;
    }
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture"])
        .env("BLENT_T2688_TEST", name)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("1 passed;"),
        "{stdout}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    true
}

#[test]
fn t2570_queued_descriptor_and_frame_do_not_poll_and_stop_keeps_queued_owner() {
    let (socket, producer) = Socket::pair().unwrap();
    let pending = socket.clone();
    let mut reader = Reader::with_nonce(socket, (64, 64), 4, 1).unwrap();
    let _observation = t2410_offer(&producer, descriptor());
    let stop = StopSignal::new().unwrap();
    crate::raw_socket::WAIT_CALLS.set(0);
    let lease = reader.next(&stop).unwrap().unwrap();
    assert_eq!(lease.bytes()[0], 1);
    assert_eq!(crate::raw_socket::WAIT_CALLS.get(), 0);
    let next = Message {
        generation: 2,
        ..descriptor()
    };
    let _observation = t2410_offer(&producer, next);
    stop.request();
    assert!(reader.next(&stop).unwrap().is_none());
    let (queued, descriptors) = pending.receive().unwrap().unwrap();
    assert_eq!(queued, next);
    assert_eq!(descriptors.len(), 1);
    assert_eq!(lease.bytes()[0], 1);
}

#[test]
fn t2410_descriptor_count_cannot_change_with_matching_nonce() {
    if isolated_descriptors() {
        return;
    }
    for slots in SLOT_COUNTS.filter(|n| *n != 4) {
        let (socket, peer) = Socket::pair().unwrap();
        let mut reader = Reader::with_nonce(socket, (64, 64), 4, 1).unwrap();
        let stop = StopSignal::new().unwrap();
        let _original = t2410_offer(&peer, descriptor());
        let retained = reader.next(&stop).unwrap().unwrap();
        let changed = Message {
            generation: 2,
            layout: Layout::new(64, 64, slots).unwrap(),
            ..descriptor()
        };
        let observer = t2410_offer(&peer, changed);
        let failure = reader
            .next(&stop)
            .err()
            .expect("T2410 changed slot count accepted");
        assert!(failure.to_string().contains("slot count"));
        observer
            .try_lock()
            .expect("T2410 descriptor or mapping retained");
        assert_eq!(retained.bytes()[0], 1);
    }
}

#[test]
fn t2410_resize_preserves_the_admitted_slot_count() {
    let (socket, peer) = Socket::pair().unwrap();
    let mut reader = Reader::with_nonce(socket, (64, 64), 4, 1).unwrap();
    let stop = StopSignal::new().unwrap();
    let _original = t2410_offer(&peer, descriptor());
    let retained = reader.next(&stop).unwrap().unwrap();
    let _other = t2410_offer(
        &peer,
        Message {
            generation: 2,
            layout: Layout::new(66, 32, 4).unwrap(),
            ..descriptor()
        },
    );
    let _restored = t2410_offer(
        &peer,
        Message {
            generation: 3,
            ..descriptor()
        },
    );
    assert_eq!(reader.next(&stop).unwrap().unwrap().bytes()[0], 3);
    assert_eq!(retained.bytes()[0], 1);
}

#[test]
fn t418_malformed_descriptors_stale_slots_and_peer_crash_are_bounded() {
    if isolated_descriptors() {
        return;
    }
    let (a, b) = Socket::pair().unwrap();
    let message = descriptor();
    assert!(Mapping::open(message, memfd(message, false), a.clone()).is_err());
    let fd = memfd(message, true);
    assert!(Mapping::open(
        Message {
            layout: Layout::new(128, 128, 4).unwrap(),
            ..message
        },
        fd.try_clone().unwrap(),
        a.clone()
    )
    .is_err());
    let mapping = Mapping::open(message, fd.try_clone().unwrap(), a.clone()).unwrap();
    let frame = Message {
        kind: FRAME,
        sequence: 1,
        ..message
    };
    assert!(mapping.lease(frame).is_err());
    for changed in [
        Message { nonce: 2, ..frame },
        Message {
            generation: 2,
            ..frame
        },
        Message {
            slot: u32::MAX,
            ..frame
        },
        message,
    ] {
        assert!(mapping.lease(changed).is_err());
    }
    assert!(unsafe { libc::ftruncate(fd.as_raw_fd(), 0) } < 0);
    assert!(
        unsafe { libc::ftruncate(fd.as_raw_fd(), (message.layout.total_bytes * 2) as i64) } < 0
    );
    for length in [0, 1, 95, 97, 128] {
        a.send_bytes(&vec![0; length], Some(fd.as_raw_fd()))
            .unwrap();
        assert!(b.receive().is_err());
    }
    a.send(message, Some(fd.as_raw_fd())).unwrap();
    let (received, fds) = b.receive().unwrap().unwrap();
    assert_eq!(received, message);
    assert_eq!(fds.len(), 1);
    assert_ne!(
        unsafe { libc::fcntl(fds[0].as_raw_fd(), libc::F_GETFD) } & libc::FD_CLOEXEC,
        0
    );
    assert!(b.receive().unwrap().is_none());
    // T2688: fork may briefly retain a CLOEXEC descriptor before exec.
    // Reproduce that extra kernel reference independently of the Arc.
    // SAFETY: a owns this socket until the duplication completes.
    let inherited = unsafe { std::os::fd::BorrowedFd::borrow_raw(a.as_raw_fd()) }
        .try_clone_to_owned()
        .unwrap();
    drop(a);
    drop(mapping);
    assert!(b.receive().unwrap().is_none());
    drop(inherited);
    assert!(b.receive().is_err());
    assert!(b.send(message, None).is_err());
}

#[test]
fn t418_cancel_partial_startup_and_crash_preserve_retained_pixels() {
    let (a, b) = Socket::pair().unwrap();
    let mut reader =
        Reader::with_nonce(a, (64, 64), 4, crate::encoder_worker::nonce().unwrap()).unwrap();
    let stop = StopSignal::new().unwrap();
    let cancel = stop.clone();
    let worker = std::thread::spawn(move || reader.next(&stop).unwrap().is_none());
    cancel.request();
    assert!(worker.join().unwrap());
    drop(b);
    let mut producer = Producer::new();
    let mut reader = producer.reader((64, 64));
    let frame = producer.frame(&mut reader, 55);
    producer.child.kill().unwrap();
    producer.child.wait().unwrap();
    assert!(reader.next(&StopSignal::new().unwrap()).is_err());
    assert!(frame.data(0).iter().all(|value| *value == 55));
    drop(frame); // Final release after peer exit must not signal/abort this process.
}

fn shared_encoder() -> super::Encoder {
    super::Encoder::with_device(
        "libx264",
        (64, 64),
        Backing::Shared,
        60,
        500,
        20,
        1,
        "/dev/null",
    )
    .unwrap()
}

#[test]
fn t2523_shared_startup_has_no_private_planes() {
    let encoder = shared_encoder();
    let frame = unsafe { &*encoder.frame.as_ptr() };
    assert!(frame.buf.iter().all(|plane| plane.is_null()));
    assert!(frame.data.iter().all(|plane| plane.is_null()));
}

#[test]
fn t418_real_encoder_accepts_shared_readonly_nv12() {
    let mut producer = Producer::new();
    let mut reader = producer.reader((64, 64));
    let mut encoder = shared_encoder();
    for value in 1..=12 {
        encoder.frame = producer.frame(&mut reader, value);
        let output = encoder.encode_prepared(value == 1).unwrap();
        assert!(!output.is_empty());
        assert!(!output[0].0.is_empty());
    }
}

fn two_slots(producer: &mut Producer) -> shared::Input {
    let input = shared::Input::open_with_nonce(
        std::path::Path::new("/nonexistent-t418-fifo"),
        Some(producer.socket.clone()),
        (64, 64),
        2,
        crate::encoder_worker::nonce().unwrap(),
    )
    .unwrap();
    assert_eq!(producer.command("service"), 1);
    input
}

#[test]
fn t2524_only_codec_references_hold_submitted_slots() {
    let mut producer = Producer::new();
    let mut input = two_slots(&mut producer);
    let stop = StopSignal::new().unwrap();
    let mut encoder = shared_encoder();
    assert_eq!(producer.command("frame 14"), 1);
    assert!(input.read(&mut encoder.frame, &stop).unwrap());
    let mut retained = ffmpeg_next::frame::Video::empty();
    unsafe {
        assert_eq!(
            ffmpeg_next::ffi::av_frame_ref(retained.as_mut_ptr(), encoder.frame.as_ptr()),
            0
        );
    }
    encoder.submit_input(&input, true).unwrap();
    assert_eq!(producer.command("frame 15"), 1);
    assert_eq!(producer.command("frame 16"), 0);
    assert!(retained.data(0).iter().all(|value| *value == 14));
    drop(retained);
    assert_eq!(
        producer.command("frame 16"),
        1,
        "T2524 worker held the slot until next read"
    );
    assert_eq!(producer.command("frame 17"), 0);
    assert!(encoder.collect_packets().unwrap()[0].1);
    assert!(input.read(&mut encoder.frame, &stop).unwrap());
    assert_eq!(encoder.frame.data(0)[0], 15);
}

#[test]
fn t2524_rejected_submission_drops_the_worker_reference() {
    let mut producer = Producer::new();
    let mut input = two_slots(&mut producer);
    let stop = StopSignal::new().unwrap();
    let mut encoder = shared_encoder();
    encoder.inner.send_eof().unwrap();
    assert_eq!(producer.command("frame 18"), 1);
    assert!(input.read(&mut encoder.frame, &stop).unwrap());
    assert!(encoder.submit_input(&input, false).is_err());
    assert_eq!(producer.command("frame 19"), 1);
    assert_eq!(producer.command("frame 20"), 1);
    assert_eq!(producer.command("frame 21"), 0);
}

#[test]
fn t2571_reusing_a_header_resets_metadata_without_changing_a_retained_frame() {
    use ffmpeg_next::{color, ffi, frame::Video, picture};
    let mut producer = Producer::new();
    let mut input = two_slots(&mut producer);
    let stop = StopSignal::new().unwrap();
    let mut frame = Video::empty();
    let original = unsafe { frame.as_ptr() };
    assert_eq!(producer.command("frame 23"), 1);
    assert!(input.read(&mut frame, &stop).unwrap());
    assert_eq!(unsafe { frame.as_ptr() }, original);
    frame.set_pts(Some(42));
    frame.set_kind(picture::Type::I);
    frame.set_color_range(color::Range::JPEG);
    let mut retained = Video::empty();
    unsafe {
        (*frame.as_mut_ptr()).flags = ffi::AV_FRAME_FLAG_CORRUPT as i32;
        assert_eq!(ffi::av_frame_ref(retained.as_mut_ptr(), frame.as_ptr()), 0);
    }
    assert_eq!(producer.command("frame 24"), 1);
    assert!(input.read(&mut frame, &stop).unwrap());
    assert_eq!(unsafe { frame.as_ptr() }, original);
    assert_eq!(frame.pts(), None);
    assert_eq!(frame.kind(), picture::Type::None);
    assert_eq!(unsafe { (*frame.as_ptr()).flags }, 0);
    assert_eq!(frame.color_range(), color::Range::MPEG);
    assert_eq!(frame.color_space(), color::Space::BT709);
    assert_eq!(frame.data(0)[0], 24);
    assert_eq!(retained.pts(), Some(42));
    assert_eq!(retained.data(0)[0], 23);
    assert_eq!(producer.command("frame 25"), 0);
    drop(retained);
    assert_eq!(producer.command("frame 25"), 1);
}

#[test]
fn t418_shared_input_uses_requested_capacity_and_stops_without_fifo() {
    let mut producer = Producer::new();
    let mut input = two_slots(&mut producer);
    let stop = StopSignal::new().unwrap();
    let mut frame = ffmpeg_next::frame::Video::empty();
    assert_eq!(producer.command("frame 14"), 1);
    assert!(input.read(&mut frame, &stop).unwrap());
    assert_eq!(producer.command("frame 15"), 1);
    assert_eq!(
        producer.command("frame 16"),
        0,
        "T418: configured two-slot bound"
    );
    assert!(input.read(&mut frame, &stop).unwrap());
    assert!(frame.data(0).iter().all(|value| *value == 15));
    stop.request();
    assert!(!input.read(&mut frame, &stop).unwrap());
    assert!(Reader::with_nonce(
        producer.socket.clone(),
        (1, 64),
        4,
        crate::encoder_worker::nonce().unwrap()
    )
    .is_err());
    assert!(Reader::with_nonce(
        producer.socket.clone(),
        (64, 64),
        9,
        crate::encoder_worker::nonce().unwrap()
    )
    .is_err());
}

// T787: the portable adapter/ownership tests always run; this additionally
// validates the selected native device when the acceptance environment supplies it.
#[test]
fn t787_native_vaapi_encodes_readonly_shared_slots_and_fifo_identically() {
    let Ok(node) = std::env::var("BLENT_TEST_VAAPI_DEVICE") else {
        return;
    };
    for (width, height) in [(128, 128), (1280, 800), (1282, 802)] {
        t787_native_case(&node, width, height);
    }
}

fn t787_native_case(node: &str, width: u32, height: u32) {
    let mut producer = Producer::new();
    assert_eq!(producer.command(&format!("resize {width} {height}")), 1);
    let mut reader = producer.reader((width, height));
    let mut shared = super::Encoder::with_device(
        "h264_vaapi_baseline",
        (width, height),
        Backing::Shared,
        60,
        500,
        18,
        1,
        node,
    )
    .unwrap();
    let mut fifo = super::Encoder::with_device(
        "h264_vaapi_baseline",
        (width, height),
        Backing::Private,
        60,
        500,
        18,
        1,
        node,
    )
    .unwrap();
    let codec = ffmpeg_next::decoder::find(ffmpeg_next::codec::Id::H264).unwrap();
    let mut decoder = ffmpeg_next::codec::context::Context::new()
        .decoder()
        .open_as(codec)
        .unwrap()
        .video()
        .unwrap();
    let mut count = 0;
    for value in [32, 48, 64, 80, 96, 112, 128, 144, 160, 176, 192, 208] {
        shared.frame = producer.frame(&mut reader, value);
        assert_eq!(
            unsafe { ffmpeg_next::ffi::av_frame_is_writable(shared.frame.as_mut_ptr()) },
            0
        );
        let force_idr = value == 32 || value == 128;
        let packets = shared.encode_prepared(force_idr).unwrap();
        let copied = fifo
            .encode(&vec![value; (width * height * 3 / 2) as usize], force_idr)
            .unwrap();
        assert!(!packets.is_empty(), "T787: synchronous packet delivery");
        assert_eq!(packets.len(), copied.len());
        assert!(shared.frame.data(0).iter().all(|&b| b == value));
        assert!(shared.frame.data(1).iter().all(|&b| b == value));
        for ((data, key), (expected, expected_key)) in packets.into_iter().zip(copied) {
            assert_eq!(
                data.as_ref(),
                expected.as_ref(),
                "T787: FIFO/shared bitstream"
            );
            assert_eq!(key, expected_key);
            if force_idr {
                assert!(key);
            }
            decoder
                .send_packet(&ffmpeg_next::Packet::copy(&data))
                .unwrap();
            let mut decoded = ffmpeg_next::frame::Video::empty();
            decoder.receive_frame(&mut decoded).unwrap();
            assert_eq!((decoded.width(), decoded.height()), (width, height));
            assert_eq!(decoded.color_space(), ffmpeg_next::color::Space::BT709);
            for row in decoded
                .data(0)
                .chunks(decoded.stride(0))
                .take(height as usize)
            {
                assert!(row[..width as usize]
                    .iter()
                    .all(|&b| b.abs_diff(value) <= 3));
            }
            count += 1;
        }
    }
    assert_eq!(count, 12);
}
