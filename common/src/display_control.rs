//! Per-tablet display intent/status protocol, independent of native slots,
//! process IDs, IPC mechanisms and UI. Replies acknowledge intent; only absence
//! of the original lease in the same owner's complete snapshot means retirement.
use crate::tablets::Identity;
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};

pub const MAX_FRAME: usize = 32_768;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lease {
    pub slot: u32,
    pub generation: u64,
}

impl Lease {
    pub fn validate(self) -> Result<()> {
        ensure!(
            self.slot < 4 && self.generation != 0,
            "invalid display lease"
        );
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Starting,
    Assigned,
    Stopping,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Assignment {
    pub target: Identity,
    pub lease: Lease,
    pub phase: Phase,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Snapshot {
    pub owner: String,
    pub assignments: Vec<Assignment>,
}

impl Snapshot {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            crate::connection::media::valid_credential(&self.owner),
            "invalid display owner"
        );
        ensure!(
            self.assignments.len() <= 4,
            "display snapshot capacity exceeded"
        );
        for (index, assignment) in self.assignments.iter().enumerate() {
            assignment.lease.validate()?;
            assignment.target.validate()?;
            let previous = &self.assignments[..index];
            ensure!(
                !previous
                    .iter()
                    .any(|entry| entry.target == assignment.target),
                "duplicate display target"
            );
            ensure!(
                !previous
                    .iter()
                    .any(|entry| entry.lease.slot == assignment.lease.slot),
                "duplicate display slot"
            );
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "command", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    Inspect {},
    Layout {
        owner: String,
        target: Identity,
        expected: Lease,
        request: Option<crate::display_layout::Request>,
    },
    Set {
        owner: String,
        target: Identity,
        enabled: bool,
        expected: Option<Lease>,
    },
}

impl Command {
    pub fn validate(&self) -> Result<()> {
        if let Self::Layout {
            owner,
            target,
            expected,
            request,
        } = self
        {
            ensure!(
                crate::connection::media::valid_credential(owner),
                "invalid layout owner"
            );
            target.validate()?;
            expected.validate()?;
            ensure!(
                request
                    .as_ref()
                    .is_none_or(|r| &r.assignment.tablet == target),
                "wrong tablet layout"
            );
            return Ok(());
        }
        let Self::Set {
            owner,
            target,
            enabled,
            expected,
        } = self
        else {
            return Ok(());
        };
        ensure!(
            crate::connection::media::valid_credential(owner),
            "invalid display owner"
        );
        target.validate()?;
        ensure!(
            *enabled == expected.is_none(),
            "Stop requires an original lease; Start requires no lease"
        );
        if let Some(lease) = expected {
            lease.validate()?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reply {
    pub snapshot: Snapshot,
    pub error: Option<String>,
    pub layout: Option<crate::display_layout::Snapshot>,
}

#[cfg(test)]
mod tests;
