//! Per-connection measurements. Pixel equality cannot identify repeated frames.
use blent_config::camera::CameraStatistics;
use std::{collections::VecDeque, sync::Mutex, time::Duration};
use tokio::time::Instant;

#[path = "metrics/timing.rs"]
mod timing;

const WINDOW: Duration = Duration::from_secs(2);
const LIMIT: usize = 256;

#[derive(Debug, Default)]
pub(crate) struct Metrics(Mutex<Counters>);

#[derive(Debug, Default)]
struct Counters {
    timing: timing::Timing,
    capture: Option<(Instant, f32)>,
    decoded: u64,
    exhausted: u64,
    last_written: u64,
    skipped: u64,
    repeats: u64,
    decode: Window,
    write: Window,
    published: Window,
    uploaded: Window,
}

#[derive(Debug, Default)]
struct Window(VecDeque<(Instant, Duration)>);

impl Window {
    fn record(&mut self, now: Instant, age: Duration) {
        if self.0.len() == LIMIT {
            self.0.pop_front();
        }
        self.0.push_back((now, age));
    }

    fn recent(&self, now: Instant) -> impl Iterator<Item = &(Instant, Duration)> {
        self.0
            .iter()
            .rev()
            .take_while(move |(t, _)| now.saturating_duration_since(*t) < WINDOW)
    }

    fn fps(&self, now: Instant) -> Option<f32> {
        let count = self.recent(now).count();
        (count > 0).then_some(count as f32 / WINDOW.as_secs_f32())
    }

    fn ages(&self, now: Instant) -> Option<[Duration; 2]> {
        let mut ages: Vec<_> = self.recent(now).map(|(_, d)| *d).collect();
        let n = ages.len().checked_sub(1)?;
        ages.sort_unstable();
        Some([ages[n / 2], ages[(n * 95).div_ceil(100)]])
    }
}

impl blent_config::camera::PreviewTiming for Metrics {
    fn published(&self, created: std::time::Instant) {
        let now = Instant::now();
        self.0
            .lock()
            .unwrap()
            .published
            .record(now, now.saturating_duration_since(created.into()));
    }
    fn uploaded(&self, created: std::time::Instant) {
        let now = Instant::now();
        self.0
            .lock()
            .unwrap()
            .uploaded
            .record(now, now.saturating_duration_since(created.into()));
    }
}

impl Metrics {
    pub fn associate(&self, frame: u64, stamp: [u8; 49]) {
        self.0.lock().unwrap().timing.associate(frame, stamp);
    }

    pub fn capture(&self, starts: u8, now: Instant, payload: &[u8]) {
        let mut counters = self.0.lock().unwrap();
        counters.timing.packet(payload, now);
        counters.capture = (starts != 0).then_some((now, f32::from(starts) / 2.0));
    }

    pub fn decoded(&self, now: Instant, exhausted: bool) -> u64 {
        let mut c = self.0.lock().unwrap();
        c.decoded += 1;
        c.exhausted += u64::from(exhausted);
        c.decode.record(now, Duration::ZERO);
        c.decoded
    }

    pub fn written(&self, id: u64, published: Instant, now: Instant) {
        let mut c = self.0.lock().unwrap();
        if id <= c.last_written {
            c.repeats += 1;
            return;
        }
        c.skipped += id - c.last_written - 1;
        c.last_written = id;
        let stages = c.timing.written(id, published, now);
        c.write
            .record(now, now.saturating_duration_since(published));
        drop(c);
        if let Some(stages) = stages {
            tracing::debug!(decoded_id = id, ?stages, "camera timing");
        }
    }

