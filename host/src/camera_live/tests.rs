use super::*;
#[test]
fn t1467_updates_are_bounded_session_bound_and_acknowledged() {
    let profile = CameraProfile::default();
    let first = Session::new(profile.clone());
    let next = Session::new(profile.clone());
    let mut edited = profile.clone();
    edited.shadow_strength = 70;
    assert!(first.update(&edited).unwrap().pending);
    assert_eq!(next.snapshot().1.strength, 40);
    let (revision, image) = first.snapshot();
    assert_eq!(image.strength, 70);
    first.applied(revision + 1);
    assert!(first.status().pending);
    first.applied(revision);
    assert!(!first.status().pending);
    edited.width = 640;
    assert!(first.update(&edited).unwrap().restart_required);
    edited.serial = Some("different-tablet".into());
    assert!(first.update(&edited).is_err());
    first.close();
    assert!(first.update(&profile).is_err());
    assert!(next.update(&profile).is_ok());
}
#[test]
fn t1467_invalid_and_exhausted_updates_preserve_original_settings() {
    let profile = CameraProfile::default();
    let session = Session::new(profile.clone());
    let mut edited = profile.clone();
    edited.shadow_strength = 101;
    assert!(session.update(&edited).is_err());
    assert_eq!(session.snapshot().1, Image::from_profile(&profile));
    session.state.lock().unwrap().revision = u64::MAX;
    edited.shadow_strength = 70;
    assert!(session.update(&edited).is_err());
    assert_eq!(session.snapshot().1, Image::from_profile(&profile));
}

pub(crate) fn geometry() -> blent_config::camera::geometry::Geometry {
    blent_config::camera::geometry::Geometry {
        capture: (1280, 720),
        output: (1280, 720),
    }
}
pub(crate) fn tuning_caps() -> Capabilities {
    Capabilities {
        minimum: -6,
        maximum: 6,
        numerator: 1,
        denominator: 3,
        center: true,
        face_priority: false,
        detail: false,
        noise_mask: 7,
        flicker_mask: 15,
    }
}
#[test]
fn t1468_tablet_receipts_do_not_acknowledge_newer_or_replacement_controls() {
    let mut profile = CameraProfile::default();
    let session = Session::new(profile.clone());
    let peer = session.begin_peer(tuning_caps(), geometry()).unwrap();
    let first = session.command().unwrap();
    session.applied(first.revision);
    assert!(session.status().pending);
    session.receipt(first.revision, 0).unwrap();
    assert!(!session.status().pending);
    profile.sensor.exposure = 100;
    profile.bitrate = 2500;
    profile.adaptive_bitrate = false;
    let status = session.update(&profile).unwrap();
    assert!(status.pending);
    assert!(!status.restart_required);
    let next = session.command().unwrap();
    assert_eq!(next.sensor.exposure, 100);
    assert_eq!(next.encoding.ceiling, 2500);
    session.applied(next.revision);
    session.receipt(first.revision, 0).unwrap();
    assert!(session.status().pending);
    session.receipt(next.revision, 2).unwrap();
    assert!(!session.status().pending);
    assert!(session.status().error.unwrap().contains("could not"));
    drop(peer);
    let _peer = session.begin_peer(tuning_caps(), geometry()).unwrap();
    assert!(session.status().pending);
    session.receipt(next.revision, 1).unwrap();
    assert!(session.status().error.unwrap().contains("unsupported"));
    let replacement = Session::new(profile);
    assert!(replacement.receipt(next.revision, 0).is_err());
    session.close();
    assert!(session.command().is_err());
}
#[test]
fn t1468_unsupported_and_invalid_receipts_preserve_admitted_state() {
    let mut profile = CameraProfile::default();
    let session = Session::new(profile.clone());
    let _peer = session.begin_peer(tuning_caps(), geometry()).unwrap();
    profile.sensor.exposure = 250;
    let status = session.update(&profile).unwrap();
    assert!(status.error.is_some());
    assert!(status.capabilities.is_some());
    assert_eq!(session.command().unwrap().sensor.exposure, 0);
    for (revision, status) in [(0, 1), (1, 3), (2, 0), (u64::MAX, 0)] {
        assert!(session.receipt(revision, status).is_err());
    }
    session.receipt(1, 0).unwrap();
    assert!(session.receipt(0, 0).is_err());
}

