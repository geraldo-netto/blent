//! Portable settings schema, validation and edit merging. No OS services.
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
#[cfg(test)]
mod cache_tests;
#[cfg(test)]
mod diagnostic_tests;
#[cfg(test)]
mod idle_read_tests;
#[cfg(test)]
mod media_tests;
mod merge;
#[cfg(test)]
mod nested_schema_tests;
#[cfg(test)]
mod schema_tests;

/// Maximum accepted configured bitrate, in kbps. This is a project policy
/// limit, not a measured capacity for every USB link. VAAPI CQP does not
/// enforce a bitrate ceiling (T259).
pub const MAX_BITRATE_KBPS: u32 = 60_000;
pub const MIN_BITRATE_KBPS: u32 = 1_000;

/// Maximum accepted frame-rate target. EDID pixel-clock validity also depends
/// on resolution; not every combination up to this limit is valid (T332).
pub const MAX_FPS: u32 = 90;
pub const MIN_FPS: u32 = 10;

/// Constant-quality target for the encoder (lower = sharper, more bits).
///
/// The default is 18. Visual quality and bandwidth depend on encoder, content
/// and device; this value does not establish a universal quality threshold.
pub const DEFAULT_QUALITY: u32 = 18;
pub const MIN_QUALITY: u32 = 12;
pub const MAX_QUALITY: u32 = 32;

/// Maximum active pixels representable in an EDID detailed timing.
pub const MAX_DIMENSION: u32 = 4095;
pub const MIN_DISPLAY_WIDTH: u32 = 640;
pub const MIN_DISPLAY_HEIGHT: u32 = 480;
pub const MAX_STREAM_SCALE: u32 = 4;
pub const TABLET_COUNTS: std::ops::RangeInclusive<u32> = 1..=crate::tablets::MAX_SESSIONS as u32;

pub fn clamp_tablet_count(value: u32) -> u32 {
    value.clamp(*TABLET_COUNTS.start(), *TABLET_COUNTS.end())
}

/// Validate every listener before allocating any tablet slot.
pub fn slot_ports(video: u16, input: u16, slots: u32) -> Result<Vec<(u16, u16)>> {
    anyhow::ensure!(
        TABLET_COUNTS.contains(&slots),
        "tablet count must be between {} and {}",
        TABLET_COUNTS.start(),
        TABLET_COUNTS.end()
    );
    let mut used = std::collections::BTreeSet::new();
    let mut ports = Vec::new();
    for slot in 0..slots {
        let offset = (2 * slot) as u16;
        let video = video
            .checked_add(offset)
            .context("video slot port exceeds 65535")?;
        let input = input
            .checked_add(offset)
            .context("input slot port exceeds 65535")?;
        for port in [video, input] {
            anyhow::ensure!(port != 0, "video and input ports must be nonzero");
            anyhow::ensure!(used.insert(port), "tablet ports overlap at {port}");
        }
        ports.push((video, input));
    }
    Ok(ports)
}

/// Resolve current selectable profiles to the stock FFmpeg name.
pub fn ffmpeg_encoder_name(name: &str) -> &str {
    crate::encoding::ffmpeg_name(name)
}

pub fn supported_encoder(name: &str) -> bool {
    name == "auto" || crate::encoding::find(name).is_some()
}

/// Longest wait in milliseconds between dirty reads of an unchanged screen.
pub const IDLE_READ_MAX_MS: std::ops::RangeInclusive<u32> = 100..=1000;

pub const PIPE_CAPACITIES_MIB: [u32; 4] = [1, 2, 4, 8];
pub const MAX_CONVERSION_THREADS: u32 = 128;
pub const DEFAULT_TUNING_CACHE_ENTRIES: u32 = 64;
pub const MAX_TUNING_CACHE_ENTRIES: u32 = 256;

pub const TUNING_CACHE_ENTRIES: std::ops::RangeInclusive<u32> = 1..=MAX_TUNING_CACHE_ENTRIES;

pub fn validated_tuning_cache_entries(value: u32) -> u32 {
    if TUNING_CACHE_ENTRIES.contains(&value) {
        value
    } else {
        DEFAULT_TUNING_CACHE_ENTRIES
    }
}

pub fn validated_conversion_threads(value: u32) -> u32 {
    if value <= MAX_CONVERSION_THREADS {
        value
    } else {
        0
    }
}

pub fn validated_pipe_capacity(value: u32) -> u32 {
    if PIPE_CAPACITIES_MIB.contains(&value) {
        value
    } else {
        1
    }
}

