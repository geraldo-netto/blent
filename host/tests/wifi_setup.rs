//! T514: Wi-Fi setup requires successful ADB observations before saving a route.
#![cfg(target_os = "linux")]
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Output};

const ADB: &str = r#"#!/bin/sh
printf '%s\n' "$*" >> "$HOME/adb.calls"
case "$BLENT_T514_MODE:$*" in
  offline:*'shell ip '*) echo 'inet 127.0.0.1/8'; exit 0;;
  invalid:*'shell ip '*) echo 'inet 224.0.0.1/24'; exit 0;;
  renumbered:*'tcpip 5555'|lost:*'tcpip 5555') : > "$HOME/restarted"; exit 0;;
  renumbered:*'addr show wlan0'|lost:*'addr show wlan0')
    if [ ! -f "$HOME/restarted" ]; then echo 'inet 192.0.2.11/24'; exit 0; fi
    [ "$BLENT_T514_MODE" = renumbered ] || exit 1
    echo 'inet 192.0.2.12/24'; exit 0;;
  lost:*'shell ip '*) exit 1;;
esac
case "$*" in
  devices|'devices -l')
    printf 'List of devices attached\nTABLET\tdevice\n'
    if [ -s "$HOME/wifi-route" ]; then read -r route < "$HOME/wifi-route"; printf '%s\tdevice\n' "$route"; fi;;
  *'shell pm path '*) echo 'package:/fixture.apk';;
  *'tcpip 5555') [ "$BLENT_T514_MODE" != tcpip-failed ];;
  *'addr show wlan0') echo 'inet 192.0.2.10/24'; [ "$BLENT_T514_MODE" = success ];;
  *'route get 1.1.1.1') echo 'src 192.0.2.20'; [ "$BLENT_T514_MODE" != probe-failed ];;
  *'inet addr') echo 'inet 192.0.2.30/24'; exit 1;;
  'connect '*) printf '%s\n' "$2" > "$HOME/wifi-route"; echo "connected to $2"; [ "$BLENT_T514_MODE" != connect-failed ];;
  'disconnect '*) : > "$HOME/wifi-route";;
  *) exit 85;;
esac
"#;

struct Fixture(tempfile::TempDir);
impl Fixture {
    fn new() -> Self {
        let root = tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
        let bin = root.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let tool = bin.join("adb");
        std::fs::write(&tool, ADB).unwrap();
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o700)).unwrap();
        let fixture = Self(root);
        std::fs::create_dir_all(fixture.config().parent().unwrap()).unwrap();
        std::fs::write(fixture.config(), "wifi_address = '192.0.2.99:5555'\n").unwrap();
        fixture
    }
    fn config(&self) -> PathBuf {
        self.0.path().join("config/blent/config.toml")
    }
    fn run(&self, mode: &str, off: bool) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_blent"));
        command
            .arg("wifi")
            .env("BLENT_T514_MODE", mode)
            .env("HOME", self.0.path())
            .env("XDG_RUNTIME_DIR", self.0.path())
            .env("XDG_CONFIG_HOME", self.0.path().join("config"))
            .env("PATH", self.0.path().join("bin"))
            .env_remove("BLENT_FAKE_TABLET");
        if off {
            command.arg("--off");
        }
        command.output().unwrap()
    }
    fn address(&self) -> String {
        blent_config::storage::load_at(&self.config()).wifi_address
    }
}

#[test]
fn t2106_unavailable_address_preserves_usb_and_the_saved_route() {
    for mode in ["offline", "invalid", "probe-failed"] {
        let fixture = Fixture::new();
        let result = fixture.run(mode, false);
        assert!(!result.status.success());
        assert!(String::from_utf8_lossy(&result.stderr).contains("same trusted network"));
        assert_eq!(fixture.address(), "192.0.2.99:5555");
        let calls = std::fs::read_to_string(fixture.0.path().join("adb.calls")).unwrap();
        assert!(
            !calls.contains("tcpip 5555"),
            "{mode} restarted ADB: {calls}"
        );
        assert!(!calls.lines().any(|line| line.starts_with("connect ")));
    }
}

