//! T1270: dependency and connection instructions match the available route.
use super::*;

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

#[test]
fn t1270_missing_adb_is_not_a_direct_usb_setup_failure() {
    let (_root, mut app) = settings_test_app(Tab::Video);
    std::sync::Arc::make_mut(&mut app.status.lock().unwrap()).adb_ok = false;
    let text = rendered(&mut app, |app, ui| {
        let status = app.status.lock().unwrap().clone();
        app.show_setup(ui, &status);
    });
    assert!(!text.contains("Setup needed"), "T1270: {text}");
    assert!(text.contains("ADB is optional"), "T1270: {text}");
    assert!(text.contains("camera or audio"), "T1270: {text}");
    assert!(!app.busy());
}

#[test]
fn t1270_disconnected_help_offers_direct_usb_without_debugging() {
    let (_root, mut app) = settings_test_app(Tab::Video);
    for running in [false, true] {
        std::sync::Arc::make_mut(&mut app.status.lock().unwrap()).daemon_running = running;
        let text = rendered(&mut app, |app, ui| {
            let status = app.status.lock().unwrap().clone();
            app.show_status(ui, &status);
        });
        assert!(text.contains("without USB debugging"), "T1270: {text}");
        assert!(
            !text.contains("enable USB debugging and allow"),
            "T1270: {text}"
        );
        assert!(!app.busy());
    }
}

#[test]
fn t1270_optional_adb_does_not_hide_display_prerequisites() {
    let (_root, mut app) = settings_test_app(Tab::Video);
    {
        let mut guard = app.status.lock().unwrap();
        let status = std::sync::Arc::make_mut(&mut guard);
        status.adb_ok = false;
        status.ffmpeg_ok = false;
        status.evdi = blent_config::display_capacity::Observation::Devices(0);
    }
    let text = rendered(&mut app, |app, ui| {
        let status = app.status.lock().unwrap().clone();
        app.show_setup(ui, &status);
    });
    assert!(text.contains("Setup needed"), "T1270: {text}");
    assert!(text.contains("ffmpeg"), "T1270: {text}");
    assert!(text.contains("Set up display and input"), "T1270: {text}");
    assert!(text.contains("ADB is optional"), "T1270: {text}");
}

#[test]
fn t1270_connection_help_matches_each_capability_combination() {
    let (_root, mut app) = settings_test_app(Tab::Video);
    for direct_usb in [false, true] {
        for adb in [false, true] {
            let text = rendered(&mut app, |_, ui| {
                crate::connection_guidance::show(ui, direct_usb, adb);
            });
            assert_eq!(
                text.contains("without USB debugging"),
                direct_usb,
                "T1270: {text}"
            );
            assert_eq!(
                text.contains("On your computer, select Find USB devices"),
                direct_usb,
                "T2034: {text}"
            );
            assert_eq!(
                text.contains("approve the matching fingerprints on your tablet"),
                direct_usb,
                "T2034: {text}"
            );
            assert_eq!(text.contains("For an ADB connection"), adb, "T1270: {text}");
            assert_eq!(
                text.contains("No supported connection route"),
                !direct_usb && !adb,
                "T1270: {text}"
            );
        }
    }
}

#[test]
fn t1790_connections_distinguishes_adb_from_direct_usb() {
    let (_root, mut app) = settings_test_app(Tab::Connections);
    std::sync::Arc::make_mut(&mut app.status.lock().unwrap()).tablets =
        vec![blent_config::workspace::Device::new(
            blent_config::tablets::Identity::Adb("known-adb".into()),
            "Known tablet".into(),
            blent_config::workspace::Presence::Connected,
            false,
        )
        .unwrap()]
        .into();
    let context = egui::Context::default();
    window_test_frame(&mut app, &context, vec![]);
    let labels = window_test_frame(&mut app, &context, vec![]);
    for expected in [
        "USB debugging (ADB)",
        "Direct USB",
        "Observed ADB tablet: Known tablet",
    ] {
        assert!(
            labels.iter().any(|(text, _)| text == expected),
            "T1790 missing route guidance: {expected}"
        );
    }
    click_settings_text(&mut app, &context, "Open Tablets", window_test_frame);
    assert!(app.tab == Tab::Overview);
    assert!(app.camera.backend.is_none());
}

#[cfg(target_os = "linux")]
#[test]
fn t2435_adb_route_guidance_explains_manual_unassigned_inventory_refresh() {
    let (_root, mut app) = settings_test_app(Tab::Connections);
    let labels = rendered(&mut app, |_, ui| {
        crate::connection_guidance::routes(ui, true, &[], "Open Tablets");
    });
    assert!(labels.contains("Refresh the device list"), "{labels}");
    assert!(labels.contains("authorize this computer"), "{labels}");
    assert!(!labels.contains("appear automatically"), "{labels}");
}

#[test]
fn t1790_unavailable_adb_and_usb_identity_are_not_reported_as_adb() {
    let (_root, mut app) = settings_test_app(Tab::Connections);
    let usb = blent_config::workspace::Device::new(
        blent_config::tablets::Identity::UsbPeer(
            blent_config::connection::pairing::PeerId::parse("ab".repeat(32)).unwrap(),
        ),
        "USB only".into(),
        blent_config::workspace::Presence::Connected,
        false,
    )
    .unwrap();
    let labels = rendered(&mut app, |_, ui| {
        crate::connection_guidance::routes(ui, false, std::slice::from_ref(&usb), "Open Tablets");
    });
    assert!(labels.contains("ADB is unavailable"));
    assert!(!labels.contains("Observed ADB tablet"));
}

#[test]
fn t2142_empty_workspace_shows_discovery_failure_and_available_routes() {
    let (_root, mut app) = settings_test_app(Tab::Overview);
    let status = Status {
        inventory_error: Some("inventory unavailable".into()),
        adb_ok: true,
        ..Default::default()
    };
    let text = rendered(&mut app, |app, ui| app.show_resources(ui, &status));
    assert!(text.contains("Tablet discovery: inventory unavailable"));
    assert!(text.contains("Connect your first tablet"));
    assert!(text.contains("For an ADB connection"));
    assert_eq!(
        text.contains("without USB debugging"),
        crate::connection_settings::DIRECT_USB_SUPPORTED
    );
}
