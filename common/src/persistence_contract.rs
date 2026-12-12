//! Portable persistence ports. These contracts contain no paths, locks, storage
//! implementation or native service types. Validation/merge stay on FileConfig.
use crate::model::FileConfig;
pub type PersistenceResult<T> = anyhow::Result<T>;
use std::sync::atomic::AtomicBool;

pub type Edit<'a> = Box<dyn FnOnce(&mut FileConfig) -> PersistenceResult<()> + Send + 'a>;
pub type Publication<'a> = Box<dyn FnOnce(&FileConfig) + Send + 'a>;

/// A complete snapshot is visible. Its crash durability can still be uncertain.
pub struct SettingsCommit {
    pub config: FileConfig,
    pub durability_warning: Option<String>,
}

/// A strict save reports this error only after the complete file is visible.
/// Consumers that retry edits must advance their baseline on this outcome.
#[derive(Debug)]
pub struct DurabilityUnconfirmed(pub String);

impl std::fmt::Display for DurabilityUnconfirmed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Configuration published but durability is unconfirmed: {}",
            self.0
        )
    }
}

impl std::error::Error for DurabilityUnconfirmed {}

pub trait Snapshots: Send + Sync {
    /// Best-effort sanitized snapshot; unavailable/malformed storage uses the
    /// same domain defaults as a missing configuration. This does not authorize
    /// an update to overwrite an unreadable persisted value.
    /// Missing storage is quiet; other read/parse failures must be diagnosed.
    fn snapshot(&self) -> FileConfig;
}

pub trait Transactions: Send + Sync {
    /// Serialize read/edit/validation/commit. Invoke edit at most once, only
    /// after reading successfully. Cancellation may reject before commit; once
    /// commit starts the returned result must describe its actual completion.
    /// Report a failure to confirm durability after publication as
    /// [DurabilityUnconfirmed] so callers can distinguish it from rejection.
    /// Dropping a waiter does not roll back an already-started transaction.
    fn transact(&self, cancelled: &AtomicBool, edit: Edit<'_>) -> PersistenceResult<FileConfig>;
}

pub trait SettingsEdits: Send + Sync {
    /// Merge changed fields over the latest stored snapshot. Publication runs
    /// exactly once after the complete snapshot becomes visible, under the same
    /// serialization boundary. A failure to confirm durability is reported with
    /// that snapshot. The caller owns any restart after publication.
    fn merge_and_publish(
        &self,
        edited: &FileConfig,
        baseline: &FileConfig,
        publish: Publication<'_>,
    ) -> PersistenceResult<SettingsCommit>;
}

pub trait ObservedSnapshots: Send + Sync {
    /// Observe a current sanitized, validated snapshot. Missing, malformed or
    /// unavailable storage is an error, never an implicit default publication.
    /// Call on a background worker; the filesystem adapter bounds text to 1 MiB.
    fn observe(&self) -> PersistenceResult<FileConfig>;
}
