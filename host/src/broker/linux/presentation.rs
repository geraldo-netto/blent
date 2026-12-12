//! Linux adapter for the independent presentation port. One process-owned
//! factory reserves one worker until its thread and Tokio runtime really retire.
use super::{
    client::{Connector, Launch},
    client_core,
};
use anyhow::{ensure, Result};
use blent_config::{
    connection::{
        control_client::{Client, Outcome, Phase, Status, SubmitError, ViewWake},
        control_view::{same_snapshot, Action, Assembler, Limits, View},
        wire::MAX_COUNTER,
    },
    retirement::Completion,
    retirement_work::runtime,
};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, Weak,
    },
    time::Duration,
};
use tokio::sync::{mpsc, oneshot};
mod exchange;
mod worker;

#[derive(Clone)]
pub struct Settings {
    pub launch: Launch,
    pub startup: Duration,
    pub transaction: Duration,
    pub poll: Duration,
    pub queue: usize,
    pub limits: Limits,
}
impl Settings {
    pub fn new(launch: Launch) -> Self {
        Self {
            launch,
            startup: Duration::from_secs(10),
            transaction: Duration::from_secs(5),
            poll: Duration::from_millis(crate::broker::polling::PRESENTATION_MS as u64),
            queue: 8,
            limits: Limits::default(),
        }
    }
    fn validate(&self) -> Result<()> {
        for value in [self.startup, self.transaction, self.poll] {
            ensure!(
                blent_config::retirement_limits::valid_deadline(value),
                "invalid broker client deadline"
            );
        }
        ensure!(
            (1..=32).contains(&self.queue),
            "invalid broker client command capacity"
        );
        Assembler::new(self.limits)?;
        Ok(())
    }
}

pub struct Factory {
    settings: Settings,
    core: client_core::Core,
}
impl blent_config::connection::control_client::Factory for Factory {
    fn start(&mut self) -> Result<Box<dyn Client>> {
        Factory::start(self, None).map(|client| Box::new(client) as Box<dyn Client>)
    }
}
impl Factory {
    pub fn configured(launch: Launch) -> Result<Self> {
        use crate::broker::polling;
        let mut settings = Settings::new(launch);
        let milliseconds = blent_config::retirement_limits::configured(
            "BLENT_USB_PRESENTATION_MS",
            polling::PRESENTATION_MS,
            polling::MAX_MS,
        )?;
        settings.poll = polling::interval(milliseconds)?;
        Self::new(settings)
    }

    pub fn new(settings: Settings) -> Result<Self> {
        settings.validate()?;
        let core = client_core::Core::new(settings.launch.clone(), 1)?;
        Ok(Self { settings, core })
    }
    pub fn start(&self, wake: Option<Weak<ViewWake>>) -> Result<Handle> {
        let admission = self.core.pool.reserve()?;
        let completion = admission.completion();
        let (commands, receiver) = mpsc::channel(self.settings.queue);
        let (stop, stopped) = oneshot::channel();
        let shared = Arc::new(Shared::new(wake));
        let worker = worker::Worker::new(
            self.settings.clone(),
            self.core.connector.clone(),
            shared.clone(),
        );
        let thread = runtime::spawn("blent-pairing-client", move || {
            worker.run(runtime::build_runtime(), receiver, stopped)
        })?;
        admission.retain(thread);
        Ok(Handle {
            commands: Mutex::new(Submissions {
                next: 0,
                sender: commands,
            }),
            stop: Mutex::new(Some(stop)),
            shared,
            completion,
        })
    }
}

struct Request {
    id: u64,
    action: Action,
}
struct Submissions {
    next: u64,
    sender: mpsc::Sender<Request>,
}
impl Submissions {
    fn submit(&mut self, action: Action) -> std::result::Result<u64, SubmitError> {
        if self.next >= MAX_COUNTER {
            return Err(SubmitError::Exhausted);
        }
        let id = self.next + 1;
        self.sender
            .try_send(Request { id, action })
            .map_err(|error| match error {
                mpsc::error::TrySendError::Full(_) => SubmitError::Full,
                mpsc::error::TrySendError::Closed(_) => SubmitError::Closed,
            })?;
        self.next = id;
        Ok(id)
    }
}

pub struct Handle {
    commands: Mutex<Submissions>,
    stop: Mutex<Option<oneshot::Sender<()>>>,
    shared: Arc<Shared>,
    completion: Completion,
}
impl Client for Handle {
    fn status(&self) -> Status {
        self.shared
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
    fn submit(&self, action: Action) -> std::result::Result<u64, SubmitError> {
        let mut commands = self
            .commands
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if self.shared.stopped.load(Ordering::Acquire) {
            return Err(SubmitError::Closed);
        }
        commands.submit(action)
    }
    fn close(&self) {
        self.shared.stop();
        if let Some(stop) = self
            .stop
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
        {
            let _ = stop.send(());
        }
    }
    fn retired(&self) -> bool {
        self.completion.is_complete()
    }
}
impl Drop for Handle {
    fn drop(&mut self) {
        self.close();
    }
}

struct Shared {
    state: Mutex<Status>,
    stopped: AtomicBool,
    wake: Option<Weak<ViewWake>>,
}
impl Shared {
    fn new(wake: Option<Weak<ViewWake>>) -> Self {
        Self {
            wake,
            state: Mutex::new(Status {
                phase: Phase::Connecting,
                view: None,
                message: None,
                outcome: None,
            }),
            stopped: AtomicBool::new(false),
        }
    }
    fn publish(
        &self,
        phase: Phase,
        view: Option<View>,
        message: Option<String>,
        completed: Option<u64>,
    ) {
        let state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if self.stopped.load(Ordering::Acquire) && !matches!(phase, Phase::Closed | Phase::Failed) {
            return;
        }
        let message: Option<String> = message.map(|text| text.chars().take(512).collect());
        let outcome = completed
            .map(|id| Outcome {
                id,
                error: message.clone(),
            })
            .or_else(|| state.outcome.clone());
        let next = Status {
            phase,
            view,
            message,
            outcome,
        };
        self.replace(state, next);
    }
    fn replace(&self, mut state: std::sync::MutexGuard<'_, Status>, next: Status) {
        let changed = !same_snapshot(state.view.as_ref(), next.view.as_ref());
        *state = next;
        drop(state);
        if changed {
            if let Some(wake) = self.wake.as_ref().and_then(Weak::upgrade) {
                wake();
            }
        }
    }
    fn stop(&self) {
        if self.stopped.swap(true, Ordering::AcqRel) {
            return;
        }
        let state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !matches!(state.phase, Phase::Closed | Phase::Failed) {
            let next = Status {
                phase: Phase::Closing,
                view: None,
                message: None,
                outcome: state.outcome.clone(),
            };
            self.replace(state, next);
        }
    }
    fn finish(&self, result: Result<()>) {
        match result {
            Ok(()) => self.publish(Phase::Closed, None, None, None),
            Err(error) => self.publish(Phase::Failed, None, Some(format!("{error:#}")), None),
        }
    }
}

#[cfg(test)]
mod tests;
