//! In-process H.264 encoding through libavcodec.
//!
//! The default CLI path sends packed NV12 through a FIFO to stock FFmpeg.
//! This optional encoder accepts FIFO input or read-only shared slot leases.
//! Automatic libx264 input uses the shared adapter validated by T418.
//! FIFO aligned frames fill writable AVFrame planes; padded widths use staging.
//! Shared AVBufferRefs retain each slot until the codec's final reference ends.
//! Baseline VAAPI uploads immutable CPU input into stock hardware-frame surfaces.
//! Other VAAPI profiles remain unsupported; device availability is checked at open.
//!
//! In-process submission can request an IDR on the next captured frame. The
//! CLI instead schedules periodic wall-clock IDRs. See the raw-input benchmark
//! for measured copy and transport costs; FFmpeg itself is not modified.
//!
//! Built only with the `inproc-encoder` feature; see host/Cargo.toml for why.

use crate::encoder_io::{FifoReader, StopSignal};
#[cfg(test)]
use crate::media::CodecConfig;
#[cfg(test)]
use crate::media_storage::MediaBytes as Bytes;
use anyhow::{Context, Result};

#[path = "encoder_hardware.rs"]
mod hardware;
#[path = "encoder_frame.rs"]
mod input_frame;
#[path = "encoder_shared.rs"]
mod shared;
// T402 fixtures retain encoded data across later submissions and exercise
// owned queue accounting. The synchronous worker needs no custom allocator.
#[cfg(test)]
#[path = "encoder_storage.rs"]
mod storage;

use input_frame::Backing;

pub struct Encoder {
    inner: ffmpeg_next::encoder::Video,
    frame: ffmpeg_next::frame::Video,
    hardware: Option<hardware::Frames>,
    pts: i64,
    // Fields drop in declaration order: the codec must close/join callbacks
    // before their shared callback context is retired.
    #[cfg(test)]
    packet_storage: std::sync::Arc<storage::PacketStorage>,
}

