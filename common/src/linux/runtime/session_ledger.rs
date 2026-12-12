//! Process-owned snapshot of the daemon's actual tablet assignments.
use super::{process_start, runtime_dir};
use crate::process_stamped_file::{self, ProcessStamp, Record};
use crate::tablets::TabletSession;
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

const MAX_SNAPSHOT_BYTES: u64 = 65_536;

#[derive(serde::Deserialize, serde::Serialize)]
pub(super) struct Sessions {
    #[serde(deserialize_with = "crate::tablets::batch::deserialize")]
    pub sessions: Vec<TabletSession>,
}

#[cfg(test)]
pub(super) type SessionSnapshot = Record<Sessions>;

pub fn sessions_path() -> Result<PathBuf> {
    Ok(runtime_dir()?.join("sessions.json"))
}

pub fn load_sessions(path: &Path) -> Option<Vec<TabletSession>> {
    let uid = unsafe { libc::geteuid() };
    let record = process_stamped_file::read::<Sessions>(path, MAX_SNAPSHOT_BYTES, uid).ok()?;
    let pid = record.owner.pid;
    (crate::daemon_is_running(pid) && process_start(pid) == Some(record.owner.start_ticks))
        .then_some(record.value.sessions)
}

/// Atomic session publication that retains CLI port overrides.
pub struct SessionLedger {
    path: PathBuf,
    pub(super) record: Record<Sessions>,
}

impl SessionLedger {
    pub fn new(path: PathBuf) -> Result<Self> {
        let pid = std::process::id();
        let ledger = Self {
            path,
            record: Record {
                owner: ProcessStamp {
                    pid,
                    start_ticks: process_start(pid).context("read daemon start time")?,
                },
                value: Sessions {
                    sessions: Vec::new(),
                },
            },
        };
        ledger.write()?;
        Ok(ledger)
    }

    fn write(&self) -> Result<()> {
        process_stamped_file::publish(&self.path, &self.record, MAX_SNAPSHOT_BYTES)?;
        Ok(())
    }

    pub fn update(&mut self, mut sessions: Vec<TabletSession>) -> Result<()> {
        crate::tablets::batch::validate(&sessions)?;
        sessions.sort_by_key(|session| session.instance);
        if self.record.value.sessions != sessions {
            let previous = std::mem::replace(&mut self.record.value.sessions, sessions);
            if let Err(error) = self.write() {
                self.record.value.sessions = previous;
                return Err(error);
            }
        }
        Ok(())
    }
}

impl Drop for SessionLedger {
    fn drop(&mut self) {
        let uid = unsafe { libc::geteuid() };
        let _ = process_stamped_file::remove_if_owned::<Sessions>(
            &self.path,
            self.record.owner,
            MAX_SNAPSHOT_BYTES,
            uid,
        );
    }
}
