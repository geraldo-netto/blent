use super::report::Report;
use super::tablet::{
    check_tablet_session, check_tablet_with, diagnostic_sessions, report_app, report_empty_tablets,
    report_forwarding,
};
use crate::config::FileConfig;
use blent_config::{
    connection::pairing::PeerId,
    tablets::{Identity, TabletSession},
};
use std::os::unix::fs::PermissionsExt;
fn native() -> TabletSession {
    TabletSession {
        identity: Identity::UsbPeer(PeerId::parse("ab".repeat(32)).unwrap()),
        instance: 0,
        video_port: 8890,
        input_port: 8891,
    }
}
#[tokio::test]
async fn t922_doctor_reports_native_display_without_adb() {
    let mut report = Report::new();
    let selected = check_tablet_with(
        &mut report,
        &FileConfig::default(),
        "/missing-t922-adb",
        Some(vec![native()]),
    )
    .await;
    assert!(selected.is_empty(), "native peer became an ADB candidate");
    let messages = report.messages.borrow().join("\n");
    assert!(
        messages.contains("USB tablet (abababababab)"),
        "T922 native status lost without ADB: {messages}"
    );
    assert_eq!((report.warnings, report.failures), (0, 0));
}
#[tokio::test]
async fn t922_native_status_cannot_dispatch_adb_device_commands() {
    let root = tempfile::tempdir().unwrap();
    let adb = root.path().join("adb");
    std::fs::write(&adb, "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$0.log\"\n").unwrap();
    std::fs::set_permissions(&adb, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut report = Report::new();
    check_tablet_session(
        &mut report,
        &FileConfig::default(),
        adb.to_str().unwrap(),
        &native(),
    )
    .await;
    assert!(
        !adb.with_extension("log").exists(),
        "T922 native identity dispatched ADB commands"
    );
}
#[tokio::test]
async fn t922_mixed_status_survives_failed_adb_inventory() {
    let mut adb = native();
    adb.instance = 1;
    adb.identity = Identity::Adb("missing".into());
    let mut report = Report::new();
    let selected = check_tablet_with(
        &mut report,
        &FileConfig::default(),
        "/missing-t922-adb",
        Some(vec![native(), adb]),
    )
    .await;
    assert!(selected.is_empty());
    let messages = report.messages.borrow().join("\n");
    assert!(messages.contains("USB tablet (abababababab)"));
    assert!(messages.contains("no longer reachable"));
    assert_eq!((report.warnings, report.failures), (2, 0));
}
#[tokio::test]
async fn t922_adb_inventory_failures_and_empty_reports_remain_visible() {
    for sessions in [None, Some(vec![])] {
        let mut report = Report::new();
        assert!(check_tablet_with(
            &mut report,
            &FileConfig::default(),
            "/missing-t922-adb",
            sessions
        )
        .await
        .is_empty());
        assert_eq!(report.warnings, 1);
    }
    let mut report = Report::new();
    let unauthorized = blent::adb_inventory::Inventory {
        unauthorized: true,
        ..Default::default()
    };
    report_empty_tablets(&mut report, &unauthorized, 30);
    assert_eq!(report.failures, 1);
    report_empty_tablets(&mut report, &Default::default(), 30);
    assert_eq!(report.warnings, 1);
    // T2498: offline and unauthorized transports are reported independently.
    let both = blent::adb_inventory::Inventory {
        unauthorized: true,
        offline: vec!["A".into(), "B".into()],
        ..Default::default()
    };
    report_empty_tablets(&mut report, &both, 30);
    assert_eq!((report.failures, report.warnings), (3, 1));
    report_empty_tablets(&mut report, &both, 0);
    let messages = report.messages.borrow().join("\n");
    // T2499: the hint names the configured automatic reset, or that it is off.
    assert!(messages.contains("resets the USB link after 30 s offline"));
    assert!(messages.contains("automatic USB reset is off (adb_offline_reset_seconds = 0)"));
    assert!(report
        .messages
        .borrow()
        .iter()
        .any(|message| message == "tablet: ADB connection offline: A, B"));
    assert_eq!(
        blent::adb_inventory::parse(
            "List of devices attached\n\nBAD\toffline\n192.0.2.1:5555\tdevice\nUSB\tdevice\n"
        )
        .unwrap(),
        ["USB", "192.0.2.1:5555"]
    );
}

#[tokio::test]
async fn t1516_missing_app_remains_a_diagnostic_candidate() {
    let root = tempfile::tempdir().unwrap();
    let adb = root.path().join("adb");
    std::fs::write(
        &adb,
        "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$0.log\"\ncase \"$*\" in\n  *'pm path io.github.geraldo_netto.blent') exit 1;;\n  *'getprop ro.serialno') printf '%s\\n' 'T1516-PHYSICAL';;\nesac\n",
    ).unwrap();
    std::fs::set_permissions(&adb, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut report = Report::new();
    let config = FileConfig::default();
    let sessions = diagnostic_sessions(
        &mut report,
        &config,
        adb.to_str().unwrap(),
        &["T1516-TABLET".into()],
        None,
    )
    .await;
    assert_eq!(
        sessions.len(),
        1,
        "T1516 missing package hid the diagnostic candidate"
    );
    assert_eq!(sessions[0].identity.adb_serial(), Some("T1516-TABLET"));
    assert!(!std::fs::read_to_string(adb.with_extension("log"))
        .unwrap()
        .contains("pm path"));
    check_tablet_session(&mut report, &config, adb.to_str().unwrap(), &sessions[0]).await;
    let messages = report.messages.borrow().join("\n");
    assert!(
        messages.contains("io.github.geraldo_netto.blent not installed"),
        "{messages}"
    );
    assert!(
        messages.contains("adb -s T1516-TABLET install -r -g blent.apk"),
        "{messages}"
    );
    let calls = std::fs::read_to_string(adb.with_extension("log")).unwrap();
    assert!(
        calls.matches("pm path").count() == 1,
        "package presence must be checked once after selection: {calls}"
    );
}

#[test]
fn t2199_ambiguous_reverse_listing_never_confirms_forwarding() {
    let mut report = Report::new();
    report_forwarding(
        &mut report,
        (crate::APP_VIDEO_PORT, crate::APP_INPUT_PORT),
        "USB",
        "USB tcp:8890 tcp:8890\nUSB tcp:8890 tcp:8890\nextra USB tcp:8891 tcp:8891\n",
    );
    assert!(report.warnings > 0);
    assert!(!report
        .messages
        .borrow()
        .iter()
        .any(|message| message.contains(": forwarded to")));
}

#[tokio::test]
async fn t2199_serial_containing_unauthorized_is_not_an_authorization_failure() {
    let root = tempfile::tempdir().unwrap();
    let adb = root.path().join("adb");
    std::fs::write(
        &adb,
        "#!/bin/sh\nprintf 'List of devices attached\\nunauthorized-tablet\\toffline\\n'\n",
    )
    .unwrap();
    std::fs::set_permissions(&adb, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut report = Report::new();
    check_tablet_with(
        &mut report,
        &FileConfig::default(),
        adb.to_str().unwrap(),
        Some(vec![]),
    )
    .await;
    // T2498: an offline transport is a failure, but never an authorization one.
    assert_eq!(report.failures, 1);
    assert_eq!(report.warnings, 0);
    let messages = report.messages.borrow().join("\n");
    assert!(messages.contains("ADB connection offline: unauthorized-tablet"));
    assert!(!messages.contains("Allow USB debugging"));
}

#[test]
fn t2199_conflicts_and_unknown_package_presence_require_inspection() {
    let mut report = Report::new();
    report_forwarding(
        &mut report,
        (crate::APP_VIDEO_PORT, crate::APP_INPUT_PORT),
        "USB",
        "USB tcp:8890 tcp:12345\nUSB tcp:8891 tcp:8891\n",
    );
    report_app(&mut report, "USB", None);
    report_app(&mut report, "USB", Some(true));
    let messages = report.messages.borrow().join("\n");
    assert_eq!(report.warnings, 2);
    assert!(messages.contains("inspect adb -s USB reverse --list"));
    assert!(messages.contains("could not determine package presence"));
    assert!(messages.contains("tablet app: installed"));
    assert!(blent::adb_inventory::parse("List of devices attached\nshort\nUSB device\n").is_none());
}
