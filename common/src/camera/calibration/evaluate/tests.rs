use super::*;
use crate::camera::Lens;

fn key() -> Configuration {
    Configuration {
        tablet: "serial:FIXTURE01".into(),
        lens: Lens::Front,
        width: 1280,
        height: 720,
    }
}

fn steady(fps: f32) -> Sample {
    Sample {
        capture_fps: Some(fps),
        decoded_fps: Some(fps),
        output_fps: Some(fps),
        skipped: 3,
        pool_drops: 1,
    }
}

fn stats(sample: Sample) -> CameraStatistics {
    CameraStatistics {
        requested: 60,
        agreed: 60,
        camera_age: None,
        capture_fps: sample.capture_fps,
        decoded_fps: sample.decoded_fps,
        output_fps: sample.output_fps,
        pool_drops: sample.pool_drops,
        skipped: sample.skipped,
        repeats: 0,
        published_fps: None,
        uploaded_fps: None,
        upload_age: None,
        output_age: None,
        decoder: None,
    }
}

fn set(sample: &mut Sample, stage: usize, value: Option<f32>) {
    match stage {
        0 => sample.capture_fps = value,
        1 => sample.decoded_fps = value,
        _ => sample.output_fps = value,
    }
}

#[test]
fn t2857_sustained_distinct_rates_at_every_stage_pass() {
    let samples = vec![steady(59.0); SAMPLES];
    let evidence = evaluate(key(), 60, &samples, 7);
    assert_eq!(evidence.failure, None);
    assert_eq!(
        (
            evidence.fps,
            evidence.measured_unix,
            evidence.blent.as_str()
        ),
        (60, 7, VERSION)
    );
    assert_eq!(
        (evidence.capture_fps, evidence.skipped, evidence.pool_drops),
        (59.0, 0, 0)
    );
    let mut store = super::super::Store::default();
    store.record(evidence);
    assert_eq!(store.ceiling(&key(), 7, VERSION), 60);
}

#[test]
fn t2857_short_slow_or_lossy_windows_record_failed_evidence() {
    let short = evaluate(key(), 60, &vec![steady(60.0); SAMPLES - 1], 7);
    assert_eq!(
        short.failure.as_deref(),
        Some("tablet streamed 19 of 20 samples at 60 FPS")
    );
    assert!(evaluate(key(), 60, &[], 7).failure.is_some());
    for stage in 0..3 {
        let mut samples = vec![steady(60.0); SAMPLES];
        let slow = &mut samples[SAMPLES / 2];
        set(slow, stage, Some(56.9));
        let failed = evaluate(key(), 60, &samples, 7);
        let name = ["capture", "decoded", "output"][stage];
        assert_eq!(
            failed.failure,
            Some(format!("{name} fell to 56.9 FPS, below 57.0"))
        );
        for missing in [None, Some(f32::NAN), Some(f32::INFINITY)] {
            let mut samples = vec![steady(60.0); SAMPLES];
            let gap = &mut samples[0];
            set(gap, stage, missing);
            assert!(evaluate(key(), 60, &samples, 7)
                .failure
                .unwrap()
                .starts_with(name));
        }
    }
    let at_threshold = vec![steady(57.0); SAMPLES];
    assert_eq!(evaluate(key(), 60, &at_threshold, 7).failure, None);
    for (skipped, drops) in [(1, 0), (0, 1), (u64::MAX, 0)] {
        let mut samples = vec![steady(60.0); SAMPLES];
        samples[SAMPLES - 1].skipped += skipped.min(1_000);
        samples[SAMPLES - 1].pool_drops += drops;
        let failed = evaluate(key(), 60, &samples, 7);
        assert!(failed.failure.unwrap().ends_with("pool drops"));
    }
    let mut reset = vec![steady(60.0); SAMPLES];
    reset[SAMPLES - 1].skipped = 0;
    assert_eq!(
        evaluate(key(), 60, &reset, 7).failure,
        None,
        "counter resets never wrap"
    );
}

#[test]
fn t2857_collector_warms_up_and_restarts_after_reconnection() {
    let mut collector = Collector::default();
    let live = stats(steady(60.0));
    assert!(!collector.observe(Duration::ZERO, None));
    assert!(!collector.observe(Duration::ZERO, Some(&stats(Sample::default()))));
    let mut at = Duration::from_secs(1);
    assert!(!collector.observe(at, Some(&live)));
    while at < Duration::from_secs(1) + WARMUP - PERIOD {
        at += PERIOD;
        assert!(!collector.observe(at, Some(&live)));
    }
    assert!(
        collector.samples.is_empty(),
        "warm-up samples are discarded"
    );
    let mut complete = false;
    for _ in 0..SAMPLES {
        at += PERIOD;
        complete = collector.observe(at, Some(&live));
    }
    assert!(complete);
    assert_eq!(collector.samples.len(), SAMPLES);
    assert!(
        !collector.observe(at + PERIOD, None),
        "a reconnection restarts the window"
    );
    assert!(collector.samples.is_empty());
}
