//! Host-owned webcam pipeline; independent of the display daemon/EVDI.
use crate::camera_control::{self as control, Report};
use crate::media_transport;
use blent_config::camera::CameraState as State;
use blent_config::tablets::Identity;
pub(crate) mod bridge;
mod calibration;
mod decoder;
mod frame_pool;
#[cfg(test)]
mod native_tests;
mod output_admission;
pub mod output_device;
pub mod output_worker;
pub mod output_writer;
mod outputs;
pub mod probe;
pub(crate) mod protocol;
#[cfg(test)]
mod retirement_tests;
mod source_color;
#[cfg(test)]
mod status_tests;
#[cfg(test)]
mod tests;
#[cfg(feature = "accessory-transport")]
pub(crate) mod usb;

use anyhow::{Context, Result};
use blent_config::camera::{
    connection::Connection, decoding::Choice, CameraOptions, CameraProfile,
};
use futures_util::{stream::FuturesUnordered, StreamExt};
use std::{path::PathBuf, sync::Arc};
type Producers = FuturesUnordered<crate::owned_task::Task>;
use tokio::{net::TcpListener, sync::watch};

/// Native implementation availability, not device/permission qualification.
pub const fn transport_capabilities() -> blent_config::camera::connection::Transports {
    media_transport::TRANSPORTS
}

pub async fn run(options: &CameraOptions, stopped: watch::Receiver<bool>) -> Result<()> {
    let mut status = Report::cli();
    let mut options = options.clone();
    if let Some(error) = blent_config::camera::calibration::attach_saved(&mut options.profile) {
        tracing::warn!(%error, "Camera calibration unavailable; using 30 FPS at most");
    }
    // Statistics for calibration and reconnection share one session.
    status.live = Some(crate::camera_live::Session::new(options.profile.clone()));
    run_native(options, stopped, status).await
}

pub async fn run_controlled(
    profile: CameraProfile,
    stop: watch::Receiver<bool>,
    status: Report,
) -> Result<()> {
    run_native(
        CameraOptions {
            profile,
            ..Default::default()
        },
        stop,
        status,
    )
    .await
}

async fn run_native(
    options: CameraOptions,
    stop: watch::Receiver<bool>,
    status: Report,
) -> Result<()> {
    let result = run_attempt(options, stop, status.clone()).await;
    status.wait_native().await;
    result
}

async fn run_attempt(
    options: CameraOptions,
    mut stop: watch::Receiver<bool>,
    status: Report,
) -> Result<()> {
    options.validate()?;
    validate_transport(options.target()?)?;
    let Some(devices) = output_admission::admit(&options, &mut stop, &status).await? else {
        return Ok(());
    };
    let ffmpeg = executable("ffmpeg")?;
    let Some(choice) = decoder_choice(&ffmpeg, &options.profile, &mut stop, &status).await? else {
        return Ok(());
    };
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let token = blent_config::credentials::random_token()?;
    if output_admission::stopped(&stop) {
        return Ok(());
    }
    let bridge = connection(&options.profile, &listener, &token, &status).await?;
    let session = Session {
        listener: &listener,
        invitation: bridge.as_ref(),
        token: &token,
        ffmpeg: &ffmpeg,
        options: &options,
        decoder: &choice,
    };
    let result = serve(session, &mut stop, &status, devices.files()).await;
    let cleanup = bridge.close().await;
    if let Err(error) = &cleanup {
        tracing::warn!(%error, "camera mapping cleanup failed");
    }
    drop(devices);
    result.and(cleanup)
}

/// T2809: measure Auto/Hardware candidates before the tablet is invited.
async fn decoder_choice(
    ffmpeg: &std::path::Path,
    profile: &CameraProfile,
    stop: &mut watch::Receiver<bool>,
    status: &Report,
) -> Result<Option<Arc<Choice>>> {
    let selection = tokio::select! {
        selection = decoder::trial::select(ffmpeg, profile, &decoder::hardware::Vaapi) => selection?,
        _ = control::cancelled(stop) => return Ok(None),
    };
    tracing::info!(decoder = %selection.summary(), "Camera decoder selected");
    let choice = Arc::new(Choice::new(selection));
    if let Some(live) = &status.live {
        live.set_decoder(choice.clone());
    }
    Ok(Some(choice))
}