    pub fn snapshot(
        &self,
        now: Instant,
        profile: &blent_config::camera::CameraProfile,
    ) -> CameraStatistics {
        let c = self.0.lock().unwrap();
        CameraStatistics {
            requested: profile.fps,
            agreed: profile.offered_fps(),
            camera_age: c.timing.snapshot(now),
            capture_fps: c
                .capture
                .filter(|(at, _)| now.saturating_duration_since(*at) < WINDOW)
                .map(|(_, fps)| fps),
            decoded_fps: c.decode.fps(now),
            output_fps: c.write.fps(now),
            pool_drops: c.exhausted,
            skipped: c.skipped,
            repeats: c.repeats,
            published_fps: c.published.fps(now),
            uploaded_fps: c.uploaded.fps(now),
            upload_age: c.uploaded.ages(now),
            output_age: c.write.ages(now),
            decoder: None,
        }
    }
}

#[test]
fn t2757_paced_writes_duplicate_pool_loss_stall_and_reconnect() {
    let m = Metrics::default();
    let start = Instant::now();
    for i in 0..50 {
        let t = start + Duration::from_millis(i * 40);
        let id = m.decoded(t, i == 2);
        if i == 2 {
            continue;
        }
        m.written(
            id,
            t,
            t + Duration::from_millis(if i % 10 == 0 { 30 } else { 5 }),
        );
        if i == 3 {
            m.written(id, t, t + Duration::from_millis(10));
        }
    }
    let now = start + Duration::from_millis(1999);
    let s = m.snapshot(now, &rate(25));
    assert_eq!((s.decoded_fps, s.output_fps), (Some(25.), Some(24.5)));
    assert_eq!((s.pool_drops, s.skipped, s.repeats), (1, 1, 1));
    assert_eq!(
        s.output_age,
        Some([Duration::from_millis(5), Duration::from_millis(30)])
    );
    let stale = m.snapshot(now + WINDOW, &rate(25));
    assert_eq!((stale.output_fps, stale.output_age), (None, None));
    assert_eq!(Metrics::default().snapshot(now, &rate(25)).repeats, 0);
    for _ in 0..500 {
        m.decoded(now, false);
    }
    assert_eq!(m.0.lock().unwrap().decode.0.len(), LIMIT);
}

#[test]
fn t2754_hidden_preview_does_not_suspend_output_or_count_unshown_thumbnails() {
    use blent_config::camera::{CameraPreview, Lens};
    let metrics = std::sync::Arc::new(Metrics::default());
    let now = Instant::now();
    metrics.written(metrics.decoded(now, false), now, now);
    let hidden = metrics.snapshot(now, &rate(30));
    assert_eq!((hidden.output_fps, hidden.published_fps), (Some(0.5), None));
    let frame = CameraPreview::new(Lens::Rear, [1, 1], vec![0; 4])
        .unwrap()
        .with_timing(metrics.clone());
    frame.published();
    assert!(metrics
        .snapshot(Instant::now(), &rate(30))
        .upload_age
        .is_none());
    frame.uploaded();
    let live = metrics.snapshot(Instant::now(), &rate(30));
    assert_eq!(
        (live.published_fps, live.uploaded_fps),
        (Some(0.5), Some(0.5))
    );
    assert!(live.upload_age.is_some());
}

#[test]
fn t2762_sensor_staleness_hidden_preview_and_fresh_connection() {
    let now = Instant::now();
    let metrics = Metrics::default();
    for starts in 0..=u8::MAX {
        metrics.capture(starts, now, &[]);
        let sample = metrics.snapshot(now, &rate(60));
        assert_eq!(
            sample.capture_fps,
            (starts != 0).then_some(f32::from(starts) / 2.0)
        );
        assert_eq!(sample.uploaded_fps, None);
        assert_eq!(metrics.snapshot(now + WINDOW, &rate(60)).capture_fps, None);
    }
    assert_eq!(
        Metrics::default().snapshot(now, &rate(60)).capture_fps,
        None
    );
}

#[cfg(test)]
fn rate(fps: u32) -> blent_config::camera::CameraProfile {
    blent_config::camera::CameraProfile {
        fps,
        ..Default::default()
    }
}
