//! The daemon owns the original monitor, tray and preference tasks through stop.
use crate::{monitor, settings_persistence::persist_mode, tray, update};
use blent::config_jobs::SettingsWorker;
use blent::session_state::Failure;
use std::future::Future;
use tokio::sync::watch;
use tokio_util::task::AbortOnDropHandle;

pub(super) struct Auxiliary {
    pub monitor: AbortOnDropHandle<()>,
    pub monitor_failure: watch::Receiver<Option<Failure>>,
    settings: AbortOnDropHandle<()>,
    mode: AbortOnDropHandle<()>,
    persistence: SettingsWorker,
    tray: AbortOnDropHandle<()>,
    update: Option<AbortOnDropHandle<()>>,
}

fn spawn(work: impl Future<Output = ()> + Send + 'static) -> AbortOnDropHandle<()> {
    AbortOnDropHandle::new(tokio::spawn(work))
}

impl Auxiliary {
    pub(super) fn start(
        monitor: monitor::Config,
        shutdown: watch::Sender<bool>,
        tablet: watch::Receiver<bool>,
        persistence: SettingsWorker,
        save: impl Future<Output = ()> + Send + 'static,
        mode: watch::Receiver<bool>,
        check_updates: bool,
    ) -> Self {
        let settings = spawn(save);
        let mode = spawn(persist_mode(mode, persistence.writer()));
        let (update, update_rx) = check_updates
            .then(|| {
                let (tx, rx) = watch::channel(None);
                (spawn(update::run(tx, "curl".into())), rx)
            })
            .unzip();
        let tray = spawn(tray::run(
            monitor.extra.mode_tx.clone(),
            tablet,
            shutdown,
            update_rx,
            monitor.extra.input_devices,
        ));
        let (report, monitor_failure) = watch::channel(None);
        let monitor = spawn(monitor::run(monitor, report));
        Self {
            monitor,
            monitor_failure,
            settings,
            mode,
            persistence,
            tray,
            update,
        }
    }

    pub(super) async fn stop(self) {
        self.monitor.abort();
        self.settings.abort();
        self.mode.abort();
        let _ = tokio::join!(self.settings, self.mode);
        self.persistence.shutdown().await;
        self.tray.abort();
        if let Some(update) = self.update {
            update.abort();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tray::tests::{
        isolated_tray, item_proxy, retired_service, tray_description, tray_property, watcher_bus,
    };
    use std::time::Duration;

    #[tokio::test]
    async fn t2497_disabling_update_checks_preserves_the_tray() {
        if std::env::var_os("BLENT_T497_TRAY").is_none() {
            isolated_tray(
                "daemon_run::auxiliary::tests::t2497_disabling_update_checks_preserves_the_tray",
            );
            return;
        }
        let (bus, mut registrations) = watcher_bus().await;
        for check_updates in [false, true] {
            verify_tray_lifetime(&bus, &mut registrations, check_updates).await;
        }
    }

    async fn verify_tray_lifetime(
        bus: &zbus::Connection,
        registrations: &mut tokio::sync::mpsc::UnboundedReceiver<String>,
        check_updates: bool,
    ) {
        let (tablet, extra, stop) = crate::discovery_tests::monitor_inputs(1, (0, 0));
        let mode = extra.mode_tx.clone();
        let monitor = monitor::Config {
            tablet,
            extra,
            ports: (0, 0),
            auto_launch: false,
            token_dir: None,
            relaunch: Default::default(),
            adb: "/missing-t2497-adb".into(),
            package_interval: Duration::from_secs(60),
            offline_reset_seconds: 0,
            usb_reset: |_| anyhow::bail!("T2497: no USB reset in the tray fixture"),
            #[cfg(feature = "accessory-transport")]
            usb: None,
        };
        let persistence =
            SettingsWorker::new(blent_config::storage::ConfigStore::default()).unwrap();
        let (tablets, tablet_rx) = watch::channel(false);
        let workers = Auxiliary::start(
            monitor,
            stop,
            tablet_rx,
            persistence,
            std::future::pending(),
            mode.subscribe(),
            check_updates,
        );
        assert_eq!(workers.update.is_some(), check_updates);
        let destination = tokio::time::timeout(Duration::from_secs(3), registrations.recv())
            .await
            .unwrap()
            .unwrap();
        let proxy = item_proxy(bus, &destination).await;
        tray_property(&proxy, "Status", "Active").await;
        mode.send(true).unwrap();
        tray_property(&proxy, "IconName", "blent-pen").await;
        tablets.send(true).unwrap();
        tray_description(&proxy, "Graphics tablet").await;
        workers.stop().await;
        retired_service(bus, &destination).await;
    }

    #[tokio::test]
    async fn t2190_losing_daemon_owner_cancels_every_auxiliary() {
        let tasks = std::array::from_fn(|_| spawn(std::future::pending()));
        let observations = tasks.each_ref().map(|task| task.abort_handle());
        let [monitor, settings, mode, tray, update] = tasks;
        let worker = SettingsWorker::new(blent_config::storage::ConfigStore::default()).unwrap();
        drop(Auxiliary {
            monitor,
            settings,
            mode,
            tray,
            update: Some(update),
            monitor_failure: watch::channel(None).1,
            persistence: worker,
        });
        tokio::task::yield_now().await;
        let all_finished = observations.iter().all(|task| task.is_finished());
        for task in observations {
            task.abort();
        }
        assert!(
            all_finished,
            "T2190 dropping the daemon detached original auxiliary work"
        );
    }
}
