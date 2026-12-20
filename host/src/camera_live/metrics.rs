//! Per-connection measurements. Pixel equality cannot identify repeated frames.
use blent_config::camera::CameraStatistics;
use std::{collections::VecDeque, sync::Mutex, time::Duration};
use tokio::time::Instant;

const WINDOW: Duration = Duration::from_secs(2);
const LIMIT: usize = 256;

#[derive(Default)]
pub(crate) struct Metrics(Mutex<Counters>);

#[derive(Default)]
struct Counters {
    decoded: u64,
    exhausted: u64,
    last_written: u64,
    skipped: u64,
    repeats: u64,
    decode: Window,
    write: Window,
}

#[derive(Default)]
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

impl Metrics {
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
        c.write
            .record(now, now.saturating_duration_since(published));
    }

    pub fn snapshot(&self, now: Instant, requested: u32) -> CameraStatistics {
        let c = self.0.lock().unwrap();
        CameraStatistics {
            requested,
            decoded_fps: c.decode.fps(now),
            output_fps: c.write.fps(now),
            pool_drops: c.exhausted,
            skipped: c.skipped,
            repeats: c.repeats,
            output_age: c.write.ages(now),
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
    let s = m.snapshot(now, 25);
    assert_eq!((s.decoded_fps, s.output_fps), (Some(25.), Some(24.5)));
    assert_eq!((s.pool_drops, s.skipped, s.repeats), (1, 1, 1));
    assert_eq!(
        s.output_age,
        Some([Duration::from_millis(5), Duration::from_millis(30)])
    );
    let stale = m.snapshot(now + WINDOW, 25);
    assert_eq!((stale.output_fps, stale.output_age), (None, None));
    assert_eq!(Metrics::default().snapshot(now, 25).repeats, 0);
    for _ in 0..500 {
        m.decoded(now, false);
    }
    assert_eq!(m.0.lock().unwrap().decode.0.len(), LIMIT);
}
