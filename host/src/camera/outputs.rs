//! Original output-device admission and shared camera frame policy.
use anyhow::{ensure, Context, Result};
use blent_config::camera::CameraProfile;
use std::{
    fs::File,
    os::unix::{
        fs::{FileTypeExt, MetadataExt, OpenOptionsExt},
        io::AsRawFd,
    },
    path::Path,
    sync::Arc,
    time::Duration,
};
use tokio::sync::watch;

/// Immutable publication metadata travels with the original pixel lease.
#[derive(Clone)]
pub struct Frame {
    pub(super) tracking: Option<(u64, Arc<crate::camera_live::metrics::Metrics>)>,
    pub(super) pixels: Arc<Vec<u8>>,
    pub(super) published: tokio::time::Instant,
}
impl Frame {
    pub fn new(pixels: Arc<Vec<u8>>) -> Self {
        Self {
            tracking: None,
            pixels,
            published: tokio::time::Instant::now(),
        }
    }
}

pub type Frames = watch::Sender<Option<Frame>>;

pub fn open_device(path: &Path, label: &str) -> Result<File> {
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NOCTTY)
        .open(path)
        .with_context(|| {
            format!(
                "Open {}: install/load v4l2loopback and allow webcam access; see docs/cameras.md",
                path.display()
            )
        })?;
    let metadata = file.metadata()?;
    ensure!(
        metadata.file_type().is_char_device(),
        "camera output must be a character device"
    );
    let name = format!(
        "/sys/dev/char/{}:{}/name",
        libc::major(metadata.rdev()),
        libc::minor(metadata.rdev())
    );
    ensure!(
        std::fs::read_to_string(name)?.trim() == label,
        "camera output must be labelled {label}"
    );
    claim_output(file)
}

/// Lock the open description. A duplicated file in a retiring native worker
/// must continue to exclude replacement sessions after the creator exits.
fn claim_output(file: File) -> Result<File> {
    let locked = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    ensure!(
        locked == 0,
        "camera output is already owned by another Blent camera process"
    );
    Ok(file)
}

pub fn blank(options: &CameraProfile) -> Result<Vec<u8>> {
    let bytes = options.frame_bytes()?;
    let pixels = bytes / 3 * 2;
    let mut frame = Vec::with_capacity(bytes);
    frame.resize(pixels, 16);
    frame.resize(bytes, 128);
    Ok(frame)
}

pub(super) use blent_config::camera::FRESH_FRAME_AGE;

pub(super) fn current_frame<'a>(
    frame: Option<&'a [u8]>,
    black: &'a [u8],
    age: Duration,
) -> &'a [u8] {
    match frame {
        Some(bytes) if age < FRESH_FRAME_AGE => bytes,
        _ => black,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn t2546_blank_initializes_each_yuv_plane_in_one_exact_backing() {
        for (width, height) in [(160, 120), (1280, 720), (1920, 1080), (1920, 120)] {
            let profile = CameraProfile {
                width,
                height,
                ..Default::default()
            };
            let pixels = (width * height) as usize;
            let bytes = pixels * 3 / 2;
            let (frame, costs) = crate::allocation_probe::measure(|| blank(&profile).unwrap());
            assert_eq!(frame.len(), bytes);
            assert_eq!(frame.capacity(), bytes);
            assert_eq!(costs.allocations, 1);
            assert_eq!(costs.reallocations, 0);
            assert!(frame[..pixels].iter().all(|&sample| sample == 16));
            assert!(frame[pixels..].iter().all(|&sample| sample == 128));
        }
        for (width, height) in [
            (159, 120),
            (160, 119),
            (161, 120),
            (1920, 1081),
            (u32::MAX, u32::MAX),
        ] {
            let profile = CameraProfile {
                width,
                height,
                ..Default::default()
            };
            assert!(blank(&profile).is_err());
        }
    }

    #[test]
    fn t539_inactive_and_stale_outputs_never_replay_camera_frames() {
        let black = [16, 128, 128];
        let live = vec![99, 99, 99];
        assert_eq!(current_frame(Some(&live), &black, Duration::ZERO), &live);
        assert_eq!(
            current_frame(Some(&live), &black, Duration::from_secs(2)),
            &black
        );
        assert_eq!(current_frame(None, &black, Duration::ZERO), &black);
        let root = tempfile::tempdir().unwrap();
        assert!(open_device(&root.path().join("missing"), "Blent Front").is_err());
        let path = root.path().join("regular");
        std::fs::write(&path, "").unwrap();
        assert!(open_device(&path, "Blent Front").is_err());
        assert!(open_device(Path::new("/dev/null"), "Blent Front").is_err());
    }
}

#[test]
fn t2747_native_output_is_exclusive_through_last_duplicate_and_partial_start() {
    let first = tempfile::NamedTempFile::new().unwrap();
    let other = tempfile::NamedTempFile::new().unwrap();
    let original = claim_output(first.reopen().unwrap()).unwrap();
    let worker = original.try_clone().unwrap();
    drop(original);
    let unrelated = claim_output(other.reopen().unwrap()).unwrap();
    assert!(claim_output(first.reopen().unwrap()).is_err());
    drop(worker);
    let _next = claim_output(first.reopen().unwrap()).unwrap();
    assert!(claim_output(other.reopen().unwrap()).is_err());
    drop(unrelated);
    assert!(claim_output(other.reopen().unwrap()).is_ok());
}

#[test]
fn t2747_crash_releases_only_the_dead_sessions_native_file() {
    use std::process::{Command, Stdio};
    let owned = tempfile::NamedTempFile::new().unwrap();
    let other = tempfile::NamedTempFile::new().unwrap();
    let _active = claim_output(other.reopen().unwrap()).unwrap();
    let file = claim_output(owned.reopen().unwrap()).unwrap();
    let mut child = Command::new("sleep")
        .arg("30")
        .stdin(Stdio::from(file))
        .spawn()
        .unwrap();
    assert!(claim_output(owned.reopen().unwrap()).is_err());
    child.kill().unwrap();
    child.wait().unwrap();
    let _replacement = claim_output(owned.reopen().unwrap()).unwrap();
    assert!(claim_output(other.reopen().unwrap()).is_err());
}
