//! T443: failed inventory commands do not mean every tablet disconnected.
use super::*;
use std::os::unix::fs::PermissionsExt;

fn fake_inventory(root: &std::path::Path) -> PathBuf {
    let path = root.join("adb");
    std::fs::write(
        &path,
        r#"#!/bin/sh
if [ "$1" = devices ]; then
    case "$(cat "$0.mode")" in
        failure) echo 'error: daemon unavailable' >&2; exit 1;;
        timeout) exec sleep 30;;
        malformed) echo 'not an inventory'; exit 0;;
        bad-status) printf 'List of devices attached\nOLD\tdevice\n'; exit 1;;
        empty) printf 'List of devices attached\n'; exit 0;;
        offline) printf 'List of devices attached\nOLD\toffline\n'; exit 0;;
    esac
fi
if [ "$4" = getprop ]; then echo old-identity; fi
if [ "$4" = pm ]; then echo package:/base.apk; fi
"#,
    )
    .unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    path
}

async fn inventory_case(mode: &str) -> (bool, bool) {
    let root = tempfile::tempdir().unwrap();
    let adb = fake_inventory(root.path());
    std::fs::write(adb.with_extension("mode"), mode).unwrap();
    let mut state = super::tests::fixture();
    state.config.adb = adb.to_str().unwrap().into();
    state.config.extra.max_tablets = 1;
    state.slots = Slots::new(1).unwrap();
    state.current = Some("OLD".into());
    state.ready.insert("OLD".into());
    state
        .slots
        .reserve(DisplayOwner::Adb("OLD".into()), 0)
        .unwrap();
    state.config.tablet.begin(Some("old-identity".into()));
    state.checked_adb = true;
    state
        .discovery
        .refresh(vec!["OLD".into()], &state.config.adb);
    let (serial, identity) = state.discovery.next().await.unwrap();
    state.probe_ready(serial, identity);
    let accepted = state.config.tablet.lease();
    state.queue_inventory(false);
    let result = tokio::time::timeout(Duration::from_secs(7), state.inventory.join_next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    state.inventory_ready(result);
    state.reconcile().await;
    let outcome = (
        state.current.as_deref() == Some("OLD"),
        accepted.apply(|| {}),
    );
    state.stop().await;
    outcome
}

#[tokio::test]
async fn t443_failed_inventory_preserves_assignment_and_accepted_lease() {
    for mode in ["failure", "malformed", "timeout"] {
        assert_eq!(inventory_case(mode).await, (true, true), "T443: {mode}");
    }
}

#[tokio::test]
async fn t443_confirmed_empty_inventory_retires_assignment() {
    assert_eq!(inventory_case("empty").await, (false, false));
}

#[tokio::test]
async fn t443_failed_exit_never_publishes_plausible_partial_inventory() {
    let root = tempfile::tempdir().unwrap();
    let adb = fake_inventory(root.path());
    std::fs::write(adb.with_extension("mode"), "bad-status").unwrap();
    assert_eq!(
        crate::adb_inventory::query(adb.to_str().unwrap()).await,
        None
    );
    assert_eq!(crate::adb_inventory::query("/missing-t443-adb").await, None);
}

#[tokio::test]
async fn t2335_busy_inventory_preserves_due_recovery_until_admission() {
    if super::tests::isolated(
        "monitor::inventory_tests::t2335_busy_inventory_preserves_due_recovery_until_admission",
    ) {
        return;
    }
    let mut state = super::tests::fixture();
    let due = Instant::now() - Duration::from_secs(11);
    state.last_reconnect = due;
    state.inventory.spawn(std::future::pending());
    for _ in 0..8 {
        state.tick();
        assert_eq!(state.last_reconnect, due);
        assert_eq!(state.inventory.len(), 1);
    }
    state.inventory.shutdown().await;
    state.tick();
    assert!(state.last_reconnect > due);
    assert_eq!(state.inventory.len(), 1);
    state.stop().await;
}

fn slow_reconnect(root: &std::path::Path) -> PathBuf {
    let path = root.join("adb");
    std::fs::write(
        &path,
        r#"#!/bin/sh
if [ "$1" = devices ]; then
    echo inventory >> "$0.calls"
    printf 'List of devices attached\n'
elif [ "$1" = connect ]; then
    touch "$0.entered"
    while [ -e "$0.hold" ]; do sleep 0.02; done
    echo "connected to $2"
fi
"#,
    )
    .unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::write(path.with_extension("hold"), "").unwrap();
    blent_config::platform::runtime::runtime_dir().unwrap();
    config::storage::ConfigStore::new(config::config_path().unwrap())
        .update(|config| {
            config.wifi_address = "192.0.2.8:5555".into();
            Ok(())
        })
        .unwrap();
    path
}

#[tokio::test]
async fn t2371_inventory_removal_precedes_delayed_reconnect_and_refresh() {
    if super::tests::isolated(
        "monitor::inventory_tests::t2371_inventory_removal_precedes_delayed_reconnect_and_refresh",
    ) {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let adb = slow_reconnect(root.path());
    let mut state = super::tests::fixture();
    state.config.adb = adb.to_str().unwrap().into();
    state
        .discovery
        .refresh(vec!["OLD".into()], &state.config.adb);
    state.discovery.next().await.unwrap();
    state.queue_inventory(true);
    let result = tokio::time::timeout(Duration::from_secs(2), state.inventory.join_next()).await;
    if result.is_err() {
        std::fs::remove_file(adb.with_extension("hold")).unwrap();
    }
    state.inventory_ready(result.unwrap().unwrap().unwrap());
    assert!(!state.discovery.present("OLD"));
    wait_for_connect(&adb).await;
    for _ in 0..8 {
        state.tick();
        assert_eq!(state.inventory.len(), 1);
    }
    std::fs::remove_file(adb.with_extension("hold")).unwrap();
    let result = state.inventory.join_next().await.unwrap().unwrap();
    state.inventory_ready(result);
    assert!(state.wifi_announced);
    assert_eq!(
        std::fs::read_to_string(adb.with_extension("calls"))
            .unwrap()
            .lines()
            .count(),
        2
    );
    state.queue_inventory(false);
    let result = state.inventory.join_next().await.unwrap().unwrap();
    state.inventory_ready(result);
    assert_eq!(
        std::fs::read_to_string(adb.with_extension("calls"))
            .unwrap()
            .lines()
            .count(),
        3
    );
    state.stop().await;
}

#[tokio::test]
async fn t2371_shutdown_during_reconnect_leaves_native_worker_funded() {
    if super::tests::isolated(
        "monitor::inventory_tests::t2371_shutdown_during_reconnect_leaves_native_worker_funded",
    ) {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let adb = slow_reconnect(root.path());
    let mut state = super::tests::fixture();
    state.config.adb = adb.to_str().unwrap().into();
    state.queue_inventory(true);
    let list = state.inventory.join_next().await.unwrap().unwrap();
    state.inventory_ready(list);
    wait_for_connect(&adb).await;
    state.stop().await;
    std::fs::remove_file(adb.with_extension("hold")).unwrap();
    drop(blent::wifi::ProcessExit);
    // Two inventories through connect and one final compensation observation.
    assert_eq!(
        std::fs::read_to_string(adb.with_extension("calls"))
            .unwrap()
            .lines()
            .count(),
        3
    );
}

async fn wait_for_connect(adb: &std::path::Path) {
    tokio::time::timeout(Duration::from_secs(2), async {
        while !adb.with_extension("entered").exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn t2498_offline_transports_follow_confirmed_inventories_only() {
    let root = tempfile::tempdir().unwrap();
    let adb = fake_inventory(root.path());
    let mut state = super::tests::fixture();
    state.config.adb = adb.to_str().unwrap().into();
    state.checked_adb = true;
    for (mode, expected) in [
        ("offline", vec!["OLD".to_owned()]),
        ("failure", vec!["OLD".to_owned()]),
        ("malformed", vec!["OLD".to_owned()]),
        ("empty", vec![]),
    ] {
        std::fs::write(adb.with_extension("mode"), mode).unwrap();
        state.queue_inventory(false);
        let result = tokio::time::timeout(Duration::from_secs(7), state.inventory.join_next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        state.inventory_ready(result);
        assert_eq!(state.offline.serials(), expected, "T2498: {mode}");
    }
    state.stop().await;
}

static RESETS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

fn record_reset(serial: &str) -> anyhow::Result<()> {
    RESETS.lock().unwrap().push(serial.into());
    assert_ne!(serial, "PANIC", "T2499: simulated adapter panic");
    anyhow::ensure!(serial != "FAIL", "T2499: simulated reset failure");
    Ok(())
}

fn offline_listing(offline: &[&str]) -> Inventory {
    Inventory::Devices {
        devices: Some(vec![]),
        offline: Some(offline.iter().map(|serial| (*serial).to_owned()).collect()),
        synthetic: vec![],
        reconnect: None,
    }
}

#[tokio::test]
async fn t2499_offline_usb_transports_are_reset_one_job_at_a_time() {
    let offline = ["OFF", "FAIL", "PANIC", "192.0.2.1:5555"];
    let mut state = super::tests::fixture();
    state.config.usb_reset = record_reset;
    state.recovery = blent_config::adb_offline::Recovery::new(1);
    state.inventory_ready(offline_listing(&offline));
    assert!(
        state.inventory.is_empty(),
        "the first reset waits for its delay"
    );
    tokio::time::sleep(Duration::from_millis(1100)).await;
    state.inventory.spawn(std::future::pending());
    state.queue_offline_reset();
    assert_eq!(
        state.inventory.len(),
        1,
        "a busy global ADB job defers resets"
    );
    state.inventory.abort_all();
    while state.inventory.join_next().await.is_some() {}
    for _ in 0..3 {
        state.inventory_ready(offline_listing(&offline));
        let result = tokio::time::timeout(Duration::from_secs(5), state.inventory.join_next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(matches!(result, Inventory::Reset { .. }));
        state.inventory_ready(result);
    }
    state.inventory_ready(offline_listing(&offline));
    assert!(state.inventory.is_empty(), "retries back off");
    assert_eq!(*RESETS.lock().unwrap(), ["FAIL", "OFF", "PANIC"]);
    state.stop().await;
}
