//! T497: mapping admission and retries use private command adapters only.
use super::kwin::{map_kwin_device, map_kwin_pass, target_output};
use super::x11::x11_query;
use super::*;
use std::collections::HashSet;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::Duration;

const TEST: &str =
    "input::mapping::coverage_tests::t497_mapping_retries_verify_device_ownership_and_readback";
const SCREEN: &str = r#"#!/bin/sh
printf '%s\n' "$*" >> "$HOME/screen-calls"
/bin/cat "$HOME/outputs"
"#;
const BUS: &str = r#"#!/bin/sh
printf '%s\n' "$*" >> "$HOME/bus-calls"
case "$*" in
  *available*) printf 'b true\n';;
  *devicesSysNames*) /bin/cat "$HOME/devices";;
  *set-property*)
    [ ! -f "$HOME/refuse" ] || exit 17
    for value do :; done
    printf 's "%s"\n' "$value" > "$HOME/mapped";;
  *outputName*) /bin/cat "$HOME/readback";;
  *name*) /bin/cat "$HOME/name";;
  *) exit 42;;
esac
"#;

fn isolated(test: &str) {
    let dir = tempfile::tempdir().unwrap();
    for (name, source) in [("kscreen-doctor", SCREEN), ("busctl", BUS)] {
        let path = dir.path().join(name);
        std::fs::write(&path, source).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test, "--nocapture"])
        .env("BLENT_T497_MAPPING", "1")
        .env("HOME", dir.path())
        .env("PATH", dir.path())
        .env("XDG_RUNTIME_DIR", dir.path())
        .env("XDG_SESSION_TYPE", "wayland")
        .output()
        .unwrap();
    print!("{}", String::from_utf8_lossy(&output.stdout));
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn outputs(root: &Path, inventory: &str) {
    std::fs::write(root.join("outputs"), inventory).unwrap();
}

fn physical(root: &Path) {
    outputs(
        root,
        r#"{"outputs":[{"id":1,"name":"fixture-physical","enabled":true,"priority":1}]}"#,
    );
}

