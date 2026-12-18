//! Stream configuration and geometry policy behind the control connection.
use crate::media::EncoderSettings;
use tokio::sync::watch;
use tracing::{info, warn};

/// Commands accepted from an authenticated controller. Persistence and channel
/// policy stay in the adapter, not in the wire dispatcher.
pub(super) trait SettingsSink: Sync {
    fn resolution_policy(&self) -> crate::persistence_port::Reply<'_>;
    fn resolution(&self, pixels: (u32, u32), millimetres: (u32, u32), auto_resolution: bool);
    fn configure(&self, bitrate: Option<u32>, fps: Option<u32>, encoder: Option<String>);
    fn mode(&self, pen_only: bool);
    fn decoders(&self, capabilities: crate::media::DecoderCapabilities);
}

struct SettingsRejection {
    operation: &'static str,
    reason: String,
    requested: Option<serde_json::Value>,
}

pub(super) struct SessionSettings<'a> {
    settings: &'a Option<watch::Sender<EncoderSettings>>,
    mode: &'a watch::Sender<bool>,
    devices: blent_config::InputDevices,
    fixed_mode: Option<bool>,
    rejection: std::sync::Mutex<Option<SettingsRejection>>,
}

impl<'a> SessionSettings<'a> {
    pub(super) fn new(
        settings: &'a Option<watch::Sender<EncoderSettings>>,
        mode: &'a watch::Sender<bool>,
        devices: blent_config::InputDevices,
    ) -> Self {
        Self {
            settings,
            mode,
            devices,
            fixed_mode: None,
            rejection: Default::default(),
        }
    }
}

impl SessionSettings<'_> {
    pub(super) fn with_fixed_mode(mut self, mode: Option<bool>) -> Self {
        self.fixed_mode = mode;
        self
    }

    pub(super) fn rejection_reply(&self) -> Option<String> {
        let rejected = self.rejection.lock().unwrap().take()?;
        let current = self.settings.as_ref()?.borrow();
        let mut reply = serde_json::json!({
            "status": "settings_rejected", "operation": rejected.operation, "error": rejected.reason,
            "fps": current.geometry.fps, "bitrate": current.bitrate,
        });
        if let Some(requested) = rejected.requested {
            reply["requested"] = requested;
        }
        Some(reply.to_string())
    }
    pub(super) fn sender(&self) -> Option<watch::Sender<EncoderSettings>> {
        self.settings.clone()
    }
    pub(super) fn forget_decoders(&self) {
        if let Some(tx) = self.settings {
            tx.send_modify(EncoderSettings::clear_decoders);
        }
    }
}

impl SettingsSink for SessionSettings<'_> {
    fn resolution_policy(&self) -> crate::persistence_port::Reply<'_> {
        use crate::persistence_port::AsyncSnapshots;
        Box::pin(async {
            let store =
                crate::config_jobs::Store::new(blent_config::storage::ConfigStore::default())?;
            store.snapshot().await
        })
    }

    fn resolution(&self, pixels: (u32, u32), millimetres: (u32, u32), auto_resolution: bool) {
        let rejection =
            apply_tablet_resolution(self.settings, pixels, millimetres, auto_resolution);
        *self.rejection.lock().unwrap() = rejection.map(|reason| SettingsRejection {
            operation: "resolution",
            reason,
            requested: None,
        });
    }
    fn configure(&self, bitrate: Option<u32>, fps: Option<u32>, encoder: Option<String>) {
        let requested = serde_json::json!({ "bitrate": bitrate, "fps": fps, "encoder": encoder });
        let rejection = apply_tablet_config(self.settings, bitrate, fps, encoder);
        *self.rejection.lock().unwrap() = rejection.map(|reason| SettingsRejection {
            operation: "config",
            reason,
            requested: Some(requested),
        });
    }
    fn decoders(&self, capabilities: crate::media::DecoderCapabilities) {
        let Some(tx) = self.settings else {
            return;
        };
        if !capabilities.valid() {
            return;
        }
        tx.send_if_modified(|settings| {
            let Some(scope) = settings.decoder_scope() else {
                return false;
            };
            let (width, height) = settings.video_dimensions();
            if !capabilities.matches(&scope, width, height, settings.geometry.fps) {
                return false;
            }
            if settings.decoders.as_ref() == Some(&capabilities) {
                return false;
            }
            settings.decoders = Some(capabilities);
            true
        });
    }
    fn mode(&self, pen_only: bool) {
        if self.fixed_mode.is_some_and(|fixed| fixed != pen_only) {
            *self.rejection.lock().unwrap() = Some(SettingsRejection {
                operation: "mode",
                reason: "Display mode unavailable".into(),
                requested: None,
            });
            return;
        }
        apply_tablet_mode(self.mode, pen_only, self.devices);
    }
}