#[test]
fn t2106_address_lost_during_restart_preserves_the_saved_route() {
    let fixture = Fixture::new();
    let result = fixture.run("lost", false);
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("after enabling network ADB"));
    assert_eq!(fixture.address(), "192.0.2.99:5555");
    let calls = std::fs::read_to_string(fixture.0.path().join("adb.calls")).unwrap();
    assert!(calls.contains("tcpip 5555"));
    assert!(!calls.lines().any(|line| line.starts_with("connect ")));
}

#[test]
fn t2106_uses_the_address_observed_after_restart() {
    let fixture = Fixture::new();
    assert!(fixture.run("renumbered", false).status.success());
    assert_eq!(fixture.address(), "192.0.2.12:5555");
    let calls = std::fs::read_to_string(fixture.0.path().join("adb.calls")).unwrap();
    let (before, after) = calls.split_once("tcpip 5555").unwrap();
    assert!(before.contains("addr show wlan0"));
    assert!(after.contains("addr show wlan0"));
    assert!(!calls.contains("connect 192.0.2.11:5555"));
}

#[test]
fn t514_failed_connect_does_not_persist_a_new_address() {
    let fixture = Fixture::new();
    let result = fixture.run("connect-failed", false);
    assert!(
        !result.status.success(),
        "T514 accepted failed connect: {}",
        String::from_utf8_lossy(&result.stdout)
    );
    assert_eq!(fixture.address(), "192.0.2.99:5555");
}

#[test]
fn t514_failed_address_probes_do_not_admit_their_stdout() {
    let fixture = Fixture::new();
    let result = fixture.run("probe-failed", false);
    assert!(
        !result.status.success(),
        "T514 accepted failed address probe: {}",
        String::from_utf8_lossy(&result.stdout)
    );
    assert_eq!(fixture.address(), "192.0.2.99:5555");
    let calls = std::fs::read_to_string(fixture.0.path().join("adb.calls")).unwrap();
    assert!(!calls.lines().any(|line| line.starts_with("connect ")));
}

#[test]
fn t514_successful_address_fallback_and_off_preserve_the_cli_contract() {
    for (mode, expected) in [
        ("success", "192.0.2.10:5555"),
        ("fallback", "192.0.2.20:5555"),
    ] {
        let fixture = Fixture::new();
        let result = fixture.run(mode, false);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert_eq!(fixture.address(), expected);
        assert!(fixture.run(mode, true).status.success());
        assert_eq!(fixture.address(), "");
        let calls = std::fs::read_to_string(fixture.0.path().join("adb.calls")).unwrap();
        assert!(calls
            .lines()
            .any(|line| line == format!("disconnect {expected}")));
    }
    let fixture = Fixture::new();
    assert!(!fixture.run("tcpip-failed", false).status.success());
    assert_eq!(fixture.address(), "192.0.2.99:5555");
}

#[test]
fn t1374_off_reports_unconfirmed_disconnect_when_native_lease_is_busy() {
    let fixture = Fixture::new();
    let runtime = fixture.0.path().join("blent");
    std::fs::create_dir(&runtime).unwrap();
    std::fs::set_permissions(&runtime, std::fs::Permissions::from_mode(0o700)).unwrap();
    // All 64 bounded stripes are held, independent of the production hash.
    let locks: Vec<_> = (0..64)
        .map(|stripe| {
            let file =
                std::fs::File::create(runtime.join(format!("wifi-attempt-{stripe}.lock"))).unwrap();
            file.lock().unwrap();
            file
        })
        .collect();
    let result = fixture.run("success", true);
    assert!(
        !result.status.success(),
        "T1374: failed admission reported Wi-Fi off"
    );
    assert!(String::from_utf8_lossy(&result.stderr).contains("disconnect unconfirmed"));
    assert!(fixture.address().is_empty());
    assert!(!fixture.0.path().join("adb.calls").exists());
    drop(locks);
}
