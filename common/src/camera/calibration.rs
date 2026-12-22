//! T2808 per-configuration webcam rate evidence. Invitations above 30 FPS
//! need current passing evidence for the same tablet, lens and size; missing,
//! stale or failed evidence keeps the 30 FPS ceiling.
use super::{bounds, CameraProfile, Lens};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
#[cfg(feature = "storage")]
use std::path::{Path, PathBuf};

/// Without calibration evidence no invitation exceeds this rate.
pub const BASELINE: u32 = *bounds::FPS.end();
/// Evidence expires after 30 days or a different Blent version.
pub const MAX_AGE_SECS: u64 = 30 * 24 * 60 * 60;
const CLOCK_SKEW_SECS: u64 = 60;
const ENTRIES: usize = 64;
#[cfg(feature = "storage")]
const FILE_BYTES: u64 = 256 * 1024;
/// Evidence is valid only for the Blent release that measured it.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Configuration {
    /// Stable tablet identity: `serial:...` or `peer:...`.
    pub tablet: String,
    pub lens: Lens,
    pub width: u32,
    pub height: u32,
}

impl Configuration {
    /// Calibration requires an explicitly selected tablet.
    pub fn of(profile: &CameraProfile) -> Option<Self> {
        let tablet = match profile.target().ok()?? {
            crate::tablets::Identity::Adb(serial) => format!("serial:{serial}"),
            crate::tablets::Identity::UsbPeer(peer) => format!("peer:{}", peer.as_str()),
        };
        Some(Self {
            tablet,
            lens: profile.lens,
            width: profile.width,
            height: profile.height,
        })
    }
}

/// Sustained distinct-frame rates measured through Camera2 capture, host
/// decoding and virtual-camera output for one tested rate.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Evidence {
    pub configuration: Configuration,
    pub fps: u32,
    pub blent: String,
    pub measured_unix: u64,
    pub capture_fps: f32,
    pub decoded_fps: f32,
    pub output_fps: f32,
    pub skipped: u64,
    pub pool_drops: u64,
    /// Present when the calibration failed; failed evidence never raises a rate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<String>,
}

impl Evidence {
    pub fn current(&self, now_unix: u64, version: &str) -> bool {
        self.blent == version
            && self.measured_unix <= now_unix.saturating_add(CLOCK_SKEW_SECS)
            && now_unix.saturating_sub(self.measured_unix) <= MAX_AGE_SECS
    }

    fn valid(&self) -> bool {
        bounds::REQUEST_FPS.contains(&self.fps)
            && super::geometry::validate_dimensions(
                self.configuration.width,
                self.configuration.height,
            )
            .is_ok()
            && (1..=128).contains(&self.configuration.tablet.len())
            && self.blent.len() <= 64
            && self
                .failure
                .as_ref()
                .is_none_or(|failure| failure.len() <= 512)
    }

    pub fn summary(&self) -> String {
        let result = self
            .failure
            .as_ref()
            .map_or_else(|| "passed".into(), |failure| format!("failed: {failure}"));
        format!(
            "{} FPS {result} · capture {:.1} · decoded {:.1} · output {:.1} FPS · {} skipped",
            self.fps, self.capture_fps, self.decoded_fps, self.output_fps, self.skipped
        )
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Store {
    #[serde(default)]
    pub evidence: Vec<Evidence>,
}

impl Store {
    pub fn find(&self, configuration: &Configuration) -> Option<&Evidence> {
        self.evidence
            .iter()
            .find(|evidence| evidence.configuration == *configuration)
    }

    /// The highest rate this configuration may be invited at.
    pub fn ceiling(&self, configuration: &Configuration, now_unix: u64, version: &str) -> u32 {
        self.find(configuration)
            .filter(|evidence| evidence.failure.is_none() && evidence.current(now_unix, version))
            .map_or(BASELINE, |evidence| evidence.fps.max(BASELINE))
    }

    /// Replace this configuration's evidence; the oldest entries are dropped.
    pub fn record(&mut self, evidence: Evidence) {
        self.evidence
            .retain(|saved| saved.configuration != evidence.configuration);
        self.evidence.push(evidence);
        let excess = self.evidence.len().saturating_sub(ENTRIES);
        self.evidence.drain(..excess);
    }

    pub fn parse(text: &str) -> Result<Self> {
        let store: Self = toml::from_str(text).context("invalid camera calibration file")?;
        ensure!(
            store.evidence.len() <= ENTRIES,
            "too many camera calibrations"
        );
        ensure!(
            store.evidence.iter().all(Evidence::valid),
            "invalid camera calibration entry"
        );
        Ok(store)
    }

    /// A missing file is an empty store; unreadable or invalid files are errors.
    #[cfg(feature = "storage")]
    pub fn load(path: &Path) -> Result<Self> {
        match crate::file_storage::read_regular_file_no_follow(path, FILE_BYTES) {
            Ok(bytes) => Self::parse(std::str::from_utf8(&bytes)?),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error).context("read camera calibration file"),
        }
    }

    #[cfg(feature = "storage")]
    pub fn save(&self, path: &Path) -> Result<()> {
        let parent = path
            .parent()
            .context("camera calibration path has no parent")?;
        std::fs::create_dir_all(parent)?;
        let text = toml::to_string(self)?;
        crate::file_storage::publish(
            path,
            text.as_bytes(),
            crate::file_storage::PublishOptions::REPLACE_SYNC_PARENT,
        )?;
        Ok(())
    }
}

pub mod evaluate;

/// Runtime fields: the attached ceiling and an explicit calibration request.
pub(super) fn validate(profile: &CameraProfile) -> Result<()> {
    ensure!(
        (BASELINE..=*bounds::REQUEST_FPS.end()).contains(&profile.rate_ceiling),
        "camera rate ceiling must be 30–60"
    );
    ensure!(
        !profile.calibrate || (profile.fps > BASELINE && Configuration::of(profile).is_some()),
        "FPS calibration needs a selected tablet and a requested rate above 30 FPS"
    );
    Ok(())
}

#[cfg(feature = "storage")]
pub fn path() -> Result<PathBuf> {
    Ok(crate::paths::data_dir()?.join("camera-calibration.toml"))
}

pub fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

/// Attach the evidence-specific ceiling before a camera start. Errors keep
/// the baseline and are returned for reporting.
pub fn attach(profile: &mut CameraProfile, store: Result<Store>, now_unix: u64) -> Option<String> {
    profile.rate_ceiling = BASELINE;
    let configuration = Configuration::of(profile)?;
    if profile.calibrate {
        // Calibration invites the requested rate; Android still refuses what it cannot do.
        profile.rate_ceiling = profile.fps.clamp(BASELINE, *bounds::REQUEST_FPS.end());
        return None;
    }
    match store {
        Ok(store) => {
            profile.rate_ceiling = store.ceiling(&configuration, now_unix, VERSION);
            None
        }
        Err(error) => Some(format!("{error:#}")),
    }
}

/// Attach the saved evidence for this host user.
#[cfg(feature = "storage")]
pub fn attach_saved(profile: &mut CameraProfile) -> Option<String> {
    let store = path().and_then(|path| Store::load(&path));
    attach(profile, store, now_unix())
}

#[cfg(test)]
mod tests;