impl Encoder {
    /// `name` is an libavcodec encoder name such as `h264_nvenc`.
    #[cfg(test)]
    pub fn new(
        name: &str,
        width: u32,
        height: u32,
        fps: u32,
        bitrate_kbps: u32,
        quality: u32,
    ) -> Result<Self> {
        Self::with_device(
            name,
            (width, height),
            Backing::Private,
            fps,
            bitrate_kbps,
            quality,
            1,
            "/dev/dri/renderD128",
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn with_device(
        name: &str,
        (width, height): (u32, u32),
        backing: Backing,
        fps: u32,
        bitrate_kbps: u32,
        quality: u32,
        workers: u32,
        device: &str,
    ) -> Result<Self> {
        crate::config::validate_encoder_for_build(name)?;
        let profile = blent_config::encoding::Profile::new(name, fps, bitrate_kbps, quality)?
            .with_workers(workers)?;
        ffmpeg_next::init().context("initialise libavcodec")?;

        let codec = ffmpeg_next::encoder::find_by_name(blent_config::ffmpeg_encoder_name(name))
            .with_context(|| format!("encoder {} not available in this libavcodec", name))?;

        // Declare storage first so error paths also close the context first.
        #[cfg(test)]
        let packet_storage = std::sync::Arc::new(storage::PacketStorage::default());
        let mut ctx = ffmpeg_next::codec::context::Context::new_with_codec(codec)
            .encoder()
            .video()
            .context("open video encoder")?;
        #[cfg(test)]
        packet_storage.install(&mut ctx);

        ctx.set_width(width);
        ctx.set_height(height);
        ctx.set_format(ffmpeg_next::format::Pixel::NV12);
        let hardware = Self::hardware_frames(&profile, device, width, height, &mut ctx)?;
        ctx.set_time_base(ffmpeg_next::Rational(1, fps.max(1) as i32));
        ctx.set_frame_rate(Some(ffmpeg_next::Rational(fps.max(1) as i32, 1)));
        // One nominal second in frames; longer at idle. Client joins can
        // request an IDR on the next captured frame.
        ctx.set_gop(profile.gop);
        ctx.set_max_b_frames(0);
        ctx.set_bit_rate(0);
        ctx.set_max_bit_rate(profile.max_rate_bps as usize);
        ctx.set_colorspace(ffmpeg_next::color::Space::BT709);
        ctx.set_color_range(ffmpeg_next::color::Range::MPEG);
        ctx.set_color_primaries(ffmpeg_next::color::Primaries::BT709);
        ctx.set_color_transfer_characteristic(ffmpeg_next::color::TransferCharacteristic::BT709);

        let mut opts = ffmpeg_next::Dictionary::new();
        Self::low_latency_options(&profile, &mut opts)?;

        let inner = ctx
            .open_with(opts)
            .with_context(|| format!("configure {}", name))?;

        let frame = input_frame::fresh(width, height, backing)?;

        Ok(Self {
            inner,
            frame,
            hardware,
            pts: 0,
            #[cfg(test)]
            packet_storage,
        })
    }

    fn hardware_frames(
        profile: &blent_config::encoding::Profile,
        device: &str,
        width: u32,
        height: u32,
        encoder: &mut ffmpeg_next::encoder::video::Video,
    ) -> Result<Option<hardware::Frames>> {
        if profile.encoder.backend != blent_config::encoding::Backend::Vaapi {
            return Ok(None);
        }
        let frames = hardware::Frames::new(device, width, height)?;
        frames.attach(encoder)?;
        Ok(Some(frames))
    }

    /// Translate shared policy to libavcodec dictionary values. Context fields stay typed.
    fn low_latency_options(
        profile: &blent_config::encoding::Profile,
        opts: &mut ffmpeg_next::Dictionary,
    ) -> Result<()> {
        for (key, value) in profile.inproc_options()? {
            opts.set(key, &value);
        }
        Ok(())
    }

    /// Feed one packed NV12 frame and collect whatever access units come out.
    ///
    /// `force_idr` makes the next frame a keyframe, which is what lets a client
    /// that just connected start decoding immediately instead of waiting for
    /// the next scheduled one.
    #[cfg(test)]
    pub fn encode(&mut self, nv12: &[u8], force_idr: bool) -> Result<Vec<(Bytes, bool)>> {
        let (w, h) = (self.frame.width() as usize, self.frame.height() as usize);
        if nv12.len() < w * h * 3 / 2 {
            anyhow::bail!("short NV12 frame: {} bytes for {}x{}", nv12.len(), w, h);
        }

        input_frame::writable(&mut self.frame)?;
        input_frame::copy_nv12(&mut self.frame, nv12);
        self.encode_prepared(force_idr)
    }

    #[cfg(test)]
    fn encode_prepared(&mut self, force_idr: bool) -> Result<Vec<(Bytes, bool)>> {
        self.submit(force_idr)?;
        self.collect_packets()
    }

    fn submit_input(&mut self, input: &shared::Input, force_idr: bool) -> Result<()> {
        let result = self.submit(force_idr);
        if matches!(input, shared::Input::Shared(_)) {
            // Upload and send have returned. Retained codec references keep
            // their own lease, even when output stalls or submission fails.
            unsafe { ffmpeg_next::ffi::av_frame_unref(self.frame.as_mut_ptr()) };
        }
        result
    }

    /// Submit a complete input frame after its exclusive writable borrow ends.
    fn submit(&mut self, force_idr: bool) -> Result<()> {
        self.frame.set_pts(Some(self.pts));
        self.pts += 1;
        if force_idr {
            self.frame.set_kind(ffmpeg_next::picture::Type::I);
        } else {
            self.frame.set_kind(ffmpeg_next::picture::Type::None);
        }

        if let Some(hardware) = &self.hardware {
            let uploaded = hardware.upload(&self.frame)?;
            self.inner
                .send_frame(&uploaded)
                .context("send VAAPI frame")?;
        } else {
            self.inner.send_frame(&self.frame).context("send frame")?;
        }
        Ok(())
    }

    #[cfg(test)]
    fn collect_packets(&mut self) -> Result<Vec<(Bytes, bool)>> {
        let storage = self.packet_storage.clone();
        let mut out = Vec::new();
        self.drain(|packet| {
            let key = packet.is_key();
            if let Some(data) = storage.payload(packet) {
                out.push((data, key));
            }
            Ok(())
        })?;
        Ok(out)
    }

    fn drain(&mut self, mut consume: impl FnMut(ffmpeg_next::Packet) -> Result<()>) -> Result<()> {
        loop {
            let mut packet = ffmpeg_next::Packet::empty();
            match self.inner.receive_packet(&mut packet) {
                Ok(()) => {}
                Err(ffmpeg_next::Error::Eof) => break,
                Err(ffmpeg_next::Error::Other {
                    errno: libc::EAGAIN,
                }) => break,
                Err(error) => return Err(error).context("receive encoded packet"),
            }
            consume(packet)?;
        }
        Ok(())
    }
}

/// Read complete NV12 input frames or shared leases and publish access units.
/// FIFO reads cross the kernel pipe boundary; shared leases retain producer
/// slots through the final AVBufferRef. Padding, cancellation and generation
/// ownership belong to the input adapter, independently of codec submission.
// Blocking thread boundary takes owned session settings and channel handles.
#[allow(clippy::too_many_arguments)]
#[cfg(test)]
pub(super) fn run_fixture(
    fifo_path: &std::path::Path,
    encoder_name: &str,
    width: u32,
    height: u32,
    fps: u32,
    bitrate_kbps: u32,
    quality: u32,
    tx: blent::capture_contract::VideoOutput,
    codec_config: CodecConfig,
    idr_wanted: std::sync::Arc<std::sync::atomic::AtomicBool>,
    stop: std::sync::Arc<StopSignal>,
    latency: crate::latency::LatencyTracker,
    raw_socket: Option<crate::raw_socket::Socket>,
    raw_slots: u32,
    workers: u32,
    vaapi_device: &str,
    nonce: u64,
) -> Result<()> {
    let generation = crate::media::EncoderGeneration::new();
    let evidence =
        latency.encoder_started(encoder_name, (width, height, fps, bitrate_kbps, quality));
    let publisher = crate::encoded_publisher::Publisher {
        output: &tx,
        latency: &latency,
        evidence: &evidence,
    };
    let codec = crate::media::Codec::from_encoder(encoder_name);
    encode_stream(
        fifo_path,
        encoder_name,
        width,
        height,
        fps,
        bitrate_kbps,
        quality,
        idr_wanted,
        stop,
        raw_socket,
        raw_slots,
        workers,
        vaapi_device,
        nonce,
        |data, key| {
            // The same-process fixture queues packets beyond this callback.
            publisher.encoded(
                codec,
                &codec_config,
                &generation,
                Bytes::copy_from_slice(data),
                key,
            );
            Ok(())
        },
    )
}

#[allow(clippy::too_many_arguments)]
pub fn encode_stream(
    fifo_path: &std::path::Path,
    encoder_name: &str,
    width: u32,
    height: u32,
    fps: u32,
    bitrate_kbps: u32,
    quality: u32,
    idr_wanted: std::sync::Arc<std::sync::atomic::AtomicBool>,
    stop: std::sync::Arc<StopSignal>,
    raw_socket: Option<crate::raw_socket::Socket>,
    raw_slots: u32,
    workers: u32,
    vaapi_device: &str,
    nonce: u64,
    mut write: impl FnMut(&[u8], bool) -> Result<()>,
) -> Result<()> {
    use std::sync::atomic::Ordering;

    let mut enc = Encoder::with_device(
        encoder_name,
        (width, height),
        if raw_socket.is_some() {
            Backing::Shared
        } else {
            Backing::Private
        },
        fps,
        bitrate_kbps,
        quality,
        workers,
        vaapi_device,
    )?;

    let mut input =
        shared::Input::open_with_nonce(fifo_path, raw_socket, (width, height), raw_slots, nonce)?;
    tracing::info!(
        "In-process encoder running: {} at {}x{}",
        encoder_name,
        width,
        height
    );

    while !stop.requested() {
        match input.read(&mut enc.frame, &stop) {
            Ok(true) => {}
            Ok(false) => break, // asked to stop mid-frame
            Err(e) => return Err(e).context("read raw capture frame"),
        }

        let force = idr_wanted.swap(false, Ordering::Relaxed);
        enc.submit_input(&input, force)?;
        enc.drain(|packet| {
            // The packet owns its buffer throughout partial writes and retries.
            if let Some(data) = packet.data() {
                write(data, packet.is_key())?;
            }
            Ok(())
        })?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "encoder_packet_tests.rs"]
mod packet_tests;
#[cfg(test)]
#[path = "raw_tests.rs"]
pub(crate) mod raw_tests;

#[cfg(test)]
#[path = "encoder_storage_replay.rs"]
mod storage_replay;

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{atomic::AtomicBool, Arc};

    #[test]
    fn t373_inproc_dictionary_preserves_boundary_policy_and_adapter_differences() {
        use std::collections::BTreeMap;
        for (fps, bitrate, quality, nvbuf, swbuf) in [
            (10, 1000, 12, 200000, 200000),
            (90, 60000, 32, 666000, 1333000),
        ] {
            for name in ["h264_nvenc", "hevc_nvenc", "libx264"] {
                let mut options = ffmpeg_next::Dictionary::new();
                let profile =
                    blent_config::encoding::Profile::new(name, fps, bitrate, quality).unwrap();
                Encoder::low_latency_options(&profile, &mut options).unwrap();
                let actual = options.iter().collect::<BTreeMap<_, _>>();
                let expected = if name.ends_with("_nvenc") {
                    format!("preset p1 tune ull zerolatency 1 delay 0 rc vbr multipass 0 rc-lookahead 0 forced-idr 1 cq {quality} bufsize {nvbuf}")
                } else {
                    format!(
                        "preset ultrafast tune zerolatency threads 1 crf {quality} bufsize {swbuf}"
                    )
                };
                let pairs = expected.split_whitespace().collect::<Vec<_>>();
                let expected = pairs
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|p| (p[0], p[1]))
                    .collect::<BTreeMap<_, _>>();
                assert_eq!(actual, expected, "T373: {name}, {fps}");
            }
        }
    }

    #[test]
    fn t284_vaapi_reports_build_limit_before_codec_initialization() {
        for name in ["h264_vaapi", "hevc_vaapi"] {
            let error = Encoder::new(name, 64, 64, 60, 500, 20)
                .err()
                .expect("T284: VAAPI must be rejected");
            assert!(
                error
                    .to_string()
                    .contains("VAAPI is unavailable in this in-process build"),
                "T284: {error:#}"
            );
            assert!(error
                .to_string()
                .contains("without --features inproc-encoder"));
        }
    }

    #[test]
    fn t310_encoded_bitstream_preserves_bt709_color_description() {
        use ffmpeg_next::color::{Primaries, Range, Space, TransferCharacteristic};
        let mut encoder = Encoder::new("libx264", 64, 64, 60, 500, 20).unwrap();
        let packets = encoder.encode(&vec![128; 64 * 64 * 3 / 2], true).unwrap();
        assert!(!packets.is_empty());
        let codec = ffmpeg_next::decoder::find(ffmpeg_next::codec::Id::H264).unwrap();
        let mut decoder = ffmpeg_next::codec::context::Context::new()
            .decoder()
            .open_as(codec)
            .unwrap()
            .video()
            .unwrap();
        for (data, _) in packets {
            decoder
                .send_packet(&ffmpeg_next::Packet::copy(&data))
                .unwrap();
        }
        decoder.send_eof().unwrap();
        let mut decoded = ffmpeg_next::frame::Video::empty();
        decoder.receive_frame(&mut decoded).unwrap();
        assert_eq!(decoded.color_space(), Space::BT709, "T310 matrix");
        assert_eq!(decoded.color_range(), Range::MPEG, "T310 limited range");
        assert_eq!(
            decoded.color_primaries(),
            Primaries::BT709,
            "T310 primaries"
        );
        assert_eq!(
            decoded.color_transfer_characteristic(),
            TransferCharacteristic::BT709,
            "T310 transfer characteristic"
        );
    }

    #[test]
    fn t266_reused_input_preserves_retained_frame_planes() {
        let mut encoder = Encoder::new("libx264", 64, 64, 60, 500, 20).unwrap();
        encoder.encode(&vec![64; 64 * 64 * 3 / 2], true).unwrap();
        let mut retained = ffmpeg_next::frame::Video::empty();
        // Model libavcodec retaining input using its real reference-counted buffers.
        unsafe {
            assert_eq!(
                ffmpeg_next::ffi::av_frame_ref(retained.as_mut_ptr(), encoder.frame.as_ptr()),
                0
            );
            assert_eq!(
                ffmpeg_next::ffi::av_frame_is_writable(encoder.frame.as_mut_ptr()),
                0
            );
        }
        encoder.encode(&vec![192; 64 * 64 * 3 / 2], false).unwrap();
        for plane in 0..2 {
            for row in 0..(64 >> plane) {
                let old = row * retained.stride(plane);
                let new = row * encoder.frame.stride(plane);
                assert_eq!(
                    &retained.data(plane)[old..old + 64],
                    &[64; 64],
                    "T266: a retained frame changed after the next submission"
                );
                assert_eq!(&encoder.frame.data(plane)[new..new + 64], &[192; 64]);
            }
        }
    }

    #[test]
    fn t265_drain_reports_codec_errors() {
        ffmpeg_next::init().unwrap();
        // A real libavcodec EINVAL exercises the failure path without hardware.
        let context = ffmpeg_next::codec::context::Context::new()
            .encoder()
            .video()
            .unwrap();
        let mut encoder = Encoder {
            hardware: None,
            inner: ffmpeg_next::codec::encoder::video::Encoder(context),
            frame: ffmpeg_next::frame::Video::empty(),
            pts: 0,
            packet_storage: Default::default(),
        };
        let error = encoder
            .collect_packets()
            .expect_err("T265: receive failures must reach the supervisor");
        assert_eq!(
            error.downcast_ref::<ffmpeg_next::Error>(),
            Some(&ffmpeg_next::Error::Other {
                errno: libc::EINVAL
            })
        );
    }

    #[test]
    fn t265_drain_preserves_packets_and_normal_exhaustion() {
        let mut encoder = Encoder::new("libx264", 64, 64, 60, 500, 20).unwrap();
        assert!(
            encoder.collect_packets().unwrap().is_empty(),
            "T265: EAGAIN is normal"
        );
        let packets = encoder.encode(&vec![128; 64 * 64 * 3 / 2], true).unwrap();
        assert!(!packets.is_empty());
        assert!(packets.iter().any(|(data, key)| !data.is_empty() && *key));
        encoder.inner.send_eof().unwrap();
        assert!(
            encoder.collect_packets().unwrap().is_empty(),
            "T265: EOF is normal"
        );
    }

    struct FifoFixture {
        stop: Arc<StopSignal>,
        task: Option<std::thread::JoinHandle<Result<()>>>,
    }

    impl FifoFixture {
        fn finished(&self) -> bool {
            self.task
                .as_ref()
                .is_none_or(std::thread::JoinHandle::is_finished)
        }

        fn settle(&mut self) -> Result<()> {
            self.stop.request();
            if let Some(task) = self.task.take() {
                task.join()
                    .map_err(|_| anyhow::anyhow!("FIFO fixture reader panicked"))??;
            }
            Ok(())
        }
    }

    impl Drop for FifoFixture {
        fn drop(&mut self) {
            let _ = self.settle();
        }
    }

    fn write_fixture_frame(
        writer: &mut impl std::io::Write,
        reader: &mut FifoFixture,
    ) -> Result<()> {
        let frame = vec![128; 64 * 64 * 3 / 2];
        let mut remaining = frame.as_slice();
        while !remaining.is_empty() {
            match writer.write(remaining) {
                Ok(0) => anyhow::bail!("FIFO fixture writer made no progress"),
                Ok(count) => remaining = &remaining[count..],
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    if reader.finished() {
                        reader.settle()?;
                        anyhow::bail!("FIFO fixture reader retired before a complete frame");
                    }
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                Err(error) => return Err(error.into()),
            }
        }
        Ok(())
    }

    fn next_video_packet(
        receiver: &mut crate::video_queue::VideoReceiver,
    ) -> Result<crate::media::VideoPacket> {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(receiver.recv())
            .map_err(Into::into)
    }

    fn encode_one_from_fifo(
        latency: crate::latency::LatencyTracker,
        name: &std::ffi::OsStr,
        encoder_name: &'static str,
    ) -> Result<u32> {
        use std::os::unix::fs::OpenOptionsExt;
        if std::path::Path::new(name).file_name() != Some(name) {
            anyhow::bail!("FIFO fixture requires a single native file name");
        }
        let dir = tempfile::tempdir()?;
        use std::os::unix::ffi::OsStrExt;
        let fifo = dir.path().join(name);
        let path = std::ffi::CString::new(fifo.as_os_str().as_bytes())?;
        if unsafe { libc::mkfifo(path.as_ptr(), 0o600) } != 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        let (tx, mut rx) = crate::video_queue::channel(8, Default::default(), Default::default());
        let stop = StopSignal::new()?;
        let stopped = stop.clone();
        // This fixture owns both pipe ends until the original reader settles.
        // Opening never waits for a reader that might fail before native startup.
        let mut writer = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&fifo)?;
        let task = std::thread::spawn(move || {
            run_fixture(
                &fifo,
                encoder_name,
                64,
                64,
                60,
                500,
                20,
                tx.into(),
                CodecConfig::default(),
                Arc::new(AtomicBool::new(false)),
                stopped,
                latency,
                None,
                4,
                1,
                "/dev/dri/renderD128",
                crate::encoder_worker::nonce()?,
            )
        });
        let mut reader = FifoFixture {
            stop,
            task: Some(task),
        };
        write_fixture_frame(&mut writer, &mut reader)?;
        let packet = next_video_packet(&mut rx);
        reader.settle()?;
        Ok(packet?.seq)
    }

