//! Isolated production-profile throughput probes. Never create a display/FIFO.
use super::{
    cli_encoder::{CliEncoder, Packetizer},
    CaptureConfig,
};
use anyhow::{ensure, Context, Result};
use blent::throughput_probe::{self, FRAME_LIMIT};
use std::{
    process::Stdio,
    time::{Duration, Instant},
};
use tokio::{io::AsyncWriteExt, process::Command};

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Measurement {
    pub workers_requested: u32,
    pub workers_effective: Option<u32>,
    pub encoder: String,
    pub first_us: u64,
    pub p95_us: u64,
    pub fps: f64,
    pub stream: Option<blent_config::negotiation::StreamProfile>,
    /// First deterministic probe frame only; not a perceptual/full-corpus score.
    pub quality_db: Option<f64>,
}

pub(crate) async fn measure(
    config: &CaptureConfig,
    scope: &blent::native_scope::Scope,
) -> Result<Measurement> {
    // Includes startup, input, drain, wait and failure cleanup. The original
    // native proof survives this deadline or selection cancellation.
    tokio::time::timeout(Duration::from_secs(8), run(config, scope))
        .await
        .context("Encoder probe exceeded eight seconds")?
}

/// T2766. Exercise the production encoder and packet parser without a display.
pub(crate) async fn one_frame(mut config: CaptureConfig) -> bool {
    let g = &mut config.geometry;
    (g.width, g.height) =
        blent_config::display::scaled_dimensions(g.width, g.height, g.stream_scale);
    g.stream_scale = 1;
    matches!(
        tokio::time::timeout(Duration::from_secs(3), encode_one(&config)).await,
        Ok(Ok(()))
    )
}

async fn encode_one(config: &CaptureConfig) -> Result<()> {
    let (w, h) = (config.geometry.width, config.geometry.height);
    ensure!(
        (2..=4096).contains(&w) && (2..=4096).contains(&h),
        "Invalid probe dimensions"
    );
    let scope = blent::native_scope::Scope::default();
    let mut child = scope.child(blent_config::commands::OwnedChild::spawn(&mut command(
        config, false,
    )?)?);
    let mut stdin = child.stdin.take().context("missing probe stdin")?;
    let mut stdout =
        tokio::io::BufReader::new(child.stdout.take().context("missing probe stdout")?);
    let mut parser = Packetizer::new(
        crate::media::Codec::from_encoder(&config.encoder),
        Default::default(),
    );
    let write = async move {
        stdin.write_all(&reference(w, h)).await?;
        drop(stdin);
        Ok::<(), anyhow::Error>(())
    };
    let (_, (_, packet)) = tokio::try_join!(write, parser.read_from(&mut stdout))?;
    ensure!(
        packet.is_some() && child.wait().await?.success(),
        "No successful encoded frame"
    );
    Ok(())
}

async fn run(config: &CaptureConfig, scope: &blent::native_scope::Scope) -> Result<Measurement> {
    run_with(config, scope, blent_config::commands::OwnedChild::spawn).await
}
pub(super) async fn run_with(
    config: &CaptureConfig,
    scope: &blent::native_scope::Scope,
    spawn: impl FnOnce(&mut Command) -> std::io::Result<blent_config::commands::OwnedChild>,
) -> Result<Measurement> {
    let (w, h) = (config.geometry.width, config.geometry.height);
    ensure!(
        (2..=4096).contains(&w) && (2..=4096).contains(&h),
        "Invalid probe dimensions"
    );
    let codec = crate::media::Codec::from_encoder(&config.encoder);
    let depth = super::cli_encoder::supports_async_depth(
        std::ffi::OsStr::new("ffmpeg"),
        crate::config::ffmpeg_encoder_name(&config.encoder),
        scope,
    )
    .await;
    let mut child =
        scope.child(spawn(&mut command(config, depth)?).context("Start isolated encoder probe")?);
    let stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let started = Instant::now();
    let input = tokio::io::BufReader::new(stdout);
    let parser = Packetizer::new(codec, Default::default());
    let ((), (times, sample)) = tokio::try_join!(
        feed(stdin, w, h),
        throughput_probe::drain(
            started,
            (parser, input),
            |(mut parser, mut input)| async move {
                let (read, frames) = parser.read_from(&mut input).await?;
                Ok(((parser, input), read, frames))
            }
        ),
    )?;
    ensure!(child.wait().await?.success(), "Encoder probe failed");
    let summary = throughput_probe::summarize(&times, 60)?;
    let mut measured = Measurement {
        workers_requested: config.requested_workers(),
        workers_effective: None,
        encoder: config.encoder.clone(),
        first_us: summary.first_us,
        p95_us: summary.p95_us,
        fps: summary.fps,
        stream: None,
        quality_db: None,
    };
    if let Some(sample) = sample {
        if config.encoder == "libx264" {
            measured.workers_effective =
                blent_config::encoder_workers::effective_x264(&sample.data);
        }
        measured.stream = super::probe_format::inspect(codec, w, h, &sample, scope)
            .await
            .ok();
        measured.quality_db = super::probe_quality::inspect(codec, w, h, &sample, scope)
            .await
            .ok();
    }
    Ok(measured)
}

