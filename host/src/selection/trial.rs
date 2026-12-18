//! Bounded, generation-specific packet-ready → render-ACK observations.
use super::Key;
use crate::latency::{EncoderEvidence, LatencyTracker, RenderSample, RenderWindow};
use blent_config::negotiation::DecoderChoice;
use std::{future::Future, time::Duration};
use tokio::sync::watch;

#[cfg(test)]
mod window_tests;

/// Capture startup has its own bound; it must not consume a candidate's window.
pub(super) async fn capture_ready(tracker: &LatencyTracker, key: &Key) -> bool {
    super::evidence::Updates::new(tracker)
        .within(Duration::from_secs(15), |e| {
            (e.active() && e.format == key.format && e.encoded() > 0).then_some(())
        })
        .await
        .is_some()
}

/// Each candidate receives its own bounded window. Never merge encoder epochs.
pub(super) async fn observe(
    tracker: &LatencyTracker,
    key: &Key,
    encoder: &str,
    decoder: Option<&DecoderChoice>,
    workers: u32,
) -> Option<Observation> {
    let started = tokio::time::Instant::now();
    let mut updates = super::evidence::Updates::new(tracker);
    let before = updates.baseline();
    let mut resources = super::resources::Window::default();
    let mut startup = Startup::default();
    updates
        .within(Duration::from_secs(6), |evidence| {
            if evidence.workers != workers {
                return None;
            }
            resources.poll(
                evidence.epoch,
                evidence.process_id,
                evidence.rendered(),
                started.elapsed(),
                &super::resources::linux::Process,
            );
            let mut result = observations(
                evidence,
                key,
                encoder,
                decoder,
                before,
                started,
                &mut startup,
            )?;
            result.resources = resources.finish();
            Some(result)
        })
        .await
}

fn observations(
    evidence: &EncoderEvidence,
    key: &Key,
    encoder: &str,
    decoder: Option<&DecoderChoice>,
    before: Option<(u64, u64)>,
    started: tokio::time::Instant,
    startup: &mut Startup,
) -> Option<Observation> {
    if !evidence.active() || !super::evidence::matches_profile(evidence, key, encoder, decoder) {
        return None;
    }
    let floor = super::evidence::render_floor(evidence, before);
    let warmup = floor.saturating_add(3);
    let (startup_us, samples) = evidence.ready_window(floor, warmup, |first, window| {
        let startup_us = startup.observe(evidence.epoch, floor, first, started)?;
        window_metrics(window?)?;
        Some(startup_us)
    })?;
    let mut result = Observation::from_samples(&samples, started)?;
    result.startup_us = startup_us;
    Some(result)
}

/// One trial-owned epoch/timestamp anchor survives bounded sample eviction.
/// Missing the original first ACK cannot invent startup evidence.
#[derive(Default)]
struct Startup(Option<(u64, tokio::time::Instant)>);
impl Startup {
    fn observe(
        &mut self,
        epoch: u64,
        floor: u64,
        first: Option<&RenderSample>,
        started: tokio::time::Instant,
    ) -> Option<u64> {
        if self.0.is_some_and(|(previous, _)| previous != epoch) {
            self.0 = None;
        }
        if self.0.is_none() {
            let first = first?;
            if first.ordinal != floor.checked_add(1)? {
                return None;
            }
            self.0 = Some((epoch, first.at));
        }
        Some(
            self.0?
                .1
                .saturating_duration_since(started)
                .as_micros()
                .min(u64::MAX as u128) as u64,
        )
    }
}

pub(super) async fn quiet(updates: &mut watch::Receiver<Option<tokio::time::Instant>>) -> bool {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let last = *updates.borrow_and_update();
            let Some(last) = last else {
                return true;
            };
            tokio::select! {
                _ = tokio::time::sleep_until(last + Duration::from_secs(2)) => return true,
                result = updates.changed() => if result.is_err() { return false; },
            }
        }
    })
    .await
    .unwrap_or(false)
}

