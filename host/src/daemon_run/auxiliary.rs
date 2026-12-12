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
        let (update_tx, update_rx) = watch::channel(None);
        let update = check_updates.then(|| spawn(update::run(update_tx, "curl".into())));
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
