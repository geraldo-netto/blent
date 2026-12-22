//! T2809 paced decoder trials on equivalent generated H.264 input. Each
//! candidate runs the production decoder command, filter chain and readback.
use anyhow::{ensure, Context, Result};
use blent_config::camera::{
    decoding::{self, Decoder, Measurement, Selection, Trial},
    CameraProfile,
};
use std::{
    hash::Hasher,
    os::fd::AsFd,
    path::{Path, PathBuf},
    sync::Mutex,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    time::Instant,
};

/// Trial length in frames: two seconds at the agreed rate, bounded.
pub(super) fn frames(fps: u32) -> u32 {
    (fps * 2).clamp(20, 120)
}

/// The tablet's output format: BT.709-signalled 8-bit 4:2:0 with access-unit delimiters.
async fn source(ffmpeg: &Path, width: u32, height: u32, fps: u32) -> Result<Vec<u8>> {
    let mut command = tokio::process::Command::new(ffmpeg);
    command
        .args(["-nostdin", "-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i"])
        .arg(format!("testsrc2=size={width}x{height}:rate={fps}"))
        .args(["-frames:v", &frames(fps).to_string(), "-vf"])
        .arg("format=yuv420p,setparams=color_primaries=bt709:color_trc=bt709:colorspace=bt709:range=tv")
        .args(["-c:v", "libx264", "-preset", "ultrafast", "-tune", "zerolatency"])
        .args(["-threads", "1", "-x264-params"])
        .arg(format!("aud=1:keyint={fps}"))
        .args(["-f", "h264", "pipe:1"])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    let output = tokio::time::timeout(Duration::from_secs(20), command.output())
        .await
        .context("decoder trial input generation timed out")??;
    ensure!(
        output.status.success(),
        "decoder trial input generation failed: {}",
        output.status
    );
    Ok(output.stdout)
}

/// Split after each following access-unit delimiter, as production appends
/// one after every picture so the decoder emits it without waiting.
pub(super) fn access_units(stream: &[u8]) -> Vec<&[u8]> {
    let mut units = Vec::new();
    let mut start = 0;
    let mut seen = false;
    for at in 0..stream.len().saturating_sub(4) {
        if stream[at..at + 4] != [0, 0, 1, crate::annex_scan::NAL_TYPE_AUD] {
            continue;
        }
        let end = at + 5;
        if seen && end > start {
            units.push(&stream[start..end]);
            start = end;
        }
        seen = true;
    }
    if start < stream.len() {
        units.push(&stream[start..]);
    }
    units
}

#[derive(Debug, Default)]
struct Output {
    received: Vec<Instant>,
    fingerprints: Vec<u64>,
}

impl Output {
    fn measure(&self, sent: &[Instant], expected: u32, cpu: Option<Duration>) -> Measurement {
        let distinct = self
            .fingerprints
            .iter()
            .collect::<std::collections::HashSet<_>>()
            .len();
        let distinct = u32::try_from(distinct).unwrap_or(u32::MAX);
        let span = match (self.received.first(), self.received.last()) {
            (Some(first), Some(last)) => last.duration_since(*first).as_secs_f64(),
            _ => 0.0,
        };
        let fps = if span > 0.0 {
            f64::from(distinct.saturating_sub(1)) / span
        } else {
            0.0
        };
        let mut ages: Vec<Duration> = self
            .received
            .iter()
            .zip(sent)
            .map(|(received, sent)| received.saturating_duration_since(*sent))
            .collect();
        ages.sort();
        let p95 = ages
            .get((ages.len() * 95).div_ceil(100).saturating_sub(1))
            .copied()
            .unwrap_or(Duration::MAX);
        Measurement {
            expected,
            distinct,
            fps,
            p95,
            cpu,
        }
    }
}

async fn feed(
    mut input: tokio::process::ChildStdin,
    units: &[&[u8]],
    fps: u32,
    sent: &mut Vec<Instant>,
) {
    let start = Instant::now();
    let period = Duration::from_secs(1) / fps;
    for (index, unit) in units.iter().enumerate() {
        tokio::time::sleep_until(start + period * index as u32).await;
        sent.push(Instant::now());
        if input.write_all(unit).await.is_err() {
            return;
        }
    }
}

async fn read(
    output: &mut tokio::process::ChildStdout,
    size: usize,
    pid: Option<u32>,
) -> Result<(Output, Option<Duration>)> {
    let mut frame = vec![0; size];
    let mut result = Output::default();
    loop {
        let first = output.read(&mut frame).await?;
        if first == 0 {
            // Sample before reaping: the exited child still reports its total.
            return Ok((result, pid.and_then(cpu_time)));
        }
        output
            .read_exact(&mut frame[first..])
            .await
            .context("decoder trial output ended inside a frame")?;
        result.received.push(Instant::now());
        let mut hash = std::hash::DefaultHasher::new();
        hash.write(&frame);
        result.fingerprints.push(hash.finish());
    }
}

/// Linux process CPU total from /proc; unknown values remain unknown.
fn cpu_time(pid: u32) -> Option<Duration> {
    let ticks = blent_config::linux::processes::Stat::read(pid)?.cpu_ticks?;
    let rate = u64::try_from(unsafe { libc::sysconf(libc::_SC_CLK_TCK) }).ok()?;
    Some(Duration::from_secs_f64(ticks as f64 / rate.max(1) as f64))
}

