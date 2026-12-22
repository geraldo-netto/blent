//! Linux dynamic status and assigned-tablet probes.
use super::{Capabilities, Source};
use crate::{autostart_enabled, command_exists, Status};
use blent_config::{
    commands::SyncCommandExt, display_control::Snapshot, linux::daemon, runtime,
    tablets::MAX_SESSIONS, workspace::Presence,
};
use std::{
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
};
#[derive(Default)]
pub(super) struct Platform {
    daemon: daemon::StatusProbe,
    gpus: Vec<blent_config::linux::gpu::Device>,
    gpu_discovery: blent_config::linux::gpu::Discovery,
    inventory: Arc<[blent_config::workspace::Device]>,
    inventory_error: Option<String>,
    refresh_inventory: bool,
    display: Option<blent_config::linux::display_control::Client>,
    previous_display: Option<Arc<Snapshot>>,
}

impl Source for Platform {
    fn refresh_devices(&mut self) {
        // Defer the forced probe until dynamic() knows the live assignments.
        self.refresh_inventory = true;
    }
    fn capabilities(&mut self) -> Capabilities {
        self.gpus = self.gpu_discovery.refresh();
        Capabilities {
            daemon_binary: crate::find_blent_bin().is_some(),
            ffmpeg: command_exists("ffmpeg"),
            position_adapter_available: blent_config::desktop::Desktop::current()
                .position_adapter_available(),
            adb: command_exists("adb"),
            autostart: autostart_enabled(),
            diagnostics: None,
        }
    }

    fn dynamic(&mut self, capabilities: &Capabilities) -> Status {
        let pid = self
            .daemon
            .poll(daemon::PidFile::configured().ok().as_ref());
        let mut status = Status {
            gpus: blent_config::linux::gpu::catalog(&self.gpus),
            daemon_binary: capabilities.daemon_binary,
            ffmpeg_ok: capabilities.ffmpeg,
            position_adapter_available: capabilities.position_adapter_available,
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
        let sessions = runtime::sessions_path()
            .ok()
            .and_then(|path| runtime::load_sessions(&path))
            .unwrap_or_default();
        status.pipe_ceiling = blent_config::linux::pipe::ceiling_bytes();
        let pipes = session_pipes(
            &sessions,
            |instance| runtime::fifo_path_for(instance).ok(),
            blent_config::linux::pipe::effective_bytes,
        );
        status.active_encoders =
            blent_config::linux::gpu::active(status.daemon_pid, &pipes.paths, &self.gpus);
        if status.daemon_running {
            status.pipe_capacities = pipes.capacities;
            self.query_display(&mut status, &sessions);
        } else {
            self.previous_display = None;
        }
        self.query_tablets(&mut status, sessions, capabilities.adb, adb_devices);
        status
    }
}

struct SessionPipes {
    capacities: Vec<(u32, Option<u32>)>,
    paths: Vec<PathBuf>,
}

fn session_pipes(
    sessions: &[runtime::TabletSession],
    mut locate: impl FnMut(u32) -> Option<PathBuf>,
    mut capacity: impl FnMut(&Path) -> Option<u32>,
) -> SessionPipes {
    let mut pipes = SessionPipes {
        capacities: Vec::with_capacity(sessions.len()),
        paths: Vec::with_capacity(sessions.len()),
    };
    for session in sessions {
        let path = locate(session.instance);
        let observed = path.as_deref().and_then(&mut capacity);
        pipes.capacities.push((session.instance, observed));
        pipes.paths.extend(path);
    }
    pipes
}

impl Platform {
    fn query_display(&mut self, status: &mut Status, sessions: &[runtime::TabletSession]) {
        let result = self.display_query(status.daemon_pid);
        match result {
            Ok(reply) => {
                status.display = Some(Arc::new(reply.snapshot));
                status.display_error = reply.error;
            }
            Err(error) => {
                status.display = None;
                status.display_error = Some(error);
            }
        }
        // The last successful poll precedes this FIFO read. The new snapshot must
        // confirm the same owner, tablet and lease before we publish the sample.
        let current = status
            .display
            .as_ref()
            .filter(|_| status.display_error.is_none());
        let snapshots = self
            .previous_display
            .as_deref()
            .zip(current.map(Arc::as_ref));
        for (slot, bytes) in &mut status.pipe_capacities {
            if !snapshots.is_some_and(|(before, after)| stable_slot(before, after, sessions, *slot))
            {
                *bytes = None;
            }
        }
        self.previous_display = current.cloned();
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

fn stable_slot(
    before: &Snapshot,
    after: &Snapshot,
    sessions: &[runtime::TabletSession],
    slot: u32,
) -> bool {
    let Some(session) = sessions.iter().find(|session| session.instance == slot) else {
        return false;
    };
    let lease = |snapshot: &Snapshot| {
        crate::resource_workspace::display_assignment(snapshot, &session.identity)
            .filter(|row| row.phase.assigned() && row.lease.slot == slot)
            .map(|row| row.lease)
    };
    before.owner == after.owner
        && lease(before).is_some_and(|original| Some(original) == lease(after))
}

struct ListedTablet<'a> {
    serial: &'a str,
    online: bool,
    fields: std::str::SplitWhitespace<'a>,
}

impl<'a> ListedTablet<'a> {
    fn model(&self) -> &'a str {
        self.fields
            .clone()
            .find_map(|field| field.strip_prefix("model:"))
            .unwrap_or(self.serial)
    }
}

fn tablet_name(serial: &str, model: &str, issue: &mut Option<String>) -> String {
    if blent_config::connection::control::names::valid_identity(model) {
        model.replace('_', " ")
    } else {
        issue.get_or_insert_with(|| "ADB inventory incomplete (invalid model)".into());
        serial.to_owned()
    }
}

fn listed_tablets(text: &str) -> impl Iterator<Item = ListedTablet<'_>> {
    text.lines().filter_map(|line| {
        let mut fields = line.split_whitespace();
        let serial = fields.next()?;
        let online = match fields.next()? {
            "device" => true,
            "offline" => false,
            _ => return None,
        };
        Some(ListedTablet {
            serial,
            online,
            fields,
        })
    })
}

