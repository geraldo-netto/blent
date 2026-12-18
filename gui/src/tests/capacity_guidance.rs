//! T2111: capacity guidance beside the Tablets setting and system setup.
use super::*;
use crate::capacity_guidance::SetupOutcome;
use blent_config::display_capacity::Observation;

fn rendered(app: &mut App, mut render: impl FnMut(&mut App, &mut egui::Ui)) -> String {
    let context = egui::Context::default();
    let output = context.run(egui::RawInput::default(), |context| {
        egui::CentralPanel::default().show(context, |ui| render(app, ui));
    });
    let mut labels = Vec::new();
    for shape in output.shapes {
        collect_text_rects(&shape.shape, &mut labels);
    }
    labels
        .into_iter()
        .map(|(text, _)| text)
        .collect::<Vec<_>>()
        .join("\n")
}

fn report(line: &str) -> Option<SetupReport> {
    setup_report(&format!("blent setup: done\n{line}\n"))
}

#[test]
fn t2111_ready_single_display_is_explained_beside_tablets() {
    let (_root, mut app) = settings_test_app(Tab::Display);
    app.draft.edited.max_tablets = 1;
    std::sync::Arc::make_mut(&mut app.status.lock().unwrap()).evdi = Observation::Devices(1);
    let text = rendered(&mut app, |app, ui| {
        let status = app.status.lock().unwrap().clone();
        app.setting_tablets(ui, &status);
    });
    assert!(
        text.contains("1 EVDI device(s) ready for 1 tablet(s)"),
        "{text}"
    );
    assert!(text.contains("prepares one by default"), "{text}");
}

#[test]
fn t2111_short_capacity_explains_setup_and_existing_boot_options() {
    let (_root, mut app) = settings_test_app(Tab::Settings);
    app.draft.edited.max_tablets = 2;
    std::sync::Arc::make_mut(&mut app.status.lock().unwrap()).evdi = Observation::Devices(1);
    let text = rendered(&mut app, |app, ui| {
        let status = app.status.lock().unwrap().clone();
        app.setting_tablets(ui, &status);
        app.show_system_setup(ui, &status);
    });
    for expected in [
        "1 of 2 EVDI devices exist",
        "initial_device_count=2",
        "Xorg",
        "/etc/modprobe.d/blent-evdi.conf",
    ] {
        assert!(text.contains(expected), "{expected}: {text}");
    }
}

#[cfg(target_os = "linux")]
#[test]
fn t2469_setup_explains_pending_absent_and_unreadable_evdi_separately() {
    use blent_config::linux::display_capacity::observe_evdi;
    let sandbox = tempfile::tempdir().unwrap();
    let module = sandbox.path().join("sys/module/evdi");
    let count = sandbox.path().join("sys/devices/evdi/count");
    std::fs::create_dir_all(module.parent().unwrap()).unwrap();
    let absent = observe_evdi(sandbox.path());
    std::fs::create_dir(&module).unwrap();
    std::fs::create_dir_all(count.parent().unwrap()).unwrap();
    std::fs::write(&count, "malformed").unwrap();
    let malformed = observe_evdi(sandbox.path());
    std::fs::remove_file(&count).unwrap();
    std::fs::create_dir(&count).unwrap();
    let unreadable = observe_evdi(sandbox.path());
    let (_root, mut app) = settings_test_app(Tab::Settings);
    for (evdi, expected) in [
        (Status::default().evdi, "Checking EVDI device capacity."),
        (absent, "The EVDI kernel module is not loaded"),
        (malformed, "EVDI device capacity could not be read."),
        (unreadable, "EVDI device capacity could not be read."),
    ] {
        let status = Status {
            evdi,
            ..Status::default()
        };
        let text = rendered(&mut app, |app, ui| {
            app.setting_tablets(ui, &status);
            app.show_system_setup(ui, &status);
        });
        assert!(text.contains(expected), "{expected}: {text}");
        assert_eq!(
            text.contains("install evdi/evdi-dkms"),
            expected.contains("not loaded")
        );
    }
}

