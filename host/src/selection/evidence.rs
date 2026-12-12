//! A selection observer subscribes before sampling. Each wake takes a fresh
//! snapshot and releases it before waiting for activity or its next deadline.
use super::Key;
use crate::latency::{EncoderEvidence, LatencyTracker};
use blent_config::negotiation::DecoderChoice;
use std::{ops::ControlFlow, time::Duration};
use tokio::{sync::watch, time::Instant};

pub(super) fn matches_profile(
    e: &EncoderEvidence,
    key: &Key,
    encoder: &str,
    decoder: Option<&DecoderChoice>,
) -> bool {
    e.name == encoder && e.format == key.format && e.decoder.as_ref() == decoder
}

pub(super) fn render_floor(e: &EncoderEvidence, before: Option<(u64, u64)>) -> u64 {
    before
        .filter(|(epoch, _)| *epoch == e.epoch)
        .map_or(0, |(_, count)| count)
}

pub(super) struct Updates<'a> {
    tracker: &'a LatencyTracker,
    activity: watch::Receiver<()>,
}

impl<'a> Updates<'a> {
    pub(super) fn new(tracker: &'a LatencyTracker) -> Self {
        Self {
            tracker,
            activity: tracker.activity_updates(),
        }
    }

    pub(super) fn baseline(&self) -> Option<(u64, u64)> {
        self.tracker
            .encoder_evidence()
            .map(|e| (e.epoch, e.rendered()))
    }

    pub(super) async fn within<T>(
        &mut self,
        budget: Duration,
        mut inspect: impl FnMut(&EncoderEvidence) -> Option<T>,
    ) -> Option<T> {
        let work = self.follow(|current, _| match current.and_then(&mut inspect) {
            Some(value) => ControlFlow::Break(value),
            None => ControlFlow::Continue(None),
        });
        tokio::time::timeout(budget, work).await.ok().flatten()
    }

    pub(super) async fn follow<T>(
        &mut self,
        mut inspect: impl FnMut(Option<&EncoderEvidence>, bool) -> ControlFlow<T, Option<Instant>>,
    ) -> Option<T> {
        let mut timed_out = false;
        loop {
            let at = match inspect(self.tracker.encoder_evidence().as_deref(), timed_out) {
                ControlFlow::Break(value) => return Some(value),
                ControlFlow::Continue(at) => at,
            };
            let Some(deadline) = at else {
                self.activity.changed().await.ok()?;
                timed_out = false;
                continue;
            };
            timed_out = tokio::select! {
                biased;
                result = self.activity.changed() => { result.ok()?; false },
                _ = tokio::time::sleep_until(deadline) => true,
            };
        }
    }
}
