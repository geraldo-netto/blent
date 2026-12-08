//! Linux lifecycle, session status and privileged setup adapters.
use super::find_blent_bin;
use crate::capacity_guidance::SetupOutcome;
use crate::Status;
use blent_config::{
    commands::{daemon_command_timeout, SyncCommandExt},
    linux::daemon,
};
use std::{path::PathBuf, process::Command, time::Duration};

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

pub(crate) fn home() -> String {
    std::env::var("HOME").unwrap_or_default()
}

pub(crate) fn pid_path() -> PathBuf {
    PathBuf::from(format!("{}/.local/share/blent/blent.pid", home()))
}

#[cfg(test)]
pub(crate) fn apply_tablet_status(
    s: &mut Status,
    text: &str,
    sessions_path: Option<&std::path::Path>,
) {
    let sessions = sessions_path
        .and_then(blent_config::runtime::load_sessions)
        .unwrap_or_default();
    apply_tablet_sessions(s, Some(text), sessions);
}

pub(crate) fn apply_tablet_sessions(
    s: &mut Status,
    text: Option<&str>,
    mut sessions: Vec<blent_config::runtime::TabletSession>,
) {
    sessions.sort_by_key(|session| session.instance);
    s.tablets = sessions
        .iter()
        .filter_map(|session| {
            let (name, presence) = assigned_tablet(&session.identity, text)?;
            blent_config::workspace::Device::new(session.identity.clone(), name, presence, true)
                .ok()
        })
        .collect();
}

fn assigned_tablet(
    identity: &blent_config::tablets::Identity,
    text: Option<&str>,
) -> Option<(String, blent_config::workspace::Presence)> {
    use blent_config::workspace::Presence;
    match text {
        None if identity.adb_serial().is_some() => Some((identity.label(), Presence::Unknown)),
        _ => {
            tablet_label(identity, text.unwrap_or_default()).map(|name| (name, Presence::Connected))
        }
    }
}

fn tablet_label(identity: &blent_config::tablets::Identity, text: &str) -> Option<String> {
    let Some(serial) = identity.adb_serial() else {
        return Some(identity.label());
    };
    let line = text.lines().find(|line| {
        let mut fields = line.split_whitespace();
        fields.next() == Some(serial) && fields.next() == Some("device")
    })?;
    Some(
        line.split_whitespace()
            .find_map(|field| field.strip_prefix("model:"))
            .unwrap_or(serial)
            .replace('_', " "),
    )
}

/// Stage the compiled setup assets after elevation so the shared transaction
/// never reads user-writable scripts or resources.
pub(crate) fn system_setup_script(max_tablets: u32) -> String {
    let count = max_tablets.clamp(1, 4);
    format!(
        r#"set -euo pipefail
root=${{1-}}
stage=$(mktemp -d -- /tmp/blent-system-setup.XXXXXXXX)
trap 'rm -rf -- "$stage"' EXIT
cat > "$stage/setup-system.sh" <<'BLENT_SYSTEM'
{system}BLENT_SYSTEM
cat > "$stage/gpu-boot-order.sh" <<'BLENT_GPU'
{gpu}BLENT_GPU
cat > "$stage/setup-evdi.sh" <<'BLENT_EVDI'
{evdi}BLENT_EVDI
cat > "$stage/blent-modules.conf" <<'BLENT_MODULES'
{modules}BLENT_MODULES
cat > "$stage/60-blent-uinput.rules" <<'BLENT_UINPUT'
{rule}BLENT_UINPUT
printf 'options evdi initial_device_count=%s initial_loglevel=3\n' '{count}' > "$stage/blent-evdi.conf"
source "$stage/setup-system.sh"
setup_system "$root/etc" "$stage" "$stage" "$root/sys/class/drm" "$root/run/systemd/system" '{count}' strict "$root/sys/devices/evdi"
"#,
        system = include_str!("../../../scripts/setup-system.sh"),
        gpu = include_str!("../../../scripts/gpu-boot-order.sh"),
        evdi = include_str!("../../../scripts/setup-evdi.sh"),
        modules = include_str!("../../../packaging/blent-modules.conf"),
        rule = include_str!("../../../packaging/60-blent-uinput.rules"),
    )
}

