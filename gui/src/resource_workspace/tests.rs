use super::*;
mod media_identity;
use crate::tests::{click_settings_text, settings_test_app, sized_window_frame, window_test_frame};
use blent_config::{
    audio::{AudioController, AudioOptions, AudioStatus},
    camera::{CameraBackend, CameraProfile, CameraState},
    display_control::{Assignment, Lease, Phase, Snapshot},
};
use std::sync::{Arc, Mutex};

struct Camera(
    Arc<Mutex<Vec<CameraProfile>>>,
    Mutex<Option<blent_config::media_start::Acknowledger>>,
);
impl CameraBackend for Camera {
    fn adjust(
        &self,
        _: &blent_config::camera::CameraProfile,
    ) -> blent_config::camera::AdjustmentResult {
        Ok(Default::default())
    }
    fn start(&self, options: CameraProfile) -> blent_config::camera::BackendResult {
        self.0.lock().unwrap().push(options);
        let (start, acknowledger) = blent_config::media_start::Start::pending();
        *self.1.lock().unwrap() = Some(acknowledger);
        Ok(start)
    }
    fn stop(&self) {
        self.1.lock().unwrap().take();
    }
    fn state(&self) -> CameraState {
        CameraState::Stopped
    }
    fn close(self: Box<Self>) -> blent_config::retirement::Fence {
        blent_config::retirement::Fence::Complete
    }
    fn set_preview_wake(&self, _: Option<blent_config::camera::PreviewWake>) {}
    fn statistics(&self) -> Option<blent_config::camera::CameraStatistics> {
        None
    }
    fn preview(&self) -> Option<Arc<blent_config::camera::CameraPreview>> {
        None
    }
}
struct Audio(
    Arc<Mutex<Vec<AudioOptions>>>,
    Mutex<Option<blent_config::media_start::Acknowledger>>,
);
impl AudioController for Audio {
    fn start(&self, options: AudioOptions) -> blent_config::camera::BackendResult {
        self.0.lock().unwrap().push(options);
        let (start, acknowledger) = blent_config::media_start::Start::pending();
        *self.1.lock().unwrap() = Some(acknowledger);
        Ok(start)
    }
    fn stop(&self) {
        self.1.lock().unwrap().take();
    }
    fn status(&self) -> AudioStatus {
        AudioStatus::default()
    }
    fn close(self: Box<Self>) -> blent_config::retirement::Fence {
        blent_config::retirement::Fence::Complete
    }
}

fn devices() -> Vec<Device> {
    ["first", "second"]
        .into_iter()
        .map(|serial| {
            Device::new(
                Identity::Adb(serial.into()),
                format!("Tablet {serial}"),
                Presence::Connected,
                true,
            )
            .unwrap()
        })
        .collect()
}

#[test]
fn t1273_media_only_catalog_entries_are_never_display_assignments() {
    let (_root, mut app) = settings_test_app(Tab::Settings);
    let context = egui::Context::default();
    let media = Device::new(
        Identity::Adb("media-only".into()),
        "Media only".into(),
        Presence::Available,
        false,
    )
    .unwrap();
    let assigned = devices();
    let mut catalog = vec![media.clone()];
    catalog.extend(assigned);
    crate::tests::settings_test_frame(&mut app, &context, vec![], |_, ui| {
        ui.vertical(|ui| crate::overview::assignments(ui, &catalog));
    });
    let labels = crate::tests::settings_test_frame(&mut app, &context, vec![], |_, ui| {
        ui.vertical(|ui| crate::overview::assignments(ui, &catalog));
    });
    assert!(labels.iter().any(|(text, _)| text == "Tablet first"));
    assert!(!labels.iter().any(|(text, _)| text == "Media only"));
    let labels = crate::tests::settings_test_frame(&mut app, &context, vec![], |_, ui| {
        ui.vertical(|ui| crate::overview::assignments(ui, std::slice::from_ref(&media)));
    });
    assert!(labels
        .iter()
        .any(|(text, _)| text == "No display assignments"));
}

fn display() -> Snapshot {
    Snapshot {
        owner: "a".repeat(64),
        assignments: vec![Assignment {
            target: blent_config::tablets::Identity::Adb("first".into()),
            lease: Lease {
                slot: 0,
                generation: 1,
            },
            phase: Phase::Assigned,
            tablet_resolution: None,
        }],
    }
}

