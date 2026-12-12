//! Temporary endpoint retirement policy, independent of ADB processes and OS IO.
use super::{classify_endpoint, Forwarding};
use anyhow::{ensure, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    Missing,
    Owned,
    Foreign,
}

pub fn route(text: &str, remote: &str, local: &str) -> Result<Route> {
    let mappings = super::parse(text)?;
    Ok(match classify_endpoint(&mappings, remote, local) {
        Forwarding::Missing => Route::Missing,
        Forwarding::Present => Route::Owned,
        Forwarding::Conflict => Route::Foreign,
    })
}

pub fn port(endpoint: &str) -> Result<u16> {
    let port = endpoint.strip_prefix("tcp:").unwrap_or("").parse::<u16>()?;
    ensure!(port != 0, "ADB endpoint requires a nonzero TCP port");
    Ok(port)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Creation {
    NotStarted,
    Uncertain,
    Acknowledged,
    RemovalPending,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cleanup {
    Complete,
    Remove,
    Wait,
}

/// A reverse command acknowledges the mapping change. A network disconnect
/// reply can precede transport disappearance, so it must only be observed.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Removal {
    Reverse,
    Disconnect,
}

impl Creation {
    pub fn creator_returned(&mut self, started: bool, acknowledged: bool) {
        *self = if acknowledged {
            Self::Acknowledged
        } else if started {
            Self::Uncertain
        } else {
            Self::NotStarted
        };
    }

    pub fn remover_returned(&mut self, started: bool, acknowledged: bool, kind: Removal) {
        *self = if !started || (acknowledged && kind == Removal::Reverse) {
            Self::Acknowledged
        } else {
            Self::RemovalPending
        };
    }

    /// An unacknowledged creator may still publish its single delegated effect.
    /// Absence alone is not a fence. Observing its exclusively owned endpoint
    /// confirms that effect occurred; the native adapter must also join commands.
    pub fn cleanup(self, route: Route) -> Cleanup {
        match (self, route) {
            (Self::NotStarted, _) => Cleanup::Complete,
            (Self::RemovalPending, Route::Missing) => Cleanup::Complete,
            (Self::RemovalPending, _) => Cleanup::Wait,
            (_, Route::Owned) => Cleanup::Remove,
            (Self::Acknowledged, _) => Cleanup::Complete,
            _ => Cleanup::Wait,
        }
    }
}

#[cfg(test)]
mod tests;
