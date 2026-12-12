//! Privileged setup transaction and its shell output contract.
use crate::capacity_guidance::SetupOutcome;
use blent_config::commands::SyncCommandExt;
use std::{process::Command, time::Duration};

/// Stage the compiled setup assets after elevation so the shared transaction
/// never reads user-writable scripts or resources.
pub(crate) fn system_setup_script(max_tablets: u32) -> String {
    let count = blent_config::model::clamp_tablet_count(max_tablets);
    format!(
        r#"set -euo pipefail
root=${{1-}}
stage=$(mktemp -d -- /tmp/blent-system-setup.XXXXXXXX)
trap 'rm -rf -- "$stage"' EXIT
cat > "$stage/setup-system.sh" <<'BLENT_SYSTEM'
{system}BLENT_SYSTEM
cat > "$stage/config-file.sh" <<'BLENT_CONFIG_FILE'
{config_file}BLENT_CONFIG_FILE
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
        system = include_str!("../../../../scripts/setup-system.sh"),
        config_file = include_str!("../../../../scripts/config-file.sh"),
        gpu = include_str!("../../../../scripts/gpu-boot-order.sh"),
        evdi = include_str!("../../../../scripts/setup-evdi.sh"),
        modules = include_str!("../../../../packaging/blent-modules.conf"),
        rule = include_str!("../../../../packaging/60-blent-uinput.rules"),
    )
}

pub(crate) fn run_system_setup(max_tablets: u32) -> Result<SetupOutcome, String> {
    let script = system_setup_script(max_tablets);
    system_setup_result(
        Command::new("pkexec").args(["bash", "-c", &script, "blent-system-setup"]),
        Duration::from_secs(120),
        blent_config::model::clamp_tablet_count(max_tablets),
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
