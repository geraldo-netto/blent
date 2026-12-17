//! Retain route ownership when an asynchronous mutation is cancelled or fails.
use super::*;
use blent::usb::{Adb, NativeCommands, Routes};

#[derive(Clone, Default)]
pub(crate) struct RouteOwner {
    routes: Arc<tokio::sync::Mutex<Option<Routes>>>,
    recheck: Arc<tokio::sync::Notify>,
}

impl RouteOwner {
    pub(super) fn reappeared(&self) {
        self.recheck.notify_one();
    }

    pub(crate) async fn prepare(&self, serial: &str, ports: (u16, u16), adb: &str) -> Result<()> {
        let mut owned = self.routes.lock().await;
        if owned.is_none() {
            *owned = Some(Routes::for_transport(
                serial,
                ports,
                Some(self.recheck.clone()),
            )?);
        }
        owned
            .as_mut()
            .unwrap()
            .prepare(&Adb(NativeCommands::new(adb.into())))
            .await
    }

    /// The display ticket remains owned until original native cleanup settles.
    /// Cancellation drops this view; Routes' bounded worker retains its debt
    /// and device/local-port leases independently of the monitor task/runtime.
    pub(super) async fn settle(&self, adb: &str, serial: &str) {
        let mut reported = false;
        loop {
            match self.retire(adb).await {
                Ok(()) => return,
                Err(error) if !reported => {
                    warn!("Display routes on {serial} remain owned: {error}");
                    reported = true;
                }
                Err(_) => {}
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    pub(crate) async fn retire(&self, adb: &str) -> Result<()> {
        let mut owned = self.routes.lock().await;
        if let Some(routes) = owned.as_mut() {
            routes.retire(&Adb(NativeCommands::new(adb.into()))).await?;
        }
        Ok(())
    }
}
