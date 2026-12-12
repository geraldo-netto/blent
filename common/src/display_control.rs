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
        let mut slots = std::collections::BTreeSet::new();
        let mut identities = Vec::new();
        for assignment in &self.assignments {
            assignment.lease.validate()?;
            assignment.target.validate()?;
            let identity = &assignment.target;
            ensure!(!identities.contains(&identity), "duplicate display target");
            ensure!(
                slots.insert(assignment.lease.slot),
                "duplicate display slot"
            );
            identities.push(identity);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "command", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    Inspect {},
    Set {
        owner: String,
        target: Identity,
        enabled: bool,
        expected: Option<Lease>,
    },
}

impl Command {
    pub fn validate(&self) -> Result<()> {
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
}

#[cfg(test)]
mod tests;
