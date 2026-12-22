use super::*;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

#[test]
fn t1963_camera_stop_uses_red_only_while_available() {
    let red = egui::Color32::from_rgb(145, 61, 61);
    for theme in [egui::Theme::Light, egui::Theme::Dark] {
        for (state, expected) in [
            (CameraState::Streaming, true),
            (CameraState::Starting, true),
            (CameraState::Stopping, true),
            (CameraState::Stopped, false),
        ] {
            let context = egui::Context::default();
            context.set_theme(theme);
            let output = context.run(Default::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    Panel::default().buttons(ui, &CameraProfile::default(), &state);
                });
            });
            assert_eq!(
                output.shapes.iter().any(
                    |shape| matches!(&shape.shape, egui::Shape::Rect(rect) if rect.fill == red)
                ),
                expected,
                "{theme:?} {state:?}"
            );
        }
    }
}

struct Backend {
    mode: Rc<Cell<u8>>,
    updates: Rc<Cell<usize>>,
    last: Rc<RefCell<Option<CameraProfile>>>,
}
impl Panel {
    pub(crate) fn attach_statistics_fixture(&mut self, identity: Identity) {
        self.backend = Some(Box::new(Backend {
            mode: Rc::new(Cell::new(3)),
            updates: Default::default(),
            last: Default::default(),
        }));
        self.owner.admit(
            Some(identity),
            blent_config::media_start::Start::acknowledged(),
        );
    }
}
impl CameraBackend for Backend {
    fn close(self: Box<Self>) -> blent_config::retirement::Fence {
        blent_config::retirement::Fence::Complete
    }
    fn start(&self, _: CameraProfile) -> blent_config::camera::BackendResult {
        panic!("live edit restarted camera")
    }
    fn stop(&self) {
        panic!("live edit stopped camera")
    }
    fn state(&self) -> CameraState {
        CameraState::Streaming
    }
    fn set_preview_wake(&self, _: Option<blent_config::camera::PreviewWake>) {}
    fn statistics(&self) -> Option<blent_config::camera::CameraStatistics> {
        Some(statistics::sample())
    }
    fn preview(&self) -> Option<std::sync::Arc<blent_config::camera::CameraPreview>> {
        None
    }
    fn adjust(&self, profile: &CameraProfile) -> blent_config::camera::AdjustmentResult {
        profile.validate()?;
        self.updates.set(self.updates.get() + 1);
        self.last.replace(Some(profile.clone()));
        Ok(blent_config::camera::adjustments::Status {
            capabilities: None,
            geometry: Some(blent_config::camera::geometry::Geometry {
                capture: (640, 360),
                output: (800, 450),
            }),
            pending: self.mode.get() == 0,
            restart_required: self.mode.get() == 1,
            error: (self.mode.get() == 2).then(|| "Unsupported control".into()),
        })
    }
}
#[test]
fn t1467_live_render_updates_without_restart_and_surfaces_each_outcome() {
    let updates = Rc::new(Cell::new(0));
    let mode = Rc::new(Cell::new(0));
    let mut panel = Panel {
        backend: Some(Box::new(Backend {
            mode: mode.clone(),
            updates: updates.clone(),
            last: Default::default(),
        })),
        ..Default::default()
    };
    let context = egui::Context::default();
    context.enable_accesskit();
    let mut profile = CameraProfile::default();
    for value in 0..4 {
        mode.set(value);
        if value == 3 {
            profile.shadow_strength = 101;
        }
        let output = context.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| panel.live_adjustments(ui, &profile));
        });
        assert!(!output.shapes.is_empty());
        assert_renderable_geometry(&context, &output.shapes, value != 3);
        let nodes = output.platform_output.accesskit_update.unwrap().nodes;
        let geometry = nodes
            .iter()
            .any(|(_, node)| node.value() == Some("Tablet capture 640 × 360, output 800 × 450"));
        assert_eq!(geometry, value != 3, "T1830 admitted camera geometry");
    }
    assert_eq!(updates.get(), 3);
    // Explicitly release fixture; no resource or native callback was admitted.
    panel.backend.take();
}

fn assert_renderable_geometry(
    context: &egui::Context,
    shapes: &[egui::epaint::ClippedShape],
    expected: bool,
) {
    let geometry = shapes.iter().find_map(|shape| match &shape.shape {
        egui::Shape::Text(text) if text.galley.text().starts_with("Tablet capture ") => {
            Some(&text.galley)
        }
        _ => None,
    });
    assert_eq!(
        geometry.is_some(),
        expected,
        "T2886 painted camera geometry"
    );
    if let Some(galley) = geometry {
        context.fonts(|fonts| {
            for section in &galley.job.sections {
                let text = &galley.text()[section.byte_range.clone()];
                assert!(
                    fonts.has_glyphs(&section.format.font_id, text),
                    "T2886 missing glyph in {text:?}"
                );
            }
        });
    }
}

/// T2885: automatic tuning briefly sets `pending`. Its progress line must not
/// move the preview and the controls below the status lines.
#[test]
fn t2885_adjustment_progress_keeps_the_preview_in_place() {
    let mode = Rc::new(Cell::new(3));
    let mut panel = Panel {
        backend: Some(Box::new(Backend {
            mode: mode.clone(),
            updates: Default::default(),
            last: Default::default(),
        })),
        ..Default::default()
    };
    let context = egui::Context::default();
    let profile = CameraProfile::default();
    let preview_top = |panel: &mut Panel| {
        let mut top = f32::NAN;
        let _ = context.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                panel.live_adjustments(ui, &profile);
                top = ui.label("Preview").rect.top();
            });
        });
        top
    };
    let settled = preview_top(&mut panel);
    mode.set(0);
    assert_eq!(
        preview_top(&mut panel),
        settled,
        "T2885: pending moved the preview"
    );
    mode.set(3);
    assert_eq!(
        preview_top(&mut panel),
        settled,
        "T2885: settling moved the preview"
    );
    // Explicitly release fixture; no resource or native callback was admitted.
    panel.backend.take();
}

