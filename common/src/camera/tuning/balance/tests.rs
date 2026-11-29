use super::*;
use crate::camera::CameraProfile;

fn caps() -> Capabilities {
    Capabilities {
        minimum: -6,
        maximum: 6,
        numerator: 1,
        denominator: 3,
        center: true,
        face_priority: false,
        noise_mask: 7,
        flicker_mask: 15,
    }
}

fn profile() -> CameraProfile {
    CameraProfile {
        width: 160,
        height: 120,
        ..Default::default()
    }
}

#[test]
fn t1845_direction_requires_consistent_scene_and_respects_time_and_camera_limits() {
    let profile = profile();
    let mut frame = vec![28; profile.frame_bytes().unwrap()];
    let mut feedback = Feedback::default();
    let mut value = Sensor::default();
    for tick in 0..40 {
        let before = value;
        value = feedback
            .observe(
                Duration::from_millis(750 * tick),
                &frame,
                &profile,
                caps(),
                value,
            )
            .unwrap();
        assert!(caps().accepts(value).is_ok());
        assert!((value.exposure - before.exposure).abs() <= 34);
        if tick == 0 {
            assert_eq!(value, before);
        }
    }
    assert_eq!(value.exposure, 200);
    assert_eq!(value.noise, Noise::Fast);
    assert_eq!(value.flicker, Flicker::Auto);
    frame.fill(235);
    for tick in 0..50 {
        value = feedback
            .observe(
                Duration::from_millis(30_000 + 750 * tick),
                &frame,
                &profile,
                caps(),
                value,
            )
            .unwrap();
    }
    assert_eq!(value.exposure, -200);
    let unchanged = feedback
        .observe(
            Duration::from_millis(30_000),
            &frame,
            &profile,
            caps(),
            value,
        )
        .unwrap();
    assert_eq!(unchanged, value);
}

#[test]
fn t1845_backlight_highlights_chroma_and_unavailable_controls() {
    let profile = profile();
    let mut frame = vec![235; profile.frame_bytes().unwrap()];
    for y in 30..90 {
        frame[y * 160 + 40..y * 160 + 120].fill(42);
    }
    frame[160 * 120..].fill(0);
    let mut feedback = Feedback::default();
    let mut value = Sensor::default();
    for tick in 0..6 {
        value = feedback
            .observe(Duration::from_secs(tick), &frame, &profile, caps(), value)
            .unwrap();
    }
    assert_eq!(value.exposure, 0);
    assert_eq!(value.metering, Metering::Center);
    let unavailable = Capabilities {
        minimum: 0,
        maximum: 0,
        numerator: 0,
        center: false,
        face_priority: false,
        noise_mask: 1,
        flicker_mask: 1,
        ..caps()
    };
    for size in [0, 1, frame.len() - 1, frame.len() + 1] {
        assert!(Feedback::default()
            .observe(Duration::ZERO, &vec![0; size], &profile, caps(), value)
            .is_err());
    }
    for tick in 0..5 {
        let actual = feedback
            .observe(
                Duration::from_secs(10 + tick),
                &frame,
                &profile,
                unavailable,
                Sensor::default(),
            )
            .unwrap();
        assert_eq!(actual, Sensor::default());
    }
}

#[test]
fn t1845_changing_light_cannot_pump_exposure() {
    let mut feedback = Feedback::default();
    let profile = profile();
    let mut value = Sensor::default();
    for tick in 0..12 {
        let frame = vec![if tick % 2 == 0 { 34 } else { 210 }; profile.frame_bytes().unwrap()];
        value = feedback
            .observe(Duration::from_secs(tick), &frame, &profile, caps(), value)
            .unwrap();
        assert_eq!(value, Sensor::default());
    }
}

#[test]
fn t1845_only_request_native_steps_within_two_ev() {
    for (numerator, denominator) in [(3, 1), (3, 2), (2, 3), (1, 250), (0, 1)] {
        let caps = Capabilities {
            minimum: -1000,
            maximum: 1000,
            numerator,
            denominator,
            ..caps()
        };
        for direction in [-1, 1] {
            let mut current = 0;
            for _ in 0..512 {
                current = exposure(current, direction, caps);
                let step = caps.exposure_bounds().2;
                if step > 0.0 {
                    let actual = (f64::from(current) / (step * 100.0)).round() * step;
                    assert!(
                        actual.abs() <= 2.000001,
                        "native step requested {actual} EV"
                    );
                }
            }
            if numerator == 1 && denominator == 250 {
                assert_eq!(current, i16::from(direction) * 200);
            }
        }
    }
}

#[test]
fn t1845_balanced_light_holds_exposure_and_releases_dim_scene_controls() {
    let profile = profile();
    let frame = vec![126; profile.frame_bytes().unwrap()];
    let mut feedback = Feedback::default();
    let mut sensor = Sensor {
        exposure: 33,
        noise: Noise::Fast,
        ..Default::default()
    };
    for tick in 0..2 {
        sensor = feedback
            .observe(Duration::from_secs(tick), &frame, &profile, caps(), sensor)
            .unwrap();
    }
    assert_eq!(sensor.exposure, 33);
    assert_eq!(sensor.noise, Noise::Device);
}

#[test]
fn t1953_bright_background_keeps_a_dark_center_subject_from_losing_exposure() {
    let profile = profile();
    let mut frame = vec![235; profile.frame_bytes().unwrap()];
    for row in 0..16 {
        for column in 0..16 {
            if (4..12).contains(&row) && (4..12).contains(&column) {
                let y = (2 * row + 1) * 120 / 32;
                let x = (2 * column + 1) * 160 / 32;
                frame[y * 160 + x] = if column < 8 { 48 } else { 180 };
            }
        }
    }
    let mut feedback = Feedback::default();
    let initial = Sensor::default();
    let sample = |feedback: &mut Feedback, seconds| {
        feedback
            .observe(
                Duration::from_secs(seconds),
                &frame,
                &profile,
                caps(),
                initial,
            )
            .unwrap()
    };
    assert_eq!(sample(&mut feedback, 0), initial);
    let result = sample(&mut feedback, 1);
    assert_eq!(result.exposure, initial.exposure);
    assert_eq!(result.metering, Metering::Center);
}
