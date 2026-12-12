use anyhow::{ensure, Result};
#[cfg(test)]
use blent_config::audio::BLOCK_FRAMES;
use blent_config::audio::{AudioProfile, Direction, PcmQueue};
use pipewire as pw;
use pw::{properties::properties, spa};
use std::{
    cell::RefCell,
    io::{Read, Write},
    os::unix::net::UnixStream,
    rc::Rc,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::Instant,
};

#[path = "clock.rs"]
mod clock;
#[path = "handoff.rs"]
mod handoff;
#[path = "ring.rs"]
mod ring;
#[path = "stop.rs"]
mod stop;
use ring::Render;
#[path = "capture.rs"]
mod capture;
use capture::Capture;

// One startup allocation; the listener owns it through native callback retirement.
enum DeviceIo {
    Microphone(Box<Render>),
    Speakers(Box<Capture>),
}

pub fn run() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    ensure!(
        args.len() == 3,
        "Expected queue milliseconds, unique node name and direction"
    );
    let direction = match args[2].as_str() {
        "microphone" => Direction::Microphone,
        "speakers" => Direction::Speakers,
        _ => anyhow::bail!("Invalid audio direction"),
    };
    let mut profile = AudioProfile::new(direction);
    profile.buffer_ms = args[0].parse()?;
    profile.validate()?;
    ensure!(
        args[1]
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_'),
        "Invalid node name"
    );
    let queue = PcmQueue::new(profile)?;
    let drift = Arc::new(clock::PublishedDrift::default());
    let (stop, stop_reader) = stop::channel()?;
    let ready = Arc::new(AtomicBool::new(false));
    let epoch = Instant::now();
    let io = match direction {
        Direction::Microphone => {
            let (producer, playback) = handoff::channel(&queue);
            input_worker(producer, epoch, stop.clone());
            DeviceIo::Microphone(Box::new(Render::new(queue, playback, drift.clone(), epoch)))
        }
        Direction::Speakers => {
            let queue = Arc::new(Mutex::new(queue));
            capture::workers(queue.clone(), epoch, stop.clone(), ready.clone());
            DeviceIo::Speakers(Box::new(Capture::new(queue.clone(), epoch)))
        }
    };
    let monitor = clock::monitor(
        drift,
        epoch,
        stop.running.clone(),
        direction == Direction::Microphone,
    );
    let result = device(&args[1], direction, io, stop_reader, ready);
    stop.request();
    clock::retire_monitor(monitor);
    result
}

fn input_worker(mut producer: handoff::Input, epoch: Instant, stop: Arc<stop::Signal>) {
    std::thread::spawn(move || {
        let _ = input(&mut std::io::stdin().lock(), &mut producer, epoch);
        stop.request();
    });
}

fn input(reader: &mut impl Read, producer: &mut handoff::Input, epoch: Instant) -> Result<()> {
    let mut bytes = vec![0; Direction::Microphone.pipe_record_bytes()];
    loop {
        reader.read_exact(&mut bytes)?;
        let block = blent_config::audio::PcmBlock::decode_pipe(Direction::Microphone, &bytes)?;
        producer.push(block, epoch.elapsed().as_millis() as u64)?;
    }
}

#[derive(Clone)]
struct LoopFailure {
    mainloop: pw::main_loop::MainLoopRc,
    first: Rc<RefCell<Option<anyhow::Error>>>,
}

impl LoopFailure {
    fn new(mainloop: &pw::main_loop::MainLoopRc) -> Self {
        Self {
            mainloop: mainloop.clone(),
            first: Rc::default(),
        }
    }

    fn report(&self, error: anyhow::Error) {
        self.first.borrow_mut().get_or_insert(error);
        self.mainloop.quit();
    }

    fn result(&self) -> Result<()> {
        self.first.borrow_mut().take().map_or(Ok(()), Err)
    }
}

fn device(
    name: &str,
    direction: Direction,
    io: DeviceIo,
    stop_reader: UnixStream,
    ready: Arc<AtomicBool>,
) -> Result<()> {
    pw::init();
    let mainloop = pw::main_loop::MainLoopRc::new(None)?;
    let context = pw::context::ContextBox::new(mainloop.loop_(), None)?;
    let core = context.connect(None)?;
    let failure = LoopFailure::new(&mainloop);
    let core_failure = failure.clone();
    let _core_listener = core
        .add_listener_local()
        .error(move |id, _, code, message| {
            core_failure.report(anyhow::anyhow!(
                "PipeWire core object {id} ({code}): {message}"
            ));
        })
        .register();
    let stream = create_stream(&core, name, direction)?;
    let _listener = stream_listener(&stream, failure.clone(), io, ready)?;
    let format = format(direction)?;
    let mut params = [spa::pod::Pod::from_bytes(&format)
        .ok_or_else(|| anyhow::anyhow!("invalid audio format"))?];
    stream.connect(
        if direction == Direction::Microphone {
            spa::utils::Direction::Output
        } else {
            spa::utils::Direction::Input
        },
        None,
        pw::stream::StreamFlags::MAP_BUFFERS | pw::stream::StreamFlags::RT_PROCESS,
        &mut params,
    )?;
    let loop_for_stop = mainloop.clone();
    let _stop = mainloop.loop_().add_io(
        stop_reader,
        spa::support::system::IoFlags::IN | spa::support::system::IoFlags::HUP,
        move |_| loop_for_stop.quit(),
    );
    mainloop.run();
    failure.result()
}

