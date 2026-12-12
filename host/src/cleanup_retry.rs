//! Retained cleanup owns a fixed-size cadence; elapsed time never settles work.
use blent_config::backoff::Backoff;
use std::time::Duration;

fn cleanup_backoff() -> Backoff {
    Backoff::new(Duration::from_millis(100), Duration::from_secs(5)).unwrap()
}

/// The original worker owns its state until its adapter confirms settlement.
pub(crate) async fn settle<S>(
    state: &mut S,
    mut step: impl AsyncFnMut(&mut S) -> anyhow::Result<bool>,
    mut pending: impl FnMut(&S, Option<anyhow::Error>),
) {
    let mut retry = cleanup_backoff();
    loop {
        match step(state).await {
            Ok(true) => return,
            result => pending(state, result.err()),
        }
        tokio::time::sleep(retry.advance()).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn t1655_retry_reaches_cap_and_new_owners_start_independently() {
        let mut retry = cleanup_backoff();
        for expected in [100, 200, 400, 800, 1600, 3200] {
            assert_eq!(retry.advance(), Duration::from_millis(expected));
        }
        for _ in 0..4096 {
            assert_eq!(retry.advance(), Duration::from_secs(5));
            assert_eq!(cleanup_backoff().advance(), Duration::from_millis(100));
        }
    }
}
