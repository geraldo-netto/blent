//! T2857 explicit FPS calibration control and saved evidence for the next start.
use blent_config::camera::{
    calibration::{self, Configuration, Store},
    CameraProfile,
};
use eframe::egui;
use std::time::{Duration, Instant};

/// Saved evidence, reread at most every two seconds while the page is shown.
#[derive(Default)]
pub(super) struct Cache(Option<(Instant, Result<Store, String>)>);

impl Cache {
    fn store(
        &mut self,
        now: Instant,
        load: impl FnOnce() -> Result<Store, String>,
    ) -> &Result<Store, String> {
        let stale = self
            .0
            .as_ref()
            .is_none_or(|(read, _)| now.saturating_duration_since(*read) >= Duration::from_secs(2));
        if stale {
            self.0 = Some((now, load()));
        }
        &self.0.as_ref().expect("cached store").1
    }
}

pub(super) fn status(
    profile: &CameraProfile,
    store: &Result<Store, String>,
    now_unix: u64,
) -> String {
    if profile.fps <= calibration::BASELINE {
        return "Not needed at 30 FPS or less.".into();
    }
    let Some(configuration) = Configuration::of(profile) else {
        return "Select a tablet to calibrate rates above 30 FPS.".into();
    };
    let store = match store {
        Ok(store) => store,
        Err(error) => {
            return format!("Calibration file unreadable: {error}. Invitations stay at 30 FPS.")
        }
    };
    let Some(evidence) = store.find(&configuration) else {
        return "Not calibrated for this tablet, lens and size. Invitations stay at 30 FPS.".into();
    };
    let ceiling = store.ceiling(&configuration, now_unix, calibration::VERSION);
    let state = if evidence.current(now_unix, calibration::VERSION) {
        "current"
    } else {
        "stale"
    };
    format!(
        "{} · {state} · invitations up to {ceiling} FPS.",
        evidence.summary()
    )
}

/// True when the user asked for a calibration start of `profile`.
pub(super) fn show(
    ui: &mut egui::Ui,
    profile: &CameraProfile,
    enabled: bool,
    cache: &mut Cache,
) -> bool {
    ui.label("FPS calibration");
    let mut clicked = false;
    ui.vertical(|ui| {
        let ready = enabled
            && profile.fps > calibration::BASELINE
            && Configuration::of(profile).is_some();
        clicked = ui
            .add_enabled(ready, egui::Button::new(format!("Calibrate {} FPS", profile.fps)))
            .on_hover_text("Runs the camera at the requested rate for about 15 seconds, measures Camera2 capture, decoding and virtual-camera output, saves the result for this tablet, lens and size, then stops. Rates above 30 FPS need a passing result from this Blent version within 30 days.")
            .clicked();
        let store = cache.store(Instant::now(), || {
            calibration::path()
                .and_then(|path| Store::load(&path))
                .map_err(|error| format!("{error:#}"))
        });
        ui.label(egui::RichText::new(status(profile, store, calibration::now_unix())).weak().size(11.0));
    });
    ui.end_row();
    clicked
}

#[cfg(test)]
mod tests {
    use super::*;
    use blent_config::camera::calibration::Evidence;

    fn profile() -> CameraProfile {
        CameraProfile {
            serial: Some("FIXTURE01".into()),
            fps: 60,
            ..Default::default()
        }
    }

    fn evidence(failure: Option<&str>, measured_unix: u64) -> Evidence {
        Evidence {
            configuration: Configuration::of(&profile()).unwrap(),
            fps: 60,
            blent: calibration::VERSION.into(),
            measured_unix,
            capture_fps: 59.0,
            decoded_fps: 59.0,
            output_fps: 58.5,
            skipped: 0,
            pool_drops: 0,
            failure: failure.map(Into::into),
        }
    }