#[test]
fn t1273_display_owner_stays_visible_without_adb_inventory() {
    let (_root, mut app) = settings_test_app(Tab::Overview);
    let status = Status {
        display: Some(Arc::new(display())),
        ..Default::default()
    };
    let devices = app.workspace_devices(&Arc::new(status.clone()));
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0].identity(), &Identity::Adb("first".into()));
    assert!(devices[0].display_assigned());
    assert_eq!(devices[0].presence(), Presence::Unknown);
    let mut invalid = display();
    invalid.owner.clear();
    let mut catalog = Catalog::new(1).unwrap();
    assert!(add_display_devices(&mut catalog, &invalid).is_err());
    assert!(catalog.devices().is_empty());
    let mut full = Catalog::new(1).unwrap();
    full.insert(devices[0].clone()).unwrap();
    let mut other = display();
    other.assignments[0].target = blent_config::tablets::Identity::Adb("second".into());
    assert!(add_display_devices(&mut full, &other).is_err());
    assert_eq!(full.devices().len(), 1);
    let status = Status {
        display: Some(Arc::new(invalid)),
        ..Default::default()
    };
    assert!(app.workspace_devices(&Arc::new(status.clone())).is_empty());
    assert!(app.message.contains("invalid display owner"));
    assert!(app.feedback_area == crate::FeedbackArea::Display);
}

#[test]
fn t1273_tablet_workspace_retains_drafts_and_stops_only_selected_resource() {
    let (_root, mut app) = settings_test_app(Tab::Overview);
    let camera = Arc::new(Mutex::new(Vec::new()));
    let audio = Arc::new(Mutex::new(Vec::new()));
    app.camera.backend = Some(Box::new(Camera(camera.clone(), Mutex::new(None))));
    app.microphone.backend = Some(Box::new(Audio(audio.clone(), Mutex::new(None))));
    app.speakers.backend = Some(Box::new(Audio(audio.clone(), Mutex::new(None))));
    {
        let mut guard = app.status.lock().unwrap();
        let status = std::sync::Arc::make_mut(&mut guard);
        status.tablets = devices().into();
        status.display = Some(Arc::new(display()));
    }
    let draft = app.draft.edited.clone();
    let context = egui::Context::default();
    click_settings_text(&mut app, &context, "Start camera", window_test_frame);
    click_settings_text(&mut app, &context, "Start microphone", window_test_frame);
    click_settings_text(&mut app, &context, "Start speakers", window_test_frame);
    assert_eq!(camera.lock().unwrap()[0].serial.as_deref(), Some("first"));
    assert!(audio
        .lock()
        .unwrap()
        .iter()
        .all(|options| options.serial.as_deref() == Some("first")));
    assert_eq!(audio.lock().unwrap().len(), 2);
    assert_eq!(app.workspace_devices(&Arc::default()).len(), 1);
    app.selected = Some(Identity::Adb("second".into()));
    let status = app.status.lock().unwrap().clone();
    assert_eq!(
        app.camera.view(app.selected.as_ref().unwrap()),
        ResourceView::Elsewhere(Activity::Starting)
    );
    app.selected = Some(Identity::Adb("first".into()));
    click_settings_text(&mut app, &context, "Stop camera", window_test_frame);
    assert!(app.camera.backend.is_none());
    assert!(app.microphone.backend.is_some());
    assert!(app.speakers.backend.is_some());
    assert_eq!(app.draft.edited, draft);
    assert_eq!(app.status.lock().unwrap().display, status.display);
    assert!(!app.busy());
    app.resource_action(
        &status,
        &Identity::Adb("first".into()),
        Resource::Microphone,
        Action::Stop,
    );
    assert!(app.microphone.backend.is_none());
    assert!(app.speakers.backend.is_some());
    app.resource_action(
        &status,
        &Identity::Adb("first".into()),
        Resource::Speakers,
        Action::Stop,
    );
    assert!(app.speakers.backend.is_none());
}

