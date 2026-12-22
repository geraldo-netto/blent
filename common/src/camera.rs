//! T539 independent camera profile; never changes display-stream settings.
use anyhow::{ensure, Result};
#[cfg(feature = "platform")]
use clap::{Args, ValueEnum};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
pub mod adjustments;
pub mod advice;
pub(crate) mod bounds;
pub mod brightness;
pub mod calibration;
pub mod transform;
pub mod tuning;
pub use adjustments::ShadowMode;
pub mod connection;
pub mod decoding;
pub mod geometry;
mod preview;
pub mod rates;
pub mod stop;
pub use preview::{CameraPreview, PreviewTiming};
/// Wake the visible preview after publishing a new thumbnail.
pub type PreviewWake = Arc<dyn Fn() + Send + Sync>;
pub const FRESH_FRAME_AGE: std::time::Duration = std::time::Duration::from_secs(2);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "platform", derive(ValueEnum))]
#[serde(rename_all = "lowercase")]
pub enum Lens {
    #[default]
    Front,
    Rear,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "platform", derive(ValueEnum))]
#[serde(rename_all = "lowercase")]
pub enum ImageMode {
    #[default]
    Manual,
    Auto,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct CameraSettings {
    pub options: CameraProfile,
}

#[cfg_attr(feature = "platform", derive(Args))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CameraProfile {
    /// Select live tablet sensor tuning. Manual retains the user's sensor values.
    #[cfg_attr(feature = "platform", arg(long, value_enum, default_value_t = CameraProfile::default().image_mode))]
    pub image_mode: ImageMode,
    #[cfg_attr(feature = "platform", command(flatten))]
    pub sensor: tuning::Sensor,
    /// Lens selected by the desktop; Android still requires camera permission.
    #[cfg_attr(feature = "platform", arg(long, value_enum, default_value_t = CameraProfile::default().lens))]
    pub lens: Lens,
    /// Continue capture when the tablet app is in the background or locked.
    #[cfg_attr(feature = "platform", arg(long))]
    pub background: bool,
    /// ADB serial; required when more than one device is connected.
    #[cfg_attr(feature = "platform", arg(long))]
    pub serial: Option<String>,
    /// Explicit direct-USB tablet certificate fingerprint; never selects ADB.
    #[cfg_attr(feature = "platform", arg(long, conflicts_with = "serial"))]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usb_peer: Option<String>,
    #[cfg_attr(feature = "platform", arg(long, default_value_t = CameraProfile::default().width))]
    pub width: u32,
    #[cfg_attr(feature = "platform", arg(long, default_value_t = CameraProfile::default().height))]
    pub height: u32,
    /// Host image-filter workers; changing this requires a camera restart.
    #[cfg_attr(feature = "platform", arg(long, default_value_t = CameraProfile::default().filter_threads, value_parser = clap::value_parser!(u8).range(i64::from(*bounds::FILTER_THREADS.start())..=i64::from(*bounds::FILTER_THREADS.end()))))]
    pub filter_threads: u8,
    /// Host webcam decoding. Auto and Hardware measure decoders before use.
    #[cfg_attr(feature = "platform", arg(long, value_enum, default_value_t = CameraProfile::default().decoder))]
    pub decoder: decoding::DecoderPreference,
    #[cfg_attr(feature = "platform", arg(long, default_value_t = CameraProfile::default().fps))]
    /// Requested maximum FPS (5–60). Above 30 needs calibration for this tablet, lens and size.
    pub fps: u32,
    /// Runtime ceiling from calibration evidence; never saved or set by flags.
    #[cfg_attr(feature = "platform", arg(skip = calibration::BASELINE))]
    #[serde(skip, default = "calibration_baseline")]
    pub rate_ceiling: u32,
    /// Measure the requested rate above 30 FPS for this tablet, lens and size,
    /// record the result and stop. Never saved.
    #[cfg_attr(feature = "platform", arg(long))]
    #[serde(skip)]
    pub calibrate: bool,
    /// Camera H.264 target bitrate in kbit/s; independent of display bitrate.
    #[cfg_attr(feature = "platform", arg(long, default_value_t = CameraProfile::default().bitrate))]
    pub bitrate: u32,
    /// Lower the camera target under congestion, then recover slowly.
    #[cfg_attr(feature = "platform", arg(long, default_value_t = CameraProfile::default().adaptive_bitrate, action = clap::ArgAction::Set))]
    pub adaptive_bitrate: bool,
    /// Adaptive floor in kbit/s, capped by the requested bitrate.
    #[cfg_attr(feature = "platform", arg(long, default_value_t = CameraProfile::default().min_bitrate))]
    pub min_bitrate: u32,
    /// Extra encoder-queue age and transport budget; not glass-to-glass latency.
    #[cfg_attr(feature = "platform", arg(long, default_value_t = CameraProfile::default().freshness_ms))]
    pub freshness_ms: u32,
    /// Additional clockwise rotation after Android sensor/display correction.
    #[cfg_attr(feature = "platform", arg(long, default_value_t = CameraProfile::default().rotation))]
    pub rotation: u16,
    /// Mirror exported camera video horizontally.
    #[cfg_attr(feature = "platform", arg(long))]
    pub mirror: bool,
    /// Host shadow correction. Auto uses smoothed central metering.
    #[cfg_attr(feature = "platform", arg(long, value_enum, default_value_t = CameraProfile::default().shadow_mode))]
    pub shadow_mode: ShadowMode,
    /// Maximum shadow correction strength, percent; highlights are protected.
    #[cfg_attr(feature = "platform", arg(long, default_value_t = CameraProfile::default().shadow_strength))]
    pub shadow_strength: u8,
}