fn validate_transport(target: Option<Identity>) -> Result<()> {
    anyhow::ensure!(
        transport_capabilities().supports(&target),
        "direct-USB camera requires accessory-transport support"
    );
    Ok(())
}

async fn connection(
    profile: &CameraProfile,
    listener: &TcpListener,
    _token: &str,
    status: &Report,
) -> Result<Box<dyn Connection<CameraProfile>>> {
    media_transport::connect(
        profile.target()?,
        listener,
        status,
        |status| {
            let original = status.reserve_native(control::NativeResource::Connection)?;
            Ok((executable("adb")?, original))
        },
        #[cfg(feature = "accessory-transport")]
        |status, launch| {
            Ok(Box::new(usb::native(
                profile,
                _token,
                || media_transport::clone_listener(listener),
                launch,
                status,
            )?))
        },
        #[cfg(not(feature = "accessory-transport"))]
        "direct-USB camera requires accessory-transport support",
    )
    .await
}

fn executable(name: &str) -> Result<PathBuf> {
    media_transport::executable(name, "camera sharing")
}

async fn serve(
    session: Session<'_>,
    stop: &mut watch::Receiver<bool>,
    status: &Report,
    devices: &[Arc<std::fs::File>; 2],
) -> Result<()> {
    serve_with(session, stop, status, devices, output_worker::start).await
}

type StartOutput = fn(
    Arc<std::fs::File>,
    &output_worker::Output,
    watch::Receiver<Option<outputs::Frame>>,
    &Report,
) -> Result<(
    crate::owned_task::Task,
    blent_config::retirement::Completion,
)>;

async fn serve_with(
    session: Session<'_>,
    stop: &mut watch::Receiver<bool>,
    status: &Report,
    devices: &[Arc<std::fs::File>; 2],
    start: StartOutput,
) -> Result<()> {
    if *stop.borrow() {
        return Ok(());
    }
    let options = session.options;
    let (front, front_rx) = watch::channel(None);
    let (rear, rear_rx) = watch::channel(None);
    let output = output_worker::Output::new(&options.profile)?;
    let mut producers = Producers::new();
    let mut completions = Vec::with_capacity(2);
    for (index, frames) in [front_rx, rear_rx].into_iter().enumerate() {
        let (work, completion) = start(devices[index].clone(), &output, frames, status)?;
        completions.push(completion);
        producers.push(work);
    }
    let frames = [front, rear];
    let result = session.invited(&frames, &mut producers, stop, status).await;
    drop(frames);
    let cleanup = finish_outputs(&mut producers).await;
    anyhow::ensure!(
        completions.iter().all(|ticket| ticket.is_complete()),
        "camera output retirement incomplete; device locks retained"
    );
    result.and(cleanup)
}

async fn finish_outputs(producers: &mut Producers) -> Result<()> {
    match tokio::time::timeout(std::time::Duration::from_secs(3), drain_outputs(producers)).await {
        Ok(result) => result,
        Err(_) => {
            producers.clear();
            anyhow::bail!("camera output cleanup exceeded its control budget; native completion remains unconfirmed")
        }
    }
}
async fn drain_outputs(producers: &mut Producers) -> Result<()> {
    let mut outcome = Ok(());
    while let Some(completed) = producers.next().await {
        let completed = completed.unwrap_or_else(|error| Err(error.into()));
        if let Err(error) = &completed {
            tracing::warn!(%error, "Original camera output failed during cleanup");
        }
        if outcome.is_ok() {
            outcome = completed;
        }
    }
    outcome
}

struct Session<'a> {
    listener: &'a TcpListener,
    invitation: &'a dyn Connection<CameraProfile>,
    token: &'a str,
    ffmpeg: &'a std::path::Path,
    options: &'a CameraOptions,
    decoder: &'a Choice,
}