/// Requested virtual input devices. The pointer preference is retained while
/// the pen is off so it can take effect again when the pen is enabled.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct InputDevices {
    /// Register the virtual touchscreen ("Blent Touch") while a tablet is
    /// attached. Opt out on desktops that hide the mouse around touch devices
    /// if you only use the pen.
    #[serde(rename = "input_touch")]
    pub touch: bool,
    /// Register "Blent Pen" for pressure, tilt and eraser. Pen-only mode needs it.
    #[serde(rename = "input_pen")]
    pub pen: bool,
    /// Register "Blent Pointer" to keep the cursor where the pen last touched
    /// when it lifts.
    #[serde(rename = "input_pointer")]
    pub pointer: bool,
}

impl InputDevices {
    pub const NONE: Self = Self {
        touch: false,
        pen: false,
        pointer: false,
    };

    pub fn any_device(self) -> bool {
        self.touch || self.pen
    }

    pub fn pointer_enabled(self) -> bool {
        self.pen && self.pointer
    }

    pub fn missing_required_pen(self, pen_only: bool) -> bool {
        pen_only && !self.pen
    }
}

impl Default for InputDevices {
    fn default() -> Self {
        Self::NONE
    }
}

/// Persistent settings, shared by the CLI daemon, the GUI and the tablet app
/// (which pushes changes over the input WebSocket).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct FileConfig {
    /// Requested CPU scheduling preference; native permission can limit it.
    pub scheduling_priority: crate::scheduling::Priority,
    /// Camera settings apply independently, without restarting the display.
    pub camera: crate::camera::CameraSettings,
    /// Saved audio preferences never restore an active session.
    pub audio: crate::audio::AudioSettings,
    pub encoder: String,
    /// Increment to discard previously tuned automatic environments on next start.
    pub calibration_generation: u32,
    /// Maximum retained measured profiles; effective at the next tuning-cache write.
    pub tuning_cache_entries: u32,
    /// Opt-in measured sparse cadence for the current encoder/decoder session.
    pub adaptive_idle: bool,
    /// Longest Linux idle dirty-read interval. Lower values sample the first
    /// change after a static screen sooner, at the cost of more idle wakeups.
    pub idle_read_max_ms: u32,
    /// Portable preferences; native host observation integration is separate.
    pub host_activity: crate::host_activity::Settings,
    /// Raw capture transport. Shared memory requires a validated native adapter.
    pub raw_transport: crate::raw_frame::RawTransport,
    /// Bounded shared slots: more tolerate retained encoder frames, costing RAM.
    pub raw_slots: u32,
    /// DRM render node used by VA-API encoders.
    /// Opaque native adapter identity; empty selects current automatic/pinned VA-API choices.
    pub encoding_gpu: String,
    pub vaapi_device: String,
    pub fps: u32,
    /// kbps
    pub bitrate: u32,
    pub width: u32,
    pub height: u32,
    /// Encoder constant-quality target: lower is sharper and costs more bits.
    ///
    /// Maps to NVENC CQ, VAAPI QP or x264 CRF. NVENC/x264 also use bitrate
    /// limits; VAAPI CQP does not enforce the configured ceiling (T259).
    pub quality: u32,
    /// Integer downscale for the stream only; the desktop keeps its native
    /// mode. 1 = native, 2 = half in each axis. Fewer streamed pixels can
    /// reduce decoder work at the cost of sharpness; the effect depends on
    /// the tablet. Scaling happens after capture, so it does not shrink the grab.
    pub stream_scale: u32,
    /// Linux raw capture pipe request, per active tablet. Kernel limits may reduce it.
    pub pipe_capacity_mib: u32,
    /// Linux conversion participants per helper, including caller. Zero = Auto.
    pub conversion_threads: u32,
    /// libx264 workers: zero tunes 1/2/4 with Auto encoder; explicit values are preserved.
    pub encoder_workers: u32,
    /// Use the tablet as a graphics tablet for the laptop's own screen rather
    /// than as a second display: no capture, no encoding, nothing streamed —
    /// the pen and touch simply drive the screen you are already looking at.
    /// This removes the streamed-video path; input and host-display latency remain.
    pub pen_only: bool,
    /// Where the virtual screen sits relative to the physical ones:
    /// "right" (default), "left", "above" or "below". Anything else is
    /// treated as "right" rather than refusing to start over a typo.
    pub position: String,
    /// Who draws the pointer over the virtual display where the host has an
    /// overlay (composited X11 sessions): "continuous" (default), "surface"
    /// or "native". Read when display sharing starts.
    pub cursor_scope: crate::cursor::Scope,
    /// Encode in 10 bits (HEVC Main10). The captured desktop is 8-bit and
    /// cannot be otherwise, so this adds no colour — it gives the encoder
    /// more precision to work in, which is what removes banding from
    /// gradients at a given bitrate. Costs a format conversion per frame.
    pub ten_bit: bool,
    /// Ask GitHub once a day whether a newer release exists, and say so in
    /// the tray and in `blent doctor`. Nothing is ever downloaded or
    /// installed by the daemon; updating stays with you or your package
    /// manager. One HTTPS request a day to api.github.com.
    pub check_updates: bool,
    /// Seconds a USB tablet may stay listed as ADB `offline` before Blent
    /// resets its USB link, as if the cable were replugged. Retries back off
    /// to at most 15 minutes while it stays offline. The reset also interrupts
    /// other programs using ADB on that tablet. 0 disables it; at most 3600.
    pub adb_offline_reset_seconds: u32,
    /// How many tablets may be attached at once, each as its own virtual
    /// screen. Linux setup requests one EVDI device by default. GUI setup requests
    /// the selected count and preserves existing boot options.
    pub max_tablets: u32,
    /// The tablet's address on the network, as `ip:port`, remembered by
    /// `blent wifi`. When the cable is not plugged in the daemon tries to
    /// reconnect to it by itself, so the tablet comes back as a screen
    /// without anyone typing an adb command. Empty disables that.
    pub wifi_address: String,
    /// Match the virtual display to whatever resolution the tablet reports
    pub auto_resolution: bool,
    pub video_port: u16,
    pub input_port: u16,
    /// Launch the Blent app on the tablet automatically when it's plugged in
    pub auto_launch_app: bool,
    #[serde(flatten)]
    pub input_devices: InputDevices,
    /// Explicit monitor/mode for non-stylus input; None keeps the preview disabled.
    pub direct_input: Option<crate::direct_input::Config>,
    /// Finger-driven mouse, independent of the legacy pen-derived pointer.
    pub input_mouse: bool,
}