#[test]
fn t1964_discard_restores_camera_while_its_tab_is_hidden() {
    for mode in [1, 2] {
        discard_hidden_camera(mode);
    }
}

fn discard_hidden_camera(mode: u8) {
    use crate::tests::{click_settings_text, settings_test_app, window_test_frame};
    let (_root, mut app) = settings_test_app(crate::Tab::Camera);
    let context = egui::Context::default();
    let last = Rc::new(RefCell::new(None));
    app.camera.backend = Some(Box::new(Backend {
        mode: Rc::new(Cell::new(mode)),
        updates: Default::default(),
        last: last.clone(),
    }));
    let admitted = blent_config::tablets::Identity::Adb("admitted-camera".into());
    app.camera.owner.admit(
        Some(admitted.clone()),
        blent_config::media_start::Start::acknowledged(),
    );
    let saved_mirror = app.draft.saved.camera.options.mirror;
    app.draft.edited.camera.options.mirror = !saved_mirror;
    window_test_frame(&mut app, &context, Vec::new());
    assert_eq!(last.borrow().as_ref().unwrap().mirror, !saved_mirror);
    app.tab = crate::Tab::Video;
    click_settings_text(&mut app, &context, "Discard", window_test_frame);
    assert!(app.tab == crate::Tab::Video);
    let restored = last.take().unwrap();
    assert_eq!(restored.serial.as_deref(), Some("admitted-camera"));
    assert_eq!(restored.mirror, saved_mirror);
    assert_eq!(app.camera.target(), Some(&admitted));
    assert_eq!(
        app.message
            .contains("Camera settings could not be restored: Unsupported control"),
        mode == 2
    );
}

fn target_controller() -> (
    blent::camera_control::Controller,
    blent::control_workers::WorkerPool,
    std::sync::mpsc::Receiver<CameraProfile>,
) {
    let pool = blent::control_workers::WorkerPool::new(1).unwrap();
    let (sent, received) = std::sync::mpsc::channel();
    let controller = blent::camera_control::Controller::with_pool(
        pool.clone(),
        move |profile, mut stop, report| {
            report.update(CameraState::Streaming);
            sent.send(profile).unwrap();
            async move {
                blent::camera_control::cancelled(&mut stop).await;
                Ok(())
            }
        },
    )
    .unwrap();
    (controller, pool, received)
}

#[test]
fn t1548_overview_target_survives_live_adjustment_and_camera_tab_restart() {
    use crate::tests::{click_settings_text, settings_test_app, window_test_frame};
    use blent_config::tablets::Identity;
    use std::time::Duration;
    for selected in [
        Identity::Adb("T1548-tablet".into()),
        Identity::UsbPeer(
            blent_config::connection::pairing::PeerId::parse("ab".repeat(32)).unwrap(),
        ),
    ] {
        let (_root, mut app) = settings_test_app(crate::Tab::Camera);
        let (controller, pool, received) = target_controller();
        app.camera.backend = Some(Box::new(controller));
        let profile = app.draft.edited.camera.options.clone();
        app.camera.start_for(&selected, &profile);
        let admitted = received.recv_timeout(Duration::from_secs(2)).unwrap();
        app.draft.edited.camera.options.mirror = !profile.mirror;
        let context = egui::Context::default();
        let text = window_test_frame(&mut app, &context, Vec::new());
        let adjusted = text
            .iter()
            .any(|(label, _)| label == "Applying camera adjustments…");
        click_settings_text(&mut app, &context, "Restart camera", window_test_frame);
        let restarted = received.recv_timeout(Duration::from_secs(2));
        app.camera.stop();
        while pool.active() != 0 {
            std::thread::yield_now();
        }
        assert!(
            adjusted,
            "T1548 admitted target was lost during live adjustment: {text:?}"
        );
        let restarted = restarted.expect("T1548 camera-tab restart was rejected");
        assert_eq!(restarted.target().unwrap(), admitted.target().unwrap());
        assert_eq!(restarted.mirror, !profile.mirror);
        assert_eq!(
            app.draft.edited.camera.options.target().unwrap(),
            profile.target().unwrap()
        );
    }
}

#[test]
fn t2909_another_tablets_live_measurements_stay_private() {
    let mut panel = Panel::default();
    panel.attach_statistics_fixture(Identity::Adb("first".into()));
    let second = Identity::Adb("second".into());
    let output = egui::Context::default().run(Default::default(), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| panel.device_statistics(ui, &second));
    });
    let mut labels = Vec::new();
    for shape in output.shapes {
        crate::test_shapes::collect_text_rects(&shape.shape, &mut labels);
    }
    assert_eq!(labels.len(), 1);
    assert_eq!(labels[0].0, "The camera is in use by another tablet.");
}

#[test]
fn t2785_expanded_statistics_render_disconnected_and_active_measurements() {
    let backend = Backend {
        mode: Default::default(),
        updates: Default::default(),
        last: Default::default(),
    };
    let context = egui::Context::default();
    context.memory_mut(|m| m.set_everything_is_visible(true));
    for (source, expected) in [
        (None, "No connected camera"),
        (Some(&backend as &dyn CameraBackend), "29.5 FPS"),
    ] {
        let output = context.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| statistics::show(ui, source));
        });
        assert!(output.shapes.iter().any(
            |s| matches!(&s.shape,egui::Shape::Text(t) if t.galley.text().contains(expected))
        ));
    }
}
