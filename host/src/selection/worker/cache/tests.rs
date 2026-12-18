use super::super::tests::{candidate, settings};
use super::*;
use crate::{attachment::Attachment, capture::CaptureConfig};
use blent_config::adb::Transport;
use std::{io::Write, os::unix::fs::PermissionsExt};

pub(in crate::selection::worker) fn setup() -> (EncoderSettings, Candidate) {
    let mut snapshot = settings();
    let mut caps: blent_config::negotiation::DecoderCapabilities = serde_json::from_str(
        include_str!("../../../../../testdata/decoder-capabilities-v2.json"),
    )
    .unwrap();
    caps.software = Some("a".repeat(64));
    snapshot.decoders = Some(caps);
    let stream = blent_config::negotiation::StreamProfile {
        codec: "h264".into(),
        format: blent_config::negotiation::Profile {
            profile: "baseline".into(),
            level: 31,
            depth: 8,
        },
    };
    let mut row = candidate("libx264", true, 120.0, 1000);
    row.measurement.stream = Some(stream.clone());
    row.decoder = snapshot.decoders.as_ref().unwrap().choose(&stream, true);
    row.observation = Some(Observation {
        resources: None,
        p50_us: 1000,
        p95_us: 2000,
        p99_us: 3000,
        ack_fps: 60.0,
        delivery_permille: 1000,
        startup_us: 5000,
        samples: 120,
    });
    (snapshot, row)
}
pub(in crate::selection::worker) fn store(path: PathBuf) -> Cache {
    Cache {
        scope: Default::default(),
        path,
        winner: Default::default(),
        fingerprint: "a".repeat(64),
        lease: None,
    }
}