impl Default for FileConfig {
    fn default() -> Self {
        Self {
            scheduling_priority: Default::default(),
            camera: Default::default(),
            audio: Default::default(),
            encoder: "auto".into(),
            calibration_generation: 0,
            tuning_cache_entries: DEFAULT_TUNING_CACHE_ENTRIES,
            adaptive_idle: false,
            idle_read_max_ms: *IDLE_READ_MAX_MS.end(),
            host_activity: Default::default(),
            raw_transport: Default::default(),
            raw_slots: 4,
            encoding_gpu: String::new(),
            vaapi_device: String::new(),
            fps: 60,
            bitrate: 20000,
            width: 2960,
            height: 1848,
            quality: DEFAULT_QUALITY,
            stream_scale: 1,
            pipe_capacity_mib: 1,
            conversion_threads: 0,
            encoder_workers: 0,
            pen_only: false,
            position: "right".into(),
            cursor_scope: Default::default(),
            ten_bit: false,
            check_updates: true,
            adb_offline_reset_seconds: crate::adb_offline::DEFAULT_DELAY_SECONDS,
            max_tablets: 1,
            wifi_address: String::new(),
            auto_resolution: true,
            video_port: 8890,
            input_port: 8891,
            auto_launch_app: true,
            input_devices: Default::default(),
            direct_input: None,
            input_mouse: true,
        }
    }
}

/// Where the virtual screen goes relative to everything already on the desktop.
#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Position {
    Right,
    Left,
    Above,
    Below,
}

impl Position {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Right => "right",
            Self::Left => "left",
            Self::Above => "above",
            Self::Below => "below",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "right" => Some(Position::Right),
            "left" => Some(Position::Left),
            "above" => Some(Position::Above),
            "below" => Some(Position::Below),
            _ => None,
        }
    }

    /// Unknown values are a typo in a config file, not a reason to refuse to
    /// bring the screen up at all.
    pub fn parse_or_default(s: &str) -> Self {
        Self::parse(s).unwrap_or(Position::Right)
    }
}

impl FileConfig {
    /// Admit a new cache identity, or leave terminal settings unchanged.
    /// Stopping/reusing existing profiles never requires a new identity.
    pub fn request_recalibration(&mut self) -> bool {
        let Some(next) = self.calibration_generation.checked_add(1) else {
            return false;
        };
        self.calibration_generation = next;
        true
    }