    #[test]
    fn t2857_status_names_missing_failed_stale_and_current_evidence() {
        let now = 2_000_000_000;
        let empty = Ok(Store::default());
        let low = CameraProfile {
            fps: 30,
            ..profile()
        };
        assert_eq!(status(&low, &empty, now), "Not needed at 30 FPS or less.");
        let automatic = CameraProfile {
            fps: 60,
            ..Default::default()
        };
        assert!(status(&automatic, &empty, now).starts_with("Select a tablet"));
        assert!(status(&profile(), &empty, now).starts_with("Not calibrated"));
        assert!(status(&profile(), &Err("bad".into()), now).contains("unreadable: bad"));
        for (saved, expected) in [
            (evidence(None, now), "60 FPS passed · capture 59.0 · decoded 59.0 · output 58.5 FPS · 0 skipped · current · invitations up to 60 FPS."),
            (evidence(Some("capture fell to 30.0 FPS, below 57.0"), now), "60 FPS failed: capture fell to 30.0 FPS, below 57.0 · capture 59.0 · decoded 59.0 · output 58.5 FPS · 0 skipped · current · invitations up to 30 FPS."),
            (evidence(None, 0), "60 FPS passed · capture 59.0 · decoded 59.0 · output 58.5 FPS · 0 skipped · stale · invitations up to 30 FPS."),
        ] {
            let mut store = Store::default();
            store.record(saved);
            assert_eq!(status(&profile(), &Ok(store), now), expected);
        }
    }

    #[test]
    fn t2857_cache_rereads_after_two_seconds_and_keeps_errors_visible() {
        let mut cache = Cache::default();
        let start = Instant::now();
        let mut reads = 0;
        for (offset, expected) in [(0, 1), (1_999, 1), (2_000, 2)] {
            cache.store(start + Duration::from_millis(offset), || {
                reads += 1;
                Err(format!("read {reads}"))
            });
            assert_eq!(reads, expected);
        }
        assert_eq!(
            cache.store(start, || unreachable!()).as_ref().unwrap_err(),
            "read 2"
        );
    }

    /// Render once with `events`; returns whether the button was clicked and the button centre.
    fn frame(
        context: &egui::Context,
        candidate: &CameraProfile,
        enabled: bool,
        events: Vec<egui::Event>,
    ) -> (bool, Option<egui::Pos2>) {
        let mut cache = Cache::default();
        let mut clicked = false;
        let output = context.run(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |context| {
                egui::CentralPanel::default().show(context, |ui| {
                    egui::Grid::new("calibration-test").show(ui, |ui| {
                        clicked = show(ui, candidate, enabled, &mut cache);
                    });
                });
            },
        );
        let mut text = Vec::new();
        for shape in output.shapes {
            crate::test_shapes::collect_text_rects(&shape.shape, &mut text);
        }
        let button = text
            .iter()
            .find(|(label, _)| label.starts_with("Calibrate "))
            .map(|(_, rect)| rect.center());
        (clicked, button)
    }

    fn click(context: &egui::Context, candidate: &CameraProfile, enabled: bool) -> bool {
        let (idle, button) = frame(context, candidate, enabled, Vec::new());
        assert!(!idle);
        let pos = button.unwrap();
        [true, false].into_iter().any(|pressed| {
            let event = egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            frame(
                context,
                candidate,
                enabled,
                vec![egui::Event::PointerMoved(pos), event],
            )
            .0
        })
    }

    #[test]
    fn t2857_button_requires_a_rate_above_thirty_a_tablet_and_an_idle_camera() {
        let context = egui::Context::default();
        let low = CameraProfile {
            fps: 30,
            ..profile()
        };
        let automatic = CameraProfile {
            fps: 60,
            ..Default::default()
        };
        assert!(click(&context, &profile(), true));
        assert!(
            !click(&context, &profile(), false),
            "an active camera cannot calibrate"
        );
        assert!(!click(&context, &low, true));
        assert!(!click(&context, &automatic, true));
    }
}