async fn target_contract(root: &Path) {
    physical(root);
    assert_eq!(
        target_output(
            &crate::native_commands::AcknowledgedCommands,
            true,
            None,
            Duration::ZERO,
            None
        )
        .await
        .as_deref(),
        Some("fixture-physical")
    );
    outputs(root, r#"{"outputs":[]}"#);
    assert!(target_output(
        &crate::native_commands::AcknowledgedCommands,
        true,
        None,
        Duration::ZERO,
        None
    )
    .await
    .is_none());
    assert!(target_output(
        &crate::native_commands::AcknowledgedCommands,
        true,
        None,
        Duration::from_millis(1),
        None
    )
    .await
    .is_none());
    outputs(root, "invalid");
    assert!(target_output(
        &crate::native_commands::AcknowledgedCommands,
        true,
        None,
        Duration::ZERO,
        None
    )
    .await
    .is_none());
    assert!(target_output(
        &crate::native_commands::AcknowledgedCommands,
        false,
        Some(u32::MAX),
        Duration::ZERO,
        None
    )
    .await
    .is_none());
    connector_contract(root).await;
}

async fn connector_contract(root: &Path) {
    let names = [crate::vdisplay::EvdiConnector {
        name: "fixture-evdi".into(),
        card: 127,
        edid: Vec::new(),
        connected: true,
    }];
    assert_eq!(
        target_output(
            &crate::native_commands::AcknowledgedCommands,
            false,
            Some(127),
            Duration::ZERO,
            Some(&names)
        )
        .await
        .as_deref(),
        Some("fixture-evdi")
    );
    outputs(root, r#"{"outputs":[]}"#);
    assert_eq!(
        target_output(
            &crate::native_commands::AcknowledgedCommands,
            false,
            Some(127),
            Duration::ZERO,
            Some(&names)
        )
        .await
        .as_deref(),
        Some("fixture-evdi")
    );
    outputs(
        root,
        r#"{"outputs":[{"name":"fixture-evdi","enabled":true}]}"#,
    );
    assert_eq!(
        target_output(
            &crate::native_commands::AcknowledgedCommands,
            false,
            Some(127),
            Duration::ZERO,
            Some(&names)
        )
        .await
        .as_deref(),
        Some("fixture-evdi")
    );
    assert!(target_output(
        &crate::native_commands::AcknowledgedCommands,
        false,
        Some(u32::MAX),
        Duration::ZERO,
        Some(&names)
    )
    .await
    .is_none());
    assert!(target_output(
        &crate::native_commands::AcknowledgedCommands,
        false,
        None,
        Duration::ZERO,
        Some(&[])
    )
    .await
    .is_none());
}

async fn device_contract(root: &Path, identity: &DeviceIdentity) {
    assert!(
        !map_kwin_device(
            &crate::native_commands::AcknowledgedCommands,
            "event7",
            identity,
            "fixture-physical",
            &mut HashSet::new()
        )
        .await
    );
    std::fs::write(root.join("name"), "s \"Other input\"").unwrap();
    assert!(
        !map_kwin_device(
            &crate::native_commands::AcknowledgedCommands,
            "event7",
            identity,
            "fixture-physical",
            &mut HashSet::new()
        )
        .await
    );
    assert!(!root.join("mapped").exists());
    std::fs::write(root.join("name"), format!("s \"{}\"", identity.pen)).unwrap();
    std::fs::write(root.join("refuse"), "").unwrap();
    assert!(
        !map_kwin_device(
            &crate::native_commands::AcknowledgedCommands,
            "event7",
            identity,
            "fixture-physical",
            &mut HashSet::new()
        )
        .await
    );
    std::fs::remove_file(root.join("refuse")).unwrap();
    std::fs::write(root.join("readback"), "s \"wrong-output\"").unwrap();
    assert!(
        !map_kwin_device(
            &crate::native_commands::AcknowledgedCommands,
            "event7",
            identity,
            "fixture-physical",
            &mut HashSet::new()
        )
        .await
    );
    std::fs::write(root.join("readback"), "s \"fixture-physical\"").unwrap();
    assert!(
        map_kwin_device(
            &crate::native_commands::AcknowledgedCommands,
            "event7",
            identity,
            "fixture-physical",
            &mut HashSet::new()
        )
        .await
    );
    assert_eq!(
        std::fs::read_to_string(root.join("mapped")).unwrap(),
        "s \"fixture-physical\"\n"
    );
}

async fn mapping_contract(root: &Path, identity: &DeviceIdentity) {
    map_devices_to_output(
        blent_config::desktop::Desktop::KdeWayland,
        &crate::native_commands::AcknowledgedCommands,
        true,
        identity,
        None,
        0,
    )
    .await;
    physical(root);
    map_devices_to_output(
        blent_config::desktop::Desktop::KdeWayland,
        &crate::native_commands::AcknowledgedCommands,
        true,
        identity,
        None,
        1,
    )
    .await;
    assert!(crate::test_logging::text().contains("KWin did not answer"));
    std::fs::write(root.join("devices"), "as 1 \"event7\"").unwrap();
    map_devices_to_output(
        blent_config::desktop::Desktop::KdeWayland,
        &crate::native_commands::AcknowledgedCommands,
        true,
        identity,
        None,
        1,
    )
    .await;
    std::fs::write(root.join("devices"), "as 0").unwrap();
    map_devices_to_output(
        blent_config::desktop::Desktop::KdeWayland,
        &crate::native_commands::AcknowledgedCommands,
        true,
        identity,
        None,
        1,
    )
    .await;
    assert!(crate::test_logging::text().contains("did not appear in KWin"));
    outputs(root, "invalid");
    map_devices_to_output(
        blent_config::desktop::Desktop::KdeWayland,
        &crate::native_commands::AcknowledgedCommands,
        true,
        identity,
        None,
        1,
    )
    .await;
    map_devices_to_output(
        blent_config::desktop::Desktop::KdeWayland,
        &crate::native_commands::AcknowledgedCommands,
        false,
        identity,
        Some(u32::MAX),
        1,
    )
    .await;
    let logs = crate::test_logging::text();
    assert!(logs.contains("No physical output found"));
    assert!(logs.contains("No EVDI output found"));
}

async fn adapter_failures(root: &Path) {
    assert!(x11_query(
        &crate::native_commands::AcknowledgedCommands,
        "missing-t497-xinput",
        &[],
        "fixture-xinput",
        "fixture failure"
    )
    .await
    .is_none());
    assert!(x11_query(
        &crate::native_commands::AcknowledgedCommands,
        root.join("busctl").to_str().unwrap(),
        &["unknown"],
        "fixture-bus",
        "fixture command failed"
    )
    .await
    .is_none());
    let (mode, mut updates) = tokio::sync::watch::channel(false);
    super::super::settings::apply_tablet_mode(
        &mode,
        true,
        blent_config::InputDevices {
            pen: true,
            ..blent_config::InputDevices::NONE
        },
    );
    assert!(*updates.borrow_and_update());
    super::super::settings::apply_tablet_mode(
        &mode,
        false,
        blent_config::InputDevices {
            pen: true,
            ..blent_config::InputDevices::NONE
        },
    );
    assert!(!*updates.borrow_and_update());
    let logs = crate::test_logging::text();
    for message in [
        "needs fixture-xinput",
        "fixture command failed",
        "Tablet switched to pen-only mode",
        "Tablet switched to second-screen mode",
    ] {
        assert!(
            logs.contains(message),
            "T497 missing adapter diagnostic: {message}"
        );
    }
}

#[tokio::test]
async fn t497_mapping_retries_verify_device_ownership_and_readback() {
    if std::env::var_os("BLENT_T497_MAPPING").is_none() {
        isolated(TEST);
        return;
    }
    crate::test_logging::enable();
    let root = std::path::PathBuf::from(std::env::var_os("HOME").unwrap());
    let identity = DeviceIdentity::for_instance(127).unwrap();
    target_contract(&root).await;
    device_contract(&root, &identity).await;
    mapping_contract(&root, &identity).await;
    adapter_failures(&root).await;
}

#[tokio::test]
async fn t1507_delayed_device_limits_foreign_name_reads_and_verifies_the_mapping() {
    if std::env::var_os("BLENT_T497_MAPPING").is_none() {
        isolated("input::mapping::coverage_tests::t1507_delayed_device_limits_foreign_name_reads_and_verifies_the_mapping");
        return;
    }
    let root = std::path::PathBuf::from(std::env::var_os("HOME").unwrap());
    physical(&root);
    let script = r#"#!/bin/sh
printf '%s\n' "$*" >> "$HOME/bus-calls"
case "$*" in
 *available*) echo 'b true';;
 *devicesSysNames*)
   echo x >> "$HOME/pass"
   set -- event0 event1 event2 event3 event4 event5 event6 event7
   [ "$(/usr/bin/wc -l < "$HOME/pass")" -lt 4 ] || set -- "$@" event8
   printf 'as %s' "$#"; printf ' "%s"' "$@"; echo;;
 *set-property*) exit 0;;
 *outputName*) echo 's "fixture-physical"';;
 *event8*name*) echo 's "Blent Touch"';;
 *name*) echo 's "Other input"';;
 *) exit 42;;