#[test]
fn t1273_pointer_gesture_cannot_cross_tablet_selection() {
    let (_root, mut app) = settings_test_app(Tab::Overview);
    let starts = Arc::new(Mutex::new(Vec::new()));
    app.camera.backend = Some(Box::new(Camera(starts.clone(), Mutex::new(None))));
    std::sync::Arc::make_mut(&mut app.status.lock().unwrap()).tablets = devices().into();
    let context = egui::Context::default();
    window_test_frame(&mut app, &context, vec![]);
    let labels = window_test_frame(&mut app, &context, vec![]);
    let point = labels
        .iter()
        .find(|(text, _)| text == "Start camera")
        .unwrap()
        .1
        .center();
    for pressed in [true, false] {
        window_test_frame(
            &mut app,
            &context,
            vec![
                egui::Event::PointerMoved(point),
                egui::Event::PointerButton {
                    pos: point,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        app.selected = Some(Identity::Adb("second".into()));
    }
    assert!(
        starts.lock().unwrap().is_empty(),
        "T1273 old pointer gesture started a different tablet"
    );
}

#[test]
fn t1273_resource_helpers_preserve_exact_usb_and_adb_choices_and_all_states() {
    assert_eq!(presence(Presence::Connected), "Connected");
    assert_eq!(presence(Presence::Available), "Available to connect");
    assert_eq!(presence(Presence::Unknown), "Connection unconfirmed");
    let peer = blent_config::connection::pairing::PeerId::parse("b".repeat(64)).unwrap();
    let targets = [
        Identity::Adb("first".into()),
        Identity::UsbPeer(peer.clone()),
    ];
    for selected in &targets {
        assert_eq!(
            identity_key(selected).1,
            selected.adb_serial().unwrap_or(peer.as_str())
        );
        let mut serial = Some("old".into());
        let mut usb = Some("old".into());
        set_target(selected, &mut serial, &mut usb);
        assert_eq!(
            Identity::selection(serial.as_deref(), usb.as_deref())
                .unwrap()
                .as_ref(),
            Some(selected)
        );
        for adb in [false, true] {
            for usb in [false, true] {
                assert_eq!(
                    supports(Transports { adb, usb }, selected),
                    if selected.adb_serial().is_some() {
                        adb
                    } else {
                        usb
                    }
                );
            }
        }
    }
    assert_ne!(
        identity_key(&Identity::Adb(peer.as_str().into())),
        identity_key(&targets[1])
    );
    for value in [
        Activity::Unknown,
        Activity::Off,
        Activity::Starting,
        Activity::Waiting,
        Activity::InUse,
        Activity::Paused,
        Activity::Stopping,
        Activity::Failed,
    ] {
        assert!(!label(ResourceView::Here(value)).is_empty());
        assert!(label(ResourceView::Elsewhere(value)).contains("another tablet"));
    }
    assert!(!label(ResourceView::Unavailable).is_empty());
    assert!(!label(ResourceView::NotStarted).is_empty());
}

#[test]
fn t1273_display_projection_is_per_target_and_requires_current_owner_evidence() {
    let first = Identity::Adb("first".into());
    let second = Identity::Adb("second".into());
    let mut status = Status::default();
    assert_eq!(display_view(&status, &first), ResourceView::Unavailable);
    status.daemon_running = true;
    assert_eq!(
        display_view(&status, &first),
        ResourceView::Here(Activity::Unknown)
    );
    for (phase, activity) in [
        (Phase::Starting, Activity::Starting),
        (Phase::Assigned, Activity::InUse),
        (Phase::Stopping, Activity::Stopping),
    ] {
        let mut snapshot = display();
        snapshot.assignments[0].phase = phase;
        status.display = Some(Arc::new(snapshot));
        assert_eq!(display_view(&status, &first), ResourceView::Here(activity));
        assert_eq!(display_view(&status, &second), ResourceView::NotStarted);
    }
}

#[test]
fn t1273_workspace_selection_and_configuration_preserve_unrelated_settings() {
    let (_root, mut app) = settings_test_app(Tab::Overview);
    let status = Status {
        tablets: devices().into(),
        display: Some(Arc::new(display())),
        daemon_running: true,
        ..Default::default()
    };
    let catalog = app.workspace_devices(&Arc::new(status.clone()));
    app.reconcile_selection(&catalog);
    let first = app.selected.clone().unwrap();
    let draft = app.draft.edited.clone();
    for (resource, tab) in [
        (Resource::Display, Tab::Display),
        (Resource::Camera, Tab::Camera),
        (Resource::Microphone, Tab::Audio(AudioDirection::Microphone)),
        (Resource::Speakers, Tab::Audio(AudioDirection::Speakers)),
    ] {
        app.resource_action(&status, &first, resource, Action::Configure);
        assert!(app.tab == tab);
        assert_eq!(app.draft.edited, draft);
    }
    app.selected = Some(Identity::Adb("lost-tablet".into()));
    let catalog = app.workspace_devices(&Arc::default());
    assert_eq!(catalog[0].presence(), Presence::Unknown);
    assert_eq!(catalog[0].identity(), app.selected.as_ref().unwrap());
    assert_eq!(app.workspace_devices(&Arc::new(status.clone())).len(), 3);
}

#[test]
fn t1273_workspace_is_adaptive_without_save_controls_on_home() {
    for size in [
        egui::vec2(380.0, 360.0),
        egui::vec2(440.0, 760.0),
        egui::vec2(1040.0, 740.0),
    ] {
        let (_root, mut app) = settings_test_app(Tab::Overview);
        app.draft.edited = app.draft.saved.clone();
        std::sync::Arc::make_mut(&mut app.status.lock().unwrap()).tablets = devices().into();
        let context = egui::Context::default();
        sized_window_frame(&mut app, &context, vec![], size);
        let labels = sized_window_frame(&mut app, &context, vec![], size);
        assert!(!labels
            .iter()
            .any(|(text, _)| text.starts_with("Save") || text == "Discard"));
        for (text, rect) in &labels {
            assert!(rect.right() <= size.x, "T1273 clipped {text}: {rect:?}");
        }
        assert!(labels.iter().any(|(text, _)| text == "Display & input"));
    }
}

#[test]
fn t1273_resource_controls_expose_named_keyboard_actions() {
    let (_root, mut app) = settings_test_app(Tab::Overview);
    std::sync::Arc::make_mut(&mut app.status.lock().unwrap()).tablets = devices().into();
    let context = egui::Context::default();
    context.enable_accesskit();
    let output = context.run(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1040.0, 740.0),
            )),
            ..Default::default()
        },
        |context| app.show_window(context),
    );
    let tree = output.platform_output.accesskit_update.unwrap();
    for title in [
        "Tablet first",
        "Connect tablet",
        "Configure display & input",
        "Start camera",
        "Start microphone",
        "Start speakers",
    ] {
        let node = tree
            .nodes
            .iter()
            .map(|(_, node)| node)
            .find(|node| node.label() == Some(title))
            .unwrap();
        assert!(
            node.supports_action(egui::accesskit::Action::Focus),
            "T1273 unreachable {title}"
        );
        assert!(
            node.supports_action(egui::accesskit::Action::Click),
            "T1273 inactive {title}"
        );
    }
}