#[test]
fn t480_atomic_private_roundtrip_ignores_interrupted_writes() {
    let dir = tempfile::tempdir().unwrap();
    let cache = store(dir.path().join("space path/profile-cache.json"));
    let (snapshot, row) = setup();
    let now = now();
    assert!(cache.load(now, &snapshot).is_none());
    cache.save(now, &row).unwrap();
    let winner = cache.load(now, &snapshot).unwrap();
    assert!(winner.cached);
    assert_eq!(winner.decoder, row.decoder);
    assert_eq!(
        cache.path.metadata().unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert!(
        cache.save(now, &winner).is_err(),
        "historical observation must not refresh its own age"
    );
    let mut incomplete = tempfile::NamedTempFile::new_in(cache.path.parent().unwrap()).unwrap();
    incomplete.write_all(b"{ interrupted").unwrap();
    drop(incomplete);
    assert!(cache.load(now, &snapshot).is_some());
    cache.invalidate();
    assert!(!cache.path.exists());
    cache.invalidate();
}

#[test]
fn t480_context_future_time_and_manual_preference_invalidate_t714_preserves_age() {
    let dir = tempfile::tempdir().unwrap();
    let mut cache = store(dir.path().join("cache"));
    let (mut snapshot, row) = setup();
    cache.save(100, &row).unwrap();
    for time in [0, 99] {
        assert!(cache.load(time, &snapshot).is_none());
    }
    assert!(cache.load(u64::MAX, &snapshot).is_some());
    cache.fingerprint = "different".into();
    cache.invalidate();
    assert!(cache.path.exists());
    assert!(cache.load(100, &snapshot).is_none());
    cache.fingerprint = "a".repeat(64);
    snapshot.encoder = "libx264".into();
    assert!(cache.load(100, &snapshot).is_none());
}

#[test]
fn t480_unknown_software_caps_format_host_route_and_capture_invalidate() {
    let (snapshot, _) = setup();
    let base = CaptureConfig::default();
    let identity = ("tablet".into(), "usb");
    let original = context::fingerprint(&identity, "host", &snapshot, &base).unwrap();
    let mut migrated = snapshot.clone();
    migrated.decoder_epoch += 9;
    migrated.decoders.as_mut().unwrap().scope = Some("88".into());
    assert_eq!(
        context::fingerprint(&identity, "host", &migrated, &base).unwrap(),
        original
    );
    for changed in [("tablet".into(), "network"), ("replacement".into(), "usb")] {
        assert_ne!(
            context::fingerprint(&changed, "host", &snapshot, &base).unwrap(),
            original
        );
    }
    assert_ne!(
        context::fingerprint(&identity, "upgraded", &snapshot, &base).unwrap(),
        original
    );
    migrated.bitrate += 1;
    assert_ne!(
        context::fingerprint(&identity, "host", &migrated, &base).unwrap(),
        original
    );
    migrated.decoders.as_mut().unwrap().software = None;
    assert!(context::fingerprint(&identity, "host", &migrated, &base).is_none());
}

#[test]
fn t480_profile_rechecks_historical_capacity_and_current_decoder_support() {
    let dir = tempfile::tempdir().unwrap();
    let cache = store(dir.path().join("cache"));
    let (mut snapshot, row) = setup();
    cache.save(100, &row).unwrap();
    assert!(cache.load(100, &snapshot).is_some());
    let mut slow = row.clone();
    slow.measurement.fps = 59.0;
    cache.save(100, &slow).unwrap();
    assert!(cache.load(100, &snapshot).is_none());
    let mut wrong = row.clone();
    wrong.measurement.stream.as_mut().unwrap().format.depth = 10;
    assert!(cache.save(100, &wrong).is_err());
    cache.save(100, &row).unwrap();
    snapshot.decoders.as_mut().unwrap().details.clear();
    assert!(cache.load(100, &snapshot).is_none());
}

#[test]
fn t480_decoder_alternative_hints_are_rechecked() {
    let dir = tempfile::tempdir().unwrap();
    let cache = store(dir.path().join("cache"));
    let (snapshot, mut row) = setup();
    row.decoder.as_mut().unwrap().operating_rate = None;
    cache.save(100, &row).unwrap();
    assert!(cache.load(100, &snapshot).is_some());
    row.decoder.as_mut().unwrap().operating_rate = Some(180);
    cache.save(100, &row).unwrap();
    assert!(cache.load(100, &snapshot).is_none());
}

#[test]
fn t480_malformed_oversized_and_symlinked_cache_is_ignored() {
    let dir = tempfile::tempdir().unwrap();
    let cache = store(dir.path().join("cache"));
    let (snapshot, row) = setup();
    for input in [
        vec![],
        b"{broken".to_vec(),
        vec![b' '; MAX_BYTES as usize + 1],
    ] {
        std::fs::write(&cache.path, input).unwrap();
        assert!(cache.load(100, &snapshot).is_none());
    }
    std::fs::remove_file(&cache.path).unwrap();
    let other = dir.path().join("other");
    std::fs::write(&other, "unchanged").unwrap();
    std::os::unix::fs::symlink(&other, &cache.path).unwrap();
    assert!(cache.read().is_none());
    cache.save(100, &row).unwrap();
    assert_eq!(std::fs::read_to_string(other).unwrap(), "unchanged");
}

#[test]
fn t480_invalid_and_out_of_bounds_observations_never_load() {
    let dir = tempfile::tempdir().unwrap();
    let cache = store(dir.path().join("cache"));
    let (snapshot, row) = setup();
    cache.save(100, &row).unwrap();
    let original: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&cache.path).unwrap()).unwrap();
    for field in [
        "samples",
        "p50_us",
        "p95_us",
        "p99_us",
        "delivery_permille",
        "startup_us",
        "ack_fps",
    ] {
        for value in [
            serde_json::json!(-1),
            serde_json::json!(u64::MAX),
            serde_json::json!("invalid"),
            serde_json::Value::Null,
        ] {
            let mut mutated = original.clone();
            mutated["observation"][field] = value;
            std::fs::write(&cache.path, serde_json::to_vec(&mutated).unwrap()).unwrap();
            assert!(cache.load(100, &snapshot).is_none(), "{field}");
        }
    }
}