#[test]
fn t1846_manual_values_survive_auto_receipts_and_live_edits() {
    let mut profile = CameraProfile::default();
    profile.sensor.exposure = -100;
    let live = Session::new(profile.clone());
    let _peer = live.begin_peer(tuning_caps(), geometry()).unwrap();
    let frame = vec![30; profile.frame_bytes().unwrap()];
    let initial = live.command().unwrap();
    assert_eq!(initial.sensor.exposure, -100);
    profile.image_mode = ImageMode::Auto;
    assert!(!live.update(&profile).unwrap().restart_required);
    let auto = live.command().unwrap();
    assert_eq!(auto.sensor, Sensor::default());
    for tick in 0..3 {
        live.observe_at(Duration::from_secs(tick), &frame).unwrap();
    }
    assert_eq!(live.command().unwrap(), auto);
    live.receipt(auto.revision, 0).unwrap();
    for tick in 4..6 {
        live.observe_at(Duration::from_secs(tick), &frame).unwrap();
    }
    let adjusted = live.command().unwrap();
    assert_eq!(adjusted.sensor.exposure, 33);
    live.update(&profile).unwrap();
    assert_eq!(live.command().unwrap(), adjusted);
    profile.bitrate = 2800;
    live.update(&profile).unwrap();
    assert_eq!(live.command().unwrap().sensor, adjusted.sensor);
    profile.image_mode = ImageMode::Manual;
    let manual = live.update(&profile).unwrap();
    assert!(!manual.restart_required);
    assert_eq!(live.command().unwrap().sensor.exposure, -100);
    profile.sensor.exposure = 100;
    live.update(&profile).unwrap();
    let edited = live.command().unwrap();
    live.receipt(edited.revision, 0).unwrap();
    for tick in 8..11 {
        live.observe_at(Duration::from_secs(tick), &frame).unwrap();
    }
    assert_eq!(live.command().unwrap(), edited);
    assert_eq!(edited.encoding.ceiling, 2800);
}

#[test]
fn t1846_reconnect_rejected_controls_and_stop_isolate_feedback() {
    let profile = CameraProfile {
        image_mode: ImageMode::Auto,
        ..Default::default()
    };
    let live = Session::new(profile.clone());
    let frame = vec![25; profile.frame_bytes().unwrap()];
    let initial = live.command().unwrap();
    live.observe_at(Duration::ZERO, &frame).unwrap();
    let peer = live.begin_peer(tuning_caps(), geometry()).unwrap();
    live.receipt(initial.revision, 1).unwrap();
    for tick in 0..4 {
        live.observe_at(Duration::from_secs(tick), &frame).unwrap();
    }
    assert_eq!(live.command().unwrap(), initial);
    drop(peer);
    let peer = live.begin_peer(tuning_caps(), geometry()).unwrap();
    live.receipt(initial.revision, 0).unwrap();
    for tick in 5..7 {
        live.observe_at(Duration::from_secs(tick), &frame).unwrap();
    }
    let changed = live.command().unwrap();
    assert_ne!(changed.sensor, initial.sensor);
    drop(peer);
    let _peer = live.begin_peer(tuning_caps(), geometry()).unwrap();
    assert_eq!(live.command().unwrap().sensor, Sensor::default());
    assert!(live.command().unwrap().revision > changed.revision);
    let replacement = Session::new(profile);
    assert_eq!(replacement.command().unwrap(), initial);
    live.close();
    assert!(live.begin_peer(tuning_caps(), geometry()).is_err());
    assert!(live.observe_at(Duration::from_secs(12), &frame).is_err());
}

#[test]
fn t1846_unsupported_manual_preset_stops_auto_and_remains_editable() {
    let mut profile = CameraProfile {
        image_mode: ImageMode::Auto,
        ..Default::default()
    };
    profile.sensor.exposure = 250;
    let live = Session::new(profile.clone());
    let _peer = live.begin_peer(tuning_caps(), geometry()).unwrap();
    profile.image_mode = ImageMode::Manual;
    assert!(live.update(&profile).unwrap().error.is_some());
    let safe = live.command().unwrap();
    assert_eq!(safe.sensor, Sensor::default());
    live.receipt(safe.revision, 0).unwrap();
    let frame = vec![30; profile.frame_bytes().unwrap()];
    for tick in 0..4 {
        live.observe_at(Duration::from_secs(tick), &frame).unwrap();
    }
    assert_eq!(live.command().unwrap(), safe);
    profile.sensor.exposure = 100;
    assert!(live.update(&profile).unwrap().error.is_none());
    assert_eq!(live.command().unwrap().sensor, profile.sensor);
}