#[test]
fn t1273_connect_and_refresh_are_explicit_passive_workspace_actions() {
    let (_root, mut app) = settings_test_app(Tab::Overview);
    std::sync::Arc::make_mut(&mut app.status.lock().unwrap()).tablets = devices().into();
    let (observed, probes) = std::sync::mpsc::sync_channel(2);
    app._status_worker = Some(crate::status_worker::StatusWorker::start(
        move |force| {
            let _ = observed.send(force);
        },
        std::time::Duration::from_secs(60),
    ));
    assert!(probes.recv().unwrap());
    let context = egui::Context::default();
    window_test_frame(&mut app, &context, vec![]);
    click_settings_text(&mut app, &context, "Refresh tablets", window_test_frame);
    assert!(probes.recv().unwrap());
    click_settings_text(&mut app, &context, "Connect tablet", window_test_frame);
    assert!(app.tab == Tab::Connections);
    assert!(app.camera.backend.is_none());
    assert!(app.microphone.backend.is_none());
    assert!(app.speakers.backend.is_none());
    drop(app._status_worker.take());
    assert!(probes
        .recv_timeout(std::time::Duration::from_secs(1))
        .is_err());
}

// T1289: resize the same context in both directions, including maximized 4K.
#[test]
fn t1289_resource_grid_reflows_without_unbounded_card_widths() {
    let (_root, mut app) = settings_test_app(Tab::Overview);
    std::sync::Arc::make_mut(&mut app.status.lock().unwrap()).tablets = devices().into();
    let context = egui::Context::default();
    for (width, columns) in [
        (1040.0, 2),
        (3840.0, 4),
        (1920.0, 4),
        (380.0, 1),
        (1040.0, 2),
    ] {
        let size = egui::vec2(width, 1100.0);
        for _ in 0..3 {
            sized_window_frame(&mut app, &context, vec![], size);
        }
        let labels = sized_window_frame(&mut app, &context, vec![], size);
        let cards: Vec<_> = ["Display & input", "Camera", "Microphone", "Speakers"]
            .iter()
            .map(|name| labels.iter().find(|(text, _)| text == name).unwrap().1)
            .collect();
        let first_row = cards
            .iter()
            .filter(|rect| (rect.top() - cards[0].top()).abs() < 1.0)
            .count();
        assert_eq!(first_row, columns, "T1289 width {width}: {cards:?}");
        for pair in cards[..columns].windows(2) {
            assert!(
                pair[1].left() - pair[0].left() <= 500.0,
                "T1289 oversized cards: {cards:?}"
            );
        }
        // T1292: keep the first card anchored within the current navigation mode.
        let left = if width >= 860.0 { 245.0 } else { 25.0 };
        assert!(
            (cards[0].left() - left).abs() < 1.0,
            "T1292 shifted cards: {cards:?}"
        );
        assert!(labels.iter().all(|(_, rect)| rect.right() <= width));
    }
}