#[test]
fn t2111_deferred_setup_with_confirmed_boot_configuration_requests_restart() {
    let sandbox = Sandbox::new();
    std::fs::create_dir_all(sandbox.0.join("sys/devices/evdi")).unwrap();
    std::fs::write(sandbox.0.join("sys/devices/evdi/count"), "1").unwrap();
    sandbox.script("bin/pgrep", "exit 0");
    mock_capacity_modprobe(&sandbox);
    sandbox.script("bin/udevadm", "exit 0");
    let outcome = system_setup_result(
        &mut system_setup_fixture(&sandbox, 3),
        Duration::from_secs(30),
        3,
    );
    assert_eq!(
        outcome,
        Ok(SetupOutcome::RebootRequired { boot_capacity: 3 })
    );
    let (_root, mut app) = settings_test_app(Tab::Settings);
    app.run_action(FeedbackArea::Setup, "Set up display and input", move || {
        crate::capacity_guidance::setup_message(&outcome.unwrap())
    });
    wait_for_work(&mut app);
    assert!(
        app.message.contains("Restart the computer"),
        "{}",
        app.message
    );
    assert!(
        app.message.contains("3 display device(s)"),
        "{}",
        app.message
    );
}

#[test]
fn t2111_preserved_lower_boot_configuration_is_not_reboot_guidance() {
    let sandbox = Sandbox::new();
    std::fs::create_dir_all(sandbox.0.join("sys/devices/evdi")).unwrap();
    std::fs::create_dir_all(sandbox.0.join("etc/modprobe.d")).unwrap();
    std::fs::write(sandbox.0.join("sys/devices/evdi/count"), "1").unwrap();
    std::fs::write(
        sandbox.0.join("etc/modprobe.d/blent-evdi.conf"),
        "options evdi initial_device_count=1\n",
    )
    .unwrap();
    sandbox.script("bin/pgrep", "exit 0");
    mock_capacity_modprobe(&sandbox);
    sandbox.script("bin/udevadm", "exit 0");
    assert_eq!(
        system_setup_result(
            &mut system_setup_fixture(&sandbox, 2),
            Duration::from_secs(30),
            2
        ),
        Ok(SetupOutcome::BootCapacityShort {
            boot_capacity: Some(1),
            requested: 2
        })
    );
}

#[test]
fn t2111_setup_report_rejects_malformed_and_obsolete_lines() {
    for line in [
        "",
        "blent-setup-result:",
        "blent-setup-result: uinput=ok evdi=ready",
        "blent-setup-result: uinput=ok evdi=ready boot-capacity=1 extra=1",
        "blent-setup-result: uinput=yes evdi=ready boot-capacity=1",
        "blent-setup-result: uinput=ok evdi=later boot-capacity=1",
        "blent-setup-result: uinput=ok evdi=ready boot-capacity=-1",
        "blent-setup-result: uinput=ok evdi=ready boot-capacity=4294967296",
        "blent-setup-result: uinput=ok evdi=ready slots=1",
        "blent-setup-result: evdi=ready uinput=ok boot-capacity=1",
        "blent-setup-result:  uinput=ok evdi=ready boot-capacity=1",
    ] {
        assert_eq!(report(line), None, "{line:?}");
    }
    assert_eq!(setup_report("no result line"), None);
}

#[test]
fn t2111_setup_outcome_requires_input_and_confirmed_boot_capacity() {
    use SetupOutcome::*;
    for (line, success, requested, expected) in [
        (
            "uinput=ok evdi=ready boot-capacity=1",
            true,
            1,
            Some(Complete),
        ),
        ("uinput=ok evdi=ready boot-capacity=1", false, 1, None),
        (
            "uinput=ok evdi=deferred boot-capacity=2",
            false,
            2,
            Some(RebootRequired { boot_capacity: 2 }),
        ),
        (
            "uinput=ok evdi=deferred boot-capacity=4294967295",
            false,
            4,
            Some(RebootRequired {
                boot_capacity: u32::MAX,
            }),
        ),
        (
            "uinput=ok evdi=deferred boot-capacity=1",
            false,
            2,
            Some(BootCapacityShort {
                boot_capacity: Some(1),
                requested: 2,
            }),
        ),
        (
            "uinput=ok evdi=ready boot-capacity=1",
            true,
            2,
            Some(BootCapacityShort {
                boot_capacity: Some(1),
                requested: 2,
            }),
        ),
        (
            "uinput=ok evdi=deferred boot-capacity=unknown",
            false,
            1,
            Some(BootCapacityShort {
                boot_capacity: None,
                requested: 1,
            }),
        ),
        (
            "uinput=failed evdi=deferred boot-capacity=2",
            false,
            2,
            None,
        ),
        ("uinput=failed evdi=ready boot-capacity=2", false, 2, None),
    ] {
        let parsed = report(&format!("blent-setup-result: {line}")).unwrap();
        assert_eq!(
            setup_outcome(&parsed, success, requested),
            expected,
            "{line} {success} {requested}"
        );
    }
}
