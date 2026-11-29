#![cfg(target_os = "linux")]
//! T1435: actual main-thread GUI startup/close on an owned display; no nested Cargo.
#[test]
fn t1435_actual_gui_entry_closes_on_private_display() {
    private_probe("process_exit.py", &[]);
}

#[test]
fn t1449_actual_gui_relaunch_preserves_original_window() {
    private_probe("activation.py", &[]);
}

#[test]
fn t1796_orca_announces_native_settings_and_keyboard_selection() {
    private_probe(
        "accessibility.py",
        &["-s", "-screen 0 1440x2400x24 -nolisten tcp"],
    );
}

fn private_probe(script: &str, display_args: &[&str]) {
    // D-Bus-activated helpers inherit these settings from the session launcher.
    use std::os::unix::fs::PermissionsExt;
    let home = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    let output = std::process::Command::new("/usr/bin/unshare")
        .args([
            "--user",
            "--map-root-user",
            "--mount",
            "--pid",
            "--fork",
            "--mount-proc",
            "--net",
            "/bin/sh",
            "-c",
            "\"$@\" & child=$!; wait \"$child\"",
            "sh",
            "/usr/bin/xvfb-run",
            "-a",
        ])
        .args(display_args)
        .args(["/usr/bin/dbus-run-session", "--", "/usr/bin/python3"])
        .arg(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests")
                .join(script),
        )
        .arg(env!("CARGO_BIN_EXE_blent-gui"))
        .env("HOME", home.path())
        .env("XDG_CONFIG_HOME", home.path().join("config"))
        .env("XDG_DATA_HOME", home.path().join("data"))
        .env("XDG_CACHE_HOME", home.path().join("cache"))
        .env("XDG_STATE_HOME", home.path().join("state"))
        .env("XDG_RUNTIME_DIR", home.path())
        .env("GSETTINGS_BACKEND", "memory")
        .env_remove("AT_SPI_BUS_ADDRESS")
        .env_remove("WAYLAND_DISPLAY")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    print!("{}", String::from_utf8_lossy(&output.stdout));
}
