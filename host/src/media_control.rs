//! One command slot and worker fence for each manual media controller.
//! Policy supplies per-medium admission, publication and native settlement.
use crate::{
    control_workers::{Completion, Worker, WorkerPool},
    start_request::Request,
};
use anyhow::Result;
use std::future::Future;
use tokio::sync::watch;

type Command<T> = Option<Request<T>>;

pub(crate) struct Supervisor<T> {
    // Drop the command sender before transferring the worker to its reaper.
    commands: watch::Sender<Command<T>>,
    worker: Worker,
}

impl<T: Clone + Send + Sync + 'static> Supervisor<T> {
    pub(crate) fn spawn<P, F, Fut>(pool: WorkerPool, name: &str, policy: P, run: F) -> Result<Self>
    where
        P: Policy<Input = T> + Send + 'static,
        F: Fn(P::Options, watch::Receiver<bool>, P::Report) -> Fut + Send + 'static,
        Fut: Future<Output = Result<()>>,
    {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let (commands, receiver) = watch::channel(None);
        let worker = Worker::spawn(pool, name, move || {
            crate::control_outcome::worker(
                || runtime.block_on(supervise(receiver, &policy, run)),
                |error| {
                    runtime.block_on(policy.wait_native());
                    policy.complete(Err(error));
                },
            );
        })?;
        Ok(Self { commands, worker })
    }

    pub(crate) fn commands(&self) -> &watch::Sender<Command<T>> {
        &self.commands
    }

    pub(crate) fn completion(&self) -> Completion {
        self.worker.completion()
    }
}

pub(crate) trait Policy {
    type Input: Clone;
    type Options;
    type Report;
    type Attempt;

    fn idle(&self, commands: &watch::Receiver<Command<Self::Input>>);
    fn begin(&self, request: Request<Self::Input>) -> (Self::Options, Self::Report, Self::Attempt);
    fn revoke(_attempt: &Self::Attempt) {}
    fn stopping(&self);
    fn wait_native(&self) -> impl Future<Output = ()> + Send;
    fn complete(&self, result: Result<()>);
    fn reject_replacement(&self, _commands: &mut watch::Receiver<Command<Self::Input>>) {}
    fn exited(&self) {}
}

pub(crate) async fn supervise<P, F, Fut>(
    mut commands: watch::Receiver<Command<P::Input>>,
    policy: &P,
    run: F,
) where
    P: Policy,
    F: Fn(P::Options, watch::Receiver<bool>, P::Report) -> Fut,
    Fut: Future<Output = Result<()>>,
{
    loop {
        let request = commands.borrow_and_update().clone();
        // A watch receiver can still consume an unread start after its owner
        // exits. Admit only the current command of a live owner. Once admitted,
        // active() retains cancellation and the original native cleanup fence.
        match commands.has_changed() {
            Err(_) => break,
            Ok(true) => continue,
            Ok(false) => {}
        }
        let available = if let Some(request) = request {
            active(request, &mut commands, policy, &run).await
        } else {
            policy.idle(&commands);
            commands.changed().await.is_ok()
        };
        if !available {
            break;
        }
    }
    policy.exited();
}

async fn active<P, F, Fut>(
    request: Request<P::Input>,
    commands: &mut watch::Receiver<Command<P::Input>>,
    policy: &P,
    run: &F,
) -> bool
where
    P: Policy,
    F: Fn(P::Options, watch::Receiver<bool>, P::Report) -> Fut,
    Fut: Future<Output = Result<()>>,
{
    let (stop, stopped) = watch::channel(false);
    let (options, report, attempt) = policy.begin(request);
    let work = crate::control_outcome::run(|| run(options, stopped, report));
    tokio::pin!(work);
    let (result, change) = tokio::select! {
        result = &mut work => {
            P::revoke(&attempt);
            (result, None)
        }
        changed = commands.changed() => {
            P::revoke(&attempt);
            policy.stopping();
            stop.send_replace(true);
            // The work still owns its cleanup after Stop.
            (work.await, Some(changed.is_ok()))
        }
    };
    policy.wait_native().await;
    match (result, change) {
        (result, None) => {
            policy.complete(result);
            commands.changed().await.is_ok()
        }
        (Ok(()), Some(changed)) => changed,
        (Err(error), Some(changed)) => {
            policy.complete(Err(error));
            policy.reject_replacement(commands);
            changed && commands.changed().await.is_ok()
        }
    }
}

pub(crate) async fn wait_native(mut settled: impl FnMut() -> bool, stopping: impl FnOnce()) {
    if !settled() {
        stopping();
        blent_config::retirement::wait_for_settlement(settled).await;
    }
}

/// Native adapters use this one-way signal to begin graceful cleanup.
pub async fn cancelled(stop: &mut watch::Receiver<bool>) {
    if !*stop.borrow_and_update() {
        let _ = stop.changed().await;
    }
}
