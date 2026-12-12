use super::report::{Level, Report};
use crate::config::FileConfig;
use crate::runtime::fifo_path_for;
use blent_config::linux::processes::{self, CaptureRole, Process};
use std::path::Path;

/// Check daemon ownership and per-slot process counts. Each tablet slot has its
/// own FIFO; duplicate encoders on one FIFO corrupt its frames.
pub(super) async fn check_processes(r: &mut Report, cfg: &FileConfig) {
    report_process_query(r, cfg, processes::same_user_processes());
}

pub(super) fn report_process_query(
    r: &mut Report,
    cfg: &FileConfig,
    query: std::io::Result<Vec<Process>>,
) {
    let inventory = match query {
        Ok(inventory) => inventory,
        Err(error) => {
            r.line(Level::Warn, "process inspection", &error.to_string());
            return;
        }
    };
    report_process_inventory(r, cfg, &inventory);
}

pub(super) fn report_process_inventory(r: &mut Report, cfg: &FileConfig, inventory: &[Process]) {
    let pid_file = crate::PidFile::configured()
        .map_err(|error| r.line(Level::Fail, "PID file", &error.to_string()))
        .ok();
    let daemons = blent_config::linux::daemon::from_processes(inventory, pid_file.as_ref());
    let tracked = report_daemon(
        r,
        &daemons,
        pid_file.as_ref().is_some_and(|file| file.path().exists()),
    );
    let fifos = match (0..cfg.max_tablets)
        .map(fifo_path_for)
        .collect::<Result<Vec<_>, _>>()
    {
        Ok(fifos) => fifos,
        Err(error) => {
            r.line(Level::Fail, "runtime directory", &format!("{error:#}"));
            return;
        }
    };
    let helpers = fifos
        .iter()
        .flat_map(|fifo| capture_pids(inventory, CaptureRole::Helper, fifo))
        .collect::<Vec<_>>();
    report_helpers(r, &helpers, tracked, cfg.max_tablets);
    for fifo in fifos {
        report_encoders(r, &encoders_for_fifo(inventory, &fifo), tracked, &fifo);
    }
}

pub(super) fn report_daemon(r: &mut Report, daemons: &[u32], pid_file_exists: bool) -> Option<u32> {
    let tracked = daemons.first().copied();
    match tracked {
        Some(pid) => r.line(Level::Ok, "daemon", &format!("running, PID {pid}")),
        None => r.line(Level::Ok, "daemon", "not running"),
    }
    if daemons.len() > 1 {
        r.line(
            Level::Fail,
            "multiple blent daemons",
            &format!("{daemons:?}"),
        );
        r.hint("blent stop reaches validated same-user daemons even without a PID file; stop them before starting again");
    } else if tracked.is_none() && pid_file_exists {
        r.line(
            Level::Warn,
            "PID file",
            "stale or not a daemon; no live daemon was found",
        );
        r.hint("blent start replaces the stale PID file");
    }
    tracked
}

pub(super) fn capture_pids(inventory: &[Process], role: CaptureRole, fifo: &Path) -> Vec<u32> {
    let uid = unsafe { libc::getuid() };
    inventory
        .iter()
        .filter(|process| process.owned_by(uid) && process.capture_role(fifo) == Some(role))
        .map(|process| process.pid)
        .collect()
}

pub(crate) fn encoders_for_fifo(inventory: &[Process], fifo: &Path) -> Vec<u32> {
    capture_pids(inventory, CaptureRole::Encoder, fifo)
}

pub(super) fn report_encoders(r: &mut Report, encoders: &[u32], tracked: Option<u32>, fifo: &Path) {
    if encoders.len() > 1 {
        r.line(
            Level::Fail,
            &format!("ffmpeg on {}", fifo.display()),
            &format!("{} running: {:?}", encoders.len(), encoders),
        );
        r.hint("two readers on one pipe corrupt frames; stop and start Blent to retire matching capture processes before capture begins");
    } else if encoders.len() == 1 && tracked.is_none() {
        r.line(
            Level::Fail,
            &format!("ffmpeg on {}", fifo.display()),
            "orphaned",
        );
        r.hint("stop and start Blent; capture startup retires processes matching this FIFO");
    } else {
        r.line(
            Level::Ok,
            &format!("ffmpeg on {}", fifo.display()),
            &format!("{}", encoders.len()),
        );
    }
}

pub(super) fn report_helpers(
    r: &mut Report,
    helpers: &[u32],
    tracked: Option<u32>,
    max_tablets: u32,
) {
    if helpers.len() > max_tablets as usize {
        r.line(
            Level::Fail,
            "evdi_helper processes",
            &format!("{} running: {:?}", helpers.len(), helpers),
        );
        r.hint("more helpers than configured tablet slots: stop and start Blent; capture startup retires matching helpers before attaching");
    } else if !helpers.is_empty() && tracked.is_none() {
        r.line(Level::Fail, "evdi_helper", "orphaned (no daemon owns it)");
        r.hint("start Blent and reconnect the tablet; capture startup retires matching helpers before attaching");
    } else {
        r.line(
            Level::Ok,
            "evdi_helper processes",
            &format!("{}", helpers.len()),
        );
    }
}