#[test]
fn t1830_geometry_is_bound_to_the_admitted_output_and_original_session() {
    let profile = CameraProfile {
        width: 800,
        height: 450,
        ..Default::default()
    };
    let live = Session::new(profile.clone());
    let mut geometry = blent_config::camera::geometry::Geometry {
        capture: (640, 360),
        output: (800, 450),
    };
    assert_eq!(live.status().geometry, None);
    let peer = live.begin_peer(tuning_caps(), geometry).unwrap();
    assert_eq!(live.status().geometry, Some(geometry));
    geometry.output = (960, 540);
    assert!(live.begin_peer(tuning_caps(), geometry).is_err());
    assert_eq!(live.status().geometry.unwrap().output, (800, 450));
    drop(peer);
    assert!(live.begin_peer(tuning_caps(), geometry).is_err());
    assert_eq!(live.status().geometry, None);
    assert_eq!(Session::new(profile).status().geometry, None);
}

#[test]
fn t1935_waiting_settings_persist_across_distinct_peer_admissions() {
    let mut profile = CameraProfile::default();
    let live = Session::new(profile.clone());
    let peer = live.begin_peer(tuning_caps(), geometry()).unwrap();
    let first = live.command().unwrap();
    live.receipt(first.revision, 2).unwrap();
    assert!(live.status().error.is_some());
    assert!(live.begin_peer(tuning_caps(), geometry()).is_err());
    drop(peer);

    profile.sensor.exposure = 300;
    assert!(live.update(&profile).unwrap().error.is_none());
    assert_eq!(live.command().unwrap().sensor.exposure, 300);
    let limits = Capabilities {
        maximum: 9,
        ..tuning_caps()
    };
    let _peer = live.begin_peer(limits, geometry()).unwrap();
    assert_eq!(live.status().capabilities, Some(limits));
    assert!(live.status().error.is_none());
    assert_eq!(live.command().unwrap().sensor.exposure, 300);
}

#[test]
fn t1955_native_face_priority_owns_auto_exposure_and_manual_restores_the_sensor() {
    let mut profile = CameraProfile {
        image_mode: ImageMode::Auto,
        ..Default::default()
    };
    profile.sensor.exposure = 100;
    let session = Session::new(profile.clone());
    let supported = Capabilities {
        face_priority: true,
        ..tuning_caps()
    };
    let peer = session.begin_peer(supported, geometry()).unwrap();
    let command = session.command().unwrap();
    assert!(command.face_priority);
    session.receipt(command.revision, 0).unwrap();
    let backlit = vec![235; profile.frame_bytes().unwrap()];
    session.observe_at(Duration::ZERO, &backlit).unwrap();
    session
        .observe_at(Duration::from_secs(1), &backlit)
        .unwrap();
    assert_eq!(session.command().unwrap().sensor.exposure, 0);
    profile.image_mode = ImageMode::Manual;
    session.update(&profile).unwrap();
    let manual = session.command().unwrap();
    assert!(!manual.face_priority);
    assert_eq!(manual.sensor, profile.sensor);
    drop(peer);
    profile.image_mode = ImageMode::Auto;
    session.update(&profile).unwrap();
    let _peer = session.begin_peer(tuning_caps(), geometry()).unwrap();
    assert!(!session.command().unwrap().face_priority);
}

