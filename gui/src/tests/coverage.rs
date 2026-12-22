//! T497: UI callbacks dispatch only isolated fixture commands.
use super::*;

#[test]
fn t537_calibration_test_preserves_external_configuration() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("blent/config.toml");
    std::fs::create_dir_all(config.parent().unwrap()).unwrap();
    let original = b"# T537 external user preferences\nwidth = 1280\nadaptive_idle = false\n";
    std::fs::write(&config, original).unwrap();
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "tests::t480_t714_recalibration_request_persists",
            "--nocapture",
        ])
        .env("HOME", root.path())
        .env("XDG_CONFIG_HOME", root.path())
        .env("APPDATA", root.path())
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("1 passed; 0 failed;"),
        "T537 child failed: {}{}",
        stdout,
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        std::fs::read(config).unwrap(),
        original,
        "T537 calibration test must preserve external user settings"
    );
}

fn fps_frame(
    app: &mut App,
    ctx: &egui::Context,
    events: Vec<egui::Event>,
) -> Vec<(String, egui::Rect)> {
    settings_test_frame(app, ctx, events, |app, ui| app.setting_frame_rate(ui))
}
fn position_frame(
    app: &mut App,
    ctx: &egui::Context,
    events: Vec<egui::Event>,
) -> Vec<(String, egui::Rect)> {
    settings_test_frame(app, ctx, events, |app, ui| app.setting_position(ui, true))
}
fn detail_frame(
    app: &mut App,
    ctx: &egui::Context,
    events: Vec<egui::Event>,
) -> Vec<(String, egui::Rect)> {
    settings_test_frame(app, ctx, events, |app, ui| app.setting_stream_detail(ui))
}
fn setup_frame(
    app: &mut App,
    ctx: &egui::Context,
    events: Vec<egui::Event>,
) -> Vec<(String, egui::Rect)> {
    app.tab = Tab::Settings;
    window_test_frame(app, ctx, events)
}

fn daemon_frame(
    app: &mut App,
    ctx: &egui::Context,
    events: Vec<egui::Event>,
) -> Vec<(String, egui::Rect)> {
    settings_test_frame(app, ctx, events, |app, ui| {
        let running = app.status.lock().unwrap().daemon_running;
        app.show_daemon_control(ui, running, capabilities());
    })
}

fn autostart_frame(
    app: &mut App,
    ctx: &egui::Context,
    events: Vec<egui::Event>,
) -> Vec<(String, egui::Rect)> {
    settings_test_frame(app, ctx, events, |app, ui| {
        let status = app.status.lock().unwrap().clone();
        app.setting_plug_and_play(ui, &status);
    })
}

fn links_frame(
    app: &mut App,
    ctx: &egui::Context,
    events: Vec<egui::Event>,
) -> Vec<(String, egui::Rect)> {
    let output = ctx.run(
        egui::RawInput {
            events,
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(700.0, 900.0),
            )),
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                app.show_header(ui);
                let status = app.status.lock().unwrap().clone();
                app.show_project_links(ui, &status);
            });
        },
    );
    for command in output.platform_output.commands {
        if let egui::OutputCommand::OpenUrl(url) = command {
            ctx.data_mut(|data| data.insert_temp(egui::Id::new("T497 url"), url.url));
        }
    }
    let mut labels = Vec::new();
    for shape in output.shapes {
        collect_text_rects(&shape.shape, &mut labels);
    }
    labels
}

#[test]
fn t497_header_links_only_request_the_expected_fork_pages() {
    let (_settings_directory, mut app) = settings_test_app(Tab::Settings);
    *app.update.lock().unwrap() = Some("999.0.0".into());
    let ctx = egui::Context::default();
    for (label, expected) in [
        (
            "Report compatibility",
            "https://github.com/geraldo-netto/blent/issues/new?",
        ),
        ("Star on GitHub", "https://github.com/geraldo-netto/blent"),
        ("open release page", RELEASES_PAGE),
    ] {
        click_settings_text(&mut app, &ctx, label, links_frame);
        if label == "Report compatibility" {
            // T2383: the form opens only after its disclosure is confirmed.
            click_settings_text(&mut app, &ctx, "Open GitHub form", links_frame);
        }
        let url = ctx
            .data(|data| data.get_temp::<String>(egui::Id::new("T497 url")))
            .unwrap();
        assert!(url.starts_with(expected), "T497 unexpected link: {url}");
    }
}