    pub fn validate(&self) -> Result<()> {
        anyhow::ensure!(
            TUNING_CACHE_ENTRIES.contains(&self.tuning_cache_entries),
            "Tuning cache entries must be between {} and {}",
            TUNING_CACHE_ENTRIES.start(),
            TUNING_CACHE_ENTRIES.end()
        );
        anyhow::ensure!(
            IDLE_READ_MAX_MS.contains(&self.idle_read_max_ms),
            "idle_read_max_ms must be between {} and {}, not {}",
            IDLE_READ_MAX_MS.start(),
            IDLE_READ_MAX_MS.end(),
            self.idle_read_max_ms
        );
        self.validate_input_mode()?;
        anyhow::ensure!(
            crate::raw_frame::SLOT_COUNTS.contains(&self.raw_slots),
            "Raw frame slots must be between {} and {}",
            crate::raw_frame::SLOT_COUNTS.start(),
            crate::raw_frame::SLOT_COUNTS.end()
        );
        crate::display::pixel_clock_10khz(self.width, self.height, self.fps)?;
        slot_ports(self.video_port, self.input_port, self.max_tablets)?;
        self.camera.options.validate().context("Camera settings")?;
        self.audio.validate()?;
        Ok(())
    }

    pub fn validate_input_mode(&self) -> Result<()> {
        if let Some(config) = &self.direct_input {
            config.validate(self.input_devices.touch, self.input_mouse)?;
        }
        anyhow::ensure!(
            !self.input_devices.missing_required_pen(self.pen_only),
            "Graphics-tablet mode requires Pen. Enable Pen or use second-screen mode."
        );
        Ok(())
    }
    /// Media and retention preferences do not require a display restart.
    /// Pipe edits are consumed by the existing helper at frame boundaries.
    pub fn requires_restart_from(&self, previous: &Self) -> bool {
        let mut without_pipe_edit = self.clone();
        without_pipe_edit.pipe_capacity_mib = previous.pipe_capacity_mib;
        without_pipe_edit.tuning_cache_entries = previous.tuning_cache_entries;
        without_pipe_edit.camera = previous.camera.clone();
        without_pipe_edit.audio = previous.audio.clone();
        without_pipe_edit != *previous
    }

    /// Merge edited leaves into the latest disk snapshot, including nested
    /// camera settings. For the same leaf, the last edited save wins; unchanged
    /// leaves retain the latest value. Optional-field removal counts as an edit.
    pub fn merge_edits(&self, baseline: &Self, latest: Self) -> Result<Self> {
        let edited = toml::Value::try_from(self)?;
        let baseline = toml::Value::try_from(baseline)?;
        let mut merged = toml::Value::try_from(latest)?;
        let table = merged
            .as_table_mut()
            .context("config must be a TOML table")?;
        merge::tables(
            edited.as_table().context("config must be a TOML table")?,
            baseline.as_table().context("config must be a TOML table")?,
            table,
        );
        let mut config: Self = merged.try_into()?;
        config.sanitize_requested();
        Ok(config)
    }

    /// Pull persisted values back into the range the pipeline can actually
    /// serve. Older builds let the tablet push 200 Mbps @ 90 fps and wrote it
    /// straight to disk, so existing installs carry settings that guarantee
    /// multi-second latency until they are clamped here.
    pub fn sanitize(&mut self) {
        self.sanitize_requested();
        self.fps = crate::display::compatible_refresh(self.width, self.height, self.fps)
            .unwrap_or(self.fps);
    }

