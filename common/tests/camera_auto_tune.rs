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
    policy: blent_config::camera::advice::Controller,
    available_kbps: u32,
}

impl Controller {
    fn sample(&mut self, stats: &CameraStatistics, hot: bool, manual: bool) {
        let needed = [6000, 3000, 1500][self.policy.level().saturating_sub(1)];
        self.policy
            .sample(stats, hot, manual, self.available_kbps >= needed);
    }

    fn selected(&self, joint: bool) -> Profile {
        let request = if joint {
            OFFERS[self.policy.level()]
        } else {
            HIGH
        };
        let evidence = Evidence {
            lens_qualified: true,
            encoder_qualified: true,
        };
        let mode = agree(request, [&OFFERS; 3], evidence).unwrap();
        Profile {
            mode,
            kbps: [6000, 3000, 1500][self.policy.level()],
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
        decoder: None,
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
    assert_eq!(c.policy.level(), 2);
    let mut stale = observation(15);
    stale.output_age = None;
    for _ in 0..20 {
        c.sample(&stale, false, false);
    }
    assert_eq!(c.policy.level(), 2);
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
    assert_eq!(c.policy.level(), 0);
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

#[test]
fn t2763_live_bounds_loss_and_uncertainty() {
    use blent_config::camera::{advice, CameraAge, CameraProfile, ImageMode};
    use std::time::Duration;
    let mut c = advice::Controller::default();
    let mut p = CameraProfile {
        width: 1280,
        height: 720,
        fps: 60,
        image_mode: ImageMode::Auto,
        bitrate: 6000,
        min_bitrate: 1800,
        adaptive_bitrate: true,
        ..Default::default()
    };
    let original = p.clone();
    let mut stats = observation(10);
    stats.output_fps = Some(30.);
    stats.camera_age = Some(CameraAge {
        sensor_clock: true,
        lower: [10, 90].map(Duration::from_millis),
        upper: [20, 110].map(Duration::from_millis),
    });
    for _ in 0..10 {
        c.proposal(&p, &stats).unwrap();
    }
    let (low, kbps) = c.proposal(&p, &stats).unwrap();
    assert_eq!((low.size, low.fps, kbps), ((640, 360), 15, 1800));
    assert_eq!(p, original);
    stats.camera_age.as_mut().unwrap().lower[1] = Duration::from_millis(12);
    for _ in 0..20 {
        c.proposal(&p, &stats).unwrap();
    }
    assert_eq!(c.level(), 2);
    stats.camera_age = None;
    for _ in 0..24 {
        c.proposal(&p, &stats).unwrap();
    }
    assert_eq!(c.level(), 0);
    for i in 1..=3 {
        stats.skipped = i;
        c.proposal(&p, &stats).unwrap();
    }
    assert_eq!(c.level(), 1);
    p.image_mode = ImageMode::Manual;
    assert!(c.proposal(&p, &stats).is_none());
    assert_eq!(c.level(), 0);
}

#[test]
fn t2763_bounded_user_limits() {
    use blent_config::camera::{advice, CameraProfile, ImageMode};
    for fps in [0, 4, 5, 6, 29, 30, 31, 60, 61, u32::MAX] {
        let p = CameraProfile {
            fps,
            image_mode: ImageMode::Auto,
            adaptive_bitrate: true,
            width: 160,
            height: 120,
            bitrate: 256,
            min_bitrate: 20000,
            ..Default::default()
        };
        let mut c = advice::Controller::default();
        for _ in 0..12 {
            let result = c.proposal(&p, &observation(90));
            assert_eq!(result.is_some(), (5..=60).contains(&fps));
            if let Some((mode, kbps)) = result {
                assert!((5..=fps.min(30)).contains(&mode.fps));
                assert_eq!((mode.size, kbps), ((160, 120), 256));
            }
        }
    }
}