#[test]
fn t1295_invalid_projection_keeps_existing_owner_stoppable() {
    let (_root, mut app) = settings_test_app(Tab::Overview);
    let camera = Arc::new(Mutex::new(Vec::new()));
    app.camera.backend = Some(Box::new(Camera(camera.clone(), Mutex::new(None))));
    let original = Identity::Adb("original".into());
    app.camera.start_for(&original, &CameraProfile::default());
    let status = Status {
        tablets: devices().into(),
        ..Default::default()
    };
    for serial in [String::new(), "bad\nserial".into(), "a".repeat(1025)] {
        app.selected = Some(Identity::Adb(serial));
        let visible = app.workspace_devices(&Arc::new(status.clone()));
        assert_eq!(visible.len(), status.tablets.len() + 1);
        assert_eq!(&visible[..status.tablets.len()], status.tablets.as_ref());
        assert_eq!(visible.last().unwrap().identity(), &original);
        assert!(app.message.contains("invalid"));
        assert_eq!(app.camera.target(), Some(&original));
    }
    assert_eq!(camera.lock().unwrap().len(), 1);
    app.camera.stop();
    assert!(app.camera.target().is_none());
}

#[test]
fn t1551_assigned_display_waits_for_status_notification_without_timed_repaint() {
    let (_root, mut app) = settings_test_app(Tab::Overview);
    let context = egui::Context::default();
    let selected = Identity::Adb("first".into());
    for display in [Some(Arc::new(display())), None] {
        let status = Status {
            display,
            daemon_running: true,
            ..Default::default()
        };
        for _ in 0..3 {
            let _ = context.run(Default::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    app.resource_card(ui, &status, &selected, Resource::Display)
                });
            });
        }
        let output = context.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                app.resource_card(ui, &status, &selected, Resource::Display)
            });
        });
        assert_eq!(
            output.viewport_output[&egui::ViewportId::ROOT].repaint_delay,
            std::time::Duration::MAX,
            "T1551 assigned/unknown display schedules idle frames"
        );
    }
}

#[test]
fn t1551_idle_display_keeps_its_disconnect_button() {
    let (_root, mut app) = settings_test_app(Tab::Overview);
    let context = egui::Context::default();
    let status = Status {
        display: Some(Arc::new(display())),
        daemon_running: true,
        ..Default::default()
    };
    let text = crate::tests::settings_test_frame(&mut app, &context, vec![], |app, ui| {
        app.resource_card(
            ui,
            &status,
            &Identity::Adb("first".into()),
            Resource::Display,
        );
    });
    assert!(
        text.iter()
            .any(|(label, _)| label == "Disconnect display & input"),
        "T1551 repaint policy changed the display action: {text:?}"
    );
}