/// Portable UI/backend contract. Only the native adapter owns OS devices.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CameraState {
    Stopped,
    Starting,
    /// Manual intent retained while host availability prevents admission.
    Paused,
    Waiting,
    PermissionRequired,
    Streaming,
    Stopping,
    Failed(String),
}

impl CameraState {
    /// A retained manual intent keeps Stop available, including while paused.
    pub fn is_active(&self) -> bool {
        !matches!(self, Self::Stopped | Self::Failed(_))
    }
}

pub type AdjustmentResult = Result<adjustments::Status>;

pub type BackendResult = Result<crate::media_start::Start>;

pub trait CameraBackend {
    fn close(self: Box<Self>) -> crate::retirement::Fence;
    fn start(&self, options: CameraProfile) -> BackendResult;
    fn stop(&self);
    fn adjust(&self, profile: &CameraProfile) -> Result<adjustments::Status>;
    fn state(&self) -> CameraState;
    /// GUI demand only. Hiding discards cached images and invalidates in-flight thumbnails.
    fn set_preview_wake(&self, wake: Option<PreviewWake>);
    fn statistics(&self) -> Option<CameraStatistics>;
    fn preview(&self) -> Option<Arc<CameraPreview>>;
}

impl Default for CameraProfile {
    fn default() -> Self {
        Self {
            image_mode: ImageMode::default(),
            sensor: Default::default(),
            lens: Lens::Front,
            background: false,
            serial: None,
            usb_peer: None,
            width: 1280,
            height: 720,
            filter_threads: 2,
            decoder: decoding::DecoderPreference::Software,
            fps: 30,
            rate_ceiling: calibration::BASELINE,
            calibrate: false,
            bitrate: 3000,
            freshness_ms: 150,
            adaptive_bitrate: true,
            min_bitrate: 1000,
            mirror: false,
            shadow_mode: ShadowMode::Auto,
            shadow_strength: 40,
            rotation: 0,
        }
    }
}

fn calibration_baseline() -> u32 {
    calibration::BASELINE
}

impl CameraProfile {
    /// The invited rate: the request capped by this start's evidence ceiling.
    pub fn offered_fps(&self) -> u32 {
        self.fps.min(
            self.rate_ceiling
                .clamp(calibration::BASELINE, *bounds::REQUEST_FPS.end()),
        )
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(self.shadow_strength <= 100, "shadow strength must be 0–100");
        ensure!(
            bounds::FILTER_THREADS.contains(&self.filter_threads),
            "camera filter threads must be 1–4"
        );
        self.sensor.validate()?;
        self.target()?;
        self.validate_freshness()?;
        ensure!(
            matches!(self.rotation, 0 | 90 | 180 | 270),
            "camera rotation must be 0, 90, 180 or 270 degrees"
        );
        geometry::validate_dimensions(self.width, self.height)?;
        ensure!(
            bounds::REQUEST_FPS.contains(&self.fps),
            "camera FPS must be 5–60"
        );
        calibration::validate(self)?;
        ensure!(
            bounds::BITRATE_KBPS.contains(&self.bitrate),
            "camera bitrate must be 256–20000 kbit/s"
        );
        Ok(())
    }

