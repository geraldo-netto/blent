use super::*;
use blent_config::camera::decoding::{DecoderPreference, HardwareApi, HardwareDecoder};

fn profile(decoder: DecoderPreference) -> CameraProfile {
    CameraProfile {
        width: 160,
        height: 120,
        decoder,
        ..Default::default()
    }
}

fn missing_gpu(name: &str) -> HardwareDecoder {
    HardwareDecoder {
        api: HardwareApi::Vaapi,
        device: format!("/nonexistent/{name}"),
        label: format!("missing {name}"),
    }
}

struct Fixed(Result<Vec<HardwareDecoder>, String>);

impl decoding::DecoderCapabilities for Fixed {
    fn hardware(&self) -> Result<Vec<HardwareDecoder>, String> {
        self.0.clone()
    }
}

fn ffmpeg() -> PathBuf {
    crate::camera::executable("ffmpeg").unwrap()
}

#[test]
fn t2809_trial_length_and_access_units_follow_production_delimiters() {
    for (fps, frames) in [
        (0, 20),
        (5, 20),
        (10, 20),
        (15, 30),
        (30, 60),
        (60, 120),
        (u32::MAX / 2, 120),
    ] {
        assert_eq!(super::frames(fps), frames);
    }
    const AUD: [u8; 6] = [0, 0, 0, 1, 9, 0xf0];
    let picture = [0, 0, 0, 1, 0x65, 1, 2];
    let stream = [&AUD[..], &picture, &AUD, &picture, &AUD, &picture].concat();
    let units = access_units(&stream);
    assert_eq!(units.len(), 3);
    assert_eq!(units[0], [&AUD[..], &picture, &AUD].concat());
    assert_eq!(units[1], [&picture[..], &AUD].concat());
    assert_eq!(units[2], picture);
    assert!(access_units(&[]).is_empty());
    assert_eq!(access_units(&[0, 0, 1]), [[0, 0, 1]]);
    assert_eq!(access_units(&picture), [picture]);
}

#[tokio::test]
async fn t2809_measurement_and_failed_trials_are_explicit() {
    let start = Instant::now();
    let sent: Vec<_> = (0..4)
        .map(|i| start + Duration::from_millis(10 * i))
        .collect();
    let output = Output {
        received: sent
            .iter()
            .map(|at| *at + Duration::from_millis(5))
            .collect(),
        fingerprints: vec![1, 2, 2, 3],
    };
    let measured = output.measure(&sent, 4, Some(Duration::from_millis(7)));
    assert_eq!(measured.distinct, 3);
    assert_eq!(measured.drops(), 1);
    assert!((measured.fps - 2.0 / 0.03).abs() < 1e-6);
    assert_eq!(measured.p95, Duration::from_millis(5));
    assert_eq!(measured.cpu, Some(Duration::from_millis(7)));
    let single = Output {
        received: vec![start],
        fingerprints: vec![1],
    };
    assert_eq!(single.measure(&sent, 4, None).fps, 0.0);
    assert_eq!(Output::default().measure(&[], 4, None).p95, Duration::MAX);

    let success = std::process::ExitStatus::default();
    let failed =
        <std::process::ExitStatus as std::os::unix::process::ExitStatusExt>::from_raw(234 << 8);
    let read = |frames: usize| -> Read {
        Ok((
            Output {
                received: vec![start; frames],
                fingerprints: vec![9; frames],
            },
            None,
        ))
    };
    let elapsed = tokio::time::timeout(Duration::ZERO, std::future::pending::<Read>())
        .await
        .unwrap_err();
    assert_eq!(
        conclude(Err(elapsed), &sent, 4, Some(success)).unwrap_err(),
        "decoder trial timed out"
    );
    assert_eq!(
        conclude(
            Ok(Err(anyhow::anyhow!("pipe closed"))),
            &sent,
            4,
            Some(success)
        )
        .unwrap_err(),
        "pipe closed"
    );
    assert_eq!(
        conclude(Ok(read(2)), &sent, 4, Some(failed)).unwrap_err(),
        "decoder exited with exit status: 234 after 2 frames"
    );
    assert!(conclude(Ok(read(2)), &sent, 4, None)
        .unwrap_err()
        .contains("unknown"));
    assert_eq!(
        conclude(Ok(read(0)), &sent, 4, Some(success)).unwrap_err(),
        "decoder produced no frames"
    );
    let (measurement, fingerprints) = conclude(Ok(read(2)), &sent, 4, Some(success)).unwrap();
    assert_eq!((measurement.expected, measurement.distinct), (4, 1));
    assert_eq!(fingerprints, [9, 9]);
    assert!(cpu_time(std::process::id()).is_some());
    assert!(cpu_time(0).is_none());
}

