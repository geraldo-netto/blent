use super::*;

const NOW: u64 = 2_000_000_000;

fn profile() -> CameraProfile {
    CameraProfile {
        serial: Some("FIXTURE01".into()),
        fps: 60,
        ..Default::default()
    }
}

fn evidence(fps: u32) -> Evidence {
    Evidence {
        configuration: Configuration::of(&profile()).unwrap(),
        fps,
        blent: VERSION.into(),
        measured_unix: NOW - 10,
        capture_fps: 59.5,
        decoded_fps: 59.4,
        output_fps: 59.3,
        skipped: 0,
        pool_drops: 0,
        failure: None,
    }
}

fn store(evidence: Evidence) -> Store {
    let mut store = Store::default();
    store.record(evidence);
    store
}

#[test]
fn t2808_configuration_requires_an_explicit_tablet_lens_and_size() {
    let key = Configuration::of(&profile()).unwrap();
    assert_eq!(key.tablet, "serial:FIXTURE01");
    assert_eq!((key.lens, key.width, key.height), (Lens::Front, 1280, 720));
    assert!(Configuration::of(&CameraProfile::default()).is_none());
    let peer = "ab".repeat(32);
    let usb = CameraProfile {
        usb_peer: Some(peer.clone()),
        lens: Lens::Rear,
        ..Default::default()
    };
    assert_eq!(
        Configuration::of(&usb).unwrap().tablet,
        format!("peer:{peer}")
    );
    let invalid = CameraProfile {
        serial: Some("a".into()),
        usb_peer: Some(peer),
        ..Default::default()
    };
    assert!(Configuration::of(&invalid).is_none());
}

#[test]
fn t2808_only_current_passing_evidence_for_the_tested_configuration_raises_the_ceiling() {
    let key = Configuration::of(&profile()).unwrap();
    assert_eq!(Store::default().ceiling(&key, NOW, VERSION), 30, "missing");
    assert_eq!(store(evidence(60)).ceiling(&key, NOW, VERSION), 60);
    assert_eq!(store(evidence(48)).ceiling(&key, NOW, VERSION), 48);
    assert_eq!(
        store(evidence(24)).ceiling(&key, NOW, VERSION),
        30,
        "never below 30"
    );
    let mut failed = evidence(60);
    failed.failure = Some("capture 41.0 FPS".into());
    assert_eq!(store(failed).ceiling(&key, NOW, VERSION), 30, "failed");
    assert_eq!(
        store(evidence(60)).ceiling(&key, NOW, "0.0.0"),
        30,
        "other version"
    );
    for (measured, current) in [
        (NOW - MAX_AGE_SECS, true),
        (NOW - MAX_AGE_SECS - 1, false),
        (NOW + 60, true),
        (NOW + 61, false),
        (0, false),
    ] {
        let mut aged = evidence(60);
        aged.measured_unix = measured;
        assert_eq!(aged.current(NOW, VERSION), current, "{measured}");
        assert_eq!(
            store(aged).ceiling(&key, NOW, VERSION),
            if current { 60 } else { 30 }
        );
    }
    for other in [
        Configuration {
            lens: Lens::Rear,
            ..key.clone()
        },
        Configuration {
            width: 1920,
            height: 1080,
            ..key.clone()
        },
        Configuration {
            tablet: "serial:other".into(),
            ..key.clone()
        },
    ] {
        assert_eq!(store(evidence(60)).ceiling(&other, NOW, VERSION), 30);
    }
}

#[test]
fn t2808_attach_sets_runtime_ceiling_and_reports_unreadable_evidence() {
    let mut requested = profile();
    assert_eq!(attach(&mut requested, Ok(store(evidence(60))), NOW), None);
    assert_eq!((requested.rate_ceiling, requested.offered_fps()), (60, 60));
    requested.fps = 30;
    assert_eq!(
        requested.offered_fps(),
        30,
        "30 FPS stays the default request"
    );
    let mut broken = profile();
    broken.rate_ceiling = 60;
    let error = attach(
        &mut broken,
        Err(anyhow::anyhow!("invalid camera calibration file")),
        NOW,
    );
    assert_eq!(error.as_deref(), Some("invalid camera calibration file"));
    assert_eq!(broken.offered_fps(), 30);
    let mut automatic = CameraProfile {
        fps: 60,
        rate_ceiling: 60,
        ..Default::default()
    };
    assert_eq!(attach(&mut automatic, Ok(store(evidence(60))), NOW), None);
    assert_eq!(
        automatic.offered_fps(),
        30,
        "automatic tablet selection has no evidence"
    );
    for ceiling in [0, 29, 30, 60, 61, u32::MAX] {
        let candidate = CameraProfile {
            rate_ceiling: ceiling,
            ..Default::default()
        };
        assert_eq!(candidate.validate().is_ok(), (30..=60).contains(&ceiling));
    }
}

