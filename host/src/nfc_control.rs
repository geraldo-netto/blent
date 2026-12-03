//! T1668: manual one-shot NFC read ownership. Each Start runs one original
//! attempt; no preference, reconnect or completion starts another read.
use crate::start_request::Request;
use anyhow::{ensure, Result};
use blent_config::nfc::{
    control::{describe, NfcController, NfcState, NfcStatus},
    NfcProfile, Outcome,
};
use std::{
    future::Future,
    sync::{Arc, Mutex},
};
use tokio::sync::watch;

#[derive(Clone)]
pub struct Report {
    status: watch::Sender<NfcStatus>,
    // One temporary ADB reverse lease per attempt.
    retirement: Arc<Mutex<Option<blent_config::retirement::Completion>>>,
}

impl Report {
    pub fn new(status: watch::Sender<NfcStatus>) -> Self {
        Self {
            status,
            retirement: Arc::new(Mutex::new(None)),
        }
    }
    /// Record proof immediately after native creation. Observation owns nothing.
    pub fn retain(&self, completion: blent_config::retirement::Completion) -> Result<()> {
        let mut slot = self.lock();
        ensure!(
            slot.as_ref()
                .is_none_or(blent_config::retirement::Completion::is_complete),
            "NFC retirement observation capacity retained"
        );
        *slot = Some(completion);
        Ok(())
    }
    fn lock(&self) -> std::sync::MutexGuard<'_, Option<blent_config::retirement::Completion>> {
        self.retirement
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
    pub(crate) fn native_retired(&self) -> bool {
        self.lock()
            .as_ref()
            .is_none_or(blent_config::retirement::Completion::is_complete)
    }
    pub(crate) async fn wait_native(&self) {
        if self.native_retired() {
            return;
        }
        self.update(NfcState::Stopping, "Waiting for NFC connection cleanup…");
        while !self.native_retired() {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    }
    pub fn update(&self, state: NfcState, detail: impl Into<String>) {
        self.status.send_modify(|status| {
            status.state = state;
            status.detail = detail.into();
            status.outcome = None;
        });
    }
    fn finish(&self, result: Result<Option<Outcome>>) {
        self.status.send_modify(|status| {
            let (state, detail, outcome) = match result {
                Ok(Some(outcome)) => (
                    NfcState::Finished,
                    describe(&outcome),
                    Some(Arc::new(outcome)),
                ),
                Ok(None) => (NfcState::Idle, "Stopped".into(), None),
                Err(error) => (NfcState::Failed, format!("{error:#}"), None),
            };
            status.completion += u64::from(outcome.is_some());
            *status = NfcStatus {
                state,
                detail,
                outcome,
                completion: status.completion,
            };
        });
    }
    pub fn status(&self) -> NfcStatus {
        self.status.borrow().clone()
    }
}

type Commands = watch::Receiver<Option<Request<NfcProfile>>>;

pub struct Controller {
    commands: Option<watch::Sender<Option<Request<NfcProfile>>>>,
    status: watch::Receiver<NfcStatus>,
    worker: Option<crate::control_workers::Worker>,
    admitted: Arc<Mutex<bool>>,
}

impl Controller {
    pub fn new<F, Fut>(run: F) -> Result<Self>
    where
        F: Fn(NfcProfile, watch::Receiver<bool>, Report) -> Fut + Send + 'static,
        Fut: Future<Output = Result<Option<Outcome>>>,
    {
        Self::with_pool(crate::control_workers::WorkerPool::shared()?, run)
    }

