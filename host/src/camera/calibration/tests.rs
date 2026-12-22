use super::*;
use blent_config::camera::calibration::evaluate::{DEADLINE, SAMPLES};

fn profile() -> CameraProfile {
    CameraProfile {
        serial: Some("FIXTURE01".into()),
        fps: 60,
        calibrate: true,
        ..Default::default()
    }
}

fn statistics(fps: f32) -> CameraStatistics {
    CameraStatistics {
        requested: 60,
        agreed: 60,
        camera_age: None,
        capture_fps: Some(fps),
        decoded_fps: Some(fps),
        output_fps: Some(fps),
        pool_drops: 0,
        skipped: 0,
        repeats: 0,
        published_fps: None,
        uploaded_fps: None,
        upload_age: None,
        output_age: None,
        decoder: None,
    }
}

#[tokio::test(start_paused = true)]
async fn t2857_sustained_statistics_pass_and_slow_or_absent_peers_fail_by_the_deadline() {
    let started = Instant::now();
    let passed = measure(&profile(), || Some(statistics(59.5)))
        .await
        .unwrap();
    assert_eq!(passed.failure, None);
    assert!(started.elapsed() < DEADLINE);
    let slow = measure(&profile(), || Some(statistics(45.0)))
        .await
        .unwrap();
    assert_eq!(
        slow.failure.as_deref(),
        Some("capture fell to 45.0 FPS, below 57.0")
    );
    let started = Instant::now();
    let absent = measure(&profile(), || None).await.unwrap();
    assert!(started.elapsed() >= DEADLINE);
    assert_eq!(
        absent.failure,
        Some(format!("tablet streamed 0 of {SAMPLES} samples at 60 FPS"))
    );
    assert!(measure(&CameraProfile::default(), || None).await.is_err());
}

#[tokio::test(start_paused = true)]
async fn t2857_run_records_failed_evidence_and_never_replaces_an_unreadable_file() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("camera-calibration.toml");
    let live = crate::camera_live::Session::new(profile());
    let error = run(&profile(), &live, &path).await.unwrap_err().to_string();
    assert!(
        error.starts_with("FPS calibration failed at 60 FPS: tablet streamed 0"),
        "{error}"
    );
    let saved = Store::load(&path).unwrap();
    let key = Configuration::of(&profile()).unwrap();
    assert!(saved.find(&key).unwrap().failure.is_some());
    assert_eq!(
        saved.ceiling(&key, calibration::now_unix(), calibration::VERSION),
        30
    );
    std::fs::write(&path, "not toml [").unwrap();
    let passed = measure(&profile(), || Some(statistics(60.0)))
        .await
        .unwrap();
    assert!(record(&path, &passed).is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "not toml [");
    std::fs::remove_file(&path).unwrap();
    record(&path, &passed).unwrap();
    assert_eq!(
        Store::load(&path)
            .unwrap()
            .ceiling(&key, calibration::now_unix(), calibration::VERSION),
        60
    );
}

#[tokio::test(start_paused = true)]
async fn t2857_camera_start_calibration_needs_its_live_session_and_path() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("camera-calibration.toml");
    let status = crate::camera::tests::new_report();
    let error = super::super::calibrate(&profile(), &status, Ok(path.clone()))
        .await
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "FPS calibration needs a live camera session"
    );
    let mut status = status;
    status.live = Some(crate::camera_live::Session::new(profile()));
    let missing =
        super::super::calibrate(&profile(), &status, Err(anyhow::anyhow!("no HOME"))).await;
    assert_eq!(missing.unwrap_err().to_string(), "no HOME");
    assert!(
        super::super::calibrate(&profile(), &status, Ok(path.clone()))
            .await
            .is_err()
    );
    assert!(Store::load(&path).unwrap().evidence[0].failure.is_some());
}

#[tokio::test(start_paused = true)]
async fn t2857_stopping_a_calibration_records_no_evidence() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("camera-calibration.toml");
    let live = crate::camera_live::Session::new(profile());
    // Stopping the camera drops the calibration future before its verdict.
    let stopped = tokio::time::timeout(DEADLINE / 2, run(&profile(), &live, &path)).await;
    assert!(stopped.is_err());
    assert!(!path.exists());
    assert_eq!(
        Store::load(&path).unwrap().ceiling(
            &Configuration::of(&profile()).unwrap(),
            calibration::now_unix(),
            calibration::VERSION
        ),
        30
    );
}