#[test]
fn t480_seeded_corruption_is_bounded_and_never_panics() {
    let dir = tempfile::tempdir().unwrap();
    let cache = store(dir.path().join("cache"));
    let (snapshot, row) = setup();
    cache.save(100, &row).unwrap();
    let original = std::fs::read(&cache.path).unwrap();
    let mut seed = 480_u64;
    for _ in 0..512 {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        let mut data = original.clone();
        let index = (seed as usize) % data.len();
        data[index] ^= (seed >> 32) as u8;
        std::fs::write(&cache.path, data).unwrap();
        if let Some(loaded) = cache.load(100, &snapshot) {
            assert!(loaded.cached);
            assert!(observation_valid(loaded.observation.as_ref().unwrap()));
        }
    }
}

#[test]
fn t2450_cache_rejects_unproducible_counts_and_unknown_trial_fields() {
    let dir = tempfile::tempdir().unwrap();
    let cache = store(dir.path().join("cache"));
    let (snapshot, mut row) = setup();
    row.observation.as_mut().unwrap().resources = Some(crate::selection::resources::Usage {
        cpu_us_per_frame: 100.0,
        peak_rss_bytes: 1000,
    });
    cache.save(100, &row).unwrap();
    let original: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&cache.path).unwrap()).unwrap();
    let mut discrepancies = Vec::new();
    for (count, expected) in [
        (11, false),
        (12, true),
        (256, true),
        (257, false),
        (4096, false),
    ] {
        row.observation.as_mut().unwrap().samples = count;
        let saved = cache.save(100, &row).is_ok();
        let mut document = original.clone();
        document["observation"]["samples"] = serde_json::json!(count);
        std::fs::write(&cache.path, serde_json::to_vec(&document).unwrap()).unwrap();
        let loaded = cache.load(100, &snapshot).is_some();
        if (saved, loaded) != (expected, expected) {
            discrepancies.push(format!("samples={count}: save={saved}, load={loaded}"));
        }
    }
    for path in ["/observation", "/observation/resources"] {
        let mut document = original.clone();
        document.pointer_mut(path).unwrap()["unexpected"] = serde_json::json!(true);
        std::fs::write(&cache.path, serde_json::to_vec(&document).unwrap()).unwrap();
        if cache.load(100, &snapshot).is_some() {
            discrepancies.push(format!("unknown field admitted at {path}"));
        }
    }
    assert!(discrepancies.is_empty(), "T2450: {discrepancies:?}");
}

#[tokio::test]
async fn t480_proven_identity_and_attachment_retirement_bound_cache_use() {
    let (snapshot, row) = setup();
    let (tx, _rx) = tokio::sync::watch::channel(snapshot.clone());
    let attachment = Attachment::new(tx);
    let dir = tempfile::tempdir().unwrap();
    assert!(attachment.lease().profile_identity().is_none());
    attachment.begin_with_transport(Some("transport:serial".into()), Some(Transport::Usb));
    assert!(attachment.lease().profile_identity().is_none());
    attachment.begin_with_transport(Some("device:tablet".into()), Some(Transport::Usb));
    assert_eq!(
        attachment.lease().profile_identity().unwrap(),
        ("tablet".into(), "usb")
    );
    let mut cache = store(dir.path().join("cache"));
    cache.lease = Some(Box::new(attachment.lease()));
    cache.save(100, &row).unwrap();
    attachment.begin_with_transport(Some("device:tablet".into()), Some(Transport::Network));
    cache.retired().await;
    assert!(!cache.active());
    assert_eq!(attachment.lease().profile_identity().unwrap().1, "network");
    assert!(cache.load(100, &snapshot).is_none());
    assert!(cache.save(100, &row).is_err());
}