#[test]
fn t1956_detail_obeys_receipts_and_resets_for_manual_and_replacement() {
    use blent_config::camera::tuning::Detail;

    let mut profile = CameraProfile {
        image_mode: ImageMode::Auto,
        ..Default::default()
    };
    let session = Session::new(profile.clone());
    let caps = Capabilities {
        detail: true,
        ..tuning_caps()
    };
    let peer = session.begin_peer(caps, geometry()).unwrap();
    let mut frame = vec![112; profile.frame_bytes().unwrap()];
    for y in (2..profile.height as usize).step_by(4) {
        frame[y * profile.width as usize..(y + 2) * profile.width as usize].fill(151);
    }
    let observe = |second, frame: &[u8]| {
        session
            .observe_at(Duration::from_secs(second), frame)
            .unwrap()
    };
    let initial = session.command().unwrap();
    observe(0, &frame);
    observe(1, &frame);
    assert_eq!(session.command().unwrap(), initial);
    session.receipt(initial.revision, 0).unwrap();
    observe(2, &frame);
    observe(3, &frame);
    let automatic = session.command().unwrap();
    assert_eq!(automatic.detail, Detail::Fast);
    assert_eq!(automatic.revision, initial.revision + 1);

    frame.fill(32);
    observe(4, &frame);
    observe(5, &frame);
    assert_eq!(session.command().unwrap(), automatic);
    session.receipt(automatic.revision, 0).unwrap();
    observe(6, &frame);
    observe(7, &frame);
    let dim = session.command().unwrap();
    assert_eq!(dim.detail, Detail::Off);
    assert_eq!(dim.revision, automatic.revision + 1);

    profile.image_mode = ImageMode::Manual;
    session.update(&profile).unwrap();
    assert_eq!(session.command().unwrap().detail, Detail::Device);
    drop(peer);
    profile.image_mode = ImageMode::Auto;
    session.update(&profile).unwrap();
    let _replacement = session.begin_peer(tuning_caps(), geometry()).unwrap();
    let replaced = session.command().unwrap();
    assert_eq!(replaced.detail, Detail::Device);
    session.receipt(replaced.revision, 0).unwrap();
    observe(8, &frame);
    observe(9, &frame);
    assert_eq!(session.command().unwrap().detail, Detail::Device);
}

#[test]
fn t2134_camera_summary_and_distinct_receipts_reconstruct_the_session() {
    let log = tempfile::NamedTempFile::new().unwrap();
    let writer = log.reopen().unwrap();
    let subscriber = tracing_subscriber::fmt()
        .without_time()
        .with_ansi(false)
        .with_writer(move || writer.try_clone().unwrap())
        .finish();
    tracing::subscriber::with_default(subscriber, || {
        let mut profile = CameraProfile {
            fps: 24,
            bitrate: 3000,
            min_bitrate: 500,
            adaptive_bitrate: true,
            image_mode: ImageMode::Manual,
            ..Default::default()
        };
        let session = Session::new(profile.clone());
        let peer = session.begin_peer(tuning_caps(), geometry()).unwrap();
        peer.log_start("c2.fixture.avc", 2400);
        let first = session.command().unwrap();
        profile.image_mode = ImageMode::Auto;
        session.update(&profile).unwrap();
        for _ in 0..3 {
            session.receipt(first.revision, 0).unwrap();
            let next = session.command().unwrap();
            assert!(next.revision > first.revision);
        }
        session
            .receipt(session.command().unwrap().revision, 2)
            .unwrap();
    });
    let text = std::fs::read_to_string(log.path()).unwrap();
    for field in [
        "capture=1280x720",
        "output=1280x720",
        "requested_fps=24",
        "agreed_fps=24",
        "encoder=c2.fixture.avc",
        "initial_kbps=2400",
        "ceiling_kbps=3000",
        "floor_kbps=500",
        "adaptive=true",
        "tuning=Manual",
        "command revision=1 mode=Manual",
        "command revision=2 mode=Auto",
        "receipt revision=1 status=0",
        "receipt revision=2 status=2",
    ] {
        assert_eq!(text.matches(field).count(), 1, "{field} in {text}");
    }
}

#[test]
fn t2423_unchanged_manual_preset_is_recomputed_for_each_lens() {
    let mut profile = CameraProfile {
        image_mode: ImageMode::Auto,
        ..Default::default()
    };
    profile.sensor.exposure = 250;
    let live = Session::new(profile.clone());
    let limited = live.begin_peer(tuning_caps(), geometry()).unwrap();
    profile.image_mode = ImageMode::Manual;
    assert!(live.update(&profile).unwrap().error.is_some());
    let fallback = live.command().unwrap();
    assert_eq!(fallback.sensor, Sensor::default());
    live.receipt(fallback.revision, 0).unwrap();
    live.applied(fallback.revision);
    drop(limited);

    let capable = Capabilities {
        maximum: 9,
        ..tuning_caps()
    };
    let peer = live.begin_peer(capable, geometry()).unwrap();
    assert!(live.update(&profile).unwrap().error.is_none());
    let restored = live.command().unwrap();
    assert_eq!(restored.sensor, profile.sensor, "T2423: request was lost");
    assert_eq!(restored.revision, fallback.revision + 1);
    live.applied(restored.revision);
    live.receipt(fallback.revision, 0).unwrap();
    assert!(live.status().pending);
    live.receipt(restored.revision, 0).unwrap();
    assert!(!live.update(&profile).unwrap().pending);
    assert_eq!(live.command().unwrap(), restored);
    drop(peer);

    let _limited = live.begin_peer(tuning_caps(), geometry()).unwrap();
    let reset = live.command().unwrap();
    assert_eq!(reset.sensor, Sensor::default());
    assert_eq!(reset.revision, restored.revision + 1);
    assert!(live.status().error.unwrap().contains("Exposure"));
    live.receipt(reset.revision, 0).unwrap();
    assert!(live.update(&profile).unwrap().error.is_some());
}

