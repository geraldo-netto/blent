//! Owns the inventory observer's saved-address reconnect job.
use crate::{
    device_tasks::DeviceTasks,
    usb::{Adb, Commands},
};
use blent_config::storage::ConfigStore;
use futures_util::FutureExt;
use std::time::Duration;
use tokio::time::Instant;

const SAVED: &str = "saved";

pub(crate) struct ReconnectScheduler {
    store: ConfigStore,
    next_retry: Instant,
    tasks: DeviceTasks<()>,
}
impl ReconnectScheduler {
    pub(crate) fn new(store: ConfigStore) -> Self {
        Self {
            store,
            next_retry: Instant::now(),
            tasks: DeviceTasks::new(1),
        }
    }

    pub(crate) fn poll<C: Commands + Clone + 'static>(
        &mut self,
        adb: &Adb<C>,
        current: &[String],
        devices: &[String],
    ) {
        // One original job survives poll cancellation. Attempt owns native
        // creation/compensation and its address until exact retirement, even
        // when this scheduler is stopped or dropped.
        let _ = self.tasks.next().now_or_never();
        if self.tasks.contains(SAVED)
            || Instant::now() < self.next_retry
            || current.iter().any(|s| devices.contains(s))
        {
            return;
        }
        let address = self.store.load().wifi_address;
        if !super::valid_address(&address) || devices.contains(&address) {
            return;
        }
        self.next_retry = Instant::now() + Duration::from_secs(5);
        let adb = adb.clone();
        let store = self.store.clone();
        self.tasks.schedule(SAVED.into(), async move {
            super::reconnect(&adb, &store).await;
        });
    }

    pub(crate) async fn stop(&mut self) {
        self.tasks.stop().await;
    }
}
