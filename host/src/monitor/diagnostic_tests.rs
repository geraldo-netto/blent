use super::*;

#[tokio::test]
async fn t929_missing_adb_reports_only_the_build_supported_requirement() {
    const TEST: &str =
        "monitor::diagnostic_tests::t929_missing_adb_reports_only_the_build_supported_requirement";
    if std::env::var_os("BLENT_T929_DIAGNOSTIC").is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", TEST, "--nocapture"])
            .env("BLENT_T929_DIAGNOSTIC", "1")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    crate::test_logging::enable();
    let mut state = super::tests::fixture();
    state.queue_inventory(false);
    let result = tokio::time::timeout(Duration::from_secs(2), state.inventory.join_next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(matches!(result, Inventory::Devices { devices: None, .. }));
    state.inventory_ready(result);
    state.stop().await;
    let message = crate::test_logging::text();
    #[cfg(feature = "accessory-transport")]
    {
        assert!(
            !message.contains("install android-tools (or adb) and restart"),
            "T929 native USB was described as requiring ADB: {message}"
        );
        assert!(message.contains("Direct USB does not require ADB"));
    }
    #[cfg(not(feature = "accessory-transport"))]
    assert!(message.contains("install android-tools (or adb) and restart"));
}

#[tokio::test]
async fn t2684_inventory_join_failure_is_not_an_empty_listing() {
    if super::tests::isolated(
        "monitor::diagnostic_tests::t2684_inventory_join_failure_is_not_an_empty_listing",
    ) {
        return;
    }
    crate::test_logging::enable();
    let mut state = super::tests::fixture();
    state.current = Some("live".into());
    state.ready.insert("live".into());
    let owner = DisplayOwner::Adb("live".into());
    let ticket = state.slots.reserve(owner.clone(), 0).unwrap();
    state.inventory.spawn(std::future::pending());
    state.inventory.abort_all();
    state.queue_inventory(false);
    assert_eq!(state.inventory.len(), 1);
    let failed = state.inventory.join_next().await;
    assert!(matches!(&failed, Some(Err(error)) if error.is_cancelled()));
    apply_event(&mut state, Event::Inventory(failed)).await;
    assert_eq!(state.slots.owner(ticket), Some(&owner));
    assert!(state.ready.contains("live"));
    state.inventory.spawn(async {
        Inventory::Devices {
            devices: Some(vec!["live".into()]),
            offline: Some(Vec::new()),
            synthetic: Vec::new(),
            reconnect: None,
        }
    });
    let next = state.inventory.join_next().await;
    apply_event(&mut state, Event::Inventory(next)).await;
    assert!(state.discovery.present("live"));
    assert_eq!(state.slots.owner(ticket), Some(&owner));
    state.stop().await;
    let log = crate::test_logging::text();
    assert_eq!(
        log.matches("ADB inventory task failed").count(),
        1,
        "T2684 {log}"
    );
}
