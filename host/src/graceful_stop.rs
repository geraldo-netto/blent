//! Cooperatively stop one command and await its original cleanup on notification.
use anyhow::Result;
use std::{future::Future, pin::Pin};
use tokio::sync::watch;

pub async fn run(
    mut work: Pin<&mut impl Future<Output = Result<()>>>,
    stop: &watch::Sender<bool>,
    requested: impl Future<Output = std::io::Result<()>>,
) -> Result<()> {
    let signal = tokio::select! {
        result = &mut work => return result,
        signal = requested => signal,
    };
    stop.send_replace(true);
    let result = work.await;
    signal?;
    result
}

#[cfg(test)]
mod tests;