    fn held_fifo_fixture() -> (FifoFixture, Arc<AtomicBool>) {
        let stop = StopSignal::new().unwrap();
        let stopped = stop.clone();
        let completed = Arc::new(AtomicBool::new(false));
        let finished = completed.clone();
        let task = std::thread::spawn(move || {
            while !stopped.requested() {
                std::thread::park_timeout(std::time::Duration::from_millis(1));
            }
            finished.store(true, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        });
        (
            FifoFixture {
                stop,
                task: Some(task),
            },
            completed,
        )
    }

    struct FixtureWriter {
        limit: usize,
        block_once: bool,
        bytes: Vec<u8>,
    }

    impl std::io::Write for FixtureWriter {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if std::mem::take(&mut self.block_once) {
                return Err(std::io::ErrorKind::WouldBlock.into());
            }
            let count = self.limit.min(bytes.len());
            self.bytes.extend_from_slice(&bytes[..count]);
            Ok(count)
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn t1214_partial_writes_and_zero_progress_preserve_original_reader() {
        for limit in (0..=64).chain([usize::MAX]) {
            let (mut reader, completed) = held_fifo_fixture();
            let mut writer = FixtureWriter {
                limit,
                block_once: true,
                bytes: Vec::new(),
            };
            assert_eq!(
                write_fixture_frame(&mut writer, &mut reader).is_ok(),
                limit != 0
            );
            reader.settle().unwrap();
            reader.settle().unwrap();
            assert!(completed.load(std::sync::atomic::Ordering::SeqCst));
            assert_eq!(writer.bytes, vec![128; if limit == 0 { 0 } else { 6144 }]);
        }
    }

    #[test]
    fn t1214_unwind_joins_original_reader() {
        let (reader, completed) = held_fifo_fixture();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            let _original_reader = reader;
            panic!("T1214 deliberate fixture unwind");
        }));
        assert!(result.is_err());
        assert!(completed.load(std::sync::atomic::Ordering::SeqCst));
    }

    #[test]
    fn t1214_rejects_invalid_fifo_names_before_native_admission() {
        for name in ["", ".", "..", "a/b", "bad\0name"] {
            assert!(encode_one_from_fifo(
                crate::latency::LatencyTracker::new(),
                std::ffi::OsStr::new(name),
                "libx264",
            )
            .is_err());
        }
    }

    #[tokio::test]
    async fn t1214_missing_encoder_settles_original_fifo_fixture() {
        const MISSING: &str = "blent-t1214-unavailable-encoder";
        if std::env::var_os("BLENT_T1214_CHILD").is_some() {
            let error = tokio::task::spawn_blocking(|| {
                encode_one_from_fifo(
                    crate::latency::LatencyTracker::new(),
                    std::ffi::OsStr::new("frames"),
                    MISSING,
                )
            })
            .await
            .unwrap()
            .unwrap_err();
            assert!(error.to_string().contains(MISSING));
            return;
        }
        use std::os::unix::fs::PermissionsExt;
        let root = Arc::new(
            tempfile::Builder::new()
                .permissions(std::fs::Permissions::from_mode(0o700))
                .tempdir()
                .unwrap(),
        );
        let mut command = tokio::process::Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--exact",
                "encoder::tests::t1214_missing_encoder_settles_original_fifo_fixture",
                "--nocapture",
            ])
            .env("BLENT_T1214_CHILD", "1")
            .env("TMPDIR", root.path())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::inherit());
        let mut child = blent_config::commands::OwnedChild::spawn(&mut command).unwrap();
        child.keep_alive(root.clone());
        let status = tokio::time::timeout(std::time::Duration::from_secs(5), child.wait()).await;
        let retired = child.retire(std::time::Duration::ZERO).await;
        assert!(
            retired.completion.is_complete(),
            "T1214 original child not reaped"
        );
        assert!(status
            .expect("T1214 reader failed but writer stayed blocked")
            .unwrap()
            .success());
        assert!(
            std::fs::read_dir(root.path()).unwrap().next().is_none(),
            "T1214 leaked original FIFO"
        );
    }

    #[test]
    fn t348_inproc_reads_native_fifo_paths() {
        use std::os::unix::ffi::OsStrExt;
        let latency = crate::latency::LatencyTracker::new();
        for name in [
            b"ordinary frames".as_slice(),
            b"native-\xff frames".as_slice(),
        ] {
            encode_one_from_fifo(
                latency.clone(),
                std::ffi::OsStr::from_bytes(name),
                "libx264",
            )
            .unwrap();
        }
    }

    #[test]
    fn t228_inproc_sequences_survive_restart() {
        let latency = crate::latency::LatencyTracker::new();
        let old = encode_one_from_fifo(latency.clone(), std::ffi::OsStr::new("frames"), "libx264")
            .unwrap();
        let fresh =
            encode_one_from_fifo(latency.clone(), std::ffi::OsStr::new("frames"), "libx264")
                .unwrap();
        assert_ne!(
            old, fresh,
            "T228: old and fresh frames cannot share an ACK identifier"
        );
        latency.on_rendered(fresh, 0);
        latency.on_rendered(old, 0);
    }

    #[test]
    fn t119_libx264_respects_vbv_ceiling_on_complex_frames() {
        let mut encoder = Encoder::new("libx264", 256, 144, 60, 200, 20).unwrap();
        let mut frame = vec![0; 256 * 144 * 3 / 2];
        let mut rng = 0x1234_5678u32;
        let mut bytes = 0usize;
        for _ in 0..180 {
            for pixel in &mut frame {
                rng ^= rng << 13;
                rng ^= rng >> 17;
                rng ^= rng << 5;
                *pixel = rng as u8;
            }
            for (data, _) in encoder.encode(&frame, false).unwrap() {
                bytes += data.len();
            }
        }
        // Three seconds at 200 kbit/s plus the CLI's 200 kbit minimum
        // reservoir. Allow 10% overhead for headers and encoder rounding.
        assert!(bytes > 1000);
        assert!(
            bytes * 8 <= (200_000 * 3 + 200_000) * 11 / 10,
            "libx264 ignored its rate ceiling: {} bits",
            bytes * 8
        );
    }
}
