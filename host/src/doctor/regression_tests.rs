//! T513: diagnostics must not manufacture a supported mode from malformed replies.
use super::desktop::check_kwin_input;
use super::report::{output_of, Report};
use super::system::check_required_commands;
use super::virtual_display::check_named_virtual_display;
use crate::config::FileConfig;
use blent::display_desktop::DisplayAdapter;
use std::os::unix::fs::PermissionsExt;

#[tokio::test]
async fn t515_failed_diagnostic_commands_cannot_supply_successful_settings() {
    let directory = tempfile::tempdir().unwrap();
    let tool = directory.path().join("fake-adb");
    std::fs::write(&tool, "#!/bin/sh\nprintf '0\\n'\nexit \"$1\"\n").unwrap();
    std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o700)).unwrap();
    let program = tool.to_str().unwrap();
    assert_eq!(
        output_of(program, &["17"]).await,
        None,
        "T515: failed commands must not report apparently valid setting values"
    );
    assert_eq!(output_of(program, &["0"]).await.as_deref(), Some("0\n"));
}

#[tokio::test]
async fn t513_keyboard_report_requires_an_exact_supported_mode() {
    if let Ok(expected) = std::env::var("BLENT_T513_WARNINGS") {
        let mut report = Report::new();
        check_kwin_input(&mut report).await;
        assert_eq!(report.failures, 0);
        let messages = report.messages.borrow();
        assert_eq!(messages[0], "KWin D-Bus: reachable via busctl");
        // T2492: reachable provider with no recognized observation needs a manual check.
        let diagnosis = std::env::var("BLENT_T513_DIAGNOSIS").unwrap();
        assert!(
            messages[1..].join("\n").starts_with(&diagnosis),
            "{messages:?}"
        );
        assert_eq!(report.warnings, expected.parse::<u32>().unwrap());
        return;
    }
    let directory = tempfile::tempdir().unwrap();
    let tool = directory.path().join("busctl");
    std::fs::write(
        &tool,
        "#!/bin/sh\ncase \"$6\" in\n  available) printf 'b true\\n' ;;\n  mode) [ \"$BLENT_T513_MODE\" != 'missing' ] || exit 1; printf 'i %s\\n' \"$BLENT_T513_MODE\" ;;\n  *) exit 99 ;;\nesac\n",
    )
    .unwrap();
    std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o700)).unwrap();
    let unavailable =
        "on-screen keyboard: mode unavailable from KWin\ncheck System Settings → Virtual Keyboard";
    let unknown =
        "on-screen keyboard: unrecognized mode from KWin\ncheck System Settings → Virtual Keyboard";
    let touch = "on-screen keyboard: pops up on touch input\nthe daemon suppresses this while its touch devices exist, then restores the saved setting";
    let mut discrepancies = Vec::new();
    for (mode, warnings, diagnosis) in [
        ("missing", 1, unavailable),
        ("-1", 1, unknown),
        ("mode2", 1, unknown),
        ("-2147483648", 1, unknown),
        ("3", 1, unknown),
        ("", 1, unknown),
        ("0", 0, "on-screen keyboard: only when asked for"),
        ("1", 1, touch),
        ("2", 1, touch),
    ] {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "doctor::regression_tests::t513_keyboard_report_requires_an_exact_supported_mode",
                "--nocapture",
            ])
            .env("PATH", directory.path())
            .env("BLENT_T513_MODE", mode)
            .env("BLENT_T513_WARNINGS", warnings.to_string())
            .env("BLENT_T513_DIAGNOSIS", diagnosis)
            .output()
            .unwrap();
        if !output.status.success() {
            discrepancies.push((mode, String::from_utf8_lossy(&output.stdout).into_owned()));
        }
    }
    assert!(discrepancies.is_empty(), "T513/T2492: {discrepancies:#?}");
}

#[tokio::test]
async fn t1335_absent_connector_does_not_assert_module_is_loaded() {
    let mut report = Report::new();
    check_named_virtual_display(
        &mut report,
        &FileConfig::default(),
        &[],
        DisplayAdapter::Wayland,
        std::ffi::OsStr::new("unused-with-no-connectors"),
    )
    .await;
    let messages = report.messages.borrow().join("\n");
    assert_eq!(report.failures, 1);
    assert!(messages.contains("none found in sysfs"));
    assert!(
        !messages.contains("module is loaded"),
        "T1335 absence is not module-load evidence"
    );
    assert!(messages.contains("system setup") && messages.contains("reboot"));
}

#[test]
fn t2185_core_tools_are_desktop_independent() {
    const TEST: &str = "doctor::regression_tests::t2185_core_tools_are_desktop_independent";
    if std::env::var_os("BLENT_T2185_CORE_TOOLS").is_some() {
        let mut report = Report::new();
        check_required_commands(&mut report);
        assert_eq!(report.failures, 0);
        assert_eq!(report.warnings, 0, "{:?}", report.messages.borrow());
        return;
    }
    let directory = tempfile::tempdir().unwrap();
    for tool in ["ffmpeg", "ffprobe", "adb", "xinput", "xrandr"] {
        let file = directory.path().join(tool);
        std::fs::write(&file, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", TEST, "--nocapture"])
        .env("BLENT_T2185_CORE_TOOLS", "1")
        .env("PATH", directory.path())
        .env("XDG_CURRENT_DESKTOP", "X-Cinnamon")
        .env("XDG_SESSION_TYPE", "x11")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