#[tokio::test]
async fn t480_t714_cache_requires_proven_identity_and_software_context() {
    let (snapshot, _) = setup();
    let (tx, _) = tokio::sync::watch::channel(snapshot.clone());
    let attachment = Attachment::new(tx);
    let mut config = CaptureConfig::default();
    assert!(
        Cache::open(&config, &snapshot, &attachment, &Default::default())
            .await
            .is_none()
    );
    assert!(
        Cache::open(&config, &snapshot, &attachment, &Default::default())
            .await
            .is_none()
    );
    attachment.begin_with_transport(Some("device:tablet".into()), Some(Transport::Usb));
    config.helper_path = std::env::current_exe().unwrap();
    let cache = Cache::open(&config, &snapshot, &attachment, &Default::default())
        .await
        .unwrap();
    assert!(cache.active());
    assert_eq!(cache.fingerprint.len(), 64);
    assert_eq!(
        cache.path.file_name().unwrap().to_str().unwrap(),
        format!("{}.json", cache.fingerprint)
    );
}

#[tokio::test(start_paused = true)]
async fn t480_historical_choice_is_not_ranked_as_this_session_and_requires_fresh_acks() {
    let (snapshot, mut row) = setup();
    row.cached = true;
    let (tx, _) = tokio::sync::watch::channel(snapshot.clone());
    let key = snapshot.selection_key();
    let chosen = super::super::choose(&tx, &key, "libx264", vec![row.clone()], |_| {
        std::future::ready(false)
    })
    .await;
    assert!(chosen.is_none());
    assert!(!tx.borrow().selection.as_ref().unwrap().verified);
    let chosen = super::super::choose(&tx, &key, "libx264", vec![row], |_| {
        std::future::ready(true)
    })
    .await;
    assert!(chosen.is_some());
    let selection = tx.borrow().selection.clone().unwrap();
    assert!(selection.verified);
    assert!(selection.reason.starts_with("Historical"));
    assert!(selection.reason.contains("not ranked this session"));
}

#[test]
fn t480_invalid_record_schema_quality_and_unknown_fields_are_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let cache = store(dir.path().join("cache"));
    let (snapshot, row) = setup();
    cache.save(100, &row).unwrap();
    let original: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&cache.path).unwrap()).unwrap();
    for (field, value) in [
        ("schema", serde_json::json!(0)),
        ("schema", serde_json::json!(u64::MAX)),
        ("quality_db", serde_json::json!(-1)),
        ("quality_db", serde_json::json!(201)),
        ("saved_at", serde_json::json!(-1)),
        ("unexpected", serde_json::json!(true)),
    ] {
        let mut mutated = original.clone();
        mutated[field] = value;
        std::fs::write(&cache.path, serde_json::to_vec(&mutated).unwrap()).unwrap();
        assert!(cache.load(100, &snapshot).is_none(), "{field}");
    }
}

#[test]
fn t612_cached_worker_and_requested_budget_must_match() {
    let root = tempfile::tempdir().unwrap();
    let cache = store(root.path().join("cache"));
    let (snapshot, mut row) = setup();
    row.measurement.workers_requested = 2;
    assert!(cache.save(100, &row).is_err());
    row.observation.as_mut().unwrap().resources = Some(crate::selection::resources::Usage {
        cpu_us_per_frame: 100.0,
        peak_rss_bytes: 1000,
    });
    cache.save(100, &row).unwrap();
    assert_eq!(
        cache
            .load(100, &snapshot)
            .unwrap()
            .measurement
            .workers_requested,
        2
    );
    let mut record: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&cache.path).unwrap()).unwrap();
    record["workers"] = serde_json::json!(1);
    std::fs::write(&cache.path, serde_json::to_vec(&record).unwrap()).unwrap();
    assert!(cache.load(100, &snapshot).is_none());
    let mut base = CaptureConfig::default();
    let identity = ("T612 tablet".into(), "usb");
    let automatic = context::fingerprint(&identity, "host", &snapshot, &base).unwrap();
    base.encoder_workers = 2;
    assert_ne!(
        context::fingerprint(&identity, "host", &snapshot, &base).unwrap(),
        automatic
    );
}