fn create_stream<'core>(
    core: &'core pw::core::Core,
    name: &str,
    direction: Direction,
) -> Result<pw::stream::StreamBox<'core>> {
    let (label, category, class) = match direction {
        Direction::Microphone => ("Blent Microphone", "Playback", "Audio/Source"),
        Direction::Speakers => ("Blent Speakers", "Capture", "Audio/Sink"),
    };
    Ok(pw::stream::StreamBox::new(
        core,
        label,
        properties! {
            "media.type" => "Audio", "media.category" => category, "media.class" => class,
            "node.description" => label, "node.name" => name,
            "node.virtual" => "true", "node.autoconnect" => "false", "priority.session" => "-10000",
            "node.latency" => "480/48000", "audio.rate" => "48000", "audio.channels" => direction.channels().to_string(),
        },
    )?)
}

fn announce(output: &mut impl Write, ready: &AtomicBool) -> std::io::Result<()> {
    output.write_all(b"READY\n")?;
    output.flush()?;
    ready.store(true, Ordering::Release);
    Ok(())
}

fn stream_listener(
    stream: &pw::stream::Stream,
    failure: LoopFailure,
    io: DeviceIo,
    ready: Arc<AtomicBool>,
) -> Result<pw::stream::StreamListener<DeviceIo>> {
    let mut attempted = false;
    Ok(stream
        .add_local_listener_with_user_data(io)
        .state_changed(move |_, _, _, state| {
            if let pw::stream::StreamState::Error(message) = &state {
                failure.report(anyhow::anyhow!("PipeWire stream: {message}"));
            }
            if state == pw::stream::StreamState::Paused && !attempted {
                attempted = true;
                if let Err(error) = announce(&mut std::io::stdout().lock(), &ready) {
                    failure.report(anyhow::anyhow!("Audio READY publication failed: {error}"));
                }
            }
        })
        .io_changed(|_, io, id, pointer, size| match io {
            DeviceIo::Microphone(render) => render.position(id, pointer, size),
            DeviceIo::Speakers(capture) => capture.position(id, pointer, size),
        })
        .process(process)
        .register()?)
}

fn format(direction: Direction) -> Result<Vec<u8>> {
    let mut info = spa::param::audio::AudioInfoRaw::new();
    info.set_format(spa::param::audio::AudioFormat::S16LE);
    info.set_rate(48000);
    info.set_channels(direction.channels() as u32);
    if direction == Direction::Speakers {
        let mut positions = [0; 64];
        positions[0] = spa::sys::SPA_AUDIO_CHANNEL_FL;
        positions[1] = spa::sys::SPA_AUDIO_CHANNEL_FR;
        info.set_position(positions);
    }
    let value = spa::pod::Value::Object(spa::pod::Object {
        type_: spa::utils::SpaTypes::ObjectParamFormat.as_raw(),
        id: spa::param::ParamType::EnumFormat.as_raw(),
        properties: info.into(),
    });
    Ok(
        spa::pod::serialize::PodSerializer::serialize(std::io::Cursor::new(Vec::new()), &value)?
            .0
            .into_inner(),
    )
}

fn process(stream: &pw::stream::Stream, io: &mut DeviceIo) {
    let Some(mut buffer) = stream.dequeue_buffer() else {
        return;
    };
    let Some(data) = buffer.datas_mut().first_mut() else {
        return;
    };
    match io {
        DeviceIo::Microphone(render) => produce(data, render),
        DeviceIo::Speakers(capture) => consume(data, capture),
    }
}