    pub fn with_pool<F, Fut>(pool: crate::control_workers::WorkerPool, run: F) -> Result<Self>
    where
        F: Fn(NfcProfile, watch::Receiver<bool>, Report) -> Fut + Send + 'static,
        Fut: Future<Output = Result<Option<Outcome>>>,
    {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let (commands, receiver) = watch::channel(None);
        let (sender, status) = watch::channel(NfcStatus {
            detail: "Ready".into(),
            ..NfcStatus::default()
        });
        let admitted = Arc::new(Mutex::new(false));
        let owned = admitted.clone();
        let worker = crate::control_workers::Worker::spawn(pool, "blent-nfc-control", move || {
            let report = Report::new(sender);
            crate::control_outcome::worker(
                || runtime.block_on(supervise(receiver, report.clone(), run, owned.clone())),
                |error| {
                    runtime.block_on(report.wait_native());
                    complete(&report, &owned, Err(error));
                },
            );
        })?;
        Ok(Self {
            commands: Some(commands),
            status,
            worker: Some(worker),
            admitted,
        })
    }
    pub fn shutdown(mut self) -> crate::control_workers::Completion {
        let complete = self.worker.as_ref().unwrap().completion();
        self.retire();
        complete
    }
    fn retire(&mut self) {
        drop(self.commands.take());
        drop(self.worker.take());
    }
}

impl NfcController for Controller {
    fn close(self: Box<Self>) -> blent_config::retirement::Fence {
        blent_config::retirement::Fence::Pending((*self).shutdown())
    }
    fn start(&self, profile: NfcProfile) -> Result<blent_config::media_start::Start> {
        profile.validate()?;
        let mut admitted = self.admitted.lock().unwrap();
        ensure!(!*admitted, "Stop the current NFC read first");
        let (request, start) = Request::new(profile);
        self.commands.as_ref().unwrap().send(Some(request))?;
        *admitted = true;
        Ok(start)
    }
    fn stop(&self) {
        let _ = self.commands.as_ref().unwrap().send(None);
    }
    fn status(&self) -> NfcStatus {
        self.status.borrow().clone()
    }
}

impl Drop for Controller {
    fn drop(&mut self) {
        self.retire();
    }
}

async fn supervise<F, Fut>(
    mut commands: Commands,
    report: Report,
    run: F,
    admitted: Arc<Mutex<bool>>,
) where
    F: Fn(NfcProfile, watch::Receiver<bool>, Report) -> Fut,
    Fut: Future<Output = Result<Option<Outcome>>>,
{
    loop {
        let request = commands.borrow_and_update().clone();
        if let Some(request) = request {
            attempt(request, &mut commands, &report, &run, &admitted).await;
        } else {
            idle(&commands, &admitted);
        }
        if commands.changed().await.is_err() {
            break;
        }
    }
}

/// A Start may arrive after the empty snapshot; only a still-empty slot releases admission.
fn idle(commands: &Commands, admitted: &Mutex<bool>) {
    let mut reservation = admitted.lock().unwrap_or_else(|p| p.into_inner());
    if commands.borrow().is_none() {
        *reservation = false;
    }
}

async fn attempt<F, Fut>(
    request: Request<NfcProfile>,
    commands: &mut Commands,
    report: &Report,
    run: &F,
    admitted: &Mutex<bool>,
) where
    F: Fn(NfcProfile, watch::Receiver<bool>, Report) -> Fut,
    Fut: Future<Output = Result<Option<Outcome>>>,
{
    let (stop, stopped) = watch::channel(false);
    report.update(NfcState::Starting, "Asking the tablet to read an NFC tag…");
    let profile = request.begin();
    let work = crate::control_outcome::run(|| run(profile, stopped, report.clone()));
    tokio::pin!(work);
    let result = tokio::select! {
        result = &mut work => result,
        _ = commands.changed() => {
            report.update(NfcState::Stopping, "Stopping NFC read…");
            stop.send_replace(true);
            work.await
        }
    };
    report.wait_native().await;
    complete(report, admitted, result);
}

fn complete(report: &Report, admitted: &Mutex<bool>, result: Result<Option<Outcome>>) {
    let mut reservation = admitted.lock().unwrap_or_else(|p| p.into_inner());
    report.finish(result);
    *reservation = false;
}

#[cfg(test)]
mod tests;
