//! T2857 explicit FPS calibration: sample the live statistics of this start,
//! record passing or failed evidence, then end the camera session.
use anyhow::{Context, Result};
use blent_config::camera::{
    calibration::{
        self,
        evaluate::{self, Collector},
        Configuration, Evidence, Store,
    },
    CameraProfile, CameraStatistics,
};
use std::path::Path;
use tokio::time::Instant;

/// Collect until enough samples or the deadline, then judge them.
pub(super) async fn measure(
    profile: &CameraProfile,
    mut statistics: impl FnMut() -> Option<CameraStatistics>,
) -> Result<Evidence> {
    let configuration =
        Configuration::of(profile).context("FPS calibration needs a selected tablet")?;
    let started = Instant::now();
    let mut collector = Collector::default();
    while started.elapsed() < evaluate::DEADLINE {
        tokio::time::sleep(evaluate::PERIOD).await;
        if collector.observe(started.elapsed(), statistics().as_ref()) {
            break;
        }
    }
    Ok(evaluate::evaluate(
        configuration,
        profile.fps,
        &collector.samples,
        calibration::now_unix(),
    ))
}

/// Keep an unreadable file instead of replacing other configurations' evidence.
pub(super) fn record(path: &Path, evidence: &Evidence) -> Result<()> {
    let mut store = Store::load(path)?;
    store.record(evidence.clone());
    store.save(path)
}

pub(super) async fn run(
    profile: &CameraProfile,
    live: &crate::camera_live::Session,
    path: &Path,
) -> Result<()> {
    let evidence = measure(profile, || {
        let metrics = live.metrics()?;
        Some(metrics.snapshot(Instant::now(), &live.profile))
    })
    .await?;
    record(path, &evidence)?;
    tracing::info!(evidence = %evidence.summary(), "Camera FPS calibration recorded");
    match evidence.failure {
        None => Ok(()),
        Some(failure) => anyhow::bail!("FPS calibration failed at {} FPS: {failure}", evidence.fps),
    }
}

#[cfg(test)]
mod tests;