fn consume(data: &mut spa::buffer::Data, capture: &mut Capture) {
    let chunk = data.chunk();
    let (offset, size, stride, flags) = (
        chunk.offset(),
        chunk.size().min(data.as_raw().maxsize),
        chunk.stride(),
        chunk.flags().bits(),
    );
    // SPA EMPTY is a neutral block even if the backing memory still contains
    // old samples. Reject corrupted/unknown flags before touching that memory.
    if flags & !2 != 0 || !matches!(stride, 0 | 4) || size > 38400 || size % 4 != 0 {
        capture.discard();
    } else if flags == 2 {
        capture.silence(size);
    } else if let Some(bytes) = data.data() {
        consume_bytes(bytes, offset, size, stride, capture);
    } else {
        capture.discard();
    }
}

fn consume_bytes(bytes: &[u8], offset: u32, size: u32, stride: i32, capture: &mut Capture) {
    if bytes.is_empty() || !bytes.len().is_multiple_of(4) {
        capture.discard();
        return;
    }
    let start = offset as usize % bytes.len();
    let first = (size as usize).min(bytes.len() - start);
    capture.chunk(bytes, start as u32, first as u32, stride);
    capture.chunk(bytes, 0, size - first as u32, stride);
}

fn produce(data: &mut spa::buffer::Data, render: &mut Render) {
    let size = match data.data() {
        Some(bytes) => {
            let count = render.quantum(bytes.len());
            render.fill(&mut bytes[..count]);
            count
        }
        None => 0,
    };
    let chunk = data.chunk_mut();
    *chunk.offset_mut() = 0;
    *chunk.stride_mut() = 2;
    *chunk.size_mut() = size as u32;
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Publication<'a> {
        ready: &'a AtomicBool,
        fail_at: usize,
        bytes: Vec<u8>,
        flushed: bool,
    }

    impl Write for Publication<'_> {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            assert!(!self.ready.load(Ordering::Acquire));
            if self.bytes.len() == self.fail_at {
                return Err(std::io::ErrorKind::BrokenPipe.into());
            }
            self.bytes.push(data[0]);
            Ok(1)
        }

        fn flush(&mut self) -> std::io::Result<()> {
            assert!(!self.ready.load(Ordering::Acquire));
            assert_eq!(self.bytes, b"READY\n");
            if self.bytes.len() == self.fail_at {
                return Err(std::io::ErrorKind::Other.into());
            }
            self.flushed = true;
            Ok(())
        }
    }

    #[test]
    fn t2487_only_a_complete_flushed_announcement_admits_pcm() {
        for fail_at in 0..=7 {
            let ready = AtomicBool::new(false);
            let mut output = Publication {
                ready: &ready,
                fail_at,
                bytes: Vec::new(),
                flushed: false,
            };
            let result = announce(&mut output, &ready);
            assert_eq!(output.bytes, &b"READY\n"[..fail_at.min(6)]);
            assert_eq!(output.flushed, fail_at == 7);
            assert_eq!(
                ready.load(Ordering::Acquire),
                fail_at == 7,
                "T2487: {fail_at}"
            );
            match fail_at {
                0..=5 => assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::BrokenPipe),
                6 => assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::Other),
                _ => result.unwrap(),
            }
        }
    }

    #[test]
    fn t719_native_callback_without_a_buffer_returns_without_capturing() {
        pw::init();
        let mainloop = pw::main_loop::MainLoopRc::new(None).unwrap();
        let context = pw::context::ContextBox::new(mainloop.loop_(), None).unwrap();
        // An owned socket pair provides no graph and cannot reach host devices.
        let (client, _peer) = std::os::unix::net::UnixStream::pair().unwrap();
        let core = context.connect_fd(client.into(), None).unwrap();
        let stream = create_stream(&core, "blent_t719_unconnected", Direction::Speakers).unwrap();
        let queue = Arc::new(Mutex::new(
            PcmQueue::new(AudioProfile::new(Direction::Speakers)).unwrap(),
        ));
        let mut io = DeviceIo::Speakers(Box::new(Capture::new(queue.clone(), Instant::now())));
        process(&stream, &mut io);
        assert_eq!(queue.lock().unwrap().queued_frames(), 0);
    }
    fn consume_fixture(
        capture: &mut Capture,
        bytes: &mut [u8],
        offset: u32,
        size: u32,
        flags: i32,
    ) {
        let mut chunk = spa::sys::spa_chunk {
            offset,
            size,
            stride: 4,
            flags,
        };
        let mut raw = spa::sys::spa_data {
            type_: spa::sys::SPA_DATA_MemPtr,
            flags: spa::sys::SPA_DATA_FLAG_READABLE,
            fd: -1,
            mapoffset: 0,
            maxsize: bytes.len() as u32,
            data: bytes.as_mut_ptr().cast(),
            chunk: &mut chunk,
        };
        // Data is repr(transparent); both backing slices outlive this callback.
        let data =
            unsafe { &mut *(&mut raw as *mut spa::sys::spa_data).cast::<spa::buffer::Data>() };
        consume(data, capture);
    }
    #[test]
    fn t719_native_chunk_flags_and_wrapping_preserve_valid_stereo_only() {
        let queue = Arc::new(Mutex::new(
            PcmQueue::new(AudioProfile::new(Direction::Speakers)).unwrap(),
        ));
        let epoch = Instant::now();
        let mut capture = Capture::new(queue.clone(), epoch);
        let mut bytes = [1; 1920];
        for flags in [-1, 1, 3, 4, i32::MIN, i32::MAX] {
            consume_fixture(&mut capture, &mut bytes, 0, 1920, flags);
            assert_eq!(
                queue.lock().unwrap().queued_frames(),
                0,
                "T719 corrupted/unknown SPA samples published"
            );
        }
        consume_fixture(&mut capture, &mut [], 0, 0, 0);
        consume_fixture(&mut capture, &mut [0; 5], 0, 4, 0);
        assert_eq!(queue.lock().unwrap().queued_frames(), 0);
        consume_fixture(&mut capture, &mut bytes, 0, 1920, 2);
        let empty = queue
            .lock()
            .unwrap()
            .pop(epoch.elapsed().as_millis() as u64)
            .unwrap()
            .unwrap();
        assert!(
            empty.samples().iter().all(|sample| *sample == 0),
            "T719 EMPTY chunk replayed stale PCM"
        );
        consume_fixture(&mut capture, &mut bytes, 1920, u32::MAX, 0);
        let wrapped = queue
            .lock()
            .unwrap()
            .pop(epoch.elapsed().as_millis() as u64)
            .unwrap()
            .unwrap();
        assert!(wrapped.samples().iter().all(|sample| *sample == 0x0101));
        let mut ring = [1; 3840];
        ring[1920..].fill(2);
        consume_fixture(&mut capture, &mut ring, 2880, 1920, 0);
        let split = queue
            .lock()
            .unwrap()
            .pop(epoch.elapsed().as_millis() as u64)
            .unwrap()
            .unwrap();
        assert!(split.samples()[..480]
            .iter()
            .all(|sample| *sample == 0x0202));
        assert!(split.samples()[480..]
            .iter()
            .all(|sample| *sample == 0x0101));
    }
    #[test]
    fn t718_native_input_validates_flags_and_flushes_discontinuity() {
        let profile = AudioProfile::new(Direction::Microphone);
        let mut queue = PcmQueue::new(profile).unwrap();
        let (mut producer, mut playback) = handoff::channel(&queue);
        let epoch = Instant::now();
        let mut bytes = Vec::new();
        for flag in [0, 0, 1] {
            bytes.push(flag);
            bytes.extend_from_slice(&[0; 24]);
            bytes.extend_from_slice(&[1; BLOCK_FRAMES * 2]);
        }
        assert!(input(&mut bytes.as_slice(), &mut producer, epoch).is_err()); // EOF ends the worker.
        playback.transfer(&mut queue, epoch);
        assert_eq!(queue.queued_frames(), BLOCK_FRAMES);
        for flag in 2..=255 {
            let mut bad = [0; 985];
            bad[0] = flag;
            assert!(input(&mut bad.as_slice(), &mut producer, epoch).is_err());
        }
        assert!(input(&mut [0; 400].as_slice(), &mut producer, epoch).is_err());
    }
}