async fn run(
    ffmpeg: &Path,
    profile: &CameraProfile,
    decoder: &Decoder,
    units: &[&[u8]],
    fps: u32,
) -> Result<Result<(Measurement, Vec<u64>), String>> {
    let mut command = super::command(ffmpeg, profile, decoder)?;
    command.stderr(std::process::Stdio::null());
    let mut child = match blent_config::commands::OwnedChild::spawn(&mut command) {
        Ok(child) => child,
        Err(error) => return Ok(Err(format!("decoder did not start: {error}"))),
    };
    let input = child.take_stdin().context("decoder trial stdin missing")?;
    let mut output = child
        .take_stdout()
        .context("decoder trial stdout missing")?;
    super::pipe::configure(output.as_fd(), profile.frame_bytes()?)?;
    let mut sent = Vec::with_capacity(units.len());
    let budget =
        Duration::from_secs(5) + Duration::from_secs(1) * (units.len() as u32 / fps.max(1));
    let pid = child.id();
    let size = profile.frame_bytes()?;
    let work = async {
        let (_, read) = tokio::join!(
            feed(input, units, fps, &mut sent),
            read(&mut output, size, pid)
        );
        read
    };
    let outcome = tokio::time::timeout(budget, work).await;
    drop(output);
    let retired = super::retire(child).await;
    ensure!(
        retired.completion.is_complete(),
        "Camera decoder trial retirement incomplete; capacity retained"
    );
    Ok(conclude(outcome, &sent, units.len(), retired.exit_status))
}

type Read = Result<(Output, Option<Duration>)>;

fn conclude(
    outcome: Result<Read, tokio::time::error::Elapsed>,
    sent: &[Instant],
    expected: usize,
    status: Option<std::process::ExitStatus>,
) -> Result<(Measurement, Vec<u64>), String> {
    let (output, cpu) = match outcome {
        Err(_) => return Err("decoder trial timed out".into()),
        Ok(Err(error)) => return Err(format!("{error:#}")),
        Ok(Ok(read)) => read,
    };
    if !status.is_some_and(|status| status.success()) {
        let status = status.map_or_else(|| "unknown".into(), |status| status.to_string());
        return Err(format!(
            "decoder exited with {status} after {} frames",
            output.received.len()
        ));
    }
    if output.received.is_empty() {
        return Err("decoder produced no frames".into());
    }
    let expected = u32::try_from(expected).unwrap_or(u32::MAX);
    Ok((output.measure(sent, expected, cpu), output.fingerprints))
}

/// Run software first, then every hardware candidate, one at a time so their
/// CPU and latency do not contend with each other.
pub async fn measure(
    ffmpeg: &Path,
    profile: &CameraProfile,
    hardware: &[decoding::HardwareDecoder],
) -> Result<Vec<Trial>> {
    let fps = blent_config::camera::rates::offer(profile.fps);
    let stream = source(ffmpeg, profile.width, profile.height, fps).await;
    let candidates =
        std::iter::once(Decoder::Software).chain(hardware.iter().cloned().map(Decoder::Hardware));
    let mut trials = Vec::new();
    for decoder in candidates {
        let result = match &stream {
            Ok(stream) => run(ffmpeg, profile, &decoder, &access_units(stream), fps).await?,
            Err(error) => Err(format!("{error:#}")),
        };
        trials.push(Trial { decoder, result });
    }
    Ok(trials)
}

#[derive(Clone, PartialEq, Eq)]
struct Key {
    ffmpeg: PathBuf,
    width: u32,
    height: u32,
    fps: u32,
    filter_threads: u8,
    hardware: Vec<decoding::HardwareDecoder>,
}

const CACHED: usize = 8;
static CACHE: Mutex<Vec<(Key, Vec<Trial>)>> = Mutex::new(Vec::new());

fn cache() -> std::sync::MutexGuard<'static, Vec<(Key, Vec<Trial>)>> {
    CACHE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Forget measurements that admitted a hardware decoder which then failed in use.
pub(super) fn forget(failed: &Decoder) {
    let Decoder::Hardware(failed) = failed else {
        return;
    };
    cache().retain(|(key, _)| !key.hardware.contains(failed));
}

/// Measure once per process for the same host decoders and stream profile.
pub(crate) async fn select(
    ffmpeg: &Path,
    profile: &CameraProfile,
    capabilities: &dyn decoding::DecoderCapabilities,
) -> Result<Selection> {
    if !decoding::needs_trial(profile.decoder) {
        return Ok(Selection::software(profile.decoder));
    }
    let hardware = match capabilities.hardware() {
        Ok(hardware) => hardware,
        Err(error) => {
            let mut selection = Selection::software(profile.decoder);
            selection.unavailable.push(error);
            return Ok(selection);
        }
    };
    let key = Key {
        ffmpeg: ffmpeg.to_owned(),
        width: profile.width,
        height: profile.height,
        fps: blent_config::camera::rates::offer(profile.fps),
        filter_threads: profile.filter_threads,
        hardware,
    };
    let cached = cache()
        .iter()
        .find(|(saved, _)| *saved == key)
        .map(|(_, trials)| trials.clone());
    let trials = match cached {
        Some(trials) => trials,
        None => {
            let trials = measure(ffmpeg, profile, &key.hardware).await?;
            let mut saved = cache();
            if saved.len() == CACHED {
                saved.remove(0);
            }
            saved.push((key.clone(), trials.clone()));
            trials
        }
    };
    Ok(decoding::choose(profile.decoder, key.fps, &trials))
}

#[cfg(test)]
mod tests;