#[test]
fn t2808_store_is_bounded_replaced_per_configuration_and_round_trips() {
    let mut saved = store(evidence(60));
    let mut failed = evidence(60);
    failed.failure = Some("decoded 40.0 FPS".into());
    saved.record(failed.clone());
    assert_eq!(saved.evidence, [failed.clone()]);
    for index in 0..70 {
        let mut other = evidence(60);
        other.configuration.tablet = format!("serial:{index}");
        saved.record(other);
    }
    assert_eq!(saved.evidence.len(), 64);
    assert!(
        saved.find(&failed.configuration).is_none(),
        "oldest dropped"
    );
    assert!(evidence(60)
        .summary()
        .starts_with("60 FPS passed · capture 59.5"));
    assert!(failed
        .summary()
        .starts_with("60 FPS failed: decoded 40.0 FPS"));
    assert!(now_unix() > NOW / 2);
}

/// File persistence needs the storage feature; the evidence policy stays portable.
#[cfg(feature = "storage")]
#[test]
fn t2808_evidence_files_round_trip_and_reject_unreadable_bytes() {
    let saved = store(evidence(60));
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("nested/camera-calibration.toml");
    assert_eq!(Store::load(&path).unwrap(), Store::default());
    saved.save(&path).unwrap();
    assert_eq!(Store::load(&path).unwrap(), saved);
    assert!(super::path().unwrap().ends_with("camera-calibration.toml"));
    std::fs::write(&path, vec![b'#'; 300 * 1024]).unwrap();
    assert!(Store::load(&path).is_err());
    std::fs::write(&path, [0xff, 0xfe]).unwrap();
    assert!(Store::load(&path).is_err());
    assert!(Store::default().save(std::path::Path::new("/")).is_err());
}

#[test]
fn t2808_invalid_or_oversized_evidence_files_are_rejected() {
    let text = toml::to_string(&store(evidence(60))).unwrap();
    assert!(Store::parse(&text).is_ok());
    assert!(Store::parse("evidence = 1").is_err());
    assert!(Store::parse(&format!("{text}\nunknown = 1\n")).is_err());
    for (field, value) in [
        ("fps = 60", "fps = 61"),
        ("fps = 60", "fps = 4"),
        ("width = 1280", "width = 1281"),
        ("tablet = \"serial:FIXTURE01\"", "tablet = \"\""),
    ] {
        assert!(text.contains(field), "{field}");
        assert!(
            Store::parse(&text.replacen(field, value, 1)).is_err(),
            "{value}"
        );
    }
    let mut long = evidence(60);
    long.failure = Some("x".repeat(513));
    assert!(Store::parse(&toml::to_string(&store(long)).unwrap()).is_err());
    let mut many = Store::default();
    for index in 0..65 {
        let mut other = evidence(60);
        other.configuration.tablet = format!("serial:{index}");
        many.evidence.push(other);
    }
    assert!(Store::parse(&toml::to_string(&many).unwrap()).is_err());
}

#[test]
fn t2857_calibration_requests_invite_the_requested_rate_and_need_a_tablet() {
    let mut requested = CameraProfile {
        calibrate: true,
        ..profile()
    };
    requested.validate().unwrap();
    let mut failed = evidence(60);
    failed.failure = Some("capture 30.0 FPS".into());
    assert_eq!(attach(&mut requested, Ok(store(failed)), NOW), None);
    assert_eq!(
        requested.offered_fps(),
        60,
        "calibration ignores earlier evidence"
    );
    for fps in [5, 30] {
        let low = CameraProfile {
            fps,
            ..requested.clone()
        };
        assert!(low.validate().is_err());
    }
    for fps in [31, 60] {
        assert!(CameraProfile {
            fps,
            ..requested.clone()
        }
        .validate()
        .is_ok());
    }
    let automatic = CameraProfile {
        calibrate: true,
        fps: 60,
        ..Default::default()
    };
    assert!(automatic.validate().is_err());
    assert!(!toml::to_string(&requested).unwrap().contains("calibrate"));
    assert!(toml::from_str::<CameraProfile>("calibrate = true\n").is_err());
}
