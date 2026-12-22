//! T495: render shared settings without advertising Linux-only operations.
use super::*;

fn app(store: ConfigStore) -> App {
    let cfg = store.load();
    App {
        workspace: None,
        desktop: Default::default(),
        selected: None,
        connection: connection_settings::Panel::default(),
        scheduling_status: "This process: High priority unavailable; using OS settings".into(),
        camera: camera_settings::Panel::default(),
        layout_panel: Default::default(),
        microphone: audio_settings::Panel::new(AudioDirection::Microphone),
        speakers: audio_settings::Panel::new(AudioDirection::Speakers),
        nfc: nfc_panel::Panel::default(),
        _status_worker: None,
        monitors: Default::default(),
        _monitor_worker: None,
        store,
        close_intent: Default::default(),
        draft: draft::Draft::new(cfg.clone(), cfg),
        status: Arc::new(Mutex::new(Arc::new(Status::default()))),
        message: String::new(),
        feedback_area: FeedbackArea::default(),
        compatibility: None,
        update: Arc::new(Mutex::new(None)),
        tab: Tab::Video,
        action: None,
    }
}

fn text(shape: &egui::Shape, labels: &mut Vec<String>) {
    match shape {
        egui::Shape::Text(value) => labels.push(value.galley.text().to_owned()),
        egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| text(shape, labels)),
        _ => {}
    }
}

#[test]
fn t495_preview_hides_linux_setup_and_capacity_controls() {
    let root = tempfile::tempdir().unwrap();
    let mut app = app(ConfigStore::new(root.path().join("config.toml")));
    let ctx = egui::Context::default();
    let mut labels = Vec::new();
    for tab in [Tab::Video, Tab::Display, Tab::Settings] {
        app.tab = tab;
        let output = ctx.run(egui::RawInput::default(), |ctx| app.show_window(ctx));
        for shape in output.shapes {
            text(&shape.shape, &mut labels);
        }
    }
    assert!(
        labels.iter().any(|label| label.contains("Windows preview")),
        "{labels:?}"
    );
    for forbidden in [
        "Capture pipe buffer",
        "Conversion threads",
        "Setup needed",
        "Display service running",
        "Start display & input",
        "Disconnect display & input",
        "Pause display",
        "Resume display",
        "Plug in via USB",
        "Set up display and input (asks for password)",
    ] {
        assert!(
            !labels.iter().any(|label| label.contains(forbidden)),
            "T495: {labels:?}"
        );
    }
}

#[test]
fn t495_unsupported_actions_never_report_success() {
    assert!(run_system_setup(4)
        .unwrap_err()
        .contains("not implemented on Windows"));
}

#[test]
fn t495_shared_settings_save_in_unicode_directory() {
    let root = tempfile::tempdir().unwrap();
    let store = ConfigStore::new(root.path().join("settings café 東京/config.toml"));
    let mut app = app(store.clone());
    app.draft.edited.fps = 30;
    app.apply(false);
    let saved = app.draft.pending.take().unwrap().finish().unwrap();
    assert_eq!(store.load().fps, 30);
    assert_eq!(saved.message(), "Settings saved");
    assert!(saved.restart.is_none());
    assert!(saved.pipe.is_none());
}

#[test]
fn t495_daemon_discovery_uses_windows_executable_suffix() {
    let root = tempfile::tempdir().unwrap();
    let sibling = root.path().join("blent.exe");
    std::fs::write(&sibling, "fixture").unwrap();
    assert_eq!(
        find_blent_bin_in(
            Some(root.path().join("blent-gui.exe")),
            root.path().join("missing.exe"),
            "".as_ref()
        ),
        Some(sibling)
    );
}

#[test]
fn t533_dependency_versions_never_imply_a_running_or_connected_backend() {
    let status = status_poll::StatusPoller::default().poll(true);
    assert!(!status.daemon_running);
    assert!(status.tablets.is_empty());
    let report = status.diagnostics.unwrap();
    assert_eq!(report.tools.len(), 2);
    assert!(report
        .lines()
        .iter()
        .any(|line| line == "Display: unavailable (unsupported)"));
}

#[test]
fn t497_windows_pipe_capacity_is_explicitly_unsupported_for_all_bounds() {
    for value in [0, 1, 2, 4, 16, 128, 1024, u32::MAX] {
        assert!(platform::publish_pipe(value)
            .unwrap_err()
            .contains("not implemented on Windows"));
    }
}

#[test]
fn t1277_bundle_notice_lookup_reports_windows_preview_limit() {
    let error = platform::bundled_notices_url().unwrap_err();
    assert!(error.contains("Windows preview"));
    assert!(error.contains("Embedded project notices remain available"));
}
