//! Daemon lifecycle through the user service or a direct child.
use super::find_blent_bin;
use blent_config::{
    commands::{daemon_command_timeout, SyncCommandExt},
    linux::daemon,
};
use std::{path::PathBuf, process::Command};

pub(crate) fn daemon_command(bin: &std::path::Path, action: &str, managed: bool) -> Command {
    if managed {
        blent_config::linux::user_service::action(action)
    } else {
        let mut command = Command::new(bin);
        command.arg(action);
        command
    }
}

pub(crate) fn service_managed() -> bool {
    service_managed_with(|| {
        !daemon::discover(daemon::PidFile::configured().ok().as_ref()).is_empty()
    })
}

pub(crate) fn service_managed_with(running: impl FnOnce() -> bool) -> bool {
    if !blent_config::linux::appimage::permits_service() {
        return false;
    }
    if blent_config::linux::user_service::Query::Active
        .output()
        .is_ok_and(|output| output.status.success())
    {
        return true;
    }
    if running() {
        return false;
    }
    blent_config::linux::autostart::systemd_available()
}

pub(crate) fn run_daemon_command(action: &str, managed: bool) -> Result<(), String> {
    let bin = if managed {
        PathBuf::new()
    } else {
        find_blent_bin().ok_or("blent binary not found")?
    };
    execute_daemon_command(action, &mut daemon_command(&bin, action, managed), managed)
}

pub(crate) fn execute_daemon_command(
    action: &str,
    command: &mut Command,
    managed: bool,
) -> Result<(), String> {
    let output = command
        .output_timeout(daemon_command_timeout(managed))
        .map_err(|e| e.to_string())?;
    if output.status.success() {
        Ok(())
    } else {
        Err(format!(
            "{} failed: {}",
            action,
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

pub(crate) fn restart_daemon() -> Result<(), String> {
    restart_with(service_managed(), run_daemon_command, start_direct_daemon)
}

pub(crate) fn restart_with(
    managed: bool,
    mut run: impl FnMut(&str, bool) -> Result<(), String>,
    start: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    if managed {
        return run("restart", true);
    }
    blent_config::lifecycle::restart(|| run("stop", false), start)
}

pub(crate) fn start_daemon() -> Result<(), String> {
    start_daemon_with(service_managed())
}

pub(crate) fn start_daemon_with(managed: bool) -> Result<(), String> {
    if managed {
        return run_daemon_command("start", true);
    }
    start_direct_daemon()
}

pub(crate) fn start_direct_daemon() -> Result<(), String> {
    let bin = find_blent_bin().ok_or("blent binary not found — run `make install`")?;
    let log_dir = blent_config::paths::data_dir().map_err(|error| error.to_string())?;
    let _ = std::fs::create_dir_all(&log_dir);
    let log = std::fs::File::create(log_dir.join("daemon.log")).map_err(|e| e.to_string())?;
    let log_err = log.try_clone().map_err(|e| e.to_string())?;
    let mut child = daemon_command(&bin, "start", false)
        .stdout(log)
        .stderr(log_err)
        .stdin(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("Failed to start daemon: {}", e))?;
    // The GUI launches the foreground daemon as a child. The
    // std::process::Child handle must still be waited on or the kernel
    // leaves a zombie behind once it exits. Reap it on a background thread
    // instead of blocking the GUI.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

pub(crate) fn stop_daemon() -> Result<(), String> {
    run_daemon_command("stop", service_managed())
}
