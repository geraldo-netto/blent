//! Linux desktop platform adapter.
mod service;
mod setup;

use super::find_blent_bin;
use std::path::PathBuf;

pub(crate) use service::{restart_daemon, start_daemon, stop_daemon};
pub(crate) use setup::run_system_setup;

#[cfg(test)]
pub(crate) use service::{
    daemon_command, execute_daemon_command, restart_with, service_managed, service_managed_with,
    start_daemon_with,
};
#[cfg(test)]
pub(crate) use setup::{
    setup_outcome, setup_report, system_setup_result, system_setup_script, SetupReport,
};

/// Autostart can be a user service or an XDG desktop entry.
pub(crate) fn autostart_enabled() -> Option<bool> {
    blent_config::linux::autostart::enabled().ok()
}

/// Change future-login registration only; lifecycle controls own daemon actions.
pub(crate) fn set_autostart(on: bool) -> Result<(), String> {
    let bin = if on {
        find_blent_bin().ok_or("blent binary not found")?
    } else {
        PathBuf::new()
    };
    blent_config::linux::autostart::set_enabled(on, &bin).map_err(|e| e.to_string())
}

pub(crate) fn os_release_name() -> String {
    std::fs::read_to_string("/etc/os-release")
        .ok()
        .and_then(|t| {
            t.lines().find_map(|l| {
                l.strip_prefix("PRETTY_NAME=")
                    .map(|v| v.trim_matches('"').to_string())
            })
        })
        .unwrap_or_default()
        + " / "
        + &std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default()
        + " ("
        + &std::env::var("XDG_SESSION_TYPE").unwrap_or_default()
        + ")"
}

/// Native display IPC stays behind the desktop platform adapter.
pub(crate) fn display_command(
    pid: u32,
    command: &blent_config::display_control::Command,
) -> String {
    blent_config::linux::display_control::Client::new()
        .and_then(|client| client.request(pid, command))
        .map(|reply| {
            reply
                .error
                .unwrap_or_else(|| "Display request accepted; waiting for tablet state.".into())
        })
        .unwrap_or_else(|error| format!("Display request unconfirmed: {error:#}"))
}

pub(crate) fn monitor_layout(
    pid: u32,
    command: &blent_config::display_control::Command,
) -> Result<blent_config::display_layout::Snapshot, String> {
    let reply = blent_config::linux::display_control::Client::new()
        .and_then(|c| c.request(pid, command))
        .map_err(|e| format!("{e:#}"))?;
    if let Some(error) = reply.error {
        return Err(error);
    }
    reply
        .layout
        .ok_or_else(|| "Monitor layout unavailable.".into())
}