#[test]
fn t714_tuned_profile_survives_elapsed_time_and_process_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tuned.json");
    let (snapshot, row) = setup();
    store(path.clone()).save(100, &row).unwrap();
    assert!(
        store(path).load(100 + 30 * 86400, &snapshot).is_some(),
        "T714: unchanged environment must not recalibrate due to age"
    );
}

#[tokio::test]
async fn t714_tuning_is_automatic_with_default_preferences() {
    let (snapshot, _) = setup();
    let (tx, _) = tokio::sync::watch::channel(snapshot.clone());
    let attachment = Attachment::new(tx);
    attachment.begin_with_transport(Some("device:T714-tablet".into()), Some(Transport::Usb));
    let config = CaptureConfig {
        helper_path: std::env::current_exe().unwrap(),
        ..Default::default()
    };
    assert!(
        Cache::open(&config, &snapshot, &attachment, &Default::default())
            .await
            .is_some(),
        "T714: default preferences must enable durable tuning"
    );
}

pub(in crate::selection::worker) fn attached_store(
    path: PathBuf,
    lease: impl blent::capture_contract::ProfileLease + 'static,
) -> Cache {
    Cache {
        scope: Default::default(),
        lease: Some(Box::new(lease)),
        ..store(path)
    }
}

/// T1493: opt-in timing only; all storage and attachment state is private.
#[tokio::test]
#[ignore = "private release-build cache timing; set BLENT_T1493_HELPER"]
async fn t1493_measure_cache_open_and_cached_selection() {
    let root = tempfile::tempdir().unwrap();
    std::env::set_var("XDG_CONFIG_HOME", root.path());
    let (snapshot, candidate) = setup();
    let (tx, _) = tokio::sync::watch::channel(snapshot.clone());
    let attachment = Attachment::new(tx);
    attachment.begin_with_transport(Some("device:T1493-private".into()), Some(Transport::Usb));
    let config = CaptureConfig {
        helper_path: std::env::var_os("BLENT_T1493_HELPER")
            .expect("explicit read-only helper path")
            .into(),
        ..Default::default()
    };
    let scope = blent::native_scope::Scope::default();
    let mut observations = Vec::new();
    for iteration in 0..10 {
        let started = std::time::Instant::now();
        let cache = Cache::open(&config, &snapshot, &attachment, &scope)
            .await
            .unwrap();
        let open_us = started.elapsed().as_micros();
        if iteration == 0 {
            cache.save(now(), &candidate).unwrap();
        }
        let selection = std::time::Instant::now();
        assert!(cache.load(now(), &snapshot).unwrap().cached);
        observations.push(serde_json::json!({"iteration":iteration,"open_us":open_us,"load_us":selection.elapsed().as_micros()}));
    }
    println!(
        "T1493_MEASURE {}",
        serde_json::json!({"observations":observations,"components":context::timing::observe(&config, &scope),"executable_bytes":std::env::current_exe().unwrap().metadata().unwrap().len(),"helper_bytes":config.helper_path.metadata().unwrap().len()})
    );
}

#[test]
fn t714_recalibration_generation_invalidates_without_changing_manual_preference() {
    let (snapshot, _) = setup();
    let mut base = CaptureConfig::default();
    let identity = ("tablet".into(), "usb");
    let before = context::fingerprint(&identity, "host", &snapshot, &base).unwrap();
    base.calibration_generation = 1;
    assert_ne!(
        context::fingerprint(&identity, "host", &snapshot, &base).unwrap(),
        before
    );
    let mut manual = snapshot;
    manual.encoder = "h264_vaapi_baseline".into();
    assert!(context::fingerprint(&identity, "host", &manual, &base).is_none());
}

