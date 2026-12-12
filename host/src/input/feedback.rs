//! Feedback from this tablet's input connection. Each session owns its channels.
use crate::latency::LatencyTracker;
use tokio::{sync::watch, time::Instant};

#[derive(Clone, Debug)]
pub struct Interactions(watch::Sender<Option<Instant>>);

impl Default for Interactions {
    fn default() -> Self {
        Self(watch::channel(None).0)
    }
}

impl Interactions {
    pub fn record(&self) {
        self.0.send_replace(Some(Instant::now()));
    }

    pub fn subscribe(&self) -> watch::Receiver<Option<Instant>> {
        self.0.subscribe()
    }
}

#[derive(Clone, Default)]
pub struct Feedback {
    pub rendered: LatencyTracker,
    pub interactions: Interactions,
}