#[test]
fn t2423_first_peer_cannot_use_an_unsupported_saved_preset() {
    let mut profile = CameraProfile::default();
    profile.sensor.exposure = 250;
    let live = Session::new(profile.clone());
    let first = live.begin_peer(tuning_caps(), geometry()).unwrap();
    let safe = live.command().unwrap();
    assert_eq!(safe.sensor, Sensor::default());
    live.receipt(safe.revision, 0).unwrap();
    assert!(live.status().error.unwrap().contains("Exposure"));
    drop(first);
    assert!(live.status().error.is_none());

    let capable = Capabilities {
        maximum: 9,
        ..tuning_caps()
    };
    let _second = live.begin_peer(capable, geometry()).unwrap();
    let restored = live.command().unwrap();
    assert_eq!(restored.sensor, profile.sensor);
    assert_eq!(restored.revision, safe.revision + 1);
    assert!(live.status().error.is_none());
}

#[test]
fn t2423_exhausted_revision_rejects_rebinding_without_installing_peer_state() {
    let mut profile = CameraProfile::default();
    profile.sensor.exposure = 250;
    let live = Session::new(profile.clone());
    live.state.lock().unwrap().revision = i64::MAX as u64;
    assert!(live.begin_peer(tuning_caps(), geometry()).is_err());
    let status = live.status();
    assert!(status.capabilities.is_none());
    assert!(status.geometry.is_none());
    assert_eq!(live.command().unwrap().sensor, profile.sensor);
    let capable = Capabilities {
        maximum: 9,
        ..tuning_caps()
    };
    let _peer = live.begin_peer(capable, geometry()).unwrap();
    assert_eq!(live.command().unwrap().revision, i64::MAX as u64);
}

#[test]
fn t2757_reconnecting_discards_retired_worker_measurements() {
    let live = Session::new(CameraProfile::default());
    let peer = live.begin_peer(tuning_caps(), geometry()).unwrap();
    let old = live.metrics().unwrap();
    drop(peer);
    assert!(live.metrics().is_none());
    let _next = live.begin_peer(tuning_caps(), geometry()).unwrap();
    let now = tokio::time::Instant::now();
    old.decoded(now, false);
    old.written(1, now, now);
    assert_eq!(
        live.metrics()
            .unwrap()
            .snapshot(now, &CameraProfile::default())
            .output_fps,
        None
    );
}

#[test]
fn t2809_session_reports_its_decoder_choice_and_requires_restart_to_change_it() {
    use blent_config::camera::decoding::{Choice, DecoderPreference, Selection};
    let profile = CameraProfile::default();
    let session = Session::new(profile.clone());
    assert!(session.decoder().is_none());
    let mut selection = Selection::software(DecoderPreference::Auto);
    selection
        .unavailable
        .push("no accessible VAAPI render node".into());
    session.set_decoder(Arc::new(Choice::new(selection.clone())));
    assert_eq!(session.decoder(), Some(selection));
    let mut edited = profile;
    edited.decoder = DecoderPreference::Hardware;
    assert!(session.update(&edited).unwrap().restart_required);
}

#[test]
fn t2808_attached_rate_ceiling_never_requires_a_restart() {
    let mut original = CameraProfile {
        fps: 60,
        ..Default::default()
    };
    original.rate_ceiling = 60;
    let session = Session::new(original.clone());
    let mut requested = original;
    requested.rate_ceiling = blent_config::camera::calibration::BASELINE;
    assert!(!session.update(&requested).unwrap().restart_required);
    // T2857: the desktop request never carries the calibration flag either.
    let calibrating = Session::new(CameraProfile {
        calibrate: true,
        ..session.profile.clone()
    });
    assert!(!calibrating.update(&requested).unwrap().restart_required);
    let stats = metrics::Metrics::default().snapshot(tokio::time::Instant::now(), &session.profile);
    assert_eq!((stats.requested, stats.agreed), (60, 60));
    requested.fps = 30;
    assert!(session.update(&requested).unwrap().restart_required);
}