esac
"#;
    std::fs::write(root.join("busctl"), script).unwrap();
    let start = std::time::Instant::now();
    map_devices_to_output(
        blent_config::desktop::Desktop::KdeWayland,
        &crate::native_commands::AcknowledgedCommands,
        true,
        &DeviceIdentity::for_instance(0).unwrap(),
        None,
        1,
    )
    .await;
    let trace = std::fs::read_to_string(root.join("bus-calls")).unwrap();
    let reads = trace.lines().filter(|l| l.ends_with(" name")).count();
    let sets = trace.lines().filter(|l| l.contains("set-property")).count();
    let verified = trace.lines().filter(|l| l.ends_with(" outputName")).count();
    println!("T1507 {} busctl processes, {reads} name reads, {sets} writes, {verified} readbacks, {:?} to mapped", trace.lines().count(), start.elapsed());
    assert_eq!((sets, verified), (1, 1));
    assert_eq!(reads, 9);
}

#[tokio::test]
async fn t1507_returning_sysname_gets_fresh_ownership_and_failed_reads_retry() {
    if std::env::var_os("BLENT_T497_MAPPING").is_none() {
        isolated("input::mapping::coverage_tests::t1507_returning_sysname_gets_fresh_ownership_and_failed_reads_retry");
        return;
    }
    let root = std::path::PathBuf::from(std::env::var_os("HOME").unwrap());
    let ident = DeviceIdentity::for_instance(0).unwrap();
    let commands = &crate::native_commands::AcknowledgedCommands;
    let mut foreign = HashSet::new();
    let sysname = || vec!["event7".to_owned()];
    assert_eq!(
        map_kwin_pass(commands, sysname(), &ident, "screen", &mut foreign).await,
        0
    );
    assert!(foreign.is_empty());
    std::fs::write(root.join("name"), "s \"external\"").unwrap();
    assert_eq!(
        map_kwin_pass(commands, sysname(), &ident, "screen", &mut foreign).await,
        0
    );
    assert!(foreign.contains("event7"));
    assert_eq!(
        map_kwin_pass(commands, vec![], &ident, "screen", &mut foreign).await,
        0
    );
    assert!(foreign.is_empty());
    std::fs::write(root.join("name"), format!("s \"{}\"", ident.touch)).unwrap();
    std::fs::write(root.join("readback"), "s \"screen\"").unwrap();
    assert_eq!(
        map_kwin_pass(commands, sysname(), &ident, "screen", &mut foreign).await,
        1
    );
    assert!(foreign.is_empty());
}

