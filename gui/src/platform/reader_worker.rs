//! One cancellable reader. Dropping its handle signals the reader before the
//! original thread join transfers to the process retirement owner.
use blent::control_workers::{Worker, WorkerPool};
use std::{future::Future, io};
use tokio::{runtime::Builder, sync::oneshot};

pub(super) struct ReaderWorker {
    stop: Option<oneshot::Sender<()>>,
    _worker: Worker,
}

impl ReaderWorker {
    pub(super) fn start<F: Future<Output = ()>>(
        name: &str,
        configure: fn(&mut Builder) -> &mut Builder,
        read: impl FnOnce(oneshot::Receiver<()>) -> F + Send + 'static,
    ) -> io::Result<Self> {
        let runtime = configure(&mut Builder::new_current_thread()).build()?;
        let (stop, cancelled) = oneshot::channel();
        let worker = Worker::spawn(WorkerPool::new(1)?, name, move || {
            runtime.block_on(read(cancelled))
        })?;
        Ok(Self {
            stop: Some(stop),
            _worker: worker,
        })
    }

    #[cfg(test)]
    pub(super) fn completion(&self) -> blent::control_workers::Completion {
        self._worker.completion()
    }
}

impl Drop for ReaderWorker {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
    }
}