#[test]
fn t714_tuned_fast_path_rejects_corrupt_measurements_and_incompatible_decoders() {
    let dir = tempfile::tempdir().unwrap();
    let cache = store(dir.path().join("cache"));
    let (snapshot, row) = setup();
    cache.save(100, &row).unwrap();
    let original: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&cache.path).unwrap()).unwrap();
    for field in [
        "fps",
        "workers_requested",
        "encoder",
        "stream",
        "quality_db",
        "first_us",
        "p95_us",
    ] {
        for value in [
            serde_json::json!(-1),
            serde_json::json!(u64::MAX),
            serde_json::json!("invalid"),
            serde_json::Value::Null,
        ] {
            let mut corrupt = original.clone();
            corrupt["measurement"][field] = value;
            std::fs::write(&cache.path, serde_json::to_vec(&corrupt).unwrap()).unwrap();
            assert!(cache.load(100, &snapshot).is_none(), "T714: {field}");
        }
    }
    cache.save(100, &row).unwrap();
    let mut incompatible = snapshot;
    incompatible.decoders.as_mut().unwrap().details.clear();
    assert!(cache.load(100, &incompatible).is_none());
}

#[test]
fn t714_historical_worker_bounds_reject_unknown_out_of_range_counts() {
    let dir = tempfile::tempdir().unwrap();
    let cache = store(dir.path().join("cache"));
    let (_, mut row) = setup();
    for count in [0, 129, u32::MAX] {
        row.measurement.workers_effective = Some(count);
        assert!(cache.save(100, &row).is_err());
    }
    for count in [1, 128] {
        row.measurement.workers_effective = Some(count);
        cache.save(100, &row).unwrap();
    }
}

#[test]
fn t727_gpu_policy_changes_invalidate_saved_candidates() {
    let (snapshot, _) = setup();
    let identity = ("tablet".to_string(), "usb");
    let mut base = CaptureConfig::default();
    let automatic = context::fingerprint(&identity, "host", &snapshot, &base).unwrap();
    base.gpu_policy = blent_config::gpu::Policy::Pinned(blent_config::encoding::Backend::Vaapi);
    let pinned = context::fingerprint(&identity, "host", &snapshot, &base).unwrap();
    assert_ne!(automatic, pinned);
    base.gpu_policy = blent_config::gpu::Policy::Software;
    assert_ne!(
        context::fingerprint(&identity, "host", &snapshot, &base).unwrap(),
        pinned
    );
}

#[derive(Default)]
struct NativeReport(std::sync::Mutex<Vec<blent_config::retirement::Completion>>);
impl blent::capture_contract::NativeRetirement for NativeReport {
    fn retain(&self, proof: blent_config::retirement::Completion) {
        self.0.lock().unwrap().push(proof);
    }
}
#[tokio::test]
async fn t1032_cache_creation_and_persistence_report_original_creators() {
    let report = std::sync::Arc::new(NativeReport::default());
    let scope = blent::native_scope::Scope::new(Some(report.clone()));
    let (snapshot, row) = setup();
    let (tx, _) = tokio::sync::watch::channel(snapshot.clone());
    let attachment = Attachment::new(tx);
    attachment.begin_with_transport(Some("device:T1032-tablet".into()), Some(Transport::Usb));
    let config = CaptureConfig {
        helper_path: std::env::current_exe().unwrap(),
        ..Default::default()
    };
    let cache = Cache::open(&config, &snapshot, &attachment, &scope)
        .await
        .unwrap();
    let created = report.0.lock().unwrap().len();
    let directory = tempfile::tempdir().unwrap();
    let mut cache = std::sync::Arc::try_unwrap(cache).ok().unwrap();
    cache.path = directory.path().join("cache.json");
    let cache = std::sync::Arc::new(cache);
    cache.remember(&row).await;
    assert!(cache.path.exists());
    let originals = report.0.lock().unwrap().clone();
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while originals.iter().any(|proof| !proof.is_complete()) {
            tokio::time::sleep(std::time::Duration::from_millis(1)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        created, 3,
        "T1032 cache lost original creator or command proofs"
    );
    assert_eq!(
        originals.len(),
        4,
        "T1032 cache persistence lost original creator"
    );
}

#[test]
fn t1195_terminal_recalibration_never_reuses_initial_durable_record() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tuned.json");
    let (snapshot, row) = setup();
    let mut base = CaptureConfig::default();
    let identity = ("tablet".into(), "usb");
    let initial = context::fingerprint(&identity, "host", &snapshot, &base).unwrap();
    let mut old = store(path.clone());
    old.fingerprint = initial.clone();
    old.save(100, &row).unwrap();
    let mut config = blent_config::FileConfig {
        calibration_generation: u32::MAX - 1,
        ..Default::default()
    };
    assert!(config.request_recalibration());
    base.calibration_generation = config.calibration_generation;
    let terminal = context::fingerprint(&identity, "host", &snapshot, &base).unwrap();
    assert_ne!(terminal, initial);
    let mut current = store(path);
    current.fingerprint = terminal.clone();
    for _ in 0..3 {
        assert!(!config.request_recalibration());
        base.calibration_generation = config.calibration_generation;
        assert_eq!(
            context::fingerprint(&identity, "host", &snapshot, &base).unwrap(),
            terminal
        );
        assert!(
            current.load(100, &snapshot).is_none(),
            "T1195 stale record reused"
        );
    }
    current.save(100, &row).unwrap();
    assert!(current.load(100, &snapshot).is_some());
    assert!(old.load(100, &snapshot).is_none());
}

