//! Linux dynamic status and assigned-tablet probes.
use super::{Capabilities, Source};
use crate::{autostart_enabled, command_exists, Status};
use blent_config::{commands::SyncCommandExt, linux::daemon, runtime};
use std::process::Command;
#[derive(Default)]
pub(super) struct Platform {
    daemon: daemon::StatusProbe,
    gpus: Vec<blent_config::linux::gpu::Device>,
    gpu_discovery: blent_config::linux::gpu::Discovery,
    inventory: Vec<blent_config::workspace::Device>,
    inventory_error: Option<String>,
    display: Option<blent_config::linux::display_control::Client>,
}

impl Source for Platform {
    fn refresh_devices(&mut self) {
        match adb_devices()
            .map_err(|error| error.to_string())
            .and_then(|text| inventory(&text))
        {
            Ok(devices) => {
                self.inventory = devices;
                self.inventory_error = None;
            }
            Err(error) => {
                self.inventory.clear();
                self.inventory_error = Some(error);
            }
        }
    }
    fn capabilities(&mut self) -> Capabilities {
        self.gpus = self.gpu_discovery.refresh();
        Capabilities {
            daemon_binary: crate::find_blent_bin().is_some(),
            ffmpeg: command_exists("ffmpeg"),
            adb: command_exists("adb"),
            autostart: autostart_enabled(),
            diagnostics: None,
        }
    }

    fn dynamic(&mut self, capabilities: &Capabilities) -> Status {
        let pid = self.daemon.poll(daemon::PidFile::configured().ok().as_ref());
        let mut status = Status {
            gpus: blent_config::linux::gpu::catalog(&self.gpus),
            daemon_binary: capabilities.daemon_binary,
            ffmpeg_ok: capabilities.ffmpeg,
            adb_ok: capabilities.adb,
            autostart: capabilities.autostart,
            diagnostics: capabilities.diagnostics.clone(),
            daemon_running: pid.is_some(),
            daemon_pid: pid.unwrap_or_default(),
            evdi: blent_config::linux::display_capacity::observe_evdi(std::path::Path::new("/")),
            uinput_ok: std::fs::OpenOptions::new()
                .write(true)
                .open("/dev/uinput")
                .is_ok(),
            ..Status::default()
        };
        let sessions = runtime::runtime_dir()
            .ok()
            .and_then(|dir| runtime::load_sessions(&dir.join("sessions.json")))
            .unwrap_or_default();
        status.pipe_ceiling = blent_config::linux::pipe::ceiling_bytes();
        status.pipe_capacities = sessions
            .iter()
            .map(|session| {
                let capacity = runtime::fifo_path_for(session.instance)
                    .ok()
                    .and_then(|path| blent_config::linux::pipe::effective_bytes(&path));
                (session.instance, capacity)
            })
            .collect();
        let fifos: Vec<_> = sessions
            .iter()
            .filter_map(|session| runtime::fifo_path_for(session.instance).ok())
            .collect();
        status.active_gpus =
            blent_config::linux::gpu::active(status.daemon_pid, &fifos, &self.gpus);
        status.inventory_error = self.inventory_error.clone();
        query_tablets(&mut status, sessions, capabilities.adb, adb_devices);
        merge_inventory(&mut status, &self.inventory);
        if status.daemon_running {
            self.query_display(&mut status);
        }
        status
    }
}

impl Platform {
    fn query_display(&mut self, status: &mut Status) {
        let result = self.display_query(status.daemon_pid);
        match result {
            Ok(reply) => {
                status.display = Some(reply.snapshot);
                status.display_error = reply.error;
            }
            Err(error) => {
                status.display = None;
                status.display_error = Some(error);
            }
        }
    }
    fn display_query(&mut self, pid: u32) -> Result<blent_config::display_control::Reply, String> {
        if self.display.is_none() {
            self.display = Some(
                blent_config::linux::display_control::Client::new()
                    .map_err(|error| error.to_string())?,
            );
        }
        self.display
            .as_ref()
            .unwrap()
            .request(pid, &blent_config::display_control::Command::Inspect {})
            .map_err(|error| format!("Display controls unavailable. In Settings, restart the display service after updating Blent. Details: {error:#}"))
    }
}

struct ListedTablet<'a> {
    serial: &'a str,
    model: &'a str,
}

impl ListedTablet<'_> {
    fn name(&self) -> String {
        self.model.replace('_', " ")
    }
}

fn listed_tablets(text: &str) -> impl Iterator<Item = ListedTablet<'_>> {
    text.lines().filter_map(|line| {
        let mut fields = line.split_whitespace();
        let serial = fields.next()?;
        if fields.next() != Some("device") {
            return None;
        }
        let model = fields
            .find_map(|field| field.strip_prefix("model:"))
            .unwrap_or(serial);
        Some(ListedTablet { serial, model })
    })
}

fn inventory(text: &str) -> Result<Vec<blent_config::workspace::Device>, String> {
    use blent_config::{
        tablets::Identity,
        workspace::{Catalog, Device, Presence},
    };
    let mut catalog = Catalog::new(1024).unwrap();
    for tablet in listed_tablets(text) {
        let device = Device::new(
            Identity::Adb(tablet.serial.to_owned()),
            tablet.name(),
            Presence::Unknown,
            false,
        )
        .map_err(|error| error.to_string())?;
        catalog.insert(device).map_err(|error| error.to_string())?;
    }
    Ok(catalog.into_devices())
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
    let Some(serial) = identity.adb_serial() else {
        return Some((identity.label(), Presence::Connected));
    };
    let Some(text) = text else {
        return Some((identity.label(), Presence::Unknown));
    };
    listed_tablets(text)
        .find(|tablet| tablet.serial == serial)
        .map(|tablet| (tablet.name(), Presence::Connected))
}

fn merge_inventory(status: &mut Status, inventory: &[blent_config::workspace::Device]) {
    let mut catalog = blent_config::workspace::Catalog::new(1024).unwrap();
    for device in status.tablets.drain(..).chain(inventory.iter().cloned()) {
        if let Err(error) = catalog.insert(device) {
            status.inventory_error = Some(match status.inventory_error.take() {
                Some(discovery) => format!("{discovery}; {error}"),
                None => error.to_string(),
            });
            break;
        }
    }
    status.tablets = catalog.into_devices();
}

#[cfg(test)]
mod tests;

fn adb_devices() -> std::io::Result<String> {
    let out = Command::new("adb")
        .args(["devices", "-l"])
        .output_bounded()?;
    if !out.status.success() {
        return Err(std::io::Error::other("ADB inventory command failed"));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

pub(super) fn query_tablets(
    status: &mut Status,
    sessions: Vec<runtime::TabletSession>,
    adb_available: bool,
    devices: impl FnOnce() -> std::io::Result<String>,
) {
    let needs_adb = adb_available
        && sessions
            .iter()
            .any(|session| session.identity.adb_serial().is_some());
    let result = if needs_adb {
        devices()
    } else {
        Ok(String::new())
    };
    if let Err(error) = &result {
        status.inventory_error = Some(format!("Cannot refresh assigned tablets: {error}"));
    }
    apply_tablet_sessions(status, result.as_deref().ok(), sessions);
}