pub(super) fn physical_dimensions(width: u32, height: u32) -> (u32, u32) {
    // Reject nonsense physical sizes instead of baking an absurd DPI into EDID.
    if (50..=1000).contains(&width) && (50..=1000).contains(&height) {
        (width, height)
    } else {
        (
            blent_config::display::DEFAULT_WIDTH_MM,
            blent_config::display::DEFAULT_HEIGHT_MM,
        )
    }
}

pub(super) fn apply_tablet_resolution(
    settings_tx: &Option<watch::Sender<EncoderSettings>>,
    pixels: (u32, u32),
    millimetres: (u32, u32),
    auto_resolution: bool,
) -> Option<String> {
    info!(
        "Tablet reports native resolution: {}x{} ({}x{} mm)",
        pixels.0, pixels.1, millimetres.0, millimetres.1
    );
    let tx = settings_tx.as_ref()?;
    let mut rejection = None;
    tx.send_if_modified(|current| {
        let Some(new) = negotiated_geometry(current, pixels, millimetres, auto_resolution) else {
            rejection = Some(
                "Unsupported display resolution/FPS combination; current settings retained".into(),
            );
            return false;
        };
        replace_if_changed(current, new)
    });
    rejection
}

pub fn negotiated_geometry(
    current: &EncoderSettings,
    pixels: (u32, u32),
    millimetres: (u32, u32),
    auto_resolution: bool,
) -> Option<EncoderSettings> {
    if pixels.0 == 0 || pixels.1 == 0 {
        warn!("Ignoring empty native resolution {}x{}", pixels.0, pixels.1);
        return None;
    }
    let selected = if auto_resolution {
        pixels
    } else {
        (current.geometry.width, current.geometry.height)
    };
    if !(crate::config::MIN_DISPLAY_WIDTH..=crate::config::MAX_DIMENSION).contains(&selected.0)
        || !(crate::config::MIN_DISPLAY_HEIGHT..=crate::config::MAX_DIMENSION).contains(&selected.1)
    {
        warn!(
            "Ignoring unsupported capture resolution {}x{}",
            selected.0, selected.1
        );
        return None;
    }
    let refresh = match blent_config::display::compatible_refresh(
        selected.0,
        selected.1,
        current.geometry.fps,
    ) {
        Ok(refresh) => refresh,
        Err(error) => {
            warn!("Ignoring unsupported display mode: {error}");
            return None;
        }
    };
    let mut settings = current.clone();
    settings.geometry.fps = refresh;
    (settings.geometry.width, settings.geometry.height) = selected;
    (settings.geometry.width_mm, settings.geometry.height_mm) =
        physical_dimensions(millimetres.0, millimetres.1);
    settings.geometry_ready = true;
    Some(settings)
}

pub(super) fn apply_tablet_config(
    settings_tx: &Option<watch::Sender<EncoderSettings>>,
    bitrate: Option<u32>,
    fps: Option<u32>,
    encoder: Option<String>,
) -> Option<String> {
    let Some(tx) = settings_tx else {
        warn!("Received config from tablet but live settings are disabled");
        return None;
    };
    // Normalize before locking: logging must not open a read/modify/write gap.
    let bitrate = bitrate.map(clamp_bitrate);
    let fps = fps.map(|f| f.clamp(crate::config::MIN_FPS, crate::config::MAX_FPS));
    let encoder = encoder.filter(|e| match crate::config::validate_encoder_for_build(e) {
        Ok(()) => true,
        Err(error) => {
            warn!("Ignoring unsupported encoder from tablet: {e}: {error}");
            false
        }
    });
    let mut rejection = None;
    let changed = tx.send_if_modified(|current| {
        let mut new = current.clone();
        new.bitrate = bitrate.unwrap_or(current.bitrate);
        new.geometry.fps = fps.unwrap_or(current.geometry.fps);
        new.encoder = encoder.unwrap_or_else(|| current.encoder.clone());
        if let Err(error) = blent_config::display::pixel_clock_10khz(
            new.geometry.width,
            new.geometry.height,
            new.geometry.fps,
        ) {
            rejection = Some(error.to_string());
            return false;
        }
        replace_if_changed(current, new)
    });
    if changed {
        log_settings(tx);
    }
    rejection
}

fn log_settings(tx: &watch::Sender<EncoderSettings>) {
    let current = tx.borrow().clone();
    info!(
        "Live settings after tablet update: encoder={} {}kbps @{}fps",
        current.encoder, current.bitrate, current.geometry.fps
    );
}

fn clamp_bitrate(requested: u32) -> u32 {
    let clamped = requested.clamp(
        crate::config::MIN_BITRATE_KBPS,
        crate::config::MAX_BITRATE_KBPS,
    );
    if clamped != requested {
        warn!(
            "Tablet asked for {} kbps — clamped to {}",
            requested, clamped
        );
    }
    clamped
}

fn replace_if_changed(current: &mut EncoderSettings, mut new: EncoderSettings) -> bool {
    if *current == new {
        return false;
    }
    if current.video_dimensions() != new.video_dimensions()
        || current.geometry.fps != new.geometry.fps
    {
        new.clear_decoders();
    }
    *current = new;
    true
}

