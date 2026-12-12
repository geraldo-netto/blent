//! One manual intent fixes its first effective target before any invitation.
use crate::tablets::Identity;
use anyhow::Result;
use std::{future::Future, sync::OnceLock};

/// One owner per explicit manual intent. No Clone/reset/reselection operation.
/// Concurrent lookups may finish in either order; the first successful binding
/// wins, and all successful callers receive that same immutable original.
/// The lookup callback grants no media authority and must independently retain
/// any native work on cancellation. A cancelled, uncommitted lookup cannot
/// publish a late binding. Existing bindings perform no further lookup.
/// Storage: one requested selector and one committed selector; O(serial length),
/// or fixed-size peer identities. Input borrows never escape construction.
pub struct OriginalTarget {
    requested: Option<Identity>,
    original: OnceLock<Identity>,
}
impl OriginalTarget {
    pub fn new(requested: Option<Identity>) -> Result<Self> {
        if let Some(identity) = &requested {
            identity.validate()?;
        }
        Ok(Self {
            requested,
            original: OnceLock::new(),
        })
    }

    pub async fn bind<F, Fut>(&self, resolve_adb: F) -> Result<&Identity>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<String>>,
    {
        if let Some(original) = self.original.get() {
            return Ok(original);
        }
        let resolved = match &self.requested {
            Some(identity) => identity.clone(),
            None => Identity::Adb(resolve_adb().await?),
        };
        resolved.validate()?;
        Ok(self.original.get_or_init(|| resolved))
    }
}

#[cfg(test)]
mod tests;