#[test]
fn t1664_overview_configure_opens_the_selected_audio_resource() {
    let (_root, mut app) = settings_test_app(Tab::Overview);
    let selected = Identity::Adb("T1664-tablet".into());
    let status = Status::default();
    let draft = app.draft.edited.clone();
    for (resource, title) in [
        (Resource::Microphone, "Microphone"),
        (Resource::Speakers, "Speakers"),
    ] {
        app.resource_action(&status, &selected, resource, Action::Configure);
        assert_eq!(app.tab.title(), title);
        assert_eq!(app.draft.edited, draft);
        assert!(app.microphone.backend.is_none());
        assert!(app.speakers.backend.is_none());
    }
}

#[test]
fn t1789_configure_camera_carries_target_without_editing_preferences() {
    for target in [
        Identity::Adb("second".into()),
        Identity::UsbPeer(
            blent_config::connection::pairing::PeerId::parse("cd".repeat(32)).unwrap(),
        ),
    ] {
        let (_root, mut app) = settings_test_app(Tab::Overview);
        app.draft.edited.camera.options.serial = Some("first".into());
        let original = app.draft.edited.clone();
        let received = Arc::new(Mutex::new(Vec::new()));
        app.camera.backend = Some(Box::new(Camera(received.clone(), Mutex::new(None))));
        app.resource_action(
            &Status::default(),
            &target,
            Resource::Camera,
            Action::Configure,
        );
        assert!(app.tab == Tab::Camera);
        assert_eq!(
            app.draft.edited, original,
            "navigation must not edit defaults"
        );
        click_settings_text(
            &mut app,
            &egui::Context::default(),
            "Start camera",
            window_test_frame,
        );
        let started = received.lock().unwrap();
        assert_eq!(started.len(), 1);
        assert_eq!(
            started[0].target().unwrap(),
            Some(target),
            "T1789 exact configured tablet"
        );
    }
}

#[test]
fn t1789_saved_target_can_be_restored_without_starting_camera() {
    let (_root, mut app) = settings_test_app(Tab::Camera);
    let original = app.draft.edited.clone();
    app.camera
        .configure_target(Identity::Adb("chosen".into()), "Chosen tablet".into());
    let context = egui::Context::default();
    // The full page scrolls; exercise the same advanced connection controls directly.
    fn frame(
        app: &mut App,
        context: &egui::Context,
        events: Vec<egui::Event>,
    ) -> Vec<(String, egui::Rect)> {
        crate::tests::settings_test_frame(app, context, events, |app, ui| {
            egui::Grid::new("t1789-target").show(ui, |ui| {
                app.camera
                    .connection_controls(ui, &mut app.draft.edited.camera.options)
            });
        })
    }
    click_settings_text(&mut app, &context, "Use saved target", frame);
    assert_eq!(
        app.camera.next_profile(&app.draft.edited.camera.options),
        original.camera.options
    );
    assert_eq!(app.draft.edited, original);
    assert!(app.camera.backend.is_none());
    frame(&mut app, &context, vec![]);
}

fn recovery_frame(
    app: &mut crate::App,
    context: &egui::Context,
    events: Vec<egui::Event>,
) -> Vec<(String, egui::Rect)> {
    crate::tests::settings_test_frame(app, context, events, |_app, ui| {
        ui.vertical(|ui| {
            card(
                ui,
                Resource::Camera,
                ResourceView::Here(Activity::Failed),
                false,
                Some("fixture backend diagnostic"),
                None,
            );
        });
    })
}

#[test]
fn t1791_resource_recovery_keeps_diagnostics_expandable() {
    let (_root, mut app) = settings_test_app(crate::Tab::Overview);
    let context = egui::Context::default();
    recovery_frame(&mut app, &context, vec![]);
    let labels = recovery_frame(&mut app, &context, vec![]);
    assert!(labels
        .iter()
        .any(|(label, _)| label.contains("open Configure for recovery details")));
    assert!(!labels
        .iter()
        .any(|(label, _)| label == "fixture backend diagnostic"));
    click_settings_text(&mut app, &context, "Details", recovery_frame);
    let labels = recovery_frame(&mut app, &context, vec![]);
    assert!(labels
        .iter()
        .any(|(label, _)| label == "fixture backend diagnostic"));
    assert_eq!(
        activity(Activity::Unknown),
        "Activity unconfirmed · open Configure to check status"
    );
}