    fn validate_freshness(&self) -> Result<()> {
        ensure!(
            bounds::BITRATE_KBPS.contains(&self.min_bitrate),
            "camera minimum bitrate must be 256–20000 kbit/s"
        );
        ensure!(
            bounds::FRESHNESS_MS.contains(&self.freshness_ms),
            "camera freshness must be 50–2000 ms"
        );
        Ok(())
    }

    /// Planar YUV420 byte size for supported, even dimensions. Unchecked public
    /// profiles must be rejected before any allocation; unrelated settings do
    /// not affect the layout. Valid bounds also prove the u64 product cannot wrap.
    pub fn frame_bytes(&self) -> Result<usize> {
        geometry::validate_dimensions(self.width, self.height)?;
        let bytes = u64::from(self.width) * u64::from(self.height) * 3 / 2;
        Ok(usize::try_from(bytes)?)
    }
}

// Diagnostic CLI options belong to the native adapter, not the saved profile.
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::CameraOptions;
#[cfg(not(target_os = "linux"))]
pub type CameraOptions = CameraProfile;

#[cfg(all(test, feature = "platform"))]
mod tests {
    use super::*;
    use crate::cli::{Cli, Commands};
    use clap::Parser;

    fn options() -> CameraOptions {
        let Some(Commands::Cameras(options)) = Cli::parse_from(["blent", "cameras"]).command else {
            panic!()
        };
        options
    }

    #[test]
    fn t938_unchecked_dimensions_never_panic_or_wrap_frame_size() {
        let profile = CameraProfile {
            width: u32::MAX,
            height: u32::MAX,
            ..Default::default()
        };
        let size = std::panic::catch_unwind(|| profile.frame_bytes());
        assert!(size.is_ok(), "T938 unchecked public dimensions panicked");
        assert!(
            size.unwrap().is_err(),
            "T938 unsupported frame size accepted"
        );
    }

    #[test]
    fn t938_dimension_boundaries_and_supported_sizes_are_exact() {
        let values = [
            0,
            1,
            119,
            120,
            121,
            159,
            160,
            161,
            480,
            720,
            1080,
            1081,
            1920,
            1921,
            u32::MAX,
        ];
        for width in values {
            for height in values {
                let profile = CameraProfile {
                    width,
                    height,
                    ..Default::default()
                };
                let size = profile.frame_bytes();
                let supported = (160..=1920).contains(&width)
                    && (120..=1080).contains(&height)
                    && width.is_multiple_of(2)
                    && height.is_multiple_of(2);
                assert_eq!(size.is_ok(), supported, "T938 {width}x{height}");
                if supported {
                    assert_eq!(
                        size.unwrap() as u64,
                        u64::from(width) * u64::from(height) * 3 / 2
                    );
                }
            }
        }
    }

    #[test]
    fn t1846_camera_cli_selects_auto_or_manual_and_rejects_unknown_modes() {
        for (input, mode) in [("auto", ImageMode::Auto), ("manual", ImageMode::Manual)] {
            let cli = Cli::try_parse_from(["blent", "cameras", "--image-mode", input]).unwrap();
            let Some(Commands::Cameras(options)) = cli.command else {
                panic!()
            };
            assert_eq!(options.image_mode, mode);
        }
        assert!(Cli::try_parse_from(["blent", "cameras", "--image-mode", "guess"]).is_err());
        assert_eq!(options().image_mode, ImageMode::Manual);
    }

    #[test]
    fn t2809_camera_cli_selects_decoder_and_defaults_to_software() {
        use decoding::DecoderPreference;
        for (input, decoder) in [
            ("software", DecoderPreference::Software),
            ("hardware", DecoderPreference::Hardware),
            ("auto", DecoderPreference::Auto),
        ] {
            let cli = Cli::try_parse_from(["blent", "cameras", "--decoder", input]).unwrap();
            let Some(Commands::Cameras(options)) = cli.command else {
                panic!()
            };
            assert_eq!(options.decoder, decoder);
        }
        assert!(Cli::try_parse_from(["blent", "cameras", "--decoder", "gpu"]).is_err());
        assert_eq!(options().decoder, DecoderPreference::Software);
    }

