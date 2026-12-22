use super::{outputs::Frames, protocol};
use anyhow::{Context, Result};
use blent_config::camera::{
    decoding::{Choice, Decoder},
    CameraProfile,
};
use std::{os::fd::AsFd, path::Path, process::Stdio, time::Duration};
use tokio::{io::AsyncWriteExt, net::TcpStream, process::Command};

pub(super) mod hardware;
mod pipe;
mod trace;
pub(super) mod trial;

#[cfg(test)]
mod filter_tests;
#[cfg(test)]
mod flow_tests;
#[cfg(test)]
mod latency_tests;
#[cfg(test)]
mod retirement_tests;

pub fn filters(options: &CameraProfile) -> String {
    format!("scale={}:{}:force_original_aspect_ratio=decrease,colorspace=all=smpte170m:trc=bt709:range=tv:format=yuv420p,pad={}:{}:(ow-iw)/2:(oh-ih)/2,format=yuv420p",
        options.width, options.height, options.width, options.height)
}

fn command(ffmpeg: &Path, options: &CameraProfile, decoder: &Decoder) -> Result<Command> {
    // FFmpeg also checks aligned decoder buffers against max_pixels. Allow
    // SIMD/macroblock padding while keeping the decode allocation bounded.
    let capture = options.invitation_profile()?;
    let pixels =
        u32::from(capture.width).div_ceil(64) * 64 * u32::from(capture.height).div_ceil(64) * 64;
    let mut command = Command::new(ffmpeg);
    let (input, prefix) = hardware::arguments(decoder);
    let mut filter = format!("{prefix}{}", filters(options));
    let mut level = "error";
    if std::env::var_os("BLENT_CAMERA_TRACE").as_deref() == Some(std::ffi::OsStr::new("1")) {
        command.stderr(Stdio::piped());
        filter.push_str(",showinfo=checksum=0");
        level = "info";
    }
    command
        .args([
            "-nostdin",
            "-hide_banner",
            "-loglevel",
            level,
            "-nostats",
            "-max_alloc",
            "67108864",
            "-max_pixels",
            &pixels.to_string(),
            "-filter_threads",
            &options.filter_threads.to_string(),
            "-threads",
            "1",
            "-flags",
            "low_delay",
            "-probesize",
            "32",
            "-analyzeduration",
            "0",
        ])
        .args(input)
        .args([
            "-f",
            "h264",
            "-i",
            "pipe:0",
            "-an",
            "-vf",
            &filter,
            "-fps_mode",
            "passthrough",
            "-threads",
            "1",
            "-f",
            "rawvideo",
            "-pix_fmt",
            "yuv420p",
            "pipe:1",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true);
    Ok(command)
}

fn admit_peer(
    header: &protocol::Header,
    options: &CameraProfile,
    status: &crate::camera_control::Report,
) -> Result<crate::camera_live::Peer> {
    options.confirm_fps(header.fps)?;
    let selected = match options.lens {
        blent_config::camera::Lens::Front => 0,
        blent_config::camera::Lens::Rear => 1,
    };
    anyhow::ensure!(
        header.lens == selected,
        "camera lens was not selected by host"
    );
    let live = status
        .live
        .clone()
        .unwrap_or_else(|| crate::camera_live::Session::new(options.clone()));
    live.begin_peer(header.capabilities, header.geometry)
}

pub async fn connection(
    mut socket: TcpStream,
    token: &str,
    ffmpeg: &Path,
    options: &CameraProfile,
    outputs: &[Frames; 2],
    status: crate::camera_control::Report,
    choice: &Choice,
) -> Result<()> {
    let header = tokio::time::timeout(Duration::from_secs(5), protocol::header(&mut socket, token))
        .await??;
    let peer = admit_peer(&header, options, &status)?;
    peer.log_start(&header.encoder, header.initial_kbps);
    let selected = choice.current();
    tracing::info!(decoder = selected.label(), "Camera decoder");
    let mut command = command(ffmpeg, options, &selected)?;
    let original = status.reserve_native(crate::camera_control::NativeResource::Decoder)?;
    let mut decoder = match blent_config::commands::OwnedChild::spawn(&mut command) {
        Ok(decoder) => decoder,
        Err(error) => {
            let error = decoder_failed(error);
            recover(choice, &selected, &error);
            return Err(error.context("start camera decoder"));
        }
    };
    original.bind(decoder.completion());
    let result = transfer(
        &mut socket,
        &mut decoder,
        options,
        &outputs[header.lens],
        peer.session(),
        header.rotation,
    )
    .await;
    outputs[header.lens].send_replace(None);
    drop(peer);
    if let Err(error) = &result {
        recover(choice, &selected, error);
    }
    let retired = retire(decoder).await;
    anyhow::ensure!(
        retired.completion.is_complete(),
        "Camera decoder retirement incomplete; capacity retained"
    );
    result
}

/// Transparently marks errors whose origin is the decoder process rather
/// than the tablet; messages and sources are unchanged.
#[derive(Debug)]
struct DecoderFailed(anyhow::Error);

impl std::fmt::Display for DecoderFailed {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.0, formatter)
    }
}

impl std::error::Error for DecoderFailed {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.0.source()
    }
}

fn decoder_failed(error: impl Into<anyhow::Error>) -> anyhow::Error {
    anyhow::Error::new(DecoderFailed(error.into()))
}