fn inventory<'a>(
    rows: impl Iterator<Item = ListedTablet<'a>>,
    issue: &mut Option<String>,
) -> Vec<blent_config::workspace::Device> {
    use blent_config::{
        tablets::Identity,
        workspace::{Catalog, Device},
    };
    let devices = rows.filter_map(|tablet| {
        if blent_config::tablets::validate_adb_serial(tablet.serial).is_err() {
            issue.get_or_insert_with(|| "ADB inventory incomplete (invalid serial)".into());
            return None;
        }
        Some(Device::new(
            Identity::Adb(tablet.serial.to_owned()),
            tablet_name(tablet.serial, tablet.model(), issue),
            if tablet.online {
                Presence::Available
            } else {
                Presence::Offline
            },
            false,
        ))
    });
    let (catalog, result) = Catalog::from_devices(devices);
    if let Err(error) = result {
        *issue = Some(format!("ADB inventory incomplete ({error})"));
    }
    // Give an online listing row precedence over offline duplicates, then
    // preserve unconfirmed display connectivity for unassigned discovery rows.
    catalog
        .into_devices()
        .into_iter()
        .map(|device| {
            if device.presence() == Presence::Available {
                device.with_presence(Presence::Unknown)
            } else {
                device
            }
        })
        .collect()
}

