use super::client::{Connector, Launch};
use anyhow::Result;
use blent_config::retirement::Pool;
use std::{future::Future, sync::Arc};
use tokio::runtime::Runtime;

pub(super) struct Core {
    pub(super) connector: Arc<Connector>,
    pub(super) pool: Pool,
}

impl Core {
    pub(super) fn new(launch: Launch, capacity: usize) -> Result<Self> {
        Ok(Self {
            connector: Arc::new(Connector::new(launch, 1)?),
            pool: Pool::new(capacity)?,
        })
    }
}

/// Publish the worker outcome before waiting out any native Connector starter
/// in runtime teardown. This entire call lives on the retained thread.
pub(super) fn finish<T>(
    runtime: Runtime,
    operation: impl Future<Output = T>,
    on_panic: impl FnOnce() -> T,
    publish: impl FnOnce(T),
) {
    let result =
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| runtime.block_on(operation)))
            .unwrap_or_else(|_| on_panic());
    publish(result);
    drop(runtime);
}