fn command(config: &CaptureConfig, depth: bool) -> Result<Command> {
    let adapter = CliEncoder { config };
    let args = adapter.encoder_arguments(
        std::ffi::OsStr::new("pipe:0"),
        adapter.output_kind(),
        depth,
        config.geometry.width,
        config.geometry.height,
    )?;
    // T447: production already bounds raw probing and retains the probe frame.
    // Startup is not measured: steady packet cadence is the ranking evidence.
    let mut command = Command::new("ffmpeg");
    command
        .args(["-loglevel", "error"])
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    Ok(command)
}

async fn feed(mut output: tokio::process::ChildStdin, width: u32, height: u32) -> Result<()> {
    let mut frame = reference(width, height);
    for index in 0..FRAME_LIMIT {
        let row = index % height as usize;
        frame[row * width as usize..(row + 1) * width as usize].fill((16 + index * 3) as u8);
        output.write_all(&frame).await?;
    }
    output.shutdown().await?;
    Ok(())
}

pub(super) fn reference(width: u32, height: u32) -> Vec<u8> {
    let pixels = width as usize * height as usize;
    let mut frame = vec![128u8; pixels * 3 / 2];
    // Deterministic mixed-detail luma; reuse a single frame allocation. Every
    // frame moves a stripe, so temporal encoders cannot benchmark only repeats.
    for (index, value) in frame[..pixels].iter_mut().enumerate() {
        let (x, y) = (index % width as usize, index / width as usize);
        *value = (16 + (((x / 8) ^ (y / 8)) * 37 % 220)) as u8;
    }
    frame[..width as usize].fill(16);
    frame
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn t434_production_profiles_measure_stock_encoders_without_capture() {
        for encoder in ["libx264", "libvpx-vp9", "libaom-av1"] {
            let config = CaptureConfig {
                encoder: encoder.into(),
                geometry: crate::media::CaptureGeometry {
                    width: 64,
                    height: 64,
                    ..Default::default()
                },
                instance: u32::MAX,
                ..Default::default()
            };
            let measured = measure(&config, &Default::default())
                .await
                .expect("T434: supported stock probe failed");
            assert_eq!(measured.encoder, encoder);
            assert!(measured.fps.is_finite() && measured.fps > 0.0);
            assert!(measured.first_us > 0);
            assert!(
                measured
                    .quality_db
                    .is_some_and(|q| q.is_finite() && q > 0.0),
                "T479: stock probe first-frame quality missing for {encoder}"
            );
            if encoder == "libx264" {
                let actual = measured
                    .stream
                    .expect("T478: stock H.264 profile inspection missing");
                assert_eq!(actual.format.profile, "constrained-baseline");
                assert_eq!(actual.format.depth, 8);
            }
        }
    }

    #[tokio::test]
    async fn t434_absent_encoder_and_missing_gpu_are_rejected() {
        let mut config = CaptureConfig {
            encoder: "absent-t434-encoder".into(),
            geometry: crate::media::CaptureGeometry {
                width: 64,
                height: 64,
                ..Default::default()
            },
            instance: u32::MAX,
            ..Default::default()
        };
        assert!(measure(&config, &Default::default()).await.is_err());
        config.encoder = "vp9_vaapi".into();
        config.vaapi_device = "/nonexistent/blent-t434-render-node".into();
        assert!(measure(&config, &Default::default()).await.is_err());
    }

    #[test]
    fn t434_probe_statistics_exclude_warmup_and_reject_lost_frames() {
        let mut times = (0..=FRAME_LIMIT as u64)
            .map(|n| 100_000 + n * 500)
            .collect::<Vec<_>>();
        times[0] = 10;
        for count in [60, 64, FRAME_LIMIT] {
            let measured = throughput_probe::summarize(&times[..count], 60).unwrap();
            assert_eq!(measured.first_us, 10);
            assert_eq!(measured.p95_us, 500);
            assert_eq!(measured.fps, 2000.0);
        }
        for count in [12, 59, FRAME_LIMIT + 1] {
            assert!(throughput_probe::summarize(&times[..count], 60).is_err());
        }
        times.swap(8, 9);
        assert!(throughput_probe::summarize(&times[..60], 60).is_err());
    }

    #[tokio::test]
    async fn t434_cancelling_probe_reaps_its_isolated_ffmpeg() {
        let config = CaptureConfig {
            encoder: "libx264".into(),
            geometry: crate::media::CaptureGeometry {
                width: 64,
                height: 64,
                ..Default::default()
            },
            instance: u32::MAX,
            ..Default::default()
        };
        let child = command(&config, false).unwrap().spawn().unwrap();
        let pid = child.id().unwrap();
        let task = tokio::spawn(async move {
            let _owned = child;
            std::future::pending::<()>().await;
        });
        tokio::task::yield_now().await;
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        tokio::time::timeout(Duration::from_secs(2), async {
            while std::path::Path::new(&format!("/proc/{pid}")).exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("T434: cancelled probe left an encoder process");
    }
}