pub(super) fn apply_tablet_mode(
    mode_tx: &watch::Sender<bool>,
    pen_only: bool,
    devices: blent_config::InputDevices,
) {
    // Only publish a real change. A watch send always wakes every
    // follower, so re-sending the current mode would tear the virtual
    // display down and back up for nothing.
    if *mode_tx.borrow() == pen_only {
        return;
    }
    // Pen-only mode with no pen device would tear the display down
    // and then drop every stroke: a blank tablet. The app's switch
    // follows the mode the daemon reports, so it simply stays off.
    if devices.missing_required_pen(pen_only) {
        warn!("Tablet asked for pen-only mode, but input_pen is off in config.toml — ignored");
        return;
    }
    info!(
        "Tablet switched to {}",
        if pen_only {
            "pen-only mode"
        } else {
            "second-screen mode"
        }
    );
    let _ = mode_tx.send(pen_only);
}

#[cfg(test)]
mod coverage_tests {
    use super::*;

    #[test]
    fn t497_mode_adapter_preserves_dependencies_and_avoids_duplicate_wakeups() {
        let (mode, mut receiver) = watch::channel(false);
        let no_settings = None;
        let disabled = SessionSettings::new(&no_settings, &mode, blent_config::InputDevices::NONE);
        disabled.mode(true);
        assert!(!*receiver.borrow());
        assert!(!receiver.has_changed().unwrap());
        let enabled = SessionSettings::new(
            &no_settings,
            &mode,
            blent_config::InputDevices {
                pen: true,
                ..blent_config::InputDevices::NONE
            },
        );
        enabled.mode(true);
        assert!(*receiver.borrow_and_update());
        enabled.mode(true);
        assert!(!receiver.has_changed().unwrap());
        enabled.mode(false);
        assert!(!*receiver.borrow_and_update());
        enabled.mode(false);
        assert!(!receiver.has_changed().unwrap());
    }

    #[test]
    fn t497_resolution_adapter_reports_rejection_and_clears_it_after_valid_input() {
        let initial = EncoderSettings {
            encoder: "libx264".into(),
            geometry: crate::media::CaptureGeometry {
                fps: 60,
                width: 1280,
                height: 800,
                width_mm: 310,
                height_mm: 194,
                stream_scale: 1,
            },
            bitrate: 20_000,
            quality: 18,
            geometry_ready: true,
            decoders: None,
            decoder_epoch: 0,
            selection: None,
        };
        let (tx, mut updates) = watch::channel(initial);
        let settings = Some(tx);
        let (mode, _rx) = watch::channel(false);
        let adapter = SessionSettings::new(
            &settings,
            &mode,
            blent_config::InputDevices {
                pen: true,
                ..blent_config::InputDevices::NONE
            },
        );
        for pixels in [(0, 0), (u32::MAX, u32::MAX), (1, 480)] {
            adapter.resolution(pixels, (0, u32::MAX), true);
            let reply: serde_json::Value =
                serde_json::from_str(&adapter.rejection_reply().unwrap()).unwrap();
            assert_eq!(reply["status"], "settings_rejected");
            assert_eq!(reply["operation"], "resolution");
            assert!(reply.get("requested").is_none());
            assert!(!updates.has_changed().unwrap());
        }
        adapter.resolution((640, 480), (220, 138), true);
        assert!(adapter.rejection_reply().is_none());
        let current = updates.borrow_and_update().clone();
        assert_eq!(
            (current.geometry.width, current.geometry.height),
            (640, 480)
        );
        assert_eq!(
            (current.geometry.width_mm, current.geometry.height_mm),
            (220, 138)
        );
        adapter.resolution((640, 480), (220, 138), true);
        assert!(!updates.has_changed().unwrap());
    }
}

#[cfg(test)]
mod persistence_contract_tests {
    use super::*;

    #[tokio::test]
    async fn t824_native_resolution_preference_reads_current_store() {
        const NAME: &str = "input::settings::persistence_contract_tests::t824_native_resolution_preference_reads_current_store";
        if std::env::var_os("BLENT_T824_SETTINGS_CHILD").is_some() {
            let none = None;
            let (mode, _) = watch::channel(false);
            let adapter = SessionSettings::new(&none, &mode, blent_config::InputDevices::NONE);
            let store = blent_config::storage::ConfigStore::default();
            for enabled in [false, true, false] {
                store
                    .update(|config| {
                        config.auto_resolution = enabled;
                        Ok(())
                    })
                    .unwrap();
                assert_eq!(
                    adapter.resolution_policy().await.unwrap().auto_resolution,
                    enabled,
                    "T824: preference was cached or read from another location"
                );
            }
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", NAME, "--nocapture"])
            .env("BLENT_T824_SETTINGS_CHILD", "1")
            .env("XDG_CONFIG_HOME", root.path())
            .env("HOME", root.path())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
