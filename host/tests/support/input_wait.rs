//! A missing native fixture event fails the test without changing its ownership oracle.
use std::time::Duration;

pub const BUDGET: Duration = Duration::from_secs(15);

pub async fn until<T>(event: &str, mut observation: impl FnMut() -> Option<T>) -> T {
    tokio::time::timeout(BUDGET, async {
        loop {
            if let Some(value) = observation() {
                return value;
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("missing fixture event after {BUDGET:?}: {event}"))
}
