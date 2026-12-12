//! A bounded sequence of delays. The caller owns waiting and completion.
use std::time::Duration;

pub struct Backoff {
    initial: Duration,
    maximum: Duration,
    current: Duration,
}

impl Backoff {
    pub fn new(initial: Duration, maximum: Duration) -> Option<Self> {
        (initial <= maximum).then_some(Self {
            initial,
            maximum,
            current: initial,
        })
    }

    pub fn current(&self) -> Duration {
        self.current
    }

    pub fn advance(&mut self) -> Duration {
        let delay = self.current;
        self.current = delay.saturating_mul(2).min(self.maximum);
        delay
    }

    pub fn reset(&mut self) {
        self.current = self.initial;
    }
}
