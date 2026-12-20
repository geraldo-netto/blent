//! T2763 one observation per second. Proposals require fresh endpoint admission.
use super::{
    geometry,
    rates::{offer, Mode},
    CameraProfile, CameraStatistics, ImageMode,
};

#[derive(Default)]
pub struct Controller {
    level: usize,
    bad: u8,
    good: u8,
    hold: u8,
    skipped: u64,
}

impl Controller {
    pub fn sample(&mut self, stats: &CameraStatistics, hot: bool, manual: bool, headroom: bool) {
        if manual {
            *self = Self::default();
            return;
        }
        let loss = stats.skipped.saturating_sub(self.skipped);
        self.skipped = stats.skipped;
        if self.hold > 0 {
            self.hold -= 1;
            return;
        }
        let Some([_, delay]) = stats.output_age else {
            self.good = 0;
            self.bad = 0;
            return;
        };
        self.observe(stats, delay, hot || loss > 0, headroom);
    }

    fn observe(
        &mut self,
        stats: &CameraStatistics,
        delay: std::time::Duration,
        forced: bool,
        headroom: bool,
    ) {
        // Uncertain timing is insufficient evidence to either step up or down.
        let (low, high) = stats.camera_age.as_ref().map_or((delay, delay), |age| {
            (delay.max(age.lower[1]), delay.max(age.upper[1]))
        });
        let pressure = forced || low.as_millis() > 75;
        let healthy = !pressure && high.as_millis() < 35 && headroom;
        self.bad = if pressure { self.bad + 1 } else { 0 };
        self.good = if healthy { self.good + 1 } else { 0 };
        self.transition();
    }

    pub fn level(&self) -> usize {
        self.level
    }

    fn transition(&mut self) {
        if self.bad >= 3 {
            self.level = (self.level + 1).min(2);
        } else if self.good >= 8 {
            self.level = self.level.saturating_sub(1);
        } else {
            return;
        }
        self.hold = 4;
        self.bad = 0;
        self.good = 0;
    }

    /// Simulate a lower capture load. Never change the reader or the saved profile.
    pub fn proposal(
        &mut self,
        limits: &CameraProfile,
        stats: &CameraStatistics,
    ) -> Option<(Mode, u32)> {
        if limits.validate().is_err()
            || limits.image_mode != ImageMode::Auto
            || !limits.adaptive_bitrate
        {
            *self = Self::default();
            return None;
        }
        // Continuous delivery at the original rate is observable in shadow mode.
        let fps = offer(limits.fps);
        let headroom = stats
            .output_fps
            .is_some_and(|rate| rate >= fps as f32 * 0.95);
        self.sample(stats, false, false, headroom);
        let half = (limits.width / 2, limits.height / 2);
        let size = if self.level == 2 && geometry::validate_dimensions(half.0, half.1).is_ok() {
            half
        } else {
            (limits.width, limits.height)
        };
        let mode = Mode {
            lens: limits.lens,
            size,
            fps: if self.level == 0 {
                fps
            } else {
                (fps / 2).max(5)
            },
        };
        let bitrate = (limits.bitrate >> self.level).max(limits.min_bitrate.min(limits.bitrate));
        Some((mode, bitrate))
    }
}