#[test]
fn t1187_terminal_snapshot_cannot_prepare_a_durable_profile_context() {
    let (mut snapshot, _) = setup();
    let base = CaptureConfig::default();
    let identity = ("terminal-tablet".into(), "usb");
    snapshot.decoder_epoch = u64::MAX - 1;
    assert!(context::fingerprint(&identity, "host", &snapshot, &base).is_some());
    snapshot.decoder_epoch = u64::MAX;
    assert!(context::fingerprint(&identity, "host", &snapshot, &base).is_none());
}

#[test]
fn t1490_cache_writes_bound_superseded_records_and_keep_current() {
    if isolated_capacity_update("t1490_cache_writes_bound_superseded_records_and_keep_current") {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let (snapshot, row) = setup();
    let unrelated = root.path().join("keep.txt");
    std::fs::write(&unrelated, b"external").unwrap();
    for index in 0..65 {
        let fingerprint = format!("{index:064x}");
        let mut cache = store(root.path().join(format!("{fingerprint}.json")));
        cache.fingerprint = fingerprint;
        cache.save(100 + index, &row).unwrap();
        assert!(cache.load(100 + index, &snapshot).is_some());
    }
    let count = std::fs::read_dir(root.path())
        .unwrap()
        .filter_map(Result::ok)
        .filter(|entry| {
            entry
                .path()
                .extension()
                .is_some_and(|extension| extension == "json")
        })
        .count();
    assert_eq!(count, 64, "T1490 superseded cache records accumulate");
    assert_eq!(std::fs::read(&unrelated).unwrap(), b"external");
    assert!(root.path().join(format!("{:064x}.json", 64)).is_file());
}

fn isolated_capacity_update(name: &str) -> bool {
    if std::env::var_os("BLENT_T1490_CONFIG").is_some() {
        return false;
    }
    let root = tempfile::tempdir().unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .arg("--exact")
        .arg(format!("selection::worker::cache::tests::{name}"))
        .arg("--nocapture")
        .env("BLENT_T1490_CONFIG", "1")
        .env("XDG_CONFIG_HOME", root.path())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    true
}

#[test]
fn t1490_existing_cache_uses_new_capacity_on_its_next_write() {
    if isolated_capacity_update("t1490_existing_cache_uses_new_capacity_on_its_next_write") {
        return;
    }
    let preferences = blent_config::storage::ConfigStore::default();
    preferences
        .update(|config| {
            config.tuning_cache_entries = 2;
            Ok(())
        })
        .unwrap();
    let directory = preferences.path().unwrap().with_file_name("tuned-profiles");
    let mut current = store(directory.join(format!("{:064x}.json", 0)));
    current.fingerprint = format!("{:064x}", 0);
    let (snapshot, row) = setup();
    current.save(100, &row).unwrap();
    for index in 1..3 {
        let mut cache = store(directory.join(format!("{index:064x}.json")));
        cache.fingerprint = format!("{index:064x}");
        cache.save(100 + index, &row).unwrap();
    }
    preferences
        .update(|config| {
            config.tuning_cache_entries = 1;
            Ok(())
        })
        .unwrap();
    current.save(104, &row).unwrap();
    assert!(current.load(104, &snapshot).is_some());
    assert_eq!(
        std::fs::read_dir(directory)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry
                .path()
                .extension()
                .is_some_and(|extension| extension == "json"))
            .count(),
        1
    );
}

