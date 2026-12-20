//! T2763 deterministic prototype. No runtime renegotiation of reader formats.
use blent_config::camera::{
    rates::{agree, Evidence, Mode},
    CameraStatistics, Lens,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Profile {
    mode: Mode,
    kbps: u32,
}

const HIGH: Mode = Mode {
    lens: Lens::Front,
    size: (1280, 720),
    fps: 60,
};
const OFFERS: [Mode; 3] = [
    HIGH,
    Mode { fps: 30, ..HIGH },
    Mode {
        fps: 30,
        size: (640, 480),
        ..HIGH
    },
];

#[derive(Default)]
struct Controller {
    level: usize,
    bad: u8,
    good: u8,
    hold: u8,
    available_kbps: u32,
}

impl Controller {
    fn sample(&mut self, stats: &CameraStatistics, hot: bool, manual: bool) {
        if manual {
            *self = Self::default();
            return;
        }
        if self.hold > 0 {
            self.hold -= 1;
            return;
        }
        let Some([_, delay]) = stats.output_age else {
            self.good = 0;
            self.bad = 0;
            return;
        };
        let pressure = hot || delay.as_millis() > 75;
        let healthy = self.can_raise(hot, delay);
        self.bad = if pressure { self.bad + 1 } else { 0 };
        self.good = if healthy { self.good + 1 } else { 0 };
        self.transition();
    }

    fn can_raise(&self, hot: bool, delay: std::time::Duration) -> bool {
        let needed = [6000, 3000, 1500][self.level.saturating_sub(1)];
        !hot && delay.as_millis() < 35 && self.available_kbps >= needed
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

    fn selected(&self, joint: bool) -> Profile {
        let request = if joint { OFFERS[self.level] } else { HIGH };
        let evidence = Evidence {
            lens_qualified: true,
            encoder_qualified: true,
        };
        let mode = agree(request, [&OFFERS; 3], evidence).unwrap();
        Profile {
            mode,
            kbps: [6000, 3000, 1500][self.level],
        }
    }
}

fn observation(age: u64) -> CameraStatistics {
    CameraStatistics {
        requested: 60,
        camera_age: None,
        capture_fps: None,
        decoded_fps: None,
        output_fps: None,
        pool_drops: 0,
        skipped: 0,
        repeats: 0,
        published_fps: None,
        uploaded_fps: None,
        upload_age: None,
        output_age: Some([10, age].map(std::time::Duration::from_millis)),
    }
}

#[test]
fn t2763_spikes_stale_thermal_and_manual() {
    let mut c = Controller::default();
    let original = c.selected(true);
    for _ in 0..5 {
        c.sample(&observation(90), false, false);
        c.sample(&observation(15), false, false);
    }
    assert_eq!(c.selected(true), original);
    for _ in 0..10 {
        c.sample(&observation(15), true, false);
    }
    assert_eq!(c.level, 2);
    let mut stale = observation(15);
    stale.output_age = None;
    for _ in 0..20 {
        c.sample(&stale, false, false);
    }
    assert_eq!(c.level, 2);
    c.sample(&observation(90), true, true);
    assert_eq!(c.selected(true), original);
}

#[derive(Default, Debug)]
struct Totals {
    missed: u32,
    delay_ms: u64,
    pixels: u64,
    changes: u32,
}

fn simulate(joint: bool) -> Totals {
    let mut c = Controller::default();
    let mut totals = Totals::default();
    for second in 0..65 {
        let profile = c.selected(joint);
        let mode = profile.mode;
        let area = mode.size.0 * mode.size.1;
        let constrained = (5..35).contains(&second);
        let (network, compute) = if constrained {
            (2000, 12_000_000)
        } else {
            (7000, 60_000_000)
        };
        let delivered = mode
            .fps
            .min(network * mode.fps / profile.kbps)
            .min(compute / area);
        let lost = mode.fps - delivered;
        let delay = 15 + u64::from(lost) * 6;
        totals.missed += lost;
        totals.delay_ms += delay;
        totals.pixels += u64::from(delivered * area);
        c.available_kbps = network;
        c.sample(&observation(delay), false, false);
        totals.changes += u32::from(c.selected(joint) != profile);
    }
    assert_eq!(c.level, 0);
    totals
}

#[test]
fn t2763_sustained_pressure_and_recovery() {
    let joint = simulate(true);
    let bitrate = simulate(false);
    println!("joint {joint:?} bitrate {bitrate:?}");
    assert!(joint.missed < bitrate.missed);
    assert!(joint.delay_ms < bitrate.delay_ms);
    assert_eq!(joint.changes, 4);
}
