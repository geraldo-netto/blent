//! Dedicated daemon settings transactions share a serial executor. Both watch
//! consumers wait for its single queue slot, preserving transaction order.
use super::{Executor, Operation, Request};
use crate::control_workers::WorkerPool;
use anyhow::{Context, Result};
use blent_config::{model::FileConfig, persistence_contract::Transactions, retirement::Completion};
use std::{sync::Arc, time::Duration};

#[derive(Clone)]
pub struct Writer {
    backend: Arc<dyn Transactions>,
    executor: Arc<Executor>,
}

impl Writer {
    pub async fn update(
        &self,
        edit: impl FnOnce(&mut FileConfig) -> Result<()> + Send + 'static,
    ) -> Result<FileConfig> {
        let operation = Operation::Edit(self.backend.clone(), Box::new(edit));
        let (request, response) = Request::new(operation, self.executor.stopped.clone(), None);
        self.executor
            .sender()?
            .send(request)
            .await
            .map_err(|_| anyhow::anyhow!("config worker stopped"))?;
        response.await.context("config worker completion")?
    }
}

pub struct SettingsWorker {
    writer: Writer,
    completion: Completion,
    reap_budget: Duration,
}

impl SettingsWorker {
    pub fn new(store: impl Transactions + 'static) -> Result<Self> {
        Self::with_pool(store, WorkerPool::shared()?)
    }

    fn with_pool(store: impl Transactions + 'static, pool: WorkerPool) -> Result<Self> {
        let reap_budget = blent_config::retirement_limits::reap_budget()?;
        let executor = Executor::new(pool, 1)?;
        let completion = executor.queue.lock().unwrap().workers[0].completion();
        Ok(Self {
            writer: Writer {
                backend: Arc::new(store),
                executor,
            },
            completion,
            reap_budget,
        })
    }

    pub fn writer(&self) -> Writer {
        self.writer.clone()
    }

    pub async fn shutdown(self) -> Completion {
        self.writer.executor.close();
        if self
            .completion
            .settled_within(self.reap_budget)
            .await
            .is_err()
        {
            tracing::warn!("Config retirement incomplete; worker capacity retained until joined");
        }
        self.completion.clone()
    }
}

impl Drop for SettingsWorker {
    fn drop(&mut self) {
        self.writer.executor.close();
    }
}

#[cfg(test)]
mod retirement_tests;
#[cfg(test)]
mod tests;