#[test]
fn t1925_start_uses_the_active_selection_palette() {
    let context = egui::Context::default();
    let accent = egui::Color32::from_rgb(85, 23, 110);
    context.style_mut(|style| style.visuals.selection.bg_fill = accent);
    let output = context.run(Default::default(), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            media_button(ui, Resource::Camera, ResourceView::NotStarted, true);
        });
    });
    assert!(output
        .shapes
        .iter()
        .any(|shape| { matches!(&shape.shape, egui::Shape::Rect(rect) if rect.fill == accent) }));
}

#[test]
fn t1952_stoppable_resources_show_red_only_when_the_action_is_enabled() {
    let red = egui::Color32::from_rgb(145, 61, 61);
    for enabled in [true, false] {
        let ctx = egui::Context::default();
        let output = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let view = ResourceView::Here(Activity::InUse);
                display_buttons(ui, view, enabled, Some(DisplayPhase::PauseReady));
                for resource in [Resource::Camera, Resource::Microphone, Resource::Speakers] {
                    media_button(ui, resource, view, enabled);
                }
            });
        });
        let red_buttons = output
            .shapes
            .iter()
            .filter(|shape| matches!(&shape.shape, egui::Shape::Rect(rect) if rect.fill == red))
            .count();
        assert_eq!(red_buttons, if enabled { 4 } else { 0 });
    }
}

#[test]
fn t2300_unchanged_sources_reuse_projection_and_selection_invalidates_it() {
    let (_root, mut app) = settings_test_app(Tab::Overview);
    let status = Arc::new(Status {
        tablets: devices().into(),
        ..Default::default()
    });
    let first = app.workspace_devices(&status);
    assert!(Arc::ptr_eq(&first, &app.workspace_devices(&status)));
    let mut status = status;
    Arc::make_mut(&mut status).daemon_running = true;
    assert!(Arc::ptr_eq(&first, &app.workspace_devices(&status)));
    app.selected = Some(Identity::Adb("offline".into()));
    let updated = app.workspace_devices(&status);
    assert!(!Arc::ptr_eq(&first, &updated));
    assert_eq!(
        updated.last().unwrap().identity(),
        app.selected.as_ref().unwrap()
    );
    assert_eq!(app.workspace_devices(&Arc::default()).len(), 1);
}

#[test]
fn t2592_workspace_keeps_only_the_views_it_projects() {
    let (_root, mut app) = settings_test_app(Tab::Overview);
    let status = Arc::new(Status {
        tablets: devices().into(),
        display: Some(Arc::new(display())),
        config: Some(crate::config_refresh::Snapshot {
            started: std::time::Instant::now(),
            config: Arc::new(app.draft.saved.clone()),
        }),
        ..Default::default()
    });
    let original = Arc::downgrade(&status);
    let config = Arc::downgrade(&status.config.as_ref().unwrap().config);
    let projection = app.workspace_devices(&status);
    assert!(!projection.is_empty());
    drop(status);
    assert!(original.upgrade().is_none());
    assert!(config.upgrade().is_none());
}

#[test]
fn t2323_overflow_keeps_the_merged_display_and_stop_target() {
    let (_root, mut app) = settings_test_app(Tab::Overview);
    let status = Status {
        tablets: (1..Catalog::MAX_DEVICES)
            .map(|i| {
                Device::new(
                    Identity::Adb(format!("tablet-{i}")),
                    format!("Tablet {i}"),
                    Presence::Available,
                    false,
                )
                .unwrap()
            })
            .collect(),
        display: Some(Arc::new(display())),
        daemon_running: true,
        ..Default::default()
    };
    app.selected = Some(Identity::Adb("one-too-many".into()));
    let devices = app.workspace_devices(&Arc::new(status.clone()));
    assert_eq!(devices.len(), Catalog::MAX_DEVICES);
    assert!(devices.last().unwrap().display_assigned());
    assert!(app.message.contains("capacity"));
    assert_eq!(
        devices.last().unwrap().identity(),
        &status.display.unwrap().assignments[0].target
    );
}

#[cfg(target_os = "linux")]
mod lifecycle;