impl Session<'_> {
    async fn invited(
        &self,
        frames: &[outputs::Frames; 2],
        producers: &mut Producers,
        stop: &mut watch::Receiver<bool>,
        status: &Report,
    ) -> Result<()> {
        tokio::select! {
            result = self.invitation.invite(self.token, &self.options.profile) => result?,
            _ = control::cancelled(stop) => return Ok(()),
            result = producer_stopped(producers) => return result,
        }
        status.update(State::Waiting);
        tracing::info!("Webcams ready; waiting for tablet permission and camera frames.");
        tokio::select! {
            result = sessions(self.listener, self.token, self.ffmpeg, (self.options, self.decoder), frames, status) => result,
            _ = control::cancelled(stop) => Ok(()),
            _ = frame_status(frames, self.options, status) => Ok(()),
            result = producer_stopped(producers) => result,
            result = self.invitation.monitor() => result,
            _ = permission_status(self.invitation, status), if self.options.profile.usb_peer.is_some() => Ok(()),
            result = calibrate(&self.options.profile, status, blent_config::camera::calibration::path()), if self.options.calibrate => result,
        }
    }
}

async fn permission_status(invitation: &dyn Connection<CameraProfile>, status: &Report) {
    while status.state().is_active() {
        status.update_permission_required(invitation.permission_required());
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
}

/// T2857: an explicit calibration ends the start after recording its evidence.
async fn calibrate(profile: &CameraProfile, status: &Report, path: Result<PathBuf>) -> Result<()> {
    let live = status
        .live
        .clone()
        .context("FPS calibration needs a live camera session")?;
    calibration::run(profile, &live, &path?).await
}

async fn producer_stopped(producers: &mut Producers) -> Result<()> {
    producers
        .next()
        .await
        .context("camera producers stopped")???;
    anyhow::bail!("camera producer stopped")
}

async fn sessions(
    listener: &TcpListener,
    token: &str,
    ffmpeg: &std::path::Path,
    (options, choice): (&CameraOptions, &Choice),
    frames: &[outputs::Frames; 2],
    status: &Report,
) -> Result<()> {
    loop {
        let (socket, _) = crate::listener_retry::transient(|| listener.accept()).await?;
        socket.set_nodelay(true)?;
        if let Err(error) = decoder::connection(
            socket,
            token,
            ffmpeg,
            &options.profile,
            frames,
            status.clone(),
            choice,
        )
        .await
        {
            tracing::info!(%error, "camera connection ended; waiting for tablet selection");
        }
    }
}

async fn frame_status(frames: &[outputs::Frames; 2], options: &CameraOptions, status: &Report) {
    let mut selected = frames[match options.lens {
        blent_config::camera::Lens::Front => 0,
        blent_config::camera::Lens::Rear => 1,
    }]
    .subscribe();
    let mut expires = None;
    loop {
        tokio::select! {
            change = selected.changed() => if change.is_err() { return; },
            _ = async { tokio::time::sleep_until(expires.unwrap()).await }, if expires.is_some() => {
                expires = None;
                status.update(State::Waiting);
                continue;
            }
        }
        let frame = selected.borrow_and_update().clone();
        let Some(frame) =
            frame.filter(|frame| frame.published.elapsed() < outputs::FRESH_FRAME_AGE)
        else {
            expires = None;
            status.update(State::Waiting);
            continue;
        };
        expires = Some(frame.published + outputs::FRESH_FRAME_AGE);
        status.streaming();
        // The watch channel coalesces frames when conversion falls behind.
        // Hidden tabs and CLI sessions skip the conversion entirely.
        status.publish_preview(|| {
            blent_config::camera::CameraPreview::from_yuv420(
                options.lens,
                options.width,
                options.height,
                &frame.pixels,
                frame.published.into_std(),
            )
            .ok()
            .map(|preview| match &frame.tracking {
                Some((_, metrics)) => preview.with_timing(metrics.clone()),
                None => preview,
            })
            .map(std::sync::Arc::new)
        });
    }
}

#[cfg(test)]
mod connection_tests;