    #[test]
    fn t2857_camera_cli_calibrates_only_on_request() {
        assert!(!options().calibrate);
        let cli = Cli::try_parse_from([
            "blent",
            "cameras",
            "--calibrate",
            "--fps",
            "60",
            "--serial",
            "FIXTURE01",
        ])
        .unwrap();
        let Some(Commands::Cameras(options)) = cli.command else {
            panic!()
        };
        assert!(options.calibrate);
        options.validate().unwrap();
        let cli = Cli::try_parse_from(["blent", "cameras", "--calibrate"]).unwrap();
        let Some(Commands::Cameras(options)) = cli.command else {
            panic!()
        };
        assert!(options.validate().is_err(), "30 FPS needs no calibration");
    }

    #[test]
    fn t618_adaptive_rate_bounds_and_fixed_override() {
        for value in [0, 255, 256, 1000, 20000, 20001, u32::MAX] {
            let mut candidate = options();
            candidate.min_bitrate = value;
            assert_eq!(candidate.validate().is_ok(), (256..=20000).contains(&value));
        }
        let cli = Cli::parse_from([
            "blent",
            "cameras",
            "--adaptive-bitrate",
            "false",
            "--min-bitrate",
            "256",
        ]);
        let Some(Commands::Cameras(profile)) = cli.command else {
            panic!()
        };
        assert!(!profile.adaptive_bitrate);
        assert_eq!(profile.min_bitrate, 256);
    }

    #[test]
    fn t616_freshness_budget_is_bounded() {
        for value in [0, 49, 50, 150, 2000, 2001, u32::MAX] {
            let mut candidate = options();
            candidate.freshness_ms = value;
            assert_eq!(candidate.validate().is_ok(), (50..=2000).contains(&value));
        }
    }

    #[test]
    fn t539_profile_limits_and_bounded_invalid_inputs() {
        let defaults = options();
        for rotation in [0, 1, 89, 90, 180, 270, 360, u16::MAX] {
            let mut candidate = defaults.clone();
            candidate.rotation = rotation;
            assert_eq!(
                candidate.validate().is_ok(),
                [0, 90, 180, 270].contains(&rotation)
            );
        }
        defaults.validate().unwrap();
        assert_eq!(defaults.frame_bytes().unwrap(), 1280 * 720 * 3 / 2);
        for value in [0, 1, 159, 160, 161, 720, 1080, 1280, 1920, 1921, u32::MAX] {
            let mut candidate = defaults.clone();
            candidate.width = value;
            assert_eq!(
                candidate.validate().is_ok(),
                (160..=1920).contains(&value) && value.is_multiple_of(2)
            );
            candidate = defaults.clone();
            candidate.height = value;
            assert_eq!(
                candidate.validate().is_ok(),
                (120..=1080).contains(&value) && value.is_multiple_of(2)
            );
        }
        for value in 0..64 {
            let mut candidate = defaults.clone();
            candidate.fps = value;
            assert_eq!(candidate.validate().is_ok(), (5..=60).contains(&value));
        }
        for value in [0, 255, 256, 3000, 20000, 20001, u32::MAX] {
            let mut candidate = defaults.clone();
            candidate.bitrate = value;
            assert_eq!(candidate.validate().is_ok(), (256..=20000).contains(&value));
        }
        #[cfg(target_os = "linux")]
        {
            let mut same = defaults;
            same.rear_device = same.front_device.clone();
            assert!(same.validate().is_err());
        }
    }
}

#[cfg(test)]
mod connection_tests;

#[cfg(all(test, feature = "platform"))]
mod filter_tests;

/// Independent latency percentile bounds. Unknown sensor clocks start at
/// Android callback delivery, which excludes prior exposure and scheduling.
#[derive(Clone, Debug)]
pub struct CameraAge {
    pub sensor_clock: bool,
    pub lower: [std::time::Duration; 2],
    pub upper: [std::time::Duration; 2],
}

/// Rates count unique host frame IDs in the preceding two seconds.
/// Skipped IDs include discarded pool frames once a later write succeeds.
#[derive(Clone, Debug)]
pub struct CameraStatistics {
    pub requested: u32,
    /// Rate invited for this start after calibration evidence.
    pub agreed: u32,
    pub camera_age: Option<CameraAge>,
    pub capture_fps: Option<f32>,
    pub decoded_fps: Option<f32>,
    pub output_fps: Option<f32>,
    pub pool_drops: u64,
    pub skipped: u64,
    pub repeats: u64,
    pub published_fps: Option<f32>,
    pub uploaded_fps: Option<f32>,
    pub upload_age: Option<[std::time::Duration; 2]>,
    pub output_age: Option<[std::time::Duration; 2]>,
    /// Decoder selection for the current camera start, when known.
    pub decoder: Option<decoding::Selection>,
}