/// Later connections of this start use software after a hardware decoder fails.
fn recover(choice: &Choice, decoder: &Decoder, error: &anyhow::Error) {
    if !error.chain().any(|cause| cause.is::<DecoderFailed>()) {
        return;
    }
    let reason = format!("{error:#}");
    if choice.failed(decoder, &reason) {
        trial::forget(decoder);
        tracing::warn!(decoder = decoder.label(), %reason, "Hardware camera decoder failed; using software");
    }
}

async fn transfer(
    socket: &mut TcpStream,
    decoder: &mut tokio::process::Child,
    options: &CameraProfile,
    frames: &Frames,
    live: std::sync::Arc<crate::camera_live::Session>,
    rotation: u8,
) -> Result<()> {
    let mut input = decoder
        .stdin
        .take()
        .context("camera decoder stdin missing")?;
    let mut output = decoder
        .stdout
        .take()
        .context("camera decoder stdout missing")?;
    pipe::configure(output.as_fd(), options.frame_bytes()?)?;
    let mut pool = super::frame_pool::Pool::for_session(live.clone())?;
    pool.orient(rotation)?;
    socket.write_all(b"OK").await?;
    let receive = receive_packets(
        socket,
        &mut input,
        Duration::from_millis(options.freshness_ms.into()),
        &live,
    );
    let metrics = live.metrics().context("missing camera peer")?;
    let decode = async {
        decode_frames(&mut pool, &mut output, frames, &metrics)
            .await
            .map_err(decoder_failed)
    };
    let diagnostics = async {
        if let Some(stderr) = decoder.stderr.take() {
            tokio::select! {
                result = trace::drain(stderr, &metrics) => result?,
                _ = trace::advise(&live,&metrics) => unreachable!(),
            }
        }
        std::future::pending::<Result<()>>().await
    };
    tokio::select! {
        result = receive => result,
        result = diagnostics => result,
        result = decode => result,
    }
}

async fn receive_packets(
    socket: &mut TcpStream,
    input: &mut tokio::process::ChildStdin,
    budget: Duration,
    live: &crate::camera_live::Session,
) -> Result<()> {
    let mut sequence = 0u64;
    let mut buffer = protocol::PacketBuffer::default();
    let mut normalizer = super::source_color::Normalizer::default();
    loop {
        let packet =
            tokio::time::timeout(Duration::from_secs(5), buffer.received(socket, live)).await??;
        let packet = normalizer.normalize(packet)?;
        tokio::time::timeout(budget, write_access_unit(input, packet))
            .await
            .context("camera decoder input stalled")
            .map_err(decoder_failed)?
            .map_err(decoder_failed)?;
        sequence = sequence
            .checked_add(1)
            .context("camera sequence exhausted")?;
        let feedback = live.command()?.feedback(sequence);
        tokio::time::timeout(budget, socket.write_all(&feedback))
            .await
            .context("camera feedback stalled")??;
    }
}

/// Keep the normalized backing alive through the final access-unit write.
async fn write_access_unit(
    input: &mut (impl tokio::io::AsyncWrite + Unpin),
    packet: super::source_color::Normalized<'_>,
) -> std::io::Result<()> {
    use super::source_color::AccessBytes;

    // AUD with primary_pic_type=7 (all slice types), then rbsp_stop_one_bit.
    const AUD: [u8; 6] = [0, 0, 0, 1, crate::annex_scan::NAL_TYPE_AUD, 0xf0];
    if let AccessBytes::Whole(bytes) = &packet.bytes {
        if !packet.picture {
            return input.write_all(bytes).await;
        }
    }
    let delimiter = if packet.picture { &AUD[..] } else { &[] };
    let segments = packet
        .bytes
        .segments()
        .into_iter()
        .chain([delimiter])
        .filter(|part| !part.is_empty());
    if !input.is_write_vectored() {
        for part in segments {
            input.write_all(part).await?;
        }
        return Ok(());
    }
    let mut parts = [std::io::IoSlice::new(&[]); 4];
    let mut count = 0;
    for part in segments {
        parts[count] = std::io::IoSlice::new(part);
        count += 1;
    }
    write_segments(input, &mut parts[..count]).await
}

async fn write_segments(
    input: &mut (impl tokio::io::AsyncWrite + Unpin),
    mut pending: &mut [std::io::IoSlice<'_>],
) -> std::io::Result<()> {
    while !pending.is_empty() {
        let written = input.write_vectored(pending).await?;
        if written == 0 {
            return Err(std::io::ErrorKind::WriteZero.into());
        }
        std::io::IoSlice::advance_slices(&mut pending, written);
    }
    Ok(())
}

async fn decode_frames(
    pool: &mut super::frame_pool::Pool,
    output: &mut (impl tokio::io::AsyncRead + Unpin),
    frames: &Frames,
    metrics: &std::sync::Arc<crate::camera_live::metrics::Metrics>,
) -> Result<()> {
    loop {
        let bytes = pool.read(output).await?;
        let id = metrics.decoded(tokio::time::Instant::now(), bytes.is_none());
        if let Some(bytes) = bytes {
            let mut frame = super::outputs::Frame::new(bytes);
            frame.tracking = Some((id, metrics.clone()));
            frames.send_replace(Some(frame));
        }
    }
}

pub(super) async fn retire(
    child: blent_config::commands::OwnedChild,
) -> blent_config::commands::Retirement {
    let retired = child.retire(Duration::from_secs(1)).await;
    if !retired.completion.is_complete() {
        tracing::warn!("Camera process retirement incomplete; capacity retained");
    }
    retired
}
