//! Encoder-epoch render progress. Idle content alone never triggers recovery.
use super::Key;
use crate::latency::{EncoderEvidence, LatencyTracker};
use std::time::Duration;
use tokio::time::Instant;

const STALL_WINDOW: Duration = Duration::from_secs(6);

#[derive(Default)]
struct Progress {
    epoch: Option<u64>,
    rendered: u64,
    pending_since: Option<Instant>,
    recovering: bool,
}
impl Progress {
    fn deadline(&mut self, evidence: &EncoderEvidence, now: Instant) -> Option<Instant> {
        self.observe_epoch(evidence);
        if evidence.rendered() > self.rendered {
            self.rendered = evidence.rendered();
            self.pending_since = None;
            self.recovering = false;
        }
        let outstanding = evidence.unrendered_output();
        if outstanding > 0 || !evidence.active() {
            self.pending_since.get_or_insert(now);
        }
        if outstanding >= 3 || !evidence.active() || self.recovering {
            return self.pending_since.map(|at| at + STALL_WINDOW);
        }
        None
    }
    fn observe_epoch(&mut self, evidence: &EncoderEvidence) {
        if self.epoch == Some(evidence.epoch) {
            return;
        }
        self.recovering = self.pending_since.is_some();
        self.epoch = Some(evidence.epoch);
        self.rendered = 0;
    }
}

pub(super) async fn failed(
    latency: &LatencyTracker,
    key: &Key,
    name: &str,
    decoder: Option<&blent_config::negotiation::DecoderChoice>,
) {
    use std::ops::ControlFlow;
    let mut progress = Progress::default();
    super::evidence::Updates::new(latency)
        .follow(|current, _| {
            let now = Instant::now();
            let deadline = current
                .filter(|e| super::evidence::matches_profile(e, key, name, decoder))
                .and_then(|e| progress.deadline(e, now));
            if deadline.is_some_and(|at| now >= at) {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(deadline)
            }
        })
        .await;
}

#[cfg(test)]
mod tests;