#[test]
fn t2892_selected_display_has_one_primary_action_and_explicit_disconnect() {
    let (_root, mut app) = settings_test_app(Tab::Overview);
    let context = egui::Context::default();
    let snapshot = display();
    app.selected = Some(snapshot.assignments[0].target.clone());
    let disconnect = "Disconnect display & input";
    for (phase, expected) in [
        (None, vec!["Start display & input"]),
        (Some(Phase::Starting), vec![disconnect]),
        (Some(Phase::Assigned), vec![disconnect]),
        (Some(Phase::PauseReady), vec!["Pause display", disconnect]),
        (Some(Phase::Pausing), vec![disconnect]),
        (Some(Phase::Paused), vec!["Resume display", disconnect]),
        (Some(Phase::PauseFailed), vec!["Resume display", disconnect]),
        (Some(Phase::Stopping), vec![disconnect]),
    ] {
        let mut frame_snapshot = snapshot.clone();
        if let Some(phase) = phase {
            frame_snapshot.assignments[0].phase = phase;
        } else {
            frame_snapshot.assignments.clear();
        }
        {
            let mut status = app.status.lock().unwrap();
            let current = Arc::make_mut(&mut status);
            current.daemon_running = true;
            current.display = Some(Arc::new(frame_snapshot));
        }
        let labels = window_test_frame(&mut app, &context, Vec::new());
        let actions: Vec<_> = labels
            .iter()
            .map(|(text, _)| text.as_str())
            .filter(|text| {
                matches!(
                    *text,
                    "Start display & input"
                        | "Stop display & input"
                        | "Pause display"
                        | "Resume display"
                ) || *text == disconnect
            })
            .collect();
        assert_eq!(actions, expected, "{phase:?}");
    }
}

#[test]
fn t2890_t2892_controls_send_pause_resume_and_disconnect_for_the_same_lease() {
    use blent_config::linux::display_control::Server;
    if crate::tests::isolated_display_owner() {
        return;
    }
    let (_root, mut app) = settings_test_app(Tab::Overview);
    let context = egui::Context::default();
    let mut snapshot = display();
    let target = snapshot.assignments[0].target.clone();
    let (ready, listening) = std::sync::mpsc::channel();
    let worker = std::thread::spawn({
        let snapshot = snapshot.clone();
        move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            runtime.block_on(async {
                let mut server = Server::bind(8).unwrap();
                ready.send(()).unwrap();
                let assignment = &snapshot.assignments[0];
                for command in [
                    DisplayCommand::Pause {
                        owner: snapshot.owner.clone(),
                        target: assignment.target.clone(),
                        expected: assignment.lease,
                        paused: true,
                    },
                    DisplayCommand::Pause {
                        owner: snapshot.owner.clone(),
                        target: assignment.target.clone(),
                        expected: assignment.lease,
                        paused: false,
                    },
                    DisplayCommand::Set {
                        owner: snapshot.owner.clone(),
                        target: assignment.target.clone(),
                        enabled: false,
                        expected: Some(assignment.lease),
                    },
                ] {
                    let call =
                        tokio::time::timeout(std::time::Duration::from_secs(3), server.next())
                            .await
                            .unwrap()
                            .unwrap();
                    assert_eq!(call.command, command);
                    server.respond(
                        call,
                        blent_config::display_control::Reply {
                            layout: None,
                            snapshot: snapshot.clone(),
                            error: None,
                        },
                    );
                }
                server.close().await;
            });
        }
    });
    listening
        .recv_timeout(std::time::Duration::from_secs(3))
        .unwrap();
    app.selected = Some(target);
    for (phase, button) in [
        (Phase::PauseReady, "Pause display"),
        (Phase::Paused, "Resume display"),
        (Phase::Paused, "Disconnect display & input"),
    ] {
        snapshot.assignments[0].phase = phase;
        {
            let mut status = app.status.lock().unwrap();
            let current = Arc::make_mut(&mut status);
            current.daemon_running = true;
            current.daemon_pid = std::process::id();
            current.display = Some(Arc::new(snapshot.clone()));
        }
        crate::tests::click_settings_text(&mut app, &context, button, window_test_frame);
        crate::tests::wait_for_work(&mut app);
        assert!(
            app.message.contains("Display request accepted"),
            "{}",
            app.message
        );
    }
    worker.join().unwrap();
}
