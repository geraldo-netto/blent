//! Native discovery retries start immediately and then wait between attempts.
use std::time::Duration;

pub(super) const RETRY_DELAY: Duration = Duration::from_millis(250);

pub(super) struct Attempt {
    index: u32,
    pub last: bool,
}

impl Attempt {
    pub async fn wait(&self) {
        if self.index != 0 {
            tokio::time::sleep(RETRY_DELAY).await;
        }
    }

    pub fn refresh(&self) -> bool {
        self.index.is_multiple_of(4)
    }
}

pub(super) fn attempts(count: u32) -> impl Iterator<Item = Attempt> {
    (0..count).map(move |index| Attempt {
        index,
        last: index + 1 == count,
    })
}