#[tokio::test]
async fn t2809_real_trials_compare_paths_and_report_unavailable_hardware() {
    let trials = measure(
        &ffmpeg(),
        &profile(DecoderPreference::Auto),
        &[missing_gpu("a")],
    )
    .await
    .unwrap();
    assert_eq!(trials.len(), 2);
    assert_eq!(trials[0].decoder, Decoder::Software);
    let (software, output) = trials[0].result.as_ref().unwrap();
    assert_eq!(software.expected, 60);
    assert_eq!(software.distinct, 60, "testsrc2 frames are all distinct");
    assert_eq!(output.len(), 60);
    assert!(software.fps > 20.0, "{software:?}");
    assert!(software.p95 < Duration::from_secs(1));
    assert!(software.cpu.is_some_and(|cpu| cpu > Duration::ZERO));
    let error = trials[1].result.as_ref().unwrap_err();
    assert!(error.starts_with("decoder exited with"), "{error}");
    let selected = decoding::choose(DecoderPreference::Auto, 30, &trials);
    assert_eq!(selected.decoder, Decoder::Software);
    assert_eq!(selected.unavailable.len(), 1);
    assert!(selected.unavailable[0].starts_with("missing a: decoder exited"));
    // A software-equivalent second path produces the same fingerprints.
    let again = measure(&ffmpeg(), &profile(DecoderPreference::Auto), &[])
        .await
        .unwrap();
    assert_eq!(again[0].result.as_ref().unwrap().1, *output);
    let broken = measure(
        Path::new("/nonexistent/ffmpeg"),
        &profile(DecoderPreference::Auto),
        &[missing_gpu("b")],
    )
    .await
    .unwrap();
    assert!(broken.iter().all(|trial| trial.result.is_err()));
    let selected = decoding::choose(DecoderPreference::Hardware, 30, &broken);
    assert_eq!(selected.decoder, Decoder::Software);
    assert!(selected.unavailable[0].starts_with("software reference failed"));
}

#[tokio::test]
async fn t2809_selection_skips_software_reports_capability_and_reuses_measurements() {
    let software = select(
        &ffmpeg(),
        &profile(DecoderPreference::Software),
        &Fixed(Err("unused".into())),
    )
    .await
    .unwrap();
    assert_eq!(software, Selection::software(DecoderPreference::Software));
    let unsupported = select(
        &ffmpeg(),
        &profile(DecoderPreference::Hardware),
        &Fixed(Err("not on this OS".into())),
    )
    .await
    .unwrap();
    assert_eq!(unsupported.decoder, Decoder::Software);
    assert_eq!(unsupported.unavailable, ["not on this OS"]);
    let gpu = Fixed(Ok(vec![missing_gpu("cached")]));
    let first = select(&ffmpeg(), &profile(DecoderPreference::Auto), &gpu)
        .await
        .unwrap();
    assert!(cache()
        .iter()
        .any(|(key, _)| key.hardware == [missing_gpu("cached")]));
    let started = std::time::Instant::now();
    let second = select(&ffmpeg(), &profile(DecoderPreference::Hardware), &gpu)
        .await
        .unwrap();
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "cached trials are reused"
    );
    assert_eq!(first.unavailable, second.unavailable);
    assert_eq!(second.preference, DecoderPreference::Hardware);
    let fixture = |index: usize| Key {
        ffmpeg: format!("/fixture/{index}").into(),
        width: 2,
        height: 2,
        fps: 5,
        filter_threads: 1,
        hardware: Vec::new(),
    };
    {
        let mut saved = cache();
        saved.clear();
        saved.extend((0..CACHED).map(|index| (fixture(index), Vec::new())));
    }
    let evict = missing_gpu("evict");
    select(
        &ffmpeg(),
        &profile(DecoderPreference::Auto),
        &Fixed(Ok(vec![evict.clone()])),
    )
    .await
    .unwrap();
    assert_eq!(cache().len(), CACHED, "the oldest measurement is evicted");
    assert!(!cache().iter().any(|(key, _)| *key == fixture(0)));
    forget(&Decoder::Hardware(evict.clone()));
    assert_eq!(cache().len(), CACHED - 1);
    assert!(!cache().iter().any(|(key, _)| key.hardware.contains(&evict)));
    forget(&Decoder::Software);
    assert_eq!(
        cache().len(),
        CACHED - 1,
        "software failures keep hardware evidence"
    );
}
