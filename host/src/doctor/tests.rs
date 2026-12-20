use super::autostart::report_autostart;
use super::codecs::report_codec;
use super::configuration::{read_config_report, report_configured_bitrate, report_configured_fps};
use super::desktop::check_osk;
use super::process_inventory::{
    capture_pids, report_daemon, report_encoders, report_helpers, report_process_inventory,
};
use super::report::Report;
use super::system::{check_tools_with_helper, report_encoder_availability, uinput_hint};
use super::tablet::{
    check_tablet_with, report_forwarding, report_tablet_refresh_rate, report_transport,
    tablet_setting,
};
use super::virtual_display::{named_outputs, report_display_outputs, report_output_mode};
use crate::config::FileConfig;
use blent_config::desktop::Desktop;
use blent_config::linux::processes::{self, CaptureRole, Process};
use blent_config::linux::programs::command_exists;
use std::path::Path;
#[tokio::test]
async fn t234_input_diagnostics_follow_desktop_and_requested_devices() {
    const TEST: &str = "doctor::tests::t234_input_diagnostics_follow_desktop_and_requested_devices";
    if let Ok(input) = std::env::var("BLENT_T234_INPUT") {
        let enabled = input == "true";
        let cfg = FileConfig {
            input_devices: blent_config::InputDevices {
                touch: enabled,
                pen: enabled,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut report = Report::new();
        check_osk(&mut report, &cfg).await;
        let expected: u32 = std::env::var("BLENT_T234_FAILURES")
            .unwrap()
            .parse()
            .unwrap();
        assert_eq!(report.failures, 0);
        if expected > 0 {
            assert_eq!(report.warnings, expected);
        }
        let trace = std::path::PathBuf::from(std::env::var_os("BLENT_T234_TRACE").unwrap());
        assert_eq!(
            trace.exists(),
            expected > 0,
            "T234: unexpected Wayland input capability probe"
        );
        if enabled && Desktop::current() == Desktop::Other {
            assert!(report.warnings > 0);
            assert!(report
                .messages
                .borrow()
                .iter()
                .any(|message| message.contains("manual")));
        }
        if !enabled {
            assert!(report
                .messages
                .borrow()
                .iter()
                .any(|message| message.contains("disabled")));
        }
        return;
    }
    for (desktop, session, inputs, failures) in [
        ("GNOME", "wayland", true, 1),
        ("sway", "wayland", true, 1),
        ("KDE", "wayland", false, 0),
        ("X-Cinnamon", "x11", true, 0),
        ("KDE", "wayland", true, 1),
        ("", "wayland", true, 1),
        ("", "", true, 0),
    ] {
        run_t234_fixture(TEST, desktop, session, inputs, failures);
    }
}

fn run_t234_fixture(test: &str, desktop: &str, session: &str, inputs: bool, failures: u32) {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    for tool in ["busctl", "qdbus", "qdbus6", "qdbus-qt6", "qdbus-qt5"] {
        let path = dir.path().join(tool);
        std::fs::write(
            &path,
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$BLENT_T234_TRACE\"\nexit 1\n",
        )
        .unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    for tool in ["xinput", "xrandr"] {
        let path = dir.path().join(tool);
        std::fs::write(&path, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test, "--nocapture"])
        .env("PATH", dir.path())
        .env("XDG_CURRENT_DESKTOP", desktop)
        .env("XDG_SESSION_TYPE", session)
        .env("BLENT_T234_INPUT", inputs.to_string())
        .env("BLENT_T234_FAILURES", failures.to_string())
        .env("BLENT_T234_TRACE", dir.path().join("trace"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn t372_diagnostics_read_raw_dimensions_from_the_shared_inventory() {
    let outputs =
        blent::kscreen::parse(include_bytes!("../../../testdata/kscreen-inventory.json")).unwrap();
    let mut report = Report::new();
    report_display_outputs(
        &mut report,
        &FileConfig::default(),
        &named_outputs(outputs, ["DVI-I-1", "HDMI-1"].into_iter()),
    );
    let messages = report.messages.borrow().join("\n");
    assert!(messages.contains("1280"), "{messages}");
    assert!(messages.contains("800"), "{messages}");
    assert!(messages.contains("HDMI-1 is disabled"), "{messages}");
    assert_eq!(report.failures, 0);
}

mod lookup_fixture {
    include!("../../../testdata/executable_lookup.rs");
}

#[test]
fn t232_executable_discovery_without_which() {
    lookup_fixture::check(
        command_exists,
        "doctor::tests::t232_executable_discovery_without_which",
    );
}

#[cfg(feature = "inproc-encoder")]
#[test]
fn t284_doctor_rejects_vaapi_even_when_ffmpeg_lists_it() {
    let inventory = " V....D h264_vaapi H.264/AVC\n V....D hevc_vaapi HEVC\n";
    for encoder in ["h264_vaapi", "hevc_vaapi"] {
        let cfg = FileConfig {
            encoder: encoder.into(),
            ..Default::default()
        };
        let mut report = Report::new();
        report_encoder_availability(&mut report, &cfg, inventory);
        assert_eq!(report.failures, 1, "T284: incompatible encoder advertised");
        assert!(report
            .messages
            .borrow()
            .join("\n")
            .contains("without --features inproc-encoder"));
    }
}

#[cfg(feature = "inproc-encoder")]
#[test]
fn t787_doctor_admits_baseline_vaapi_stock_codec_name() {
    let cfg = FileConfig {
        encoder: "h264_vaapi_baseline".into(),
        ..Default::default()
    };
    let mut report = Report::new();
    report_encoder_availability(&mut report, &cfg, " V....D h264_vaapi H.264/AVC\n");
    assert_eq!(report.failures, 0);
}

mod daemon_fixture {
    include!("../../../testdata/daemon_process.rs");
}

#[test]
fn t2709_named_process_fixtures_share_the_materialized_program() {
    use std::os::unix::{ffi::OsStrExt, fs::MetadataExt};

    let fixture = daemon_fixture::Fixture::new();
    let original = std::fs::metadata(fixture.root.path().join("blent")).unwrap();
    for role in ["evdi_helper", "ffmpeg", "evdi_helper"] {
        let child = fixture.start_named(role, &["--t2709", role]);
        let proc = std::path::PathBuf::from(format!("/proc/{}", child.pid()));
        let alias = fixture.root.path().join(role).canonicalize().unwrap();
        let executable = proc.join("exe");
        assert_eq!(std::fs::read_link(&executable).unwrap(), alias);
        let expected = [
            alias.as_os_str().as_bytes(),
            b"\0--t2709\0",
            role.as_bytes(),
            b"\0",
        ]
        .concat();
        assert_eq!(std::fs::read(proc.join("cmdline")).unwrap(), expected);
        let observed = std::fs::metadata(executable).unwrap();
        assert_eq!(
            (observed.dev(), observed.ino()),
            (original.dev(), original.ino())
        );
    }
}

#[test]
fn t436_doctor_fixture_ignores_unrelated_live_daemon() {
    let fixture = daemon_fixture::Fixture::new();
    let unrelated = fixture.start(&["start"]);
    let output = std::process::Command::new("/bin/sh")
        .args(["-c", "umask 0002; exec \"$@\"", "blent-t436"])
        .arg(std::env::current_exe().unwrap())
        .args(["doctor::tests::t251_doctor_", "--nocapture"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "T436: {}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(blent_config::linux::processes::Process::read(unrelated.pid()).is_some());
}

#[tokio::test]
async fn t251_doctor_recovers_daemons_without_broad_orphan_matches() {
    if std::env::var_os("BLENT_T251_CHILD").is_some() {
        check_t251_report(true).await;
        return;
    }
    let fixture = daemon_fixture::Fixture::new();
    let daemon = fixture.start(&[]);
    let diagnostic = fixture.start(&["doctor"]);
    let unrelated = fixture.start_named(
        "evdi_helper",
        &["--capture-fifo", "/unrelated/capture.fifo"],
    );
    let fifo = fixture.root.path().join("runtime/blent/capture-0.fifo");
    let helper = fixture.start_named("evdi_helper", &["--capture-fifo", fifo.to_str().unwrap()]);
    let encoder = fixture.start_named("ffmpeg", &["-i", fifo.to_str().unwrap()]);
    run_t251_report_child(
        &fixture,
        diagnostic.pid(),
        Some(daemon.pid()),
        "doctor::tests::t251_doctor_recovers_daemons_without_broad_orphan_matches",
    );
    for pid in [
        daemon.pid(),
        diagnostic.pid(),
        unrelated.pid(),
        helper.pid(),
        encoder.pid(),
    ] {
        assert!(
            blent_config::linux::processes::Process::read(pid).is_some(),
            "T251: diagnostics signalled a fixture"
        );
    }
}

#[tokio::test]
async fn t251_doctor_ignores_diagnostic_commands_and_unrelated_helpers() {
    if std::env::var_os("BLENT_T251_CHILD").is_some() {
        check_t251_report(false).await;
        return;
    }
    let fixture = daemon_fixture::Fixture::new();
    let doctor = fixture.start(&["doctor"]);
    let status = fixture.start(&["status"]);
    let unrelated = fixture.start_named(
        "evdi_helper",
        &["--capture-fifo", "/unrelated/capture.fifo"],
    );
    run_t251_report_child(
        &fixture,
        doctor.pid(),
        None,
        "doctor::tests::t251_doctor_ignores_diagnostic_commands_and_unrelated_helpers",
    );
    for pid in [doctor.pid(), status.pid(), unrelated.pid()] {
        assert!(blent_config::linux::processes::Process::read(pid).is_some());
    }
}

#[test]
fn t251_orphan_remediation_uses_validated_lifecycle_commands() {
    let root = tempfile::tempdir().unwrap();
    let mut report = Report::new();
    report_helpers(&mut report, &[11], None, 1);
    report_helpers(&mut report, &[11, 12], Some(10), 1);
    report_encoders(&mut report, &[13], None, &root.path().join("capture.fifo"));
    report_encoders(
        &mut report,
        &[13, 14],
        Some(10),
        &root.path().join("capture.fifo"),
    );
    report_daemon(&mut report, &[10, 20], false);
    assert_eq!(report.failures, 5);
    let text = report.messages.borrow().join("\n");
    assert!(!text.contains("pkill"), "T251: {text}");
    assert!(text.contains("blent stop reaches validated same-user daemons"));
}

#[test]
fn t251_inventory_filters_foreign_owners_before_classification() {
    let fixture = daemon_fixture::Fixture::new();
    let daemon = fixture.start(&["start"]);
    let fifo = fixture.root.path().join("capture.fifo");
    let helper = fixture.start_named("evdi_helper", &["--capture-fifo", fifo.to_str().unwrap()]);
    let mut daemon_process = Process::read(daemon.pid()).unwrap();
    let mut helper_process = Process::read(helper.pid()).unwrap();
    assert_eq!(
        blent_config::linux::daemon::from_processes(&[daemon_process.clone()], None),
        [daemon.pid()]
    );
    assert_eq!(
        capture_pids(&[helper_process.clone()], CaptureRole::Helper, &fifo),
        [helper.pid()]
    );
    daemon_process.uid = daemon_process.uid.wrapping_add(1);
    helper_process.uid = helper_process.uid.wrapping_add(1);
    assert!(blent_config::linux::daemon::from_processes(&[daemon_process], None).is_empty());
    assert!(capture_pids(&[helper_process], CaptureRole::Helper, &fifo).is_empty());
}

fn run_t251_report_child(
    fixture: &daemon_fixture::Fixture,
    diagnostic: u32,
    daemon: Option<u32>,
    name: &str,
) {
    use std::os::unix::fs::DirBuilderExt;
    let runtime = fixture.root.path().join("runtime");
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&runtime)
        .unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture"])
        .env("BLENT_T251_CHILD", "1")
        .env("BLENT_T251_ROOT", fixture.root.path())
        .env("BLENT_T251_DIAGNOSTIC", diagnostic.to_string())
        .env("BLENT_T251_DAEMON", daemon.unwrap_or(0).to_string())
        .env("HOME", fixture.root.path())
        .env("XDG_RUNTIME_DIR", runtime)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "T251: {}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

async fn check_t251_report(running: bool) {
    let root = std::path::PathBuf::from(std::env::var_os("BLENT_T251_ROOT").unwrap());
    // Keep real /proc identity and liveness validation; inject only this
    // fixture's process inventory at the production reporting boundary.
    let inventory = processes::same_user_processes()
        .unwrap()
        .into_iter()
        .filter(|process| process.executable.starts_with(&root))
        .collect::<Vec<_>>();
    let diagnostic = std::env::var("BLENT_T251_DIAGNOSTIC").unwrap();
    let daemon = std::env::var("BLENT_T251_DAEMON").unwrap();
    let file = crate::PidFile::configured().unwrap();
    let path = file.path();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    for stale in [
        None,
        Some("invalid"),
        Some("4294967295"),
        Some(diagnostic.as_str()),
        Some(daemon.as_str()),
    ] {
        let _ = std::fs::remove_file(path);
        if let Some(text) = stale {
            std::fs::write(path, text).unwrap();
        }
        let mut report = Report::new();
        report_process_inventory(
            &mut report,
            &FileConfig {
                max_tablets: 1,
                ..Default::default()
            },
            &inventory,
        );
        let text = report.messages.borrow().join("\n");
        assert_eq!(report.failures, 0, "T251: {stale:?}: {text}");
        assert!(
            !text.contains("pkill"),
            "T251: broad process remediation: {text}"
        );
        let state = if running {
            format!("running, PID {daemon}")
        } else {
            "not running".into()
        };
        assert!(text.contains(&format!("daemon: {state}")), "T251: {text}");
        let helpers = usize::from(running);
        assert!(
            text.contains(&format!("evdi_helper processes: {helpers}")),
            "T251: {text}"
        );
    }
}

#[test]
fn t278_doctor_uses_the_same_mdns_network_classification() {
    for serial in [
        "adb-TABLET-nonce._adb-tls-connect._tcp",
        "tablet._adb._tcp.local.",
        "192.0.2.1:5555",
    ] {
        let mut report = Report::new();
        report_transport(&mut report, serial);
        assert_eq!(report.warnings, 1, "T278: {serial}");
        let text = report.messages.borrow().join("\n");
        assert!(text.contains("Network ADB"), "T278: {text}");
    }
    let mut usb = Report::new();
    report_transport(&mut usb, "USB_TABLET");
    assert_eq!(usb.warnings, 0);
    assert!(usb
        .messages
        .borrow()
        .iter()
        .any(|line| line == "transport: USB"));
}

#[test]
fn t313_doctor_accepts_current_cli_vaapi_profiles() {
    let inventory = " V....D h264_vaapi H.264/AVC (VAAPI)\n V....D libx264 H.264/AVC\n";
    for (encoder, failures) in [("h264_vaapi", 0), ("hevc_vaapi", 1)] {
        let mut cfg = FileConfig {
            encoder: encoder.into(),
            ..Default::default()
        };
        cfg.sanitize();
        assert_eq!(cfg.encoder, encoder, "T313: accepted configuration changed");
        let mut report = Report::new();
        report_encoder_availability(&mut report, &cfg, inventory);
        let expected = if cfg!(feature = "inproc-encoder") {
            1
        } else {
            failures
        };
        assert_eq!(report.failures, expected, "T313: encoder {encoder}");
        assert_eq!(report.warnings, 0);
        if cfg!(feature = "inproc-encoder") {
            assert!(report
                .messages
                .borrow()
                .join("\n")
                .contains("VAAPI is unavailable in this in-process build"));
        } else if failures > 0 {
            assert!(report
                .messages
                .borrow()
                .iter()
                .any(|message| message == "also listed: h264_vaapi, libx264"));
        }
    }
}

#[test]
fn t440_system_refresh_setting_is_separate_from_app_preference() {
    let mut report = Report::new();
    report_tablet_refresh_rate(&mut report, "0");
    assert_eq!(
        (report.warnings, report.failures),
        (0, 0),
        "T440: default-compatible 60 Hz is not a fault"
    );
    let text = report.messages.borrow().join("\n");
    assert!(
        text.contains("60 Hz") && text.contains("Blent"),
        "T440: {text}"
    );
    assert!(
        !text.contains("Adaptive (120 Hz)"),
        "T440: unsolicited faster-panel recommendation: {text}"
    );
}

#[test]
fn t301_saved_bitrate_warnings_cover_both_limits() {
    for (bitrate, expected, warnings) in [
        (0, "0 Mbps — clamped to 1 Mbps at runtime", 1),
        (999, "0.999 Mbps — clamped to 1 Mbps at runtime", 1),
        (1000, "1 Mbps", 0),
        (60000, "60 Mbps", 0),
        (60001, "60.001 Mbps — clamped to 60 Mbps at runtime", 1),
    ] {
        let raw = FileConfig {
            bitrate,
            ..Default::default()
        };
        let mut effective = raw.clone();
        effective.sanitize();
        let mut report = Report::new();
        report_configured_bitrate(&mut report, &effective, Some(&raw));
        assert_eq!(report.warnings, warnings, "T301: saved bitrate {bitrate}");
        assert_eq!(report.failures, 0);
        assert!(
            report
                .messages
                .borrow()
                .iter()
                .any(|message| message.contains(expected)),
            "T301: inaccurate bitrate diagnostic: {:?}",
            report.messages.borrow()
        );
    }
}

#[test]
fn t301_saved_fps_warnings_cover_both_limits() {
    for (fps, warnings) in [(0, 1), (9, 1), (10, 0), (90, 0), (91, 1)] {
        let raw = FileConfig {
            fps,
            ..Default::default()
        };
        let mut effective = raw.clone();
        effective.sanitize();
        let mut report = Report::new();
        report_configured_fps(&mut report, &effective, Some(&raw));
        assert_eq!(report.warnings, warnings, "T301: saved fps {fps}");
        assert_eq!(report.failures, 0);
        if warnings > 0 {
            let text = report.messages.borrow().join("\n");
            assert!(text.contains(&format!("{fps} — clamped to {} at runtime", effective.fps)));
            assert_eq!(
                text.contains("above is duplicate frames"),
                fps > 90,
                "T301: high-rate guidance must not be given for a low rate"
            );
        }
    }
}

#[test]
fn t149_config_health_distinguishes_invalid_missing_and_valid_files() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("config.toml");
    for content in ["fps = invalid\n", "fps = 'wrong type'\n"] {
        std::fs::write(&path, content).unwrap();
        let mut report = Report::new();
        assert!(read_config_report(&mut report, &path).is_none());
        assert_eq!(report.failures, 1, "malformed config was reported healthy");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), content);
    }
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    let mut report = Report::new();
    assert!(read_config_report(&mut report, &path).is_none());
    assert_eq!(report.failures, 1);
    std::fs::remove_dir(&path).unwrap();
    let mut report = Report::new();
    assert!(read_config_report(&mut report, &path).is_none());
    assert_eq!(report.failures, 0);
    assert!(report
        .messages
        .borrow()
        .iter()
        .any(|line| line.contains("defaults")));
    std::fs::write(&path, "fps = 120\n").unwrap();
    let mut report = Report::new();
    assert_eq!(
        read_config_report(&mut report, &path).unwrap().fps,
        120,
        "diagnostics must retain raw values before runtime clamps"
    );
    assert_eq!(report.failures, 0);
}

#[test]
fn t438_codec_report_follows_requested_family_and_legacy_scope() {
    for (encoder, name, inventory, failures, warning) in [
        (
            "libvpx-vp9",
            "VP9",
            "BLENT_CODECS_V2:h264=hw;hevc=hw10;vp9=none;av1=sw",
            1,
            false,
        ),
        (
            "libaom-av1",
            "AV1",
            "BLENT_CODECS_V2:h264=hw;hevc=hw10;vp9=hw;av1=sw",
            0,
            true,
        ),
        ("libvpx-vp9", "VP9", "BLENT_CODECS_V1:hw10", 0, true),
    ] {
        let cfg = FileConfig {
            encoder: encoder.into(),
            ..Default::default()
        };
        let mut report = Report::new();
        report_codec(&mut report, &cfg, Some(inventory));
        let text = report.messages.borrow().join("\n");
        assert!(text.contains(name), "T438: wrong codec: {text}");
        assert!(
            !text.contains("HEVC"),
            "T438: unrelated legacy HEVC claimed: {text}"
        );
        assert_eq!(report.failures, failures);
        assert_eq!(report.warnings > 0, warning);
        assert!(text.contains("not a decode test"));
    }
}

#[test]
fn t438_auto_is_a_policy_not_a_missing_ffmpeg_encoder() {
    let cfg = FileConfig {
        encoder: "auto".into(),
        ..Default::default()
    };
    let mut report = Report::new();
    report_encoder_availability(
        &mut report,
        &cfg,
        " V..... libx264 H.264\n V..... libaom-av1 AV1",
    );
    assert_eq!(
        report.failures, 0,
        "T438: auto was treated as a literal encoder"
    );
    assert!(report.messages.borrow().join("\n").contains("libx264"));
}

#[test]
fn t098_codec_report_requires_decoder_evidence() {
    let cfg = FileConfig {
        encoder: "hevc_nvenc".into(),
        ..Default::default()
    };
    for (raw, ten_bit, warnings, failures, message) in [
        (None, false, 1, 0, "unknown"),
        (Some("video/hevc Main10"), false, 1, 0, "unknown"),
        (
            Some("data=\"BLENT_CODECS_V2:hevc=none\""),
            false,
            0,
            1,
            "no HEVC decoder",
        ),
        (
            Some("data=\"BLENT_CODECS_V2:hevc=sw10\""),
            false,
            1,
            0,
            "software",
        ),
        (
            Some("data=\"BLENT_CODECS_V2:hevc=hw8\""),
            true,
            0,
            1,
            "Main10 not reported",
        ),
        (
            Some("data=\"BLENT_CODECS_V2:hevc=hw10\""),
            true,
            0,
            0,
            "hardware HEVC Main10",
        ),
        (
            Some("data=\"BLENT_CODECS_V2:hevc=unknown10\""),
            false,
            1,
            0,
            "acceleration unknown",
        ),
    ] {
        let mut report = Report::new();
        report_codec(
            &mut report,
            &FileConfig {
                ten_bit,
                ..cfg.clone()
            },
            raw,
        );
        assert_eq!(
            (report.warnings, report.failures),
            (warnings, failures),
            "{raw:?}"
        );
        let text = report.messages.borrow().join("\n");
        assert!(text.contains(message), "{text}");
        assert!(
            !text.contains("switch the encoder") && !text.contains("tick 10-bit"),
            "{text}"
        );
    }
}

#[tokio::test]
async fn t099_doctor_targets_active_sessions_and_actual_ports() {
    let temp = tempfile::tempdir().unwrap();
    let adb = temp.path().join("adb");
    let log = temp.path().join("calls");
    std::fs::write(&adb, format!(r#"#!/bin/sh
printf '%s\n' "$*" >> '{}'
case "$*" in
  devices) printf 'List of devices attached\nPHONE\tdevice\nTABLET\tdevice\n192.0.2.1:5555\tdevice\nEXTRA\tdevice\n';;
  '-s 192.0.2.1:5555 reverse --list') printf 'USB tcp:8890 tcp:19000\nUSB tcp:8891 tcp:19100\n';;
  '-s EXTRA reverse --list') printf 'USB tcp:8890 tcp:19004\nUSB tcp:8891 tcp:19104\n';;
  *'pm path io.github.geraldo_netto.blent') [ "$2" = TABLET ] && echo package:/app/blent.apk;;
esac
exit 0
"#, log.display())).unwrap();
    std::fs::set_permissions(&adb, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut report = Report::new();
    let sessions = vec![
        crate::runtime::TabletSession {
            identity: blent_config::tablets::Identity::Adb("192.0.2.1:5555".into()),
            instance: 0,
            video_port: 19000,
            input_port: 19100,
        },
        crate::runtime::TabletSession {
            identity: blent_config::tablets::Identity::Adb("EXTRA".into()),
            instance: 2,
            video_port: 19004,
            input_port: 19104,
        },
    ];
    let selected = check_tablet_with(
        &mut report,
        &FileConfig::default(),
        adb.to_str().unwrap(),
        Some(sessions),
    )
    .await;
    assert_eq!(selected, ["192.0.2.1:5555", "EXTRA"]);
    let calls = std::fs::read_to_string(&log).unwrap();
    assert!(!calls.contains("-s PHONE"), "{calls}");
    let messages = report.messages.borrow().join("\n");
    assert!(!messages.contains("not forwarded"), "{messages}");
    assert!(
        messages.contains("19004") && messages.contains("19104"),
        "{messages}"
    );
    std::fs::write(&log, "").unwrap();
    let mut report = Report::new();
    let selected = check_tablet_with(
        &mut report,
        &FileConfig::default(),
        adb.to_str().unwrap(),
        None,
    )
    .await;
    // T1516 diagnostics include an authorized tablet without the app.
    assert_eq!(selected, ["PHONE"]);
    assert_eq!(
        std::fs::read_to_string(&log)
            .unwrap()
            .matches("pm path")
            .count(),
        1
    );
    assert!(report.messages.borrow().join("\n").contains("candidate"));
}

#[test]
fn t076_forwarding_checks_exact_app_to_host_ports_and_hints_selected_tablet() {
    let cfg = FileConfig {
        video_port: 19000,
        input_port: 19001,
        ..Default::default()
    };
    let mut r = Report::new();
    report_forwarding(
        &mut r,
        (cfg.video_port, cfg.input_port),
        "TABLET",
        "USB tcp:19000 tcp:19000\nUSB tcp:19001 tcp:19001\n",
    );
    assert_eq!(r.warnings, 2);
    let hints = r.messages.borrow().join("\n");
    assert!(hints.contains("adb -s TABLET reverse tcp:8890 tcp:19000"));
    assert!(hints.contains("adb -s TABLET reverse tcp:8891 tcp:19001"));
    let mut healthy = Report::new();
    report_forwarding(
        &mut healthy,
        (cfg.video_port, cfg.input_port),
        "TABLET",
        "USB tcp:8890 tcp:19000\nUSB tcp:8891 tcp:19001\n",
    );
    assert_eq!(healthy.warnings, 0);
}

use std::os::unix::fs::PermissionsExt;

#[tokio::test]
async fn t023_missing_or_unloadable_helper_is_reported() {
    let mut r = Report::new();
    check_tools_with_helper(
        &mut r,
        &FileConfig::default(),
        Path::new("/nonexistent-blent-test/evdi_helper"),
    )
    .await;
    assert!(r
        .messages
        .borrow()
        .iter()
        .any(|m| m.contains("evdi_helper") && m.contains("could not execute")));
}

#[test]
fn t024_one_helper_per_tablet_is_healthy() {
    let mut r = Report::new();
    report_helpers(&mut r, &[11, 12], Some(10), 2);
    assert_eq!(r.failures, 0);
    report_helpers(&mut r, &[11, 12, 13], Some(10), 2);
    assert_eq!(r.failures, 1);
}

#[test]
fn t025_auto_resolution_does_not_report_a_working_mode_as_corrupt() {
    let mut r = Report::new();
    let cfg = FileConfig {
        auto_resolution: true,
        ..Default::default()
    };
    report_output_mode(&mut r, &cfg, "DVI-I-1", 1920, 1080);
    assert_eq!(r.failures, 0);
    assert!(!r.messages.borrow().iter().any(|m| m.contains("skewed")));
}

#[tokio::test]
async fn t026_colour_queries_target_the_selected_tablet() {
    let path = std::env::temp_dir().join(format!("blent-adb-colour-{}", std::process::id()));
    std::fs::write(
        &path,
        "#!/bin/sh\n[ \"$1 $2\" = '-s TABLET' ] || exit 1\nprintf '%s' \"$7\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    for (namespace, key) in [
        ("system", "blue_light_filter"),
        ("system", "screen_mode_setting"),
        ("secure", "refresh_rate_mode"),
    ] {
        assert_eq!(
            tablet_setting(path.to_str().unwrap(), Some("TABLET"), namespace, key)
                .await
                .as_deref(),
            Some(key)
        );
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn t058_packaged_udev_hint_works_outside_a_source_checkout() {
    let root = std::env::temp_dir().join(format!("blent-udev-doctor-{}", std::process::id()));
    std::fs::create_dir_all(root.join("usr/lib/udev/rules.d")).unwrap();
    std::fs::write(
        root.join("usr/lib/udev/rules.d/60-blent-uinput.rules"),
        "rule",
    )
    .unwrap();
    let hint = uinput_hint(&root);
    assert!(!hint.contains("packaging/"));
    assert!(hint.contains("udevadm trigger"));
    assert!(hint.contains("seat"));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn t060_missing_service_is_distinguished_from_disabled_service() {
    let mut r = Report::new();
    report_autostart(&mut r, "not-found", Some(String::new()), Some(false));
    let messages = r.messages.borrow().join("\n");
    assert!(messages.contains("not installed"), "{messages}");
    assert!(!messages.contains("enable --now"));
}

#[cfg(not(feature = "inproc-encoder"))]
#[tokio::test]
async fn t2765_inventory_alone_cannot_confirm_nvenc_execution() {
    let mut report = Report::new();
    let cfg = FileConfig {
        encoder: "h264_nvenc".into(),
        ..Default::default()
    };
    report_encoder_availability(&mut report, &cfg, " V....D h264_nvenc H264");
    let cfg = crate::capture::CaptureConfig::for_daemon(&cfg, Default::default(), None);
    super::system::verify_encoders(
        &mut report,
        "h264_nvenc",
        &cfg,
        " V....D h264_nvenc H264\n V..... libx264 AVC",
        |trial| std::future::ready(trial.encoder == "libx264"),
    )
    .await;
    assert_eq!(report.failures, 1);
    let output = report.messages.borrow().join("\n");
    assert!(output.contains("h264_nvenc: required encoder unavailable"));
    assert!(output.contains("libx264: encoded one frame"));
}

#[cfg(not(feature = "inproc-encoder"))]
#[tokio::test]
async fn t2767_show_resolved_node_only_with_frame_evidence() {
    for (node, works, detail) in [
        ("/dev/dri/renderD129", true, "verified /dev/dri/renderD129"),
        ("/fixture/override", false, "unverified /fixture/override"),
        ("", false, "unavailable"),
    ] {
        let cfg = crate::capture::CaptureConfig {
            encoder: "auto".into(),
            vaapi_device: node.into(),
            ..Default::default()
        };
        let mut report = Report::new();
        super::system::verify_encoders(
            &mut report,
            "auto",
            &cfg,
            " V....D h264_vaapi H264\n V..... libx264 AVC",
            |trial| std::future::ready(works || trial.encoder == "libx264"),
        )
        .await;
        let output = report.messages.borrow().join("\n");
        assert!(
            output.contains(&format!("VAAPI render node: {detail}")),
            "{output}"
        );
        assert!(output.contains("libx264: encoded one frame"));
    }
}