#[tokio::test]
async fn t2195_unsupported_desktop_reports_manual_mapping_without_native_commands() {
    struct NoCommands;
    impl CommandPort for NoCommands {
        fn output<'a>(
            &'a self,
            program: &'a str,
            _: &'a [&'a str],
        ) -> std::pin::Pin<
            Box<
                dyn std::future::Future<Output = std::io::Result<std::process::Output>> + Send + 'a,
            >,
        > {
            panic!("unexpected command on unsupported desktop: {program}")
        }
    }
    const NAME: &str = "input::mapping::coverage_tests::t2195_unsupported_desktop_reports_manual_mapping_without_native_commands";
    if crate::test_logging::isolated(NAME) {
        return;
    }
    for _ in 0..2 {
        map_devices_to_output(
            blent_config::desktop::Desktop::Other,
            &NoCommands,
            true,
            &DeviceIdentity::for_instance(0).unwrap(),
            None,
            1,
        )
        .await;
    }
    assert_eq!(
        crate::test_logging::text()
            .matches("manual mapping")
            .count(),
        1
    );
}

#[tokio::test]
async fn t2198_kwin_last_attempt_refreshes_negative_ownership() {
    const TEST: &str =
        "input::mapping::coverage_tests::t2198_kwin_last_attempt_refreshes_negative_ownership";
    if std::env::var_os("BLENT_T497_MAPPING").is_none() {
        isolated(TEST);
        return;
    }
    let root = std::path::PathBuf::from(std::env::var_os("HOME").unwrap());
    physical(&root);
    let script = r#"#!/bin/sh
printf '%s\n' "$*" >> "$HOME/bus-calls"
case "$*" in
 *available*) echo 'b true';;
 *devicesSysNames*) echo x >> "$HOME/pass"; echo 'as 1 "event7"';;
 *set-property*) exit 0;;
 *outputName*) echo 's "fixture-physical"';;
 *name*)
   if [ "$(/usr/bin/wc -l < "$HOME/pass")" -eq 20 ]; then
     echo 's "Blent Touch"'
   else
     echo 's "Other input"'
   fi;;
 *) exit 42;;
esac
"#;
    std::fs::write(root.join("busctl"), script).unwrap();
    map_devices_to_output(
        blent_config::desktop::Desktop::KdeWayland,
        &crate::native_commands::AcknowledgedCommands,
        true,
        &DeviceIdentity::for_instance(0).unwrap(),
        None,
        1,
    )
    .await;
    assert_eq!(
        std::fs::read_to_string(root.join("pass"))
            .unwrap()
            .lines()
            .count(),
        20
    );
    let trace = std::fs::read_to_string(root.join("bus-calls")).unwrap();
    assert_eq!(
        trace.lines().filter(|line| line.ends_with(" name")).count(),
        6
    );
    assert_eq!(
        trace
            .lines()
            .filter(|line| line.ends_with(" outputName"))
            .count(),
        1
    );
}