pub(super) async fn uninterrupted<T>(
    input: &mut watch::Receiver<Option<tokio::time::Instant>>,
    work: impl Future<Output = T>,
) -> Option<T> {
    tokio::select! {
        biased;
        _ = input.changed() => None,
        result = work => Some(result),
    }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Observation {
    #[serde(default)]
    pub resources: Option<super::resources::Usage>,
    pub p50_us: u32,
    pub p95_us: u32,
    pub p99_us: u32,
    pub ack_fps: f64,
    pub delivery_permille: u64,
    pub startup_us: u64,
    pub samples: usize,
}

fn window_metrics(window: RenderWindow<'_>) -> Option<(f64, u64)> {
    let duration = window
        .last
        .at
        .saturating_duration_since(window.first.at)
        .as_secs_f64();
    let output = window
        .last
        .output
        .saturating_sub(window.first.output)
        .max(1);
    let delivery = (window.count - 1) as u64 * 1000 / output;
    if window.count < 12 || duration < 2.0 || delivery < 900 {
        return None;
    }
    Some(((window.count - 1) as f64 / duration, delivery.min(1000)))
}

impl Observation {
    pub fn from_samples(samples: &[RenderSample], started: tokio::time::Instant) -> Option<Self> {
        let first = samples.first()?;
        let (ack_fps, delivery_permille) = window_metrics(RenderWindow {
            first,
            last: samples.last()?,
            count: samples.len(),
        })?;
        let mut times: Vec<_> = samples.iter().map(|s| s.micros).collect();
        times.sort_unstable();
        let percentile = |percent: usize| times[((times.len() - 1) * percent).div_ceil(100)];
        Some(Self {
            resources: None,
            p50_us: percentile(50),
            p95_us: percentile(95),
            p99_us: percentile(99),
            ack_fps,
            delivery_permille,
            samples: samples.len(),
            startup_us: first
                .at
                .saturating_duration_since(started)
                .as_micros()
                .min(u64::MAX as u128) as u64,
        })
    }

    pub fn improves(&self, previous: &Self) -> bool {
        let margin = (previous.p95_us / 10).max(2_000);
        self.comparable(previous) && self.p95_us.saturating_add(margin) < previous.p95_us
    }

    pub fn similar_speed(&self, previous: &Self) -> bool {
        self.comparable(previous) && self.p95_us.abs_diff(previous.p95_us) <= 2_000
    }

    fn comparable(&self, previous: &Self) -> bool {
        (0.8..=1.25).contains(&(self.ack_fps / previous.ack_fps))
            && self.p99_us <= previous.p99_us.saturating_add(2_000)
            && self.startup_us <= previous.startup_us.saturating_add(2_000_000)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test(start_paused = true)]
    async fn t627_capture_readiness_rejects_missing_retired_and_wrong_format_output() {
        let key = Key {
            format: (640, 480, 60, 20_000, 18),
            epoch: 1,
            decoders: None,
        };
        for state in 0..4 {
            let tracker = LatencyTracker::new();
            if state > 0 {
                let format = if state == 1 {
                    (1280, 800, 60, 20_000, 18)
                } else {
                    key.format
                };
                let evidence = tracker.encoder_started("libx264", format);
                tracker.on_encoded_for(1, &evidence);
                if state == 2 {
                    drop(tracker.encoder_activity(evidence));
                }
            }
            let started = tokio::time::Instant::now();
            assert_eq!(capture_ready(&tracker, &key).await, state == 3);
            assert_eq!(
                started.elapsed(),
                if state == 3 {
                    Duration::ZERO
                } else {
                    Duration::from_secs(15)
                }
            );
        }
    }

    async fn acknowledge(
        tracker: &LatencyTracker,
        evidence: &std::sync::Arc<EncoderEvidence>,
        count: usize,
    ) {
        for _ in 0..count {
            let seq = tracker.next_sequence();
            tracker.on_encoded_for(seq, evidence);
            tracker.on_rendered(seq, 100);
            tokio::time::advance(Duration::from_millis(200)).await;
        }
    }

    #[tokio::test(start_paused = true)]
    async fn t479_restarted_generation_needs_its_own_warmup_and_window() {
        let tracker = LatencyTracker::new();
        let key = Key {
            format: (640, 480, 60, 20000, 18),
            epoch: 1,
            decoders: None,
        };
        let worker = tokio::spawn({
            let tracker = tracker.clone();
            let key = key.clone();
            async move { observe(&tracker, &key, "libx264", None, 0).await }
        });
        tokio::task::yield_now().await;
        let old = tracker.encoder_started("libx264", key.format);
        acknowledge(&tracker, &old, 5).await;
        let current = tracker.encoder_started("libx264", key.format);
        acknowledge(&tracker, &current, 10).await;
        assert!(
            !worker.is_finished(),
            "T479: merged retired samples or omitted warmup"
        );
        acknowledge(&tracker, &current, 6).await;
        let observed = worker
            .await
            .unwrap()
            .expect("matching generation must complete");
        assert!(observed.samples >= 12);
        assert_eq!(observed.ack_fps, 5.0);
        assert_eq!(
            observed.startup_us, 1_000_000,
            "first matching ACK, not the post-warmup sample"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn t479_tablet_interaction_cancels_work_and_quiet_wait_is_bounded() {
        let tracker = blent::input::feedback::Interactions::default();
        let mut input = tracker.subscribe();
        let pending = uninterrupted(&mut input, async {
            tracker.record();
            std::future::pending::<()>().await;
        });
        assert!(pending.await.is_none());
        assert!(quiet(&mut input).await);
        let busy = tokio::spawn({
            let tracker = tracker.clone();
            async move {
                loop {
                    tracker.record();
                    tokio::time::sleep(Duration::from_millis(500)).await;
                }
            }
        });
        tokio::task::yield_now().await;
        let started = tokio::time::Instant::now();
        assert!(!quiet(&mut input).await);
        assert_eq!(started.elapsed(), Duration::from_secs(10));
        busy.abort();
        let _ = busy.await;
    }
    fn samples(latency: u32, spacing: u64, count: u64) -> Vec<RenderSample> {
        let now = tokio::time::Instant::now();
        (0..count)
            .map(|index| RenderSample {
                sequence: index as u32,
                ordinal: index + 4,
                output: index + 4,
                ready_at: now + Duration::from_millis(index * spacing),
                at: now + Duration::from_millis(index * spacing),
                micros: latency,
                media_pts_us: None,
                keyframe: false,
            })
            .collect()
    }
    #[test]
    fn t479_measured_tail_improves_over_a_host_only_winner() {
        let started = tokio::time::Instant::now();
        let high = Observation::from_samples(&samples(30_000, 50, 41), started).unwrap();
        let baseline = Observation::from_samples(&samples(12_000, 50, 41), started).unwrap();
        assert!(baseline.improves(&high));
        assert!(!high.improves(&baseline));
        assert_eq!(baseline.p95_us, 12_000);
        assert_eq!(baseline.samples, 41);
        assert_eq!(baseline.delivery_permille, 1000);
    }
    #[test]
    fn t479_sparse_stalled_dropped_and_too_short_trials_are_not_speed_proof() {
        let started = tokio::time::Instant::now();
        assert!(Observation::from_samples(&[], started).is_none());
        assert!(Observation::from_samples(&samples(10, 1, 50), started).is_none());
        assert!(Observation::from_samples(&samples(10, 500, 8), started).is_none());
        let mut dropped = samples(10, 50, 41);
        for sample in &mut dropped {
            sample.output *= 2;
        }
        assert!(Observation::from_samples(&dropped, started).is_none());
        assert!(Observation::from_samples(&samples(12_000, 200, 16), started).is_some());
    }
    #[test]
    fn t2659_render_trial_keeps_ceiling_ranks_for_ties_and_extremes() {
        let started = tokio::time::Instant::now();
        for count in 12..=blent_config::encoding::RENDER_TRIAL_SAMPLE_LIMIT {
            let mut observed = samples(0, 200, count as u64);
            for (index, sample) in observed.iter_mut().enumerate() {
                sample.micros = match index % 7 {
                    0 => u32::MAX,
                    1 => 0,
                    2..=4 => 10_000,
                    _ => (index as u32).wrapping_mul(2_654_435_761),
                };
            }
            let mut sorted: Vec<_> = observed.iter().map(|sample| sample.micros).collect();
            sorted.sort();
            let expected = [50, 95, 99].map(|percent| {
                let rank = ((count - 1) as f64 * f64::from(percent) / 100.0).ceil() as usize;
                sorted[rank]
            });
            let receipt = Observation::from_samples(&observed, started).unwrap();
            assert_eq!(
                [receipt.p50_us, receipt.p95_us, receipt.p99_us],
                expected,
                "count {count}"
            );
        }
    }

    #[test]
    fn t479_noise_unmatched_rates_and_worse_tail_do_not_displace_incumbent() {
        let started = tokio::time::Instant::now();
        let previous = Observation::from_samples(&samples(12_000, 50, 41), started).unwrap();
        let noise = Observation {
            p95_us: 11_000,
            ..previous.clone()
        };
        let different_load = Observation {
            p95_us: 5_000,
            ack_fps: 3.0,
            ..previous.clone()
        };
        let bad_tail = Observation {
            p95_us: 5_000,
            p99_us: 90_000,
            ..previous.clone()
        };
        assert!(!noise.improves(&previous));
        assert!(!different_load.improves(&previous));
        assert!(!bad_tail.improves(&previous));
    }
}