#[derive(Clone, Copy)]
enum AssignedObservation<'a> {
    Offline(&'a str),
    Online(&'a str),
}

// The session ledger admits at most four slots. Keep a borrowed model and
// presence per slot. An online row settles the slot even if an offline
// row for the same serial appeared earlier.
#[derive(Default)]
struct AssignmentIndex<'a> {
    matches: [Option<AssignedObservation<'a>>; MAX_SESSIONS],
    remaining: usize,
}

impl<'a> AssignmentIndex<'a> {
    fn record(&mut self, tablet: &ListedTablet<'a>, sessions: &[runtime::TabletSession]) {
        if self.remaining == 0 {
            return;
        }
        for (slot, session) in self.matches.iter_mut().zip(sessions) {
            if session.identity.adb_serial() != Some(tablet.serial)
                || matches!(slot, Some(AssignedObservation::Online(_)))
            {
                continue;
            }
            if tablet.online {
                *slot = Some(AssignedObservation::Online(tablet.model()));
                self.remaining -= 1;
            } else if slot.is_none() {
                *slot = Some(AssignedObservation::Offline(tablet.model()));
            }
        }
    }

    fn observe(
        text: &'a str,
        sessions: &[runtime::TabletSession],
        discovery: Option<&mut Arc<[blent_config::workspace::Device]>>,
        issue: &mut Option<String>,
    ) -> Self {
        let mut index = Self {
            remaining: sessions
                .iter()
                .filter(|s| s.identity.adb_serial().is_some())
                .count(),
            ..Self::default()
        };
        let mut rows = listed_tablets(text);
        if let Some(devices) = discovery {
            *devices = inventory(
                rows.by_ref().inspect(|row| index.record(row, sessions)),
                issue,
            )
            .into();
        }
        // A full discovery catalog cannot establish absence beyond its limit.
        while index.remaining != 0 {
            let Some(row) = rows.next() else { break };
            index.record(&row, sessions);
        }
        index
    }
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

#[cfg(test)]
pub(crate) fn apply_tablet_sessions(
    s: &mut Status,
    text: Option<&str>,
    sessions: Vec<runtime::TabletSession>,
) {
    s.tablets = assigned_tablets(text, sessions, None, &mut s.inventory_error).into();
}

fn assigned_tablets(
    text: Option<&str>,
    mut sessions: Vec<runtime::TabletSession>,
    discovery: Option<&mut Arc<[blent_config::workspace::Device]>>,
    issue: &mut Option<String>,
) -> Vec<blent_config::workspace::Device> {
    sessions.sort_by_key(|session| session.instance);
    let observed = text.map(|text| AssignmentIndex::observe(text, &sessions, discovery, issue));
    sessions
        .into_iter()
        .enumerate()
        .filter_map(|(slot, session)| {
            let (name, presence) =
                assigned_tablet(&session.identity, observed.as_ref(), slot, issue)?;
            blent_config::workspace::Device::new(session.identity, name, presence, true).ok()
        })
        .collect()
}

fn assigned_tablet(
    identity: &blent_config::tablets::Identity,
    observed: Option<&AssignmentIndex>,
    slot: usize,
    issue: &mut Option<String>,
) -> Option<(String, Presence)> {
    let Some(serial) = identity.adb_serial() else {
        return Some((identity.label(), Presence::Connected));
    };
    let Some(index) = observed else {
        return Some((identity.label(), Presence::Unknown));
    };
    let (model, presence) = match index.matches.get(slot)?.as_ref()? {
        AssignedObservation::Online(model) => (*model, Presence::Connected),
        AssignedObservation::Offline(model) => (*model, Presence::Offline),
    };
    Some((tablet_name(serial, model, issue), presence))
}

fn merge_inventory(
    assigned: Vec<blent_config::workspace::Device>,
    inventory: &Arc<[blent_config::workspace::Device]>,
    issue: &mut Option<String>,
) -> Arc<[blent_config::workspace::Device]> {
    if assigned.is_empty() {
        return inventory.clone();
    }
    let devices = assigned.into_iter().chain(inventory.iter().cloned());
    let (catalog, result) = blent_config::workspace::Catalog::from_devices(devices.map(Ok));
    if let Err(error) = result {
        *issue = Some(match issue.take() {
            Some(discovery) => format!("{discovery}; {error}"),
            None => error.to_string(),
        });
    }
    catalog.into_devices().into()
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

impl Platform {
    fn sample(
        refresh: bool,
        sessions: &[runtime::TabletSession],
        adb_available: bool,
        devices: impl FnOnce() -> std::io::Result<String>,
    ) -> Option<std::io::Result<String>> {
        let assigned = sessions
            .iter()
            .any(|session| session.identity.adb_serial().is_some());
        (refresh || assigned).then(|| {
            if adb_available {
                devices()
            } else {
                Err(std::io::Error::other("ADB executable unavailable"))
            }
        })
    }

    fn discard_cached_offline_assignments(&mut self, sessions: &[runtime::TabletSession]) {
        let is_stale = |device: &blent_config::workspace::Device| {
            device.presence() == Presence::Offline
                && sessions
                    .iter()
                    .any(|session| &session.identity == device.identity())
        };
        if self.inventory.iter().any(is_stale) {
            self.inventory = self
                .inventory
                .iter()
                .filter(|device| !is_stale(device))
                .cloned()
                .collect();
        }
    }

    pub(super) fn query_tablets(
        &mut self,
        status: &mut Status,
        sessions: Vec<runtime::TabletSession>,
        adb_available: bool,
        devices: impl FnOnce() -> std::io::Result<String>,
    ) {
        let refresh = std::mem::take(&mut self.refresh_inventory);
        let sample = Self::sample(refresh, &sessions, adb_available, devices);
        if !refresh && sample.is_some() {
            // Only the current assigned-device sample can diagnose offline.
            // Keep the separately refreshed inventory for unrelated devices.
            self.discard_cached_offline_assignments(&sessions);
        }
        status.inventory_error = if refresh {
            None
        } else {
            self.inventory_error.clone()
        };
        if let Some(Err(error)) = &sample {
            status.inventory_error = Some(format!("Cannot refresh tablets: {error}"));
            if refresh {
                self.inventory = Arc::default();
            }
        }
        let text = sample.as_ref().and_then(|result| result.as_deref().ok());
        let assigned = assigned_tablets(
            text,
            sessions,
            refresh.then_some(&mut self.inventory),
            &mut status.inventory_error,
        );
        if refresh {
            self.inventory_error = status.inventory_error.clone();
        }
        status.tablets = merge_inventory(assigned, &self.inventory, &mut status.inventory_error);
    }
}
