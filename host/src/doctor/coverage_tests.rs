//! T497: diagnostics describe supplied state without changing system settings.
use super::autostart::report_autostart;
use super::configuration::{
    check_config, check_version, report_configured_display, report_configured_input,
    report_input_dependencies,
};
use super::desktop::{check_kwin_input, report_x11_mapping_tools};
use super::process_inventory::report_process_query;
use super::report::{section, Report};
use super::system::{
    check_helper_execution, check_modules_at, check_tablet_capacity, check_tablet_capacity_at,
    report_tablet_capacity,
};
use super::tablet::check_colour;
use super::virtual_display::{
    check_named_virtual_display, named_outputs, report_connectors, report_desktop_colour_profiles,
    report_display_outputs, report_output_mode,
};
use crate::config::FileConfig;
use crate::vdisplay;
use blent::display_desktop::DisplayAdapter;
use blent_config::desktop::Desktop;
use blent_config::display_capacity::{Assessment, Observation};
use blent_config::linux::display_capacity::observe_evdi;
use std::path::Path;

#[test]
fn t497_process_inventory_failure_is_unknown_not_an_empty_success() {
    let mut report = Report::new();
    report_process_query(
        &mut report,
        &FileConfig::default(),
        Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "fixture process access denied",
        )),
    );
    assert_eq!(report.warnings, 1);
    assert_eq!(report.failures, 0);
    let messages = report.messages.borrow().join("\n");
    assert!(messages.contains("process inspection"));
    assert!(messages.contains("fixture process access denied"));
    assert!(!messages.contains("daemon PID"));
}

#[tokio::test]
async fn t497_virtual_output_diagnostics_tolerate_missing_and_malformed_inventories() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let program = root.path().join("kscreen");
    let inventory = root.path().join("inventory");
    std::fs::write(&program, "#!/bin/sh\n/bin/cat \"${0%/*}/inventory\"\n").unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let cfg = FileConfig::default();
    let mut report = Report::new();
    check_named_virtual_display(
        &mut report,
        &cfg,
        &[],
        DisplayAdapter::Wayland,
        program.as_os_str(),
    )
    .await;
    assert_eq!(report.failures, 1);
    let connectors = [vdisplay::EvdiConnector {
        name: "fixture-evdi".into(),
        card: 127,
        edid: Vec::new(),
        connected: true,
    }];
    for text in ["invalid", "{}", r#"{"outputs":[]}"#] {
        std::fs::write(&inventory, text).unwrap();
        let mut report = Report::new();
        check_named_virtual_display(
            &mut report,
            &cfg,
            &connectors,
            DisplayAdapter::Wayland,
            program.as_os_str(),
        )
        .await;
        assert_eq!(report.warnings, 1);
        assert_eq!(report.failures, 0);
        assert!(report.messages.borrow().join("\n").contains("fixture-evdi"));
    }
    std::fs::remove_file(program).unwrap();
    let mut report = Report::new();
    check_named_virtual_display(
        &mut report,
        &cfg,
        &connectors,
        DisplayAdapter::Wayland,
        root.path().join("missing").as_os_str(),
    )
    .await;
    assert_eq!(report.warnings, 1);
    assert_eq!(report.failures, 0);
    assert!(report.messages.borrow().join("\n").contains("fixture-evdi"));
}

#[test]
fn t497_module_diagnostics_use_supplied_files_without_loading_drivers() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    std::fs::create_dir_all(root.join("sys/devices/evdi")).unwrap();
    std::fs::create_dir_all(root.join("dev")).unwrap();
    let mut cfg = FileConfig::default();
    cfg.input_devices.touch = true;
    let mut report = Report::new();
    check_modules_at(&mut report, &cfg, root);
    assert_eq!(report.failures, 2);
    for count in ["2", "0", "-1", "invalid", "4294967296"] {
        std::fs::write(root.join("sys/devices/evdi/count"), count).unwrap();
        std::fs::write(root.join("dev/uinput"), "").unwrap();
        let mut report = Report::new();
        check_modules_at(&mut report, &cfg, root);
        assert_eq!(report.failures, u32::from(count != "2"));
        assert!(report
            .messages
            .borrow()
            .iter()
            .any(|text| text.contains("writable")));
    }
    std::fs::remove_file(root.join("dev/uinput")).unwrap();
    std::fs::create_dir(root.join("dev/uinput")).unwrap();
    let mut report = Report::new();
    check_modules_at(&mut report, &cfg, root);
    assert_eq!(report.failures, 2);
    assert!(report
        .messages
        .borrow()
        .iter()
        .any(|text| text.contains("not writable")));
}