#[cfg(test)]
mod clock_tests {
    use super::*;
    #[test]
    fn t720_clocked_microphone_ipc_validates_counters_before_native_delivery() {
        let epoch = Instant::now();
        let profile = AudioProfile::new(Direction::Microphone);
        let mut queue = PcmQueue::new(profile).unwrap();
        let (mut producer, mut playback) = handoff::channel(&queue);
        let clock = blent_config::audio::ClockSample {
            epoch: 1,
            frames: 0,
            nanos: 1,
        };
        let bytes = [
            &[0][..],
            &blent_config::audio::ClockSample::encode(Some(clock)).unwrap(),
            &[1; 960],
        ]
        .concat();
        assert!(input(&mut bytes.as_slice(), &mut producer, epoch).is_err()); // EOF after one whole block.
        playback.transfer(&mut queue, epoch);
        assert_eq!(
            queue
                .pop(epoch.elapsed().as_millis() as u64)
                .unwrap()
                .unwrap()
                .clock,
            Some(clock)
        );
        let mut invalid = bytes.clone();
        invalid[1..9].fill(0);
        assert!(input(&mut invalid.as_slice(), &mut producer, epoch).is_err());
        playback.transfer(&mut queue, epoch);
        assert_eq!(queue.queued_frames(), 0);
    }
}