#[test]
fn t2384_compatibility_form_uses_observed_or_saved_encoder_evidence() {
    let (_settings_directory, mut app) = settings_test_app(Tab::About);
    let ctx = egui::Context::default();
    app.draft.edited.encoder = "hevc_nvenc".into();
    for (saved, observed, expected) in [
        (
            "auto",
            &["h264_vaapi"][..],
            "Observed%20encoder%3A%20h264_vaapi",
        ),
        (
            "libx264",
            &[],
            "Configured%20encoder%3A%20libx264%20%28active%20encoder%20unknown%29",
        ),
        (
            "auto",
            &[],
            "Encoder%20unknown%20%28automatic%20selection%29",
        ),
        (
            "auto",
            &["libx264", "h264_vaapi", "libx264"],
            "Observed%20encoders%3A%20h264_vaapi%2C%20libx264",
        ),
        ("not-a-known-encoder", &[], "Encoder%20unknown"),
    ] {
        app.draft.saved.encoder = saved.into();
        std::sync::Arc::make_mut(&mut app.status.lock().unwrap()).active_encoders = observed
            .iter()
            .map(|&name| blent_config::gpu::ActiveEncoder {
                name,
                description: format!("Active encoder: {name}"),
            })
            .collect();
        click_settings_text(&mut app, &ctx, "Report compatibility", links_frame);
        click_settings_text(&mut app, &ctx, "Open GitHub form", links_frame);
        let url = ctx
            .data(|data| data.get_temp::<String>(egui::Id::new("T497 url")))
            .unwrap();
        let (_, fields) = url.split_once("&gpu=").unwrap();
        assert_eq!(fields.split('&').next().unwrap(), expected);
        assert!(!url.contains("hevc_nvenc"));
    }
}

fn opened_url(ctx: &egui::Context) -> Option<String> {
    ctx.data_mut(|data| data.remove_temp::<String>(egui::Id::new("T497 url")))
}

