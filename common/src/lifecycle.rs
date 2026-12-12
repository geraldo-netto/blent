//! Shared bounded lifecycle policy; native adapters supply state and operations.
use anyhow::Result;
use std::{
    ops::ControlFlow,
    time::{Duration, Instant},
};

/// Poll native state without allowing an absent/unresponsive service to hang UI.
pub fn wait_until(timeout: Duration, mut ready: impl FnMut() -> Result<bool>) -> Result<()> {
    poll_transition(
        timeout,
        || match ready() {
            Ok(false) => ControlFlow::Continue(()),
            Ok(true) => ControlFlow::Break(Ok(())),
            Err(error) => ControlFlow::Break(Err(error)),
        },
        |remaining| std::thread::sleep(Duration::from_millis(20).min(remaining)),
        |()| Err(anyhow::anyhow!("daemon transition timed out")),
    )
}

/// Pending observations carry the information returned at expiry. Completed
/// observations bypass the deadline, including an immediate error.
pub(crate) fn poll_transition<T, Pending>(
    timeout: Duration,
    mut observe: impl FnMut() -> ControlFlow<T, Pending>,
    wait: impl Fn(Duration),
    expired: impl FnOnce(Pending) -> T,
) -> T {
    let started = Instant::now();
    loop {
        match observe() {
            ControlFlow::Break(result) => return result,
            ControlFlow::Continue(pending) if started.elapsed() >= timeout => {
                return expired(pending);
            }
            ControlFlow::Continue(_) => wait(timeout.saturating_sub(started.elapsed())),
        }
    }
}

/// A failed stop must never create a second instance.
pub fn restart(
    stop: impl FnOnce() -> Result<(), String>,
    start: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    stop()?;
    start()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn t524_transition_bounds_errors_and_restart_order() {
        let mut calls = 0;
        wait_until(Duration::from_secs(1), || {
            calls += 1;
            Ok(calls == 2)
        })
        .unwrap();
        assert_eq!(calls, 2);
        assert!(wait_until(Duration::ZERO, || Ok(false)).is_err());
        assert!(wait_until(Duration::ZERO, || anyhow::bail!("probe failed"))
            .unwrap_err()
            .to_string()
            .contains("probe failed"));
        wait_until(Duration::ZERO, || Ok(true)).unwrap();
        assert!(restart(|| Err("stop failed".into()), || panic!("must not launch")).is_err());
        assert_eq!(
            restart(|| Ok(()), || Err("start failed".into())),
            Err("start failed".into())
        );
        restart(|| Ok(()), || Ok(())).unwrap();
    }
}
