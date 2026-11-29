use super::*;
fn capabilities() -> Capabilities {
    Capabilities::decode([
        255, 255, 255, 250, 0, 0, 0, 6, 0, 0, 0, 1, 0, 0, 0, 3, 1, 7, 15, 0,
    ])
    .unwrap()
}
#[test]
fn t1468_command_has_independent_cross_language_byte_oracle() {
    let profile = super::super::CameraProfile::default();
    let encoding = Encoding::from_profile(&profile);
    let mut edited = profile.clone();
    encoding.write_profile(&mut edited);
    assert_eq!(profile, edited);
    let command = Command {
        revision: 1,
        face_priority: false,
        detail: Detail::Device,
        sensor: Sensor {
            exposure: -100,
            metering: Metering::Center,
            noise: Noise::Fast,
            flicker: Flicker::Hz50,
        },
        encoding: Encoding {
            ceiling: 3000,
            floor: 1000,
            adaptive: true,
        },
    };
    assert_eq!(
        command.feedback(0x0807_0605_0403_0201),
        [8, 7, 6, 5, 4, 3, 2, 1, 0, 0, 0, 0, 0, 0, 0, 1, 255, 156, 1, 2, 2, 11, 184, 3, 232, 1]
    );
    assert_eq!(
        Command {
            face_priority: true,
            ..command
        }
        .feedback(1)[25],
        3
    );
    for (detail, wire) in [(Detail::Fast, 7), (Detail::Off, 11)] {
        let chosen = Command {
            face_priority: true,
            detail,
            ..command
        };
        assert_eq!(chosen.feedback(1)[25], wire);
    }
    assert_eq!(
        Sensor::default(),
        Sensor {
            exposure: 0,
            metering: Metering::Device,
            noise: Noise::Device,
            flicker: Flicker::Device
        }
    );
}
#[test]
fn t1468_capabilities_and_sensor_bounds_are_independent() {
    let caps = capabilities();
    assert_eq!(caps.exposure_bounds(), (-2.0, 2.0, 1.0 / 3.0));
    for exposure in -400..=400 {
        let sensor = Sensor {
            exposure,
            ..Default::default()
        };
        assert_eq!(sensor.validate().is_ok(), (-300..=300).contains(&exposure));
        assert_eq!(
            caps.accepts(sensor).is_ok(),
            (-200..=200).contains(&exposure)
        );
    }
    let minimal = Capabilities {
        minimum: 0,
        maximum: 0,
        numerator: 0,
        denominator: 1,
        center: false,
        face_priority: false,
        detail: false,
        noise_mask: 1,
        flicker_mask: 1,
    };
    assert!(minimal.accepts(Sensor::default()).is_ok());
    for sensor in [
        Sensor {
            metering: Metering::Center,
            ..Default::default()
        },
        Sensor {
            noise: Noise::Fast,
            ..Default::default()
        },
        Sensor {
            flicker: Flicker::Auto,
            ..Default::default()
        },
    ] {
        assert!(minimal.accepts(sensor).is_err());
        assert!(caps.accepts(sensor).is_ok());
    }
}
#[test]
fn t1468_invalid_capability_fields_are_rejected() {
    let valid = [
        255, 255, 255, 250, 0, 0, 0, 6, 0, 0, 0, 1, 0, 0, 0, 3, 1, 7, 15, 0,
    ];
    for (index, value) in [
        (0, 1),
        (4, 255),
        (8, 255),
        (12, 255),
        (15, 0),
        (16, 2),
        (17, 0),
        (17, 8),
        (18, 0),
        (18, 16),
        (19, 4),
    ] {
        let mut bytes = valid;
        bytes[index] = value;
        assert!(Capabilities::decode(bytes).is_err(), "{index}:{value}");
    }
}

#[test]
fn t1880_manual_compensation_respects_wire_precision_native_indices_and_three_ev() {
    for (numerator, denominator, minimum, maximum, low, high) in [
        (7, 10, -10, 10, -280, 280),
        (145, 10_000, -2, 2, -1, 1),
        (2, 3, -1, 2, -66, 133),
        (4, 1, -1, 1, 0, 0),
        (1, 250, -1000, 1000, -300, 300),
        (0, 1, -5, 5, 0, 0),
        (1, 3, 0, 1, 0, 33),
    ] {
        let caps = Capabilities {
            minimum,
            maximum,
            numerator,
            denominator,
            ..capabilities()
        };
        assert_eq!(caps.manual_exposure(i16::MIN), low);
        assert_eq!(caps.manual_exposure(i16::MAX), high);
        let mut previous = low;
        for requested in -400..=400 {
            let exposure = caps.manual_exposure(requested);
            caps.accepts(Sensor {
                exposure,
                ..Default::default()
            })
            .unwrap();
            assert!((previous..=high).contains(&exposure));
            assert_eq!(caps.manual_exposure(exposure), exposure);
            previous = exposure;
        }
    }
}

#[test]
fn t1967_accepts_only_whole_wire_values_inside_supported_steps() {
    for (numerator, denominator, minimum, maximum, expected) in [
        (2499, 10_000, -4, 4, -99..=99),
        (9999, 10_000, -1, 1, -99..=99),
        (7, 10, -3, 10, -210..=280),
        (4, 1, -1, 1, 0..=0),
        (0, 1, -6, 6, 0..=0),
    ] {
        let caps = Capabilities {
            numerator,
            denominator,
            minimum,
            maximum,
            ..capabilities()
        };
        for exposure in -301..=301 {
            let sensor = Sensor {
                exposure,
                ..Default::default()
            };
            assert_eq!(
                caps.accepts(sensor).is_ok(),
                expected.contains(&exposure),
                "{caps:?}, {exposure}"
            );
        }
    }
}

#[test]
fn t1967_manual_ties_round_away_from_zero_at_exact_rational_midpoint() {
    let caps = Capabilities {
        numerator: 5,
        denominator: 6,
        ..capabilities()
    };
    for (cents, expected) in [
        (-126, -167),
        (-125, -167),
        (-124, -83),
        (124, 83),
        (125, 167),
        (126, 167),
    ] {
        assert_eq!(caps.manual_exposure(cents), expected, "{cents}");
    }
}

#[test]
fn t1955_face_priority_is_an_independent_capability_flag() {
    let mut bytes = [
        255, 255, 255, 250, 0, 0, 0, 6, 0, 0, 0, 1, 0, 0, 0, 3, 1, 7, 15, 0,
    ];
    bytes[19] = 1;
    assert!(Capabilities::decode(bytes).unwrap().face_priority);
}

#[test]
fn t1956_camera_can_advertise_detail_without_face_priority() {
    let bytes = [
        255, 255, 255, 250, 0, 0, 0, 6, 0, 0, 0, 1, 0, 0, 0, 3, 1, 7, 15, 2,
    ];
    let caps = Capabilities::decode(bytes).unwrap();
    assert!(!caps.face_priority);
    assert!(caps.detail);
    for features in 0..=255 {
        let mut candidate = bytes;
        candidate[19] = features;
        assert_eq!(Capabilities::decode(candidate).is_ok(), features <= 3);
    }
}