pub(crate) fn run_system_setup(max_tablets: u32) -> Result<SetupOutcome, String> {
    let script = system_setup_script(max_tablets);
    system_setup_result(
        Command::new("pkexec").args(["bash", "-c", &script, "blent-system-setup"]),
        Duration::from_secs(120),
        max_tablets.clamp(1, 4),
    )
}

/// T2111: the `blent-setup-result:` line printed by scripts/setup-system.sh.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct SetupReport {
    uinput_ok: bool,
    evdi_deferred: bool,
    boot_capacity: Option<u32>,
}

pub(crate) fn setup_report(stdout: &str) -> Option<SetupReport> {
    let line = stdout
        .lines()
        .rev()
        .find_map(|line| line.strip_prefix("blent-setup-result: "))?;
    let fields: Vec<_> = line.split(' ').collect();
    let [uinput, evdi, boot] = fields.as_slice() else {
        return None;
    };
    Some(SetupReport {
        uinput_ok: setup_field(uinput, "uinput=", ["ok", "failed"])? == "ok",
        evdi_deferred: setup_field(evdi, "evdi=", ["deferred", "ready"])? == "deferred",
        boot_capacity: match boot.strip_prefix("boot-capacity=")? {
            "unknown" => None,
            count => Some(count.parse().ok()?),
        },
    })
}

fn setup_field<'a>(field: &'a str, key: &str, allowed: [&str; 2]) -> Option<&'a str> {
    field
        .strip_prefix(key)
        .filter(|value| allowed.contains(value))
}

/// Failed input activation stays a failure; capacity guidance needs a
/// confirmed boot configuration.
pub(crate) fn setup_outcome(
    report: &SetupReport,
    success: bool,
    requested: u32,
) -> Option<SetupOutcome> {
    if !report.uinput_ok {
        return None;
    }
    match report.boot_capacity.filter(|count| *count >= requested) {
        None => Some(SetupOutcome::BootCapacityShort {
            boot_capacity: report.boot_capacity,
            requested,
        }),
        Some(boot_capacity) if report.evdi_deferred => {
            Some(SetupOutcome::RebootRequired { boot_capacity })
        }
        Some(_) => success.then_some(SetupOutcome::Complete),
    }
}

pub(crate) fn system_setup_result(
    command: &mut Command,
    timeout: Duration,
    requested: u32,
) -> Result<SetupOutcome, String> {
    let out = command
        .output_timeout(timeout)
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::TimedOut {
                "Setup response timed out. Setup may still be running with elevated permissions. Wait and check its status before trying again.".to_owned()
            } else {
                format!("pkexec failed to run: {e}")
            }
        })?;
    setup_report(&String::from_utf8_lossy(&out.stdout))
        .and_then(|report| setup_outcome(&report, out.status.success(), requested))
        .ok_or_else(|| {
            format!(
                "Setup failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            )
        })
}

pub(crate) fn daemon_command(bin: &std::path::Path, action: &str, managed: bool) -> Command {
    if managed {
        let mut command = Command::new("systemctl");
        command.args(["--user", action, "blent.service"]);
        command
    } else {
        let mut command = Command::new(bin);
        command.arg(action);
        command
    }
}

pub(crate) fn service_managed() -> bool {
    service_managed_with(|| !daemon::discover(Some(&pid_path())).is_empty())
}

pub(crate) fn service_managed_with(running: impl FnOnce() -> bool) -> bool {
    if !blent_config::linux::appimage::permits_service() {
        return false;
    }
    if Command::new("systemctl")
        .args(["--user", "is-active", "--quiet", "blent.service"])
        .output_bounded()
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
    let log_dir = PathBuf::from(format!("{}/.local/share/blent", home()));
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