    /// Clamp scalar settings without changing an explicitly requested timing.
    /// Call validate before committing or activating this configuration.
    pub fn sanitize_requested(&mut self) {
        if !supported_encoder(&self.encoder) {
            tracing::warn!("Unknown encoder {:?} — using auto", self.encoder);
            self.encoder = "auto".into();
        }
        let bitrate = self.bitrate.clamp(MIN_BITRATE_KBPS, MAX_BITRATE_KBPS);
        if bitrate != self.bitrate {
            tracing::warn!(
                "Bitrate {} kbps is outside the configured range {}–{} kbps — clamped to {} kbps",
                self.bitrate,
                MIN_BITRATE_KBPS,
                MAX_BITRATE_KBPS,
                bitrate
            );
            self.bitrate = bitrate;
        }

        let fps = self.fps.clamp(MIN_FPS, MAX_FPS);
        if fps != self.fps {
            tracing::warn!("fps {} out of range — clamped to {}", self.fps, fps);
            self.fps = fps;
        }

        self.quality = self.quality.clamp(MIN_QUALITY, MAX_QUALITY);
        self.stream_scale = self.stream_scale.clamp(1, MAX_STREAM_SCALE);
        self.pipe_capacity_mib = validated_pipe_capacity(self.pipe_capacity_mib);
        self.tuning_cache_entries = validated_tuning_cache_entries(self.tuning_cache_entries);
        self.raw_slots = self.raw_slots.clamp(
            *crate::raw_frame::SLOT_COUNTS.start(),
            *crate::raw_frame::SLOT_COUNTS.end(),
        );
        self.conversion_threads = validated_conversion_threads(self.conversion_threads);
        self.encoder_workers = self
            .encoder_workers
            .min(crate::encoder_workers::MAX_WORKERS);
        self.max_tablets = clamp_tablet_count(self.max_tablets);
        self.adb_offline_reset_seconds = self
            .adb_offline_reset_seconds
            .min(crate::adb_offline::MAX_DELAY_SECONDS);
        self.host_activity.viewer_grace_secs = self
            .host_activity
            .viewer_grace_secs
            .min(crate::host_activity::MAX_VIEWER_GRACE_SECONDS);
        self.width = self.width.clamp(MIN_DISPLAY_WIDTH, MAX_DIMENSION);
        self.height = self.height.clamp(MIN_DISPLAY_HEIGHT, MAX_DIMENSION);

        if Position::parse(&self.position).is_none() {
            tracing::warn!(
                "Unknown position {:?} — falling back to \"right\"",
                self.position
            );
            self.position = "right".into();
        }
        self.position = Position::parse_or_default(&self.position).as_str().into();
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn t2499_offline_reset_delay_defaults_and_clamps() {
        assert_eq!(
            super::FileConfig::default().adb_offline_reset_seconds,
            crate::adb_offline::DEFAULT_DELAY_SECONDS
        );
        let max = crate::adb_offline::MAX_DELAY_SECONDS;
        for (configured, sanitized) in [(0, 0), (1, 1), (max, max), (max + 1, max), (u32::MAX, max)]
        {
            let mut config = super::FileConfig {
                adb_offline_reset_seconds: configured,
                ..Default::default()
            };
            config.sanitize_requested();
            assert_eq!(config.adb_offline_reset_seconds, sanitized, "{configured}");
        }
        let parsed: super::FileConfig = toml::from_str("adb_offline_reset_seconds = 0\n").unwrap();
        assert_eq!(parsed.adb_offline_reset_seconds, 0);
        assert!(toml::from_str::<super::FileConfig>("adb_offline_reset_seconds = -1\n").is_err());
    }

    #[test]
    fn t2505_viewer_grace_defaults_clamps_and_rejects_invalid_values() {
        use crate::host_activity::{DEFAULT_VIEWER_GRACE_SECONDS, MAX_VIEWER_GRACE_SECONDS};
        use std::time::Duration;
        let default = super::FileConfig::default().host_activity;
        assert_eq!(default.viewer_grace_secs, DEFAULT_VIEWER_GRACE_SECONDS);
        assert_eq!(default.viewer_grace(), Duration::from_secs(30));
        let max = MAX_VIEWER_GRACE_SECONDS;
        for (configured, sanitized) in [(0, 0), (1, 1), (max, max), (max + 1, max), (u32::MAX, max)]
        {
            let mut config = super::FileConfig::default();
            config.host_activity.viewer_grace_secs = configured;
            assert_eq!(
                config.host_activity.viewer_grace(),
                Duration::from_secs(sanitized.into()),
                "{configured}"
            );
            config.sanitize_requested();
            assert_eq!(
                config.host_activity.viewer_grace_secs, sanitized,
                "{configured}"
            );
        }
        let parsed: super::FileConfig =
            toml::from_str("[host_activity]\nviewer_grace_secs = 0\n").unwrap();
        assert_eq!(parsed.host_activity.viewer_grace(), Duration::ZERO);
        assert!(parsed.host_activity.pause_without_viewer);
        for value in ["-1", "4294967296", "1.5", "'30'", "true", "[]", "{}"] {
            assert!(
                toml::from_str::<super::FileConfig>(&format!(
                    "[host_activity]\nviewer_grace_secs = {value}\n"
                ))
                .is_err(),
                "{value}"
            );
        }
    }

    #[test]
    fn t1533_raw_slot_validation_rejects_out_of_range_capacity() {
        for slots in (0..=64).chain([u32::MAX]) {
            let config = FileConfig {
                raw_slots: slots,
                ..Default::default()
            };
            assert_eq!(
                config.validate().is_ok(),
                (2..=crate::raw_frame::MAX_SLOTS).contains(&slots),
                "T1533: raw_slots={slots}"
            );
        }
    }

    #[test]
    fn t1533_raw_slot_sanitization_matches_transport_capacity() {
        for slots in (0..=64).chain([u32::MAX]) {
            let mut config = FileConfig {
                raw_slots: slots,
                ..Default::default()
            };
            config.sanitize_requested();
            assert_eq!(
                config.raw_slots,
                slots.clamp(2, crate::raw_frame::MAX_SLOTS),
                "T1533: raw_slots={slots}"
            );
            config.validate().unwrap();
            crate::raw_frame::Layout::new(config.width, config.height, config.raw_slots).unwrap();
        }
    }

    #[test]
    fn t1534_positions_accept_current_names_and_reject_obsolete_aliases() {
        for (text, expected) in [
            ("right", super::Position::Right),
            ("left", super::Position::Left),
            ("above", super::Position::Above),
            ("below", super::Position::Below),
        ] {
            assert_eq!(super::Position::parse(text), Some(expected));
        }
        for text in ["top", "bottom", " TOP ", "Bottom", "", "abov", "left\0"] {
            assert!(
                super::Position::parse(text).is_none(),
                "T1534 obsolete/invalid position accepted: {text:?}"
            );
        }
    }

    #[test]
    fn t612_worker_capacity_roundtrip_and_sanitize() {
        for value in [0, 1, 2, 128] {
            let config: FileConfig = toml::from_str(&format!("encoder_workers = {value}")).unwrap();
            assert_eq!(config.encoder_workers, value);
            let restored: FileConfig = toml::from_str(&toml::to_string(&config).unwrap()).unwrap();
            assert_eq!(restored.encoder_workers, value);
        }
        let mut invalid = FileConfig {
            encoder_workers: u32::MAX,
            ..Default::default()
        };
        invalid.sanitize();
        assert_eq!(invalid.encoder_workers, 128);
    }

    #[test]
    fn t492_adaptive_idle_preference_round_trips_without_changing_motion_rate() {
        let config: super::FileConfig = toml::from_str("adaptive_idle = true\nfps = 30").unwrap();
        let encoded: toml::Value = toml::from_str(&toml::to_string(&config).unwrap()).unwrap();
        assert_eq!(
            encoded.get("adaptive_idle").and_then(toml::Value::as_bool),
            Some(true)
        );
        assert_eq!(config.fps, 30);
        let defaults: toml::Value =
            toml::from_str(&toml::to_string(&super::FileConfig::default()).unwrap()).unwrap();
        assert_eq!(
            defaults.get("adaptive_idle").and_then(toml::Value::as_bool),
            Some(false)
        );
    }
    use super::*;

    #[test]
    fn t2196_device_preferences_keep_the_file_contract_and_effective_behavior() {
        for mask in 0..8 {
            let touch = mask & 1 != 0;
            let pen = mask & 2 != 0;
            let pointer = mask & 4 != 0;
            let text =
                format!("input_touch = {touch}\ninput_pen = {pen}\ninput_pointer = {pointer}");
            let config: FileConfig = toml::from_str(&text).unwrap();
            let devices = config.input_devices;
            assert_eq!(devices.any_device(), touch || pen);
            assert_eq!(devices.pointer_enabled(), pen && pointer);
            assert_eq!(devices.missing_required_pen(true), !pen);
            assert!(!devices.missing_required_pen(false));
            let serialized = toml::Value::try_from(config).unwrap();
            assert_eq!(serialized["input_touch"].as_bool(), Some(touch));
            assert_eq!(serialized["input_pen"].as_bool(), Some(pen));
            assert_eq!(serialized["input_pointer"].as_bool(), Some(pointer));
        }
    }

    #[test]
    fn t2768_virtual_input_requires_explicit_choices() {
        assert_eq!(FileConfig::default().input_devices, InputDevices::NONE);
        for mask in 0..8 {
            let selected = InputDevices {
                touch: mask & 1 != 0,
                pen: mask & 2 != 0,
                pointer: mask & 4 != 0,
            };
            let mut text = String::new();
            for (name, enabled) in [
                ("touch", selected.touch),
                ("pen", selected.pen),
                ("pointer", selected.pointer),
            ] {
                if enabled {
                    text.push_str(&format!("input_{name} = true\n"));
                }
            }
            let cfg: FileConfig = toml::from_str(&text).unwrap();
            assert_eq!(cfg.input_devices, selected);
            assert_eq!(selected.any_device(), selected.pen || selected.touch);
            let saved = toml::to_string(&cfg).unwrap();
            assert_eq!(
                toml::from_str::<FileConfig>(&saved).unwrap().input_devices,
                selected
            );
        }
    }

    #[test]
    fn t2196_partial_device_settings_default_and_unknown_or_bad_values_fail() {
        let config: FileConfig = toml::from_str("input_pen = false").unwrap();
        assert_eq!(
            config.input_devices,
            InputDevices {
                pen: false,
                ..Default::default()
            }
        );
        for invalid in [
            "input_trackpad = true",
            "input_devices = {}",
            "input_touch = 1",
            "extra = false",
        ] {
            assert!(toml::from_str::<FileConfig>(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn t543_camera_preferences_round_trip_without_starting_or_restarting_display() {
        let baseline = FileConfig::default();
        let mut edited = baseline.clone();
        edited.camera.options.lens = crate::camera::Lens::Rear;
        edited.camera.options.background = true;
        edited.camera.options.mirror = true;
        edited.camera.options.rotation = 270;
        let text = toml::to_string(&edited).unwrap();
        assert!(
            !text.contains("enabled"),
            "T543 camera start must remain transient"
        );
        let restored: FileConfig = toml::from_str(&text).unwrap();
        assert_eq!(restored.camera, edited.camera);
        assert!(!restored.requires_restart_from(&baseline));
        let old: FileConfig = toml::from_str("fps = 60").unwrap();
        assert_eq!(old.camera, baseline.camera);
        let mut invalid_camera = restored;
        invalid_camera.camera.options.fps = 0;
        assert!(invalid_camera.camera.options.validate().is_err());
        assert!(invalid_camera.validate().is_err()); // full persistence includes media policy
        crate::display::pixel_clock_10khz(
            invalid_camera.width,
            invalid_camera.height,
            invalid_camera.fps,
        )
        .unwrap();
        let mut latest = baseline.clone();
        latest.fps = 30;
        let merged = edited.merge_edits(&baseline, latest).unwrap();
        assert_eq!(merged.fps, 30);
        assert_eq!(merged.camera, edited.camera);
    }

    #[test]
    fn t1195_bounded_recalibration_admission_matches_wider_integer_oracle() {
        for initial in (0..=32).chain(u32::MAX - 32..=u32::MAX) {
            let mut config = FileConfig {
                calibration_generation: initial,
                ..Default::default()
            };
            let mut expected = u64::from(initial);
            for _ in 0..40 {
                let admitted = expected < u64::from(u32::MAX);
                assert_eq!(config.request_recalibration(), admitted, "T1195");
                expected = (expected + u64::from(admitted)).min(u64::from(u32::MAX));
                assert_eq!(u64::from(config.calibration_generation), expected);
            }
            let restored: FileConfig = toml::from_str(&toml::to_string(&config).unwrap()).unwrap();
            assert_eq!(restored, config);
        }
    }

    #[test]
    fn t1195_invalid_recalibration_values_cannot_admit_a_configuration() {
        for value in ["-1", "4294967296", "1.5", "true", "'1'", "[]"] {
            assert!(
                toml::from_str::<FileConfig>(&format!("calibration_generation = {value}")).is_err()
            );
        }
    }

    #[test]
    fn t480_t1194_obsolete_cache_preference_is_not_in_current_schema() {
        let config: FileConfig = toml::from_str("").unwrap();
        let value = toml::Value::try_from(config).unwrap();
        assert!(value.get("profile_cache").is_none());
        assert_eq!(value["calibration_generation"].as_integer(), Some(0));
        for input in ["profile_cache = true", "profile_cache = false"] {
            assert!(
                toml::from_str::<FileConfig>(input).is_err(),
                "T1679 accepted obsolete settings"
            );
        }
    }

    #[test]
    fn t1194_unknown_obsolete_values_cannot_change_current_tuning_controls() {
        let current = "calibration_generation = 42\nadaptive_idle = true";
        let config: FileConfig = toml::from_str(current).unwrap();
        assert_eq!(config.calibration_generation, 42);
        assert!(config.adaptive_idle);
        assert!(!toml::to_string(&config).unwrap().contains("profile_cache"));
        for value in [
            "true",
            "false",
            "0",
            "-1",
            "4294967296",
            "[]",
            "{}",
            "'unused'",
        ] {
            let input = format!("profile_cache = {value}\n{current}");
            assert!(
                toml::from_str::<FileConfig>(&input).is_err(),
                "T1679 accepted obsolete settings"
            );
        }
    }

    #[test]
    fn t474_conversion_capacity_defaults_round_trips_and_rejects_invalid_values() {
        let old: FileConfig = toml::from_str("fps = 60").unwrap();
        assert_eq!(
            toml::Value::try_from(old)
                .unwrap()
                .get("conversion_threads")
                .and_then(toml::Value::as_integer),
            Some(0)
        );
        for (value, expected) in [
            (0, 0),
            (1, 1),
            (64, 64),
            (128, 128),
            (129, 0),
            (u32::MAX, 0),
        ] {
            let mut config: FileConfig =
                toml::from_str(&format!("conversion_threads = {value}")).unwrap();
            config.sanitize();
            assert_eq!(
                toml::Value::try_from(config)
                    .unwrap()
                    .get("conversion_threads")
                    .and_then(toml::Value::as_integer),
                Some(expected)
            );
        }
    }

    #[test]
    fn t415_pipe_capacity_round_trips_and_invalid_values_fall_back() {
        for (value, expected) in [(1, 1), (2, 2), (4, 4), (8, 8), (0, 1), (3, 1), (16, 1)] {
            let mut config: FileConfig =
                toml::from_str(&format!("pipe_capacity_mib = {value}")).unwrap();
            config.sanitize();
            let saved = toml::Value::try_from(config).unwrap();
            assert_eq!(
                saved
                    .get("pipe_capacity_mib")
                    .and_then(toml::Value::as_integer),
                Some(expected),
                "T415: {value}"
            );
        }
        let defaults = toml::Value::try_from(FileConfig::default()).unwrap();
        assert_eq!(defaults["pipe_capacity_mib"].as_integer(), Some(1));
    }

    #[test]
    fn t474_conversion_edit_merges_and_requires_explicit_restart() {
        let baseline = FileConfig::default();
        let latest = FileConfig {
            pipe_capacity_mib: 4,
            ..baseline.clone()
        };
        let edited = FileConfig {
            conversion_threads: 128,
            ..baseline.clone()
        };
        let merged = edited.merge_edits(&baseline, latest).unwrap();
        assert_eq!(merged.conversion_threads, 128);
        assert_eq!(merged.pipe_capacity_mib, 4);
        assert!(merged.requires_restart_from(&baseline));
        let unchanged = baseline.merge_edits(&baseline, merged.clone()).unwrap();
        assert_eq!(unchanged, merged);
    }

    #[test]
    fn t434_auto_is_default_but_explicit_choices_survive() {
        assert!(supported_encoder("auto"));
        assert_eq!(FileConfig::default().encoder, "auto");
        for name in ["auto", "h264_vaapi_baseline", "libvpx-vp9", "libaom-av1"] {
            let mut settings = FileConfig {
                encoder: name.into(),
                ..Default::default()
            };
            settings.sanitize();
            assert_eq!(settings.encoder, name);
        }
    }

    #[test]
    fn t093_all_slot_ports_are_unique_nonzero_and_representable() {
        for (video, input, slots) in [
            (0, 8891, 1),
            (8890, 0, 1),
            (8890, 8890, 1),
            (8890, 8892, 2),
            (8890, 8894, 3),
            (65535, 65534, 2),
            (65529, 65528, 5),
        ] {
            assert!(
                slot_ports(video, input, slots).is_err(),
                "accepted {video}/{input} x{slots}"
            );
        }
        for slots in 1..=4 {
            let ports = slot_ports(8890, 8891, slots).unwrap();
            assert_eq!(ports.len(), slots as usize);
            assert_eq!(
                ports.last(),
                Some(&(8890 + 2 * (slots - 1) as u16, 8891 + 2 * (slots - 1) as u16))
            );
        }
        assert_eq!(
            slot_ports(65529, 65528, 4).unwrap().last(),
            Some(&(65535, 65534))
        );
        assert_eq!(
            slot_ports(19000, 20000, 2).unwrap(),
            [(19000, 20000), (19002, 20002)]
        );
    }

    #[test]
    fn t017_merge_preserves_external_changes_and_applies_only_user_edits() {
        let mut baseline = FileConfig::default();
        baseline.input_devices.touch = true;
        let edited = FileConfig {
            fps: 90,
            input_devices: crate::InputDevices {
                touch: false,
                ..Default::default()
            },
            ..baseline.clone()
        };
        let latest = FileConfig {
            wifi_address: "192.0.2.1:5555".into(),
            quality: 24,
            width: 1920,
            encoder: "hevc_nvenc".into(),
            fps: 30,
            ..baseline.clone()
        };
        let merged = edited.merge_edits(&baseline, latest.clone()).unwrap();
        assert_eq!(merged.wifi_address, latest.wifi_address);
        assert_eq!(merged.quality, 24);
        assert_eq!(merged.width, 1920);
        assert_eq!(merged.encoder, "hevc_nvenc");
        assert_eq!(merged.fps, 90);
        assert!(!merged.input_devices.touch);
        assert_eq!(
            baseline.merge_edits(&baseline, latest.clone()).unwrap(),
            latest
        );
    }

    #[test]
    fn t061_dimensions_fit_edid_active_pixel_fields() {
        let mut config = FileConfig {
            width: 8192,
            height: 8192,
            ..FileConfig::default()
        };
        config.sanitize();
        assert_eq!((config.width, config.height), (4095, 4095));
    }

    #[test]
    fn t063_unknown_encoder_is_not_persisted_as_valid_configuration() {
        let mut config = FileConfig {
            encoder: "unknown-codec".into(),
            ..FileConfig::default()
        };
        config.sanitize();
        assert_eq!(config.encoder, FileConfig::default().encoder);
    }
}