#[test]
fn t2449_contended_rejection_is_visible_to_a_new_reader() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("winner");
    let (snapshot, row) = setup();
    let failed = store(path.clone());
    failed.save(100, &row).unwrap();
    let lock = retention::Transaction::open(dir.path()).unwrap();
    let bytes = std::fs::read(&path).unwrap();
    failed.invalidate();
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    drop(lock);
    let next = store(path.clone());
    assert!(
        next.load(100, &snapshot).is_none(),
        "T2449 reused failed winner"
    );
    next.save(100, &row).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    failed.invalidate();
    assert!(next.load(100, &snapshot).is_some());
}

#[test]
fn t2449_unlink_failure_quarantines_only_the_pinned_inode() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("winner");
    let (snapshot, row) = setup();
    let failed = store(path.clone());
    failed.save(100, &row).unwrap();
    assert!(failed.load(100, &snapshot).is_some());
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o500)).unwrap();
    failed.invalidate();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let next = store(path);
    assert!(
        next.load(100, &snapshot).is_none(),
        "T2449 reused after unlink failure"
    );
    next.save(100, &row).unwrap();
    assert!(next.load(100, &snapshot).is_some());
}

#[test]
fn t2449_double_failure_keeps_one_pin_until_invalidation_can_retry() {
    use std::os::unix::fs::OpenOptionsExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("winner");
    let (snapshot, row) = setup();
    let failed = store(path.clone());
    failed.save(100, &row).unwrap();
    // O_PATH still pins the inode and supports fstat, but cannot set xattrs.
    let pin = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_PATH)
        .open(&path)
        .unwrap();
    assert!(!quarantine::eligible(&pin));
    failed.winner.lock().unwrap().as_mut().unwrap().file = pin;
    let lock = retention::Transaction::open(dir.path()).unwrap();
    failed.invalidate();
    assert!(failed.load(100, &snapshot).is_none());
    drop(lock);
    failed.invalidate();
    assert!(!path.exists());
    failed.save(100, &row).unwrap();
    assert!(failed.load(100, &snapshot).is_some());
}

#[test]
fn t2336_invalidation_never_removes_another_publication() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("winner");
    let (snapshot, row) = setup();
    let failed = store(path.clone());
    let latest = store(path.clone());
    latest.save(100, &row).unwrap();
    assert!(failed.load(100, &snapshot).is_some());
    latest.save(100, &row).unwrap();
    failed.invalidate();
    assert!(path.exists(), "a byte-identical newer winner must survive");
    assert!(failed.load(100, &snapshot).is_some());
    let transaction = retention::Transaction::open(dir.path()).unwrap();
    failed.invalidate();
    assert!(path.exists(), "invalidation bypassed a publishing writer");
    let bytes = std::fs::read(&path).unwrap();
    transaction
        .publish(path.file_name().unwrap(), &bytes, 4)
        .unwrap();
    drop(transaction);
    failed.invalidate();
    assert!(path.exists());
    assert!(failed.load(100, &snapshot).is_some());
    failed.invalidate();
    assert!(!path.exists());
}