#[test]
fn t2383_compatibility_report_discloses_sent_details_before_opening() {
    let (_settings_directory, mut app) = settings_test_app(Tab::About);
    let ctx = egui::Context::default();
    app.draft.saved.encoder = "libx264".into();
    click_settings_text(&mut app, &ctx, "Report compatibility", links_frame);
    assert_eq!(
        opened_url(&ctx),
        None,
        "T2383 form opened before disclosure"
    );
    let labels = links_frame(&mut app, &ctx, Vec::new());
    let text = labels
        .iter()
        .map(|(text, _)| text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    for expected in [
        "GitHub receives these details as soon as the form opens",
        "The issue is published only if you submit it on GitHub",
        "Configured encoder: libx264 (active encoder unknown)",
        env!("CARGO_PKG_VERSION"),
    ] {
        assert!(
            text.contains(expected),
            "T2383 missing {expected:?} in {text}"
        );
    }
    assert!(
        !text.contains("Nothing is sent"),
        "T2383 false privacy claim"
    );
    click_settings_text(&mut app, &ctx, "Cancel", links_frame);
    assert_eq!(opened_url(&ctx), None, "T2383 cancel opened the form");
    let labels = links_frame(&mut app, &ctx, Vec::new());
    assert!(!labels.iter().any(|(text, _)| text == "Open GitHub form"));
    click_settings_text(&mut app, &ctx, "Report compatibility", links_frame);
    click_settings_text(&mut app, &ctx, "Open GitHub form", links_frame);
    let url = opened_url(&ctx).expect("T2383 confirmed form did not open");
    assert!(url.contains("Configured%20encoder%3A%20libx264"));
    let labels = links_frame(&mut app, &ctx, Vec::new());
    assert!(!labels.iter().any(|(text, _)| text == "Open GitHub form"));
}

#[test]
fn t497_display_dropdowns_change_only_the_requested_preference() {
    let (_settings_directory, mut app) = settings_test_app(Tab::Video);
    let ctx = egui::Context::default();
    click_settings_text(&mut app, &ctx, "60 fps", fps_frame);
    click_settings_text(&mut app, &ctx, "30 fps", fps_frame);
    assert_eq!(app.draft.edited.fps, 30);
    click_settings_text(&mut app, &ctx, "Right of the other screens", position_frame);
    click_settings_text(&mut app, &ctx, "Above the other screens", position_frame);
    assert_eq!(app.draft.edited.position, "above");
    click_settings_text(&mut app, &ctx, "Full — sharpest", detail_frame);
    click_settings_text(&mut app, &ctx, "Half — fewer pixels", detail_frame);
    assert_eq!(app.draft.edited.stream_scale, 2);
    assert_eq!(app.draft.edited.fps, 30);
    assert_eq!(app.draft.edited.width, app.draft.saved.width + 2);
    for value in [0, 3, u32::MAX] {
        app.draft.edited.stream_scale = value;
        let labels = detail_frame(&mut app, &ctx, vec![]);
        assert!(labels
            .iter()
            .any(|(label, _)| label == crate::video_settings::scale_label(value)));
    }
}

#[test]
fn t1230_lower_stream_presets_save_exact_output_without_starting_display() {
    let (_directory, mut app) = settings_test_app(Tab::Video);
    app.draft.edited = app.draft.saved.clone();
    let original = app.draft.edited.clone();
    let ctx = egui::Context::default();
    for (label, scale, expected) in [
        ("180p (320 × 180)", 4, (320, 180)),
        ("360p (640 × 360)", 2, (640, 360)),
    ] {
        click_settings_text(&mut app, &ctx, label, detail_frame);
        assert!(!app.draft.edited.auto_resolution);
        assert_eq!(
            (app.draft.edited.width, app.draft.edited.height),
            (1280, 720)
        );
        assert_eq!(app.draft.edited.stream_scale, scale);
        assert_eq!(
            (
                app.draft.edited.width / scale,
                app.draft.edited.height / scale
            ),
            expected
        );
        assert_eq!(
            (app.draft.edited.fps, app.draft.edited.bitrate),
            (original.fps, original.bitrate)
        );
        app.draft.edited.sanitize();
        assert_eq!(
            (
                app.draft.edited.width / scale,
                app.draft.edited.height / scale
            ),
            expected
        );
        app.apply(false);
        wait_for_work(&mut app);
        assert_eq!(app.store.load(), app.draft.edited);
    }
}

#[test]
fn t497_action_retirement_reports_failure_and_refreshes_status() {
    let (_settings_directory, mut app) = settings_test_app(Tab::Video);
    let (tx, rx) = std::sync::mpsc::channel();
    app.action = Some(action_feedback::Job::new(
        FeedbackArea::Settings,
        "Fixture action",
        rx,
    ));
    app.run_action(FeedbackArea::Settings, "Fixture action", || {
        panic!("T497 busy action must not dispatch")
    });
    drop(tx);
    app.poll_action();
    assert_eq!(app.message, "Fixture action returned no result; its effect is unconfirmed. Check saved preferences in General before retrying.");
    assert!(!app.busy());
    app.run_action(FeedbackArea::Settings, "Fixture action", || {
        "Completed fixture action".into()
    });
    wait_for_work(&mut app);
    assert_eq!(app.message, "Fixture action: Completed fixture action");
}

#[test]
fn t497_setup_errors_preserve_the_program_failure() {
    let error = system_setup_result(
        &mut Command::new("/nonexistent/t497-pkexec"),
        Duration::from_secs(1),
        1,
    )
    .unwrap_err();
    assert!(error.contains("pkexec failed to run"));
    let mut command = Command::new("/bin/sh");
    command.args(["-c", "echo 'fixture rejection' >&2; exit 42"]);
    assert_eq!(
        system_setup_result(&mut command, Duration::from_secs(1), 1).unwrap_err(),
        "Setup failed: fixture rejection"
    );
    let mut command = Command::new("/bin/sh");
    command.args(["-c", "echo 'fixture rejection' >&2; exit 42"]);
    assert_eq!(
        execute_daemon_command("start", &mut command, true).unwrap_err(),
        "start failed: fixture rejection"
    );
}

#[test]
fn t2460_gui_update_requires_http_success_and_strict_utf8() {
    const TEST: &str = "tests::coverage::t2460_gui_update_requires_http_success_and_strict_utf8";
    let Some(directory) = std::env::var_os("BLENT_T2460_GUI_FIXTURE") else {
        let sandbox = Sandbox::new();
        sandbox.script("curl", "/bin/cat \"$BLENT_T2460_GUI_FIXTURE/reply\"\nfor flag; do\n  if [ \"$flag\" = '--write-out' ]; then printf '\\n'; /bin/cat \"$BLENT_T2460_GUI_FIXTURE/status\"; fi\ndone");
        let child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", TEST, "--nocapture"])
            .env("BLENT_T2460_GUI_FIXTURE", &sandbox.0)
            .env("PATH", &sandbox.0)
            .output()
            .unwrap();
        assert!(
            child.status.success(),
            "{}{}",
            String::from_utf8_lossy(&child.stdout),
            String::from_utf8_lossy(&child.stderr)
        );
        return;
    };
    let directory = std::path::PathBuf::from(directory);
    let metadata = b"{\"tag_name\":\"v999.0.0\"}";
    let mut observed = Vec::new();
    for (status, reply) in [
        ("200", metadata.as_slice()),
        ("302", metadata.as_slice()),
        ("404", metadata.as_slice()),
        ("200", b"{\"tag_name\":\"v999.0.0\",\"name\":\"\xff\"}"),
    ] {
        std::fs::write(directory.join("status"), status).unwrap();
        std::fs::write(directory.join("reply"), reply).unwrap();
        observed.push(check_for_update());
    }
    assert_eq!(observed, [Some("999.0.0".into()), None, None, None]);
}

#[test]
fn t497_setup_and_lifecycle_actions_use_private_stub_commands() {
    if std::env::var_os("BLENT_T497_GUI_ACTIONS").is_none() {
        isolated_actions();
        return;
    }
    let (_settings_directory, mut app) = settings_test_app(Tab::Settings);
    app.draft.edited.input_devices.touch = true;
    app.draft.saved.input_devices.touch = true;
    let ctx = egui::Context::default();
    use blent_config::display_capacity::Observation;
    for evdi in [
        Observation::Unavailable,
        Observation::Devices(0),
        Observation::Devices(4),
    ] {
        *std::sync::Arc::make_mut(&mut app.status.lock().unwrap()) = Status {
            evdi,
            ..Default::default()
        };
        let labels = setup_frame(&mut app, &ctx, vec![]);
        assert!(labels
            .iter()
            .any(|(label, _)| label.contains("Setup needed")));
        assert!(labels.iter().any(|(label, _)| label.contains("ffmpeg")));
        assert!(labels
            .iter()
            .any(|(label, _)| label.contains("android-tools")));
        assert!(labels
            .iter()
            .any(|(label, _)| label.contains("ADB is optional")));
    }
    click_settings_text(
        &mut app,
        &ctx,
        "Set up display and input (asks for password)",
        setup_frame,
    );
    wait_for_work(&mut app);
    assert_eq!(
        app.message,
        "Set up display and input: System setup complete"
    );
    for (running, expected) in [
        (false, "Start Blent service: Display service starting…"),
        (true, "Stop Blent service: Display service stopped"),
    ] {
        std::sync::Arc::make_mut(&mut app.status.lock().unwrap()).daemon_running = running;
        click_settings_text(
            &mut app,
            &ctx,
            if running {
                "Stop display service (all tablets)"
            } else {
                "Start display service (all tablets)"
            },
            setup_frame,
        );
        wait_for_work(&mut app);
        assert_eq!(app.message, expected);
        // T1805: Connections uses a separate control, with the same service owner.
        click_settings_text(
            &mut app,
            &ctx,
            if running {
                "Stop display service (all tablets)"
            } else {
                "Start display service (all tablets)"
            },
            daemon_frame,
        );
        wait_for_work(&mut app);
        assert_eq!(app.message, expected);
    }
    autostart_actions(&mut app, &ctx);
    restart_daemon().unwrap();
    direct_daemon_reaped();
    assert_eq!(check_for_update(), Some("999.0.0".into()));
}

// T2143: direct launch retires its exact child and uses the private log.
fn direct_daemon_reaped() {
    start_daemon_with(false).unwrap();
    let log = blent_config::paths::data_dir().unwrap().join("daemon.log");
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    loop {
        let pid = std::fs::read_to_string(&log)
            .ok()
            .and_then(|text| text.trim().parse::<u32>().ok());
        if pid.is_some_and(|pid| !std::path::Path::new(&format!("/proc/{pid}")).exists()) {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "direct child was not reaped"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// T1974: login startup and opening the tablet app are independent preferences.
fn autostart_actions(app: &mut App, ctx: &egui::Context) {
    for open_app in [false, true] {
        app.draft.edited.auto_launch_app = open_app;
        for (enabled, message) in [
            (false, "Blent will start with the desktop"),
            (true, "Blent will not start with the desktop"),
        ] {
            std::sync::Arc::make_mut(&mut app.status.lock().unwrap()).autostart = Some(enabled);
            click_settings_text(app, ctx, "Start Blent with the desktop", autostart_frame);
            wait_for_work(app);
            assert_eq!(
                app.message,
                format!("Change login startup preference: {message}")
            );
            assert_eq!(
                app.draft.edited.auto_launch_app, open_app,
                "T1974: login startup changed the tablet app preference"
            );
        }
    }
}

fn isolated_actions() {
    let sandbox = Sandbox::new();
    let log = sandbox.0.join("actions");
    sandbox.script(
        "pkexec",
        "echo setup >> \"$BLENT_T497_GUI_ACTIONS\"; echo 'blent-setup-result: uinput=ok evdi=ready boot-capacity=1'",
    );
    sandbox.script(
        "systemctl",
        "printf '%s\\n' \"$*\" >> \"$BLENT_T497_GUI_ACTIONS\"; case \"$*\" in *LoadState*) echo loaded;; esac",
    );
    sandbox.script(
        "blent",
        "printf '%s\\n' \"$*\" >> \"$BLENT_T497_GUI_ACTIONS\"; printf '%s\\n' \"$$\"",
    );
    sandbox.script(
        "curl",
        "printf '%s\\n200' '{\"tag_name\":\"v999.0.0\",\"draft\":false,\"prerelease\":false}'",
    );
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "tests::coverage::t497_setup_and_lifecycle_actions_use_private_stub_commands",
            "--nocapture",
        ])
        .env("BLENT_T497_GUI_ACTIONS", &log)
        .env("PATH", &sandbox.0)
        .env("HOME", &sandbox.0)
        .env("XDG_CONFIG_HOME", &sandbox.0)
        .env("XDG_DATA_HOME", &sandbox.0)
        .env_remove("APPIMAGE")
        .env_remove("APPDIR")
        .env_remove(blent_config::linux::appimage::LAUNCHER)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let actions = std::fs::read_to_string(log).unwrap();
    for expected in [
        "setup",
        "--user start blent.service",
        "--user stop blent.service",
        "--user restart blent.service",
        "--user enable blent.service",
        "--user disable blent.service",
    ] {
        assert!(
            actions.contains(expected),
            "T497 missing {expected}: {actions}"
        );
    }
}
