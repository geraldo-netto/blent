//! Runtime startup for workers whose native thread stays in an admitted record.
use super::Thread;
use std::{future::Future, io};
use tokio::runtime::{Builder, Runtime};

pub fn build_runtime() -> io::Result<Runtime> {
    Builder::new_current_thread().enable_all().build()
}

/// Build before spawning so a caller can reject admission synchronously.
pub fn spawn_with_runtime<F: Future<Output = ()>>(
    name: &str,
    work: impl FnOnce() -> F + Send + 'static,
) -> io::Result<Thread> {
    let runtime = build_runtime()?;
    spawn(name, move || runtime.block_on(work()))
}

/// The caller reserves admission before spawning and retains the returned
/// thread with any additional native completion requirements. Workers that
/// need to report startup errors themselves call build_runtime on the thread.
pub fn spawn(name: &str, work: impl FnOnce() + Send + 'static) -> io::Result<Thread> {
    Ok(Thread::new(
        std::thread::Builder::new().name(name.into()).spawn(work)?,
    ))
}
