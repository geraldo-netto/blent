//! T2857 portable calibration verdict from T2757 two-second statistics windows.
use super::{Configuration, Evidence, VERSION};
use crate::camera::CameraStatistics;
use std::time::Duration;

/// Discard the first frames while the encoder, decoder and output settle.
pub const WARMUP: Duration = Duration::from_secs(3);
pub const PERIOD: Duration = Duration::from_millis(500);
/// Ten seconds of half-second samples after warm-up.
pub const SAMPLES: usize = 20;
/// A tablet that never streams the invited rate fails within this bound.
pub const DEADLINE: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Sample {
    pub capture_fps: Option<f32>,
    pub decoded_fps: Option<f32>,
    pub output_fps: Option<f32>,
    pub skipped: u64,
    pub pool_drops: u64,
}

impl From<&CameraStatistics> for Sample {
    fn from(stats: &CameraStatistics) -> Self {
        Self {
            capture_fps: stats.capture_fps,
            decoded_fps: stats.decoded_fps,
            output_fps: stats.output_fps,
            skipped: stats.skipped,
            pool_drops: stats.pool_drops,
        }
    }
}

fn lowest(samples: &[Sample], stage: impl Fn(&Sample) -> Option<f32>) -> f32 {
    samples
        .iter()
        .map(|sample| stage(sample).filter(|fps| fps.is_finite()).unwrap_or(0.0))
        .fold(f32::INFINITY, f32::min)
        .min(f32::MAX)
}

/// Every stage must sustain 95% of the tested rate in every sample, with no
/// skipped IDs or pool drops during the window.
pub fn evaluate(
    configuration: Configuration,
    fps: u32,
    samples: &[Sample],
    measured_unix: u64,
) -> Evidence {
    let window = samples.first().zip(samples.last());
    let (skipped, pool_drops) = window.map_or((0, 0), |(first, last)| {
        (
            last.skipped.saturating_sub(first.skipped),
            last.pool_drops.saturating_sub(first.pool_drops),
        )
    });
    let mut evidence = Evidence {
        configuration,
        fps,
        blent: VERSION.into(),
        measured_unix,
        capture_fps: lowest(samples, |sample| sample.capture_fps),
        decoded_fps: lowest(samples, |sample| sample.decoded_fps),
        output_fps: lowest(samples, |sample| sample.output_fps),
        skipped,
        pool_drops,
        failure: None,
    };
    evidence.failure = verdict(&evidence, samples.len());
    evidence
}

fn verdict(evidence: &Evidence, samples: usize) -> Option<String> {
    if samples < SAMPLES {
        return Some(format!(
            "tablet streamed {samples} of {SAMPLES} samples at {} FPS",
            evidence.fps
        ));
    }
    let required = evidence.fps as f32 * 0.95;
    for (stage, rate) in [
        ("capture", evidence.capture_fps),
        ("decoded", evidence.decoded_fps),
        ("output", evidence.output_fps),
    ] {
        if rate < required {
            return Some(format!(
                "{stage} fell to {rate:.1} FPS, below {required:.1}"
            ));
        }
    }
    if evidence.skipped + evidence.pool_drops > 0 {
        return Some(format!(
            "{} skipped IDs and {} pool drops",
            evidence.skipped, evidence.pool_drops
        ));
    }
    None
}

#[derive(Debug, Default)]
/// Collects samples after a warm-up that restarts when the peer reconnects.
pub struct Collector {
    warm: Option<Duration>,
    pub samples: Vec<Sample>,
}

impl Collector {
    /// `elapsed` is time since the calibration began; `stats` is None without a peer.
    pub fn observe(&mut self, elapsed: Duration, stats: Option<&CameraStatistics>) -> bool {
        let Some(stats) = stats.filter(|stats| stats.decoded_fps.is_some()) else {
            self.warm = None;
            self.samples.clear();
            return false;
        };
        let warm = *self.warm.get_or_insert(elapsed);
        if elapsed.saturating_sub(warm) >= WARMUP {
            self.samples.push(Sample::from(stats));
        }
        self.samples.len() >= SAMPLES
    }
}

#[cfg(test)]
mod tests;
