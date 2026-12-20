//! Linux output admission and original file retirement stay off the coordinator.
use super::{control, outputs, Report};
use crate::owned_task::Task;
use anyhow::{Context, Result};
use blent_config::{camera::CameraOptions, retirement::Admission, retirement_work::Cleanup};
use std::{
    fs::File,
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio::sync::{oneshot, watch};

type Files = [Arc<File>; 2];
type Reply = oneshot::Sender<Result<Option<Devices>>>;

/// The native constructor admits its close sponsor before opening any file.
/// Borrowed views may only be handed to separately observed original workers.
pub(super) struct Devices(Option<Lease>);
struct Lease {
    files: Files,
    admission: Admission,
}
impl Devices {
    pub(super) fn files(&self) -> &Files {
        &self.0.as_ref().expect("live output lease").files
    }
}
impl Drop for Devices {
    fn drop(&mut self) {
        let Lease { files, admission } = self.0.take().expect("live output lease");
        admission.retain(Cleanup::new(move || drop(files)));
    }
}

pub(super) async fn admit(
    options: &CameraOptions,
    stop: &mut watch::Receiver<bool>,
    report: &Report,
) -> Result<Option<Devices>> {
    if stopped(stop) {
        return Ok(None);
    }
    let (work, reply) = start(options, stop.clone(), report)?;
    let result = tokio::select! { biased;
        _ = control::cancelled(stop) => Ok(None),
        result = reply => result.context("camera output constructor lost its reply")?,
    };
    drop(work); // Actual join remains independently observed, including cancellation.
    let devices = result?;
    if stopped(stop) {
        return Ok(None);
    }
    Ok(devices)
}
fn start(
    options: &CameraOptions,
    stop: watch::Receiver<bool>,
    report: &Report,
) -> Result<(Task, oneshot::Receiver<Result<Option<Devices>>>)> {
    let creator = report.reserve_native(control::NativeResource::Devices)?;
    let original = report.reserve_native(control::NativeResource::Devices)?;
    let admission = crate::work_admission::reserve()?;
    original.bind(admission.completion());
    let (ready, reply) = oneshot::channel();
    let paths = [options.front_device.clone(), options.rear_device.clone()];
    let work = Task::spawn_blocking(move || construct(paths, stop, ready, admission))?;
    creator.bind(work.completion());
    Ok((work, reply))
}
fn construct(
    paths: [PathBuf; 2],
    stop: watch::Receiver<bool>,
    ready: Reply,
    admission: Admission,
) -> Result<()> {
    let result = open_pair(
        &paths,
        &stop,
        &ready,
        Path::new("/sys/class/video4linux"),
        Path::new("/usr/local/libexec/blent/provision-webcams"),
    )
    .map(|files| files.map(|files| Devices(Some(Lease { files, admission }))));
    // A rejected/late result retires through its already admitted close sponsor.
    let _ = ready.send(result);
    Ok(())
}
fn open_pair(
    paths: &[PathBuf; 2],
    stop: &watch::Receiver<bool>,
    ready: &Reply,
    sysfs: &Path,
    helper: &Path,
) -> Result<Option<Files>> {
    if cancelled(stop, ready) {
        return Ok(None);
    }
    let defaults = CameraOptions::default();
    if paths == &[defaults.front_device.clone(), defaults.rear_device.clone()] {
        let mut command = std::process::Command::new("/usr/bin/pkexec");
        provision_missing(sysfs, paths, helper, &mut command)?;
    }
    let front = Arc::new(available(
        &paths[0],
        &defaults.front_device,
        "Blent Front",
        stop,
        ready,
    )?);
    if cancelled(stop, ready) {
        return Ok(None);
    }
    let rear = Arc::new(available(
        &paths[1],
        &defaults.rear_device,
        "Blent Rear",
        stop,
        ready,
    )?);
    if cancelled(stop, ready) {
        return Ok(None);
    }
    Ok(Some([front, rear]))
}
fn cancelled(stop: &watch::Receiver<bool>, ready: &Reply) -> bool {
    ready.is_closed() || stopped(stop)
}
pub(super) fn stopped(stop: &watch::Receiver<bool>) -> bool {
    *stop.borrow() || stop.has_changed().is_err()
}

// Only the installed administrator operation can request elevation. It
// accepts no arguments. The admitted constructor waits for its actual exit
// even on cancellation. The normal open still verifies identity and locks.
fn provision_missing(
    sysfs: &Path,
    paths: &[PathBuf; 2],
    helper: &Path,
    command: &mut std::process::Command,
) -> Result<()> {
    for (path, label) in paths.iter().zip(["Blent Front", "Blent Rear"]) {
        if candidates(sysfs, path, path, label).is_ok() {
            continue;
        }
        anyhow::ensure!(
            helper.is_file(),
            "Missing {label}. Install the Linux capacity helper described in docs/cameras.md"
        );
        let status = command
            .arg(helper)
            .status()
            .context("Start webcam provisioning with polkit")?;
        anyhow::ensure!(
            status.success(),
            "Webcam provisioning declined or failed ({status})"
        );
        break;
    }
    Ok(())
}

fn candidates(
    sysfs: &Path,
    requested: &Path,
    preferred: &Path,
    label: &str,
) -> Result<Vec<PathBuf>> {
    if requested != preferred {
        return Ok(vec![requested.to_owned()]);
    }
    let mut found = Vec::new();
    for entry in std::fs::read_dir(sysfs).context("Inspect Linux video devices")? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(number) = name
            .to_str()
            .and_then(|n| n.strip_prefix("video"))
            .and_then(|n| n.parse::<u32>().ok())
        else {
            continue;
        };
        if std::fs::read_to_string(entry.path().join("name")).is_ok_and(|s| s.trim() == label) {
            found.push((number, Path::new("/dev").join(name)));
        }
    }
    found.sort_by_key(|(index, path)| (path != preferred, *index));
    anyhow::ensure!(
        !found.is_empty(),
        "No {label} device. Set up v4l2loopback as described in docs/cameras.md"
    );
    Ok(found.into_iter().map(|(_, path)| path).collect())
}

fn available(
    requested: &Path,
    preferred: &Path,
    label: &str,
    stop: &watch::Receiver<bool>,
    ready: &Reply,
) -> Result<File> {
    let paths = candidates(
        Path::new("/sys/class/video4linux"),
        requested,
        preferred,
        label,
    )?;
    let mut failure = None;
    for path in paths {
        anyhow::ensure!(!cancelled(stop, ready), "Camera opening cancelled");
        match outputs::open_device(&path, label) {
            Ok(file) => return Ok(file),
            Err(error) => failure = Some(error),
        }
    }
    Err(failure.context("Empty webcam candidate list")?)
}

#[cfg(test)]
mod tests;
