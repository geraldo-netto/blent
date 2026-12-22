//! Per-tablet display intent/status protocol, independent of native slots,
//! process IDs, IPC mechanisms and UI. Replies acknowledge intent; only absence
//! of the original lease in the same owner's complete snapshot means retirement.
use crate::{tablet_resolution, tablets::Identity};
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
    PauseReady,
    Pausing,
    Paused,
    PauseFailed,
    Stopping,
}

impl Phase {
    pub fn assigned(self) -> bool {
        !matches!(self, Self::Starting | Self::Stopping)
    }

    pub fn can_arrange(self) -> bool {
        self.assigned() && self != Self::PauseFailed
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Assignment {
    pub target: Identity,
    pub lease: Lease,
    pub phase: Phase,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub tablet_resolution: Option<tablet_resolution::View>,
}

impl Assignment {
    fn validate(&self) -> Result<()> {
        self.lease.validate()?;
        self.target.validate()?;
        self.tablet_resolution
            .as_ref()
            .map_or(Ok(()), tablet_resolution::View::validate)
    }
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
            assignment.validate()?;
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
    TabletResolution {
        owner: String,
        target: Identity,
        expected: Lease,
        controller: u64,
        revision: u64,
        #[serde(deserialize_with = "Deserialize::deserialize")]
        resolution: Option<tablet_resolution::Pixels>,
    },
    Set {
        owner: String,
        target: Identity,
        enabled: bool,
        expected: Option<Lease>,
    },
    Pause {
        owner: String,
        target: Identity,
        expected: Lease,
        paused: bool,
    },
}

impl Command {
    pub fn validate(&self) -> Result<()> {
        if let Self::TabletResolution {
            owner,
            target,
            expected,
            controller,
            revision,
            resolution,
        } = self
        {
            return validate_tablet_resolution(
                owner,
                target,
                *expected,
                *controller,
                *revision,
                *resolution,
            );
        }
        if let Self::Pause {
            owner,
            target,
            expected,
            ..
        } = self
        {
            ensure!(
                crate::connection::media::valid_credential(owner),
                "invalid display owner"
            );
            target.validate()?;
            return expected.validate();
        }
        self.validate_display()
    }

    fn validate_display(&self) -> Result<()> {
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

fn validate_tablet_resolution(
    owner: &str,
    target: &Identity,
    expected: Lease,
    controller: u64,
    revision: u64,
    resolution: Option<tablet_resolution::Pixels>,
) -> Result<()> {
    ensure!(
        crate::connection::media::valid_credential(owner),
        "invalid display owner"
    );
    target.validate()?;
    expected.validate()?;
    ensure!(
        controller != 0 && revision != 0,
        "invalid tablet display revision"
    );
    resolution.map_or(Ok(()), tablet_resolution::Pixels::validate)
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