#[tokio::test]
async fn t2379_display_inventory_identifies_the_missing_observation() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let program = root.path().join("kscreen");
    let connectors = [vdisplay::EvdiConnector {
        name: "DVI-I-7".into(),
        card: 127,
        edid: Vec::new(),
        connected: true,
    }];
    let mut observed = Vec::new();
    for (adapter, inventory) in [
        (DisplayAdapter::X11, None),
        (DisplayAdapter::Wayland, None),
        (DisplayAdapter::Unavailable, None),
        (DisplayAdapter::Wayland, Some("invalid")),
        (
            DisplayAdapter::Wayland,
            Some(r#"{"outputs":[{"name":"DP-1"}]}"#),
        ),
        (
            DisplayAdapter::Wayland,
            Some(
                r#"{"outputs":[{"name":"DVI-I-7","enabled":true,"size":{"width":1920,"height":1080}}]}"#,
            ),
        ),
    ] {
        if let Some(inventory) = inventory {
            let script = format!("#!/bin/sh\nprintf '%s' '{inventory}'\n");
            std::fs::write(&program, script).unwrap();
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let mut report = Report::new();
        let outputs = check_named_virtual_display(
            &mut report,
            &FileConfig::default(),
            &connectors,
            adapter,
            program.as_os_str(),
        )
        .await;
        let messages = report.messages.borrow();
        observed.push((report.warnings, outputs.len(), messages[1..].join("\n")));
    }
    assert_eq!(observed, [
        (1, 0, "display inventory: unavailable\ncheck the EVDI connector in Display Settings or run `xrandr --current --query`".into()),
        (1, 0, "display inventory: unavailable\ncheck the EVDI connector in your session's Display Settings".into()),
        (1, 0, "display inventory: unavailable\ncheck the EVDI connector in your session's Display Settings".into()),
        (1, 0, "display inventory: unparseable JSON output\ncheck the EVDI connector in your session's Display Settings".into()),
        (1, 0, "desktop output: none of the listed outputs matches an observed EVDI connector\ncheck the EVDI connector in your session's Display Settings".into()),
        (0, 1, "desktop output mode: DVI-I-7 at 1920x1080".into()),
    ]);
}

#[test]
fn t2380_desktop_mode_requires_positive_representable_dimensions() {
    let mut discrepancies = Vec::new();
    for (size, valid) in [
        (None, false),
        (Some((0, 0)), false),
        (Some((0, 1080)), false),
        (Some((1920, 0)), false),
        (Some((-1, 1080)), false),
        (Some((1920, -1)), false),
        (Some((i64::from(u32::MAX) + 1 + 1920, 1080)), false),
        (Some((1920, i64::from(u32::MAX) + 1 + 1080)), false),
        (Some((i64::MAX, i64::MAX)), false),
        (Some((1, 1)), true),
        (Some((1920, 1080)), true),
        (Some((i64::from(u32::MAX), i64::from(u32::MAX))), true),
    ] {
        let mut output = serde_json::json!({"name": "fixture", "enabled": true});
        if let Some((width, height)) = size {
            output["size"] = serde_json::json!({"width": width, "height": height});
        }
        let listing = serde_json::json!({"outputs": [output]});
        let outputs = blent::kscreen::parse(&serde_json::to_vec(&listing).unwrap()).unwrap();
        for auto_resolution in [false, true] {
            let cfg = FileConfig {
                auto_resolution,
                width: 1920,
                height: 1080,
                ..Default::default()
            };
            let mut report = Report::new();
            report_display_outputs(&mut report, &cfg, &outputs);
            let text = report.messages.borrow().join("\n");
            let unavailable = text.contains("fixture mode dimensions unavailable or out of range");
            let expected_warnings =
                u32::from(!valid || (!auto_resolution && size != Some((1920, 1080))));
            if unavailable == valid || report.warnings != expected_warnings {
                discrepancies.push((
                    size,
                    auto_resolution,
                    report.warnings,
                    expected_warnings,
                    text,
                ));
            }
        }
    }
    assert!(discrepancies.is_empty(), "T2380: {discrepancies:#?}");
}

#[test]
fn t497_disabled_input_and_missing_capacity_are_diagnostics_not_system_changes() {
    let directory = tempfile::tempdir().unwrap();
    let cfg = FileConfig {
        input_devices: blent_config::InputDevices {
            touch: false,
            pen: false,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut report = Report::new();
    check_modules_at(&mut report, &cfg, directory.path());
    assert_eq!(report.warnings, 1);
    assert_eq!(report.failures, 1);
    for (wanted, cards) in [(2, 0), (8, 2), (128, 128), (u32::MAX, 0), (2, u32::MAX)] {
        let mut report = Report::new();
        report_tablet_capacity(
            &mut report,
            Assessment::new(wanted, Observation::Devices(cards)),
        );
        assert_eq!(report.warnings, u32::from(cards < wanted.clamp(1, 4)));
        assert_eq!(report.failures, 0);
    }
}

/// T2112: `blent doctor` and the host settings setup prompt agree. The GUI
/// regression t2112_settings_capacity_agrees_with_shared_assessment uses the
/// same cases.
#[test]
fn t2112_doctor_capacity_agrees_with_shared_assessment() {
    for (tablets, count, ready) in [
        (1, Some("1"), true),
        (2, Some("1"), false),
        (1, Some("0"), false),
        (1, None, false),
    ] {
        let directory = tempfile::tempdir().unwrap();
        if let Some(count) = count {
            std::fs::create_dir_all(directory.path().join("sys/devices/evdi")).unwrap();
            std::fs::write(directory.path().join("sys/devices/evdi/count"), count).unwrap();
        }
        let cfg = FileConfig {
            max_tablets: tablets,
            ..Default::default()
        };
        let mut report = Report::new();
        check_tablet_capacity_at(&mut report, &cfg, directory.path());
        let messages = report.messages.borrow().join("\n");
        assert!(messages.contains("tablet slots"), "{messages}");
        assert_eq!(report.warnings, u32::from(!ready), "{messages}");
        assert_eq!(report.failures, 0);
        assert_eq!(
            Assessment::new(tablets, observe_evdi(directory.path())).needs_setup(),
            !ready
        );
    }
}

#[test]
fn t497_capacity_adapter_reports_requested_multiple_slots() {
    let cfg = FileConfig {
        max_tablets: 2,
        ..Default::default()
    };
    let mut report = Report::new();
    check_tablet_capacity(&mut report, &cfg);
    let messages = report.messages.borrow().join("\n");
    assert!(messages.contains("tablet slots"));
    assert!(messages.contains('2'));
    assert_eq!(report.failures, 0);
}

#[test]
fn t497_colour_profiles_apply_only_to_confirmed_virtual_outputs() {
    let outputs = blent::kscreen::parse(
        br#"{"outputs":[
        {"name":"physical"}, {"name":"DVI-I-1"},
        {"name":"DVI-I-2","iccProfilePath":"/fixture/sRGB.icc"}] }"#,
    )
    .unwrap();
    let mut report = Report::new();
    report_desktop_colour_profiles(
        &mut report,
        &named_outputs(outputs, ["DVI-I-1", "DVI-I-2"].into_iter()),
    );
    assert_eq!(report.warnings, 1);
    assert_eq!(report.failures, 0);
    let text = report.messages.borrow().join("\n");
    assert!(text.contains("/fixture/sRGB.icc"));
    assert!(!text.contains("physical"));
}

const DIAGNOSTICS_TEST: &str =
    "doctor::coverage_tests::t497_live_adapters_read_only_private_command_fixtures";

fn diagnostics_child() {
    use std::os::unix::fs::PermissionsExt;
    let directory = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    let tools = directory.path().join("bin");
    std::fs::create_dir(&tools).unwrap();
    for (name, source) in [
        (
            "adb",
            "#!/bin/sh\nfor key do :; done\n/bin/cat \"$HOME/$key\"\n",
        ),
        (
            "curl",
            "#!/bin/sh\n/bin/cat \"$HOME/release\"\nprintf '\\n200'\n",
        ),
        ("kscreen-doctor", "#!/bin/sh\nprintf '{\"outputs\":[]}'\n"),
        ("xinput", "#!/bin/sh\nexit 0\n"),
        ("xrandr", "#!/bin/sh\nexit 0\n"),
    ] {
        let path = tools.join(name);
        std::fs::write(&path, source).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", DIAGNOSTICS_TEST, "--nocapture"])
        .env("BLENT_T497_DIAGNOSTICS", "1")
        .env("PATH", &tools)
        .env("HOME", directory.path())
        .env("XDG_CONFIG_HOME", directory.path())
        .env("XDG_RUNTIME_DIR", directory.path())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = std::str::from_utf8(&output.stdout).unwrap();
    let mut sections = stdout.lines();
    for title in [
        "Kernel modules",
        "Tools",
        "Processes",
        "Tablet",
        "Virtual display",
        "Autostart",
        "Desktop",
        "Colour",
        "Configuration",
    ] {
        assert!(
            sections.any(|line| line == title),
            "T2200 missing or reordered {title}"
        );
    }
}

async fn colour_queries(root: &Path) {
    for (blue, mode, failures, warnings) in
        [("1", "0", 1, 1), ("0", "2", 0, 0), ("null", "null", 0, 0)]
    {
        std::fs::write(root.join("blue_light_filter"), blue).unwrap();
        std::fs::write(root.join("screen_mode_setting"), mode).unwrap();
        std::fs::write(root.join("refresh_rate_mode"), "0").unwrap();
        let mut report = Report::new();
        check_colour(&mut report, Some("fixture")).await;
        assert_eq!(report.failures, failures);
        assert_eq!(report.warnings, warnings);
        assert!(report
            .messages
            .borrow()
            .iter()
            .any(|text| text.contains("effective display mode")));
    }
    let mut report = Report::new();
    check_colour(&mut report, None).await;
    assert!(report.messages.borrow().is_empty());
}

async fn version_queries(root: &Path) {
    let cfg = FileConfig {
        check_updates: true,
        ..Default::default()
    };
    for (body, warnings, expected) in [
        ("{\"tag_name\":\"v999.0.0\"}", 1, "available"),
        ("{\"tag_name\":\"v0.0.1\"}", 0, "latest"),
        ("invalid", 0, "could not check"),
    ] {
        std::fs::write(root.join("release"), body).unwrap();
        let mut report = Report::new();
        check_version(&mut report, &cfg).await;
        assert_eq!(report.warnings, warnings);
        assert_eq!(report.failures, 0);
        assert!(report
            .messages
            .borrow()
            .iter()
            .any(|text| text.contains(expected)));
    }
    let disabled = FileConfig {
        check_updates: false,
        ..cfg
    };
    let mut report = Report::new();
    check_version(&mut report, &disabled).await;
    assert!(report
        .messages
        .borrow()
        .join("\n")
        .contains("update check disabled"));
}

#[tokio::test]
async fn t497_live_adapters_read_only_private_command_fixtures() {
    if std::env::var_os("BLENT_T497_DIAGNOSTICS").is_none() {
        diagnostics_child();
        return;
    }
    let root = std::path::PathBuf::from(std::env::var_os("HOME").unwrap());
    super::run().await.unwrap();
    colour_queries(&root).await;
    version_queries(&root).await;
    let mut report = Report::new();
    report_x11_mapping_tools(&mut report);
    assert_eq!(report.failures, 0);
    std::fs::remove_file(root.join("bin/xinput")).unwrap();
    std::fs::remove_file(root.join("bin/xrandr")).unwrap();
    report_x11_mapping_tools(&mut report);
    assert_eq!(report.warnings, 2);
    check_kwin_input(&mut report).await;
    assert_eq!(report.warnings, 3);
    assert_eq!(report.failures, 0);
    // Only this re-executed process has its environment changed.
    std::env::set_var("XDG_CONFIG_HOME", "relative");
    std::env::set_var("HOME", "relative");
    check_config(&mut report, &FileConfig::default());
    assert_eq!(report.failures, 1);
}

#[test]
fn t497_input_report_distinguishes_disabled_and_dependent_devices() {
    for flags in 0..16 {
        let cfg = FileConfig {
            input_devices: blent_config::InputDevices {
                touch: flags & 1 != 0,
                pen: flags & 2 != 0,
                pointer: flags & 4 != 0,
            },
            pen_only: flags & 8 != 0,
            ..Default::default()
        };
        let mut report = Report::new();
        report_configured_input(&mut report, &cfg);
        report_input_dependencies(&mut report, &cfg);
        let text = report.messages.borrow().join("\n");
        assert_eq!(
            text.contains("display-only"),
            !cfg.input_devices.touch && !cfg.input_devices.pen
        );
        assert_eq!(
            report.warnings,
            u32::from(cfg.pen_only && !cfg.input_devices.pen)
        );
        assert_eq!(report.failures, 0);
    }
}

#[test]
fn t497_display_report_follows_mode_position_and_actual_dimensions() {
    for position in ["left", "right", "above", "below", "unknown"] {
        for enabled in [false, true] {
            let cfg = FileConfig {
                position: position.into(),
                auto_resolution: enabled,
                pen_only: enabled,
                ..Default::default()
            };
            let mut report = Report::new();
            report_configured_display(&mut report, &cfg, Desktop::Wayland, true);
            report_output_mode(&mut report, &cfg, "fixture", 640, 480);
            assert_eq!(report.warnings, u32::from(!enabled));
            assert_eq!(report.failures, 0);
            let text = report.messages.borrow().join("\n");
            assert_eq!(text.contains("follows the tablet"), enabled);
            assert_eq!(text.contains("no display is streamed"), enabled);
        }
    }
}

/// T2118: doctor distinguishes placement capability from the desktop name.
#[test]
fn t2118_position_report_names_desktop_scope() {
    for (desktops, session, applied) in [
        ("KDE", "wayland", true),
        ("KDE", "wayland", false),
        ("X-Cinnamon", "x11", false),
        ("GNOME", "wayland", false),
        ("", "wayland", true),
    ] {
        let mut report = Report::new();
        report_configured_display(
            &mut report,
            &FileConfig::default(),
            Desktop::detect(desktops, session),
            applied,
        );
        let text = report.messages.borrow().join("\n");
        assert!(text.contains("right of the other screens"), "{text}");
        assert_eq!(
            !text.contains("automatic placement unavailable"),
            applied,
            "{text}"
        );
        assert_eq!(report.warnings + report.failures, 0);
    }
}

/// T2129: doctor reports the saved pointer scope and where it applies.
#[test]
fn t2129_pointer_report_names_scope_and_desktop() {
    use blent_config::cursor::Scope;
    for (scope, drawn) in [
        (Scope::Continuous, "drawn by Blent on every screen"),
        (Scope::Surface, "drawn by Blent on the tablet screen only"),
        (Scope::Native, "drawn by the desktop"),
    ] {
        for (desktop, applied) in [
            (Desktop::X11, true),
            (Desktop::Wayland, false),
            (Desktop::Other, false),
        ] {
            let cfg = FileConfig {
                cursor_scope: scope,
                ..Default::default()
            };
            let mut report = Report::new();
            report_configured_display(&mut report, &cfg, desktop, true);
            let text = report.messages.borrow().join("\n");
            assert!(text.contains(drawn), "{text}");
            assert_eq!(!text.contains("keeps its own pointer"), applied, "{text}");
            assert_eq!(report.warnings + report.failures, 0);
        }
    }
}

#[test]
fn t497_connector_and_autostart_reports_preserve_unknown_states() {
    section("T497 isolated diagnostics");
    let mut report = Report::new();
    report_connectors(
        &mut report,
        &[
            vdisplay::EvdiConnector {
                name: "one".into(),
                card: 7,
                edid: Vec::new(),
                connected: true,
            },
            vdisplay::EvdiConnector {
                name: "two".into(),
                card: 8,
                edid: Vec::new(),
                connected: false,
            },
        ],
    );
    assert_eq!(report.warnings, 1);
    assert!(report
        .messages
        .borrow()
        .join("\n")
        .contains("two (disconnected"));
    for (load, enabled, warnings) in [
        ("not-found", Some("enabled"), 1),
        ("loaded", Some("enabled\n"), 0),
        ("loaded", Some("disabled"), 1),
        ("loaded", None, 1),
    ] {
        let mut report = Report::new();
        report_autostart(&mut report, load, enabled.map(str::to_owned), Some(false));
        assert_eq!(report.warnings, warnings);
        assert_eq!(report.failures, 0);
    }
}

#[tokio::test]
async fn t497_helper_probe_accepts_usage_and_reports_process_failures() {
    use std::os::unix::fs::PermissionsExt;
    let directory = tempfile::tempdir().unwrap();
    let helper = directory.path().join("fake-helper");
    for (body, failures) in [
        ("exit 0", 0),
        ("echo Usage: >&2; exit 1", 0),
        ("echo loader-error >&2; exit 2", 1),
    ] {
        std::fs::write(&helper, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut report = Report::new();
        check_helper_execution(&mut report, &helper).await;
        assert_eq!(report.failures, failures);
    }
    std::fs::remove_file(&helper).unwrap();
    let mut report = Report::new();
    check_helper_execution(&mut report, &helper).await;
    assert_eq!(report.failures, 1);
}

#[test]
fn t2469_doctor_only_suggests_installing_evdi_when_the_module_is_observed_absent() {
    let directory = tempfile::tempdir().unwrap();
    let module = directory.path().join("sys/module/evdi");
    std::fs::create_dir_all(module.parent().unwrap()).unwrap();
    for loaded in [false, true] {
        if loaded {
            std::fs::create_dir(&module).unwrap();
        }
        let mut report = Report::new();
        check_modules_at(&mut report, &FileConfig::default(), directory.path());
        let messages = report.messages.borrow().join("\n");
        assert_eq!(messages.contains("install a stock EVDI module"), !loaded);
        assert!(messages.contains(if loaded {
            "device count unreadable"
        } else {
            "not loaded"
        }));
    }
}

#[test]
fn t757_evdi_hints_preserve_live_displays() {
    let directory = tempfile::tempdir().unwrap();
    let count = directory.path().join("sys/devices/evdi/count");
    std::fs::create_dir_all(count.parent().unwrap()).unwrap();
    for value in [
        None,
        Some("0"),
        Some("invalid"),
        Some("-1"),
        Some("4294967296"),
    ] {
        if let Some(value) = value {
            std::fs::write(&count, value).unwrap();
        }
        let mut report = Report::new();
        check_modules_at(&mut report, &FileConfig::default(), directory.path());
        assert_safe_evdi_hint(&report);
    }
    for wanted in [1, 2, 4, 0, 5, u32::MAX] {
        for observation in [
            Observation::Devices(0),
            Observation::Pending,
            Observation::NotLoaded,
            Observation::Unavailable,
        ] {
            let mut report = Report::new();
            report_tablet_capacity(&mut report, Assessment::new(wanted, observation));
            assert_safe_evdi_hint(&report);
        }
    }
}

fn assert_safe_evdi_hint(report: &Report) {
    let text = report.messages.borrow().join("\n");
    assert!(!text.contains("tee /sys/devices/evdi/add"), "T757: {text}");
    assert!(!text.contains("sudo modprobe evdi"), "T757: {text}");
    for required in [
        "initial_device_count=",
        "reboot",
        "Xorg",
        "Xwayland", // T2753
        "preserve existing options",
        "keep the live module loaded",
    ] {
        assert!(text.contains(required), "T757 missing {required}: {text}");
    }
}
