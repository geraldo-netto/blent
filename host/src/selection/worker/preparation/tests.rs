use super::super::cache::tests::{setup, store};
use super::*;
use crate::attachment::Attachment;
use std::sync::atomic::{AtomicUsize, Ordering};

struct FakeProbes {
    row: Candidate,
    calls: AtomicUsize,
}
impl Probes for FakeProbes {
    fn requested_workers(&self) -> u32 {
        0
    }
    fn scope(&self) -> blent::native_scope::Scope {
        Default::default()
    }
    async fn candidates(
        &self,
        _: &EncoderSettings,
        _: &blent::native_scope::Scope,
    ) -> Vec<Candidate> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let mut row = self.row.clone();
        row.measurement.workers_requested = 1;
        vec![row]
    }
}
fn acknowledge(
    latency: &LatencyTracker,
    snapshot: &EncoderSettings,
    row: &Candidate,
) -> Arc<crate::latency::EncoderEvidence> {
    let evidence = latency.encoder_started_with_decoder(
        &row.measurement.encoder,
        snapshot.selection_key().format,
        row.decoder.clone(),
    );
    for seq in 0..3 {
        latency.on_encoded_for(seq, &evidence);
        latency.on_rendered_from(
            seq,
            1000,
            row.decoder.as_ref().map(|d| d.receipt()).as_deref(),
        );
    }
    evidence
}

#[tokio::test(start_paused = true)]
async fn t480_reused_profile_failure_releases_admission_and_restarts_measurements() {
    let (snapshot, row) = setup();
    let dir = tempfile::tempdir().unwrap();
    let cache = Arc::new(store(dir.path().join("cache")));
    cache.save(cache::now(), &row).unwrap();
    let probes = FakeProbes {
        row: row.clone(),
        calls: AtomicUsize::new(0),
    };
    let feedback = Feedback::default();
    let (tx, mut updates) = watch::channel(snapshot.clone());
    let work = optimize_with(&probes, &tx, &snapshot, &feedback, Some(cache.clone()));
    let driver = async {
        drop(updates.wait_for(|s| s.selection.is_some()).await.unwrap());
        assert!(!tx.borrow().selection.as_ref().unwrap().verified);
        let evidence = acknowledge(&feedback.rendered, &snapshot, &row);
        drop(
            updates
                .wait_for(|s| s.selection.as_ref().is_some_and(|s| s.verified))
                .await
                .unwrap(),
        );
        assert!(
            ADMISSION.try_acquire().is_ok(),
            "T480: healthy cached profile monopolized probes"
        );
        assert!(tx
            .borrow()
            .selection
            .as_ref()
            .unwrap()
            .reason
            .contains("historical profile"));
        for seq in 3..6 {
            feedback.rendered.on_encoded_for(seq, &evidence);
        }
        drop(
            updates
                .wait_for(|s| {
                    s.selection
                        .as_ref()
                        .is_some_and(|s| s.reason.starts_with("Measuring"))
                })
                .await
                .unwrap(),
        );
    };
    tokio::time::timeout(Duration::from_secs(30), async {
        tokio::join!(work, driver);
    })
    .await
    .unwrap();
    assert_eq!(probes.calls.load(Ordering::SeqCst), 1); // T714: probes only after failure.
    assert!(cache.load(cache::now(), &snapshot).is_none());
    assert_eq!(tx.borrow().effective_encoder(), "libx264");
    assert!(!tx.borrow().selection.as_ref().unwrap().verified);
}

#[tokio::test(start_paused = true)]
async fn t480_failed_fresh_render_check_discards_cache_and_preserves_fallback() {
    let (snapshot, row) = setup();
    let dir = tempfile::tempdir().unwrap();
    let cache = Arc::new(store(dir.path().join("cache")));
    cache.save(cache::now(), &row).unwrap();
    let (tx, _) = watch::channel(snapshot.clone());
    let latency = LatencyTracker::new();
    assert!(cached(&tx, &snapshot, &latency, Some(&cache))
        .await
        .is_none());
    assert!(cache.load(cache::now(), &snapshot).is_none());
    assert!(!tx.borrow().selection.as_ref().unwrap().verified);
}

#[tokio::test(start_paused = true)]
async fn t480_interaction_cancels_calibration_without_claiming_success() {
    let (snapshot, row) = setup();
    let (tx, _) = watch::channel(snapshot.clone());
    let probes = FakeProbes {
        row,
        calls: AtomicUsize::new(0),
    };
    let feedback = Feedback::default();
    let work = optimize_with(&probes, &tx, &snapshot, &feedback, None);
    let driver = async {
        tokio::task::yield_now().await;
        feedback.interactions.record();
    };
    tokio::join!(work, driver);
    assert!(tx
        .borrow()
        .selection
        .as_ref()
        .unwrap()
        .reason
        .starts_with("Calibration interrupted"));
}

#[tokio::test(start_paused = true)]
async fn t480_empty_current_inventory_and_optional_save_failures_preserve_fallback() {
    let mut snapshot = super::super::tests::settings();
    snapshot.decoders.as_mut().unwrap().codecs.clear();
    snapshot.decoders.as_mut().unwrap().hardware.clear();
    let (tx, _) = watch::channel(snapshot.clone());
    let attachment = Attachment::new(tx.clone());
    optimize(
        &CaptureConfig::default(),
        &tx,
        &snapshot,
        &Feedback::default(),
        &attachment,
        &Default::default(),
    )
    .await;
    assert!(tx
        .borrow()
        .selection
        .as_ref()
        .unwrap()
        .reason
        .contains("Preserved fallback"));
    let dir = tempfile::tempdir().unwrap();
    let cache = Arc::new(store(dir.path().join("cache")));
    let (_, mut row) = setup();
    cache.remember(&row).await;
    assert!(cache.load(cache::now(), &setup().0).is_some());
    row.observation = None;
    cache.remember(&row).await;
    assert!(cache.load(cache::now(), &setup().0).is_some());
}

#[tokio::test(start_paused = true)]
async fn t714_tuned_start_verifies_rendering_without_probe_matrix() {
    let (snapshot, row) = setup();
    let dir = tempfile::tempdir().unwrap();
    let cache = Arc::new(store(dir.path().join("cache")));
    cache.save(cache::now(), &row).unwrap();
    let probes = FakeProbes {
        row: row.clone(),
        calls: AtomicUsize::new(0),
    };
    let feedback = Feedback::default();
    let (tx, mut updates) = watch::channel(snapshot.clone());
    let work = prepare(&probes, &tx, &snapshot, &feedback, Some(&cache));
    let driver = async {
        drop(updates.wait_for(|s| s.selection.is_some()).await.unwrap());
        acknowledge(&feedback.rendered, &snapshot, &row)
    };
    let (result, _evidence) = tokio::join!(work, driver);
    assert!(matches!(result, Some(Prepared::Cached(_))));
    assert_eq!(
        probes.calls.load(Ordering::SeqCst),
        0,
        "T714: tuned startup must skip the expensive probe matrix"
    );
}

#[tokio::test(start_paused = true)]
async fn t714_normal_retirement_preserves_tuned_profile_for_reconnect() {
    let (snapshot, row) = setup();
    let (tx, _) = watch::channel(snapshot.clone());
    let attachment = Attachment::new(tx);
    attachment.begin_with_transport(
        Some("device:T714-tablet".into()),
        Some(blent_config::adb::Transport::Usb),
    );
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cache");
    let cache = Arc::new(super::super::cache::tests::attached_store(
        path.clone(),
        attachment.lease(),
    ));
    cache.save(cache::now(), &row).unwrap();
    attachment.begin_with_transport(
        Some("device:T714-tablet".into()),
        Some(blent_config::adb::Transport::Usb),
    );
    watch_cached(
        &cache,
        &LatencyTracker::new(),
        &snapshot.selection_key(),
        &row,
    )
    .await;
    assert!(
        store(path).load(cache::now(), &snapshot).is_some(),
        "T714: normal attachment retirement erased durable tuning"
    );
}

#[tokio::test(start_paused = true)]
async fn t714_pending_and_terminal_states_follow_trial_outcomes() {
    let (snapshot, row) = setup();
    let key = snapshot.selection_key();
    let (tx, _) = watch::channel(snapshot);
    assert!(tx.borrow().calibrating());
    let result = choose(&tx, &key, "libx264", vec![row.clone()], |_| {
        assert!(tx.borrow().calibrating());
        std::future::ready(true)
    })
    .await;
    assert!(result.is_some());
    assert!(!tx.borrow().calibrating());
    choose(&tx, &key, "libx264", vec![row], |_| {
        std::future::ready(false)
    })
    .await;
    assert!(!tx.borrow().calibrating());
    assert!(!tx.borrow().selection.as_ref().unwrap().verified);
    publish(&tx, &key, "libx264", "Cancelled trial; restored fallback");
    assert!(!tx.borrow().calibrating());
    tx.send_modify(|s| s.clear_decoders());
    assert!(tx.borrow().calibrating());
    assert!(!publish(&tx, &key, "libx264", "retired"));
    assert!(tx.borrow().calibrating());
    tx.send_modify(|s| s.encoder = "libx264".into());
    assert!(!tx.borrow().calibrating());
}

#[tokio::test(start_paused = true)]
async fn t715_saved_profile_waits_for_native_encoder_start_without_recalibrating() {
    for delay in [0, 6, 13, 29] {
        let (snapshot, row) = setup();
        let dir = tempfile::tempdir().unwrap();
        let cache = Arc::new(store(dir.path().join("cache")));
        cache.save(cache::now(), &row).unwrap();
        let probes = FakeProbes {
            row: row.clone(),
            calls: AtomicUsize::new(0),
        };
        let feedback = Feedback::default();
        let (tx, mut updates) = watch::channel(snapshot.clone());
        let work = prepare(&probes, &tx, &snapshot, &feedback, Some(&cache));
        let driver = async {
            drop(updates.wait_for(|s| s.selection.is_some()).await.unwrap());
            tokio::time::sleep(Duration::from_secs(delay)).await;
            acknowledge(&feedback.rendered, &snapshot, &row)
        };
        let (result, _evidence) = tokio::join!(work, driver);
        assert!(
            matches!(result, Some(Prepared::Cached(_))),
            "T715: {delay}s native startup discarded a valid profile"
        );
        assert_eq!(probes.calls.load(Ordering::SeqCst), 0);
        assert!(cache.load(cache::now(), &snapshot).is_some());
        assert!(tx.borrow().selection.as_ref().unwrap().verified);
    }
}

struct HeldProbe {
    parent: blent::native_scope::Scope,
    cleanup: std::sync::Mutex<Option<ProbeCleanup>>,
    started: std::sync::Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
}
struct ProbeCleanup {
    entered: std::sync::mpsc::Sender<()>,
    release: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
}
impl Drop for ProbeCleanup {
    fn drop(&mut self) {
        let _ = self.entered.send(());
        let _ = self.release.lock().unwrap().recv();
    }
}
struct ReleaseProbe(std::sync::mpsc::Sender<()>);
impl Drop for ReleaseProbe {
    fn drop(&mut self) {
        let _ = self.0.send(());
    }
}
impl Probes for HeldProbe {
    fn requested_workers(&self) -> u32 {
        0
    }
    fn scope(&self) -> blent::native_scope::Scope {
        self.parent.clone()
    }
    async fn candidates(
        &self,
        _: &EncoderSettings,
        scope: &blent::native_scope::Scope,
    ) -> Vec<Candidate> {
        let mut command = tokio::process::Command::new("/bin/sleep");
        command.arg("60");
        let mut child = scope.spawn(&mut command).unwrap();
        child.keep_alive(self.cleanup.lock().unwrap().take().unwrap());
        self.started
            .lock()
            .unwrap()
            .take()
            .unwrap()
            .send(())
            .unwrap();
        let _child = child;
        std::future::pending().await
    }
}
#[tokio::test]
async fn t1033_preparation_cancellation_retains_original_global_probe_admission() {
    let (entered_tx, entered) = std::sync::mpsc::channel();
    let (release, held) = std::sync::mpsc::channel();
    let release = ReleaseProbe(release);
    let (started_tx, started) = tokio::sync::oneshot::channel();
    let probes = HeldProbe {
        parent: Default::default(),
        cleanup: std::sync::Mutex::new(Some(ProbeCleanup {
            entered: entered_tx,
            release: std::sync::Mutex::new(held),
        })),
        started: std::sync::Mutex::new(Some(started_tx)),
    };
    let snapshot = super::super::tests::settings();
    let (settings, _) = watch::channel(snapshot.clone());
    let work = tokio::spawn(async move {
        prepare(&probes, &settings, &snapshot, &Feedback::default(), None).await;
    });
    started.await.unwrap();
    work.abort();
    assert!(work.await.unwrap_err().is_cancelled());
    entered.recv_timeout(Duration::from_secs(5)).unwrap();
    let retained = ADMISSION.try_acquire().is_err();
    drop(release);
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if ADMISSION.try_acquire().is_ok() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .unwrap();
    assert!(
        retained,
        "T1033 preparation bypassed original native admission scope"
    );
}

struct DelayedAdmission {
    entered: tokio::sync::Notify,
    release: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
    progressed: std::sync::atomic::AtomicBool,
}

struct DelayedLease(Arc<DelayedAdmission>);
impl blent::capture_contract::ProfileLease for DelayedLease {
    fn identity(&self) -> Option<(String, &'static str)> {
        None
    }
    fn active(&self) -> bool {
        self.0.entered.notify_one();
        let progressed = self
            .0
            .release
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(2))
            .is_ok();
        self.0.progressed.store(progressed, Ordering::Release);
        false
    }
    fn retired(&self) -> blent::capture_contract::Signal<'_> {
        Box::pin(std::future::pending())
    }
}

#[tokio::test]
async fn t2337_slow_cache_admission_does_not_block_retirement_and_settings() {
    let dir = tempfile::tempdir().unwrap();
    let (release, held) = std::sync::mpsc::channel();
    let delayed = Arc::new(DelayedAdmission {
        entered: Default::default(),
        release: std::sync::Mutex::new(held),
        progressed: Default::default(),
    });
    let cache = Arc::new(super::super::cache::tests::attached_store(
        dir.path().join("cache"),
        DelayedLease(delayed.clone()),
    ));
    let (snapshot, _) = setup();
    let (tx, _) = watch::channel(snapshot.clone());
    let attachment = Attachment::new(tx.clone());
    let original = attachment.lease();
    let latency = LatencyTracker::new();
    let work = cached(&tx, &snapshot, &latency, Some(&cache));
    let controller = async {
        delayed.entered.notified().await;
        attachment.begin(Some("other".into()));
        assert!(!original.apply(|| {}));
        tx.send_modify(|current| current.encoder = "libx264".into());
        release.send(()).unwrap();
    };
    let (answer, ()) = tokio::join!(work, controller);
    assert!(answer.is_none());
    assert_eq!(tx.borrow().encoder, "libx264");
    assert!(delayed.progressed.load(Ordering::Acquire));
}

#[tokio::test(start_paused = true)]
async fn t2803_reuse_requires_new_render_receipts_then_monitors_health() {
    let (mut snapshot, row) = setup();
    snapshot.decoder_epoch = 7;
    let tracker = LatencyTracker::new();
    let evidence = acknowledge(&tracker, &snapshot, &row);
    let selected = Selected {
        workers: 0,
        key: snapshot.selection_key(),
        encoder: "libx264".into(),
        decoder: row.decoder.clone(),
        reason: String::new(),
        verified: true,
        calibrating: false,
    };
    evidence.remember_avc(&selected);
    assert!(!evidence.retry_avc(&snapshot));
    snapshot.decoder_epoch = 9;
    assert!(!evidence.retry_avc(&snapshot));
    snapshot.decoders.as_mut().unwrap().scope = Some("9".into());
    let (tx, _) = watch::channel(snapshot.clone());
    let mut work = Box::pin(retry_running(&tx, &snapshot, &tracker));
    assert!(futures_util::poll!(&mut work).is_pending());
    let receipt = row.decoder.unwrap().receipt();
    for seq in 3..7 {
        tracker.on_encoded_for(seq, &evidence);
        tracker.on_rendered_from(seq, 1000, if seq == 3 { None } else { Some(&receipt) });
        assert!(futures_util::poll!(&mut work).is_pending());
        let selection = tx.borrow().selection.clone().unwrap();
        assert_eq!(selection.verified, seq == 6);
        assert_eq!(selection.key.epoch, 9);
    }
    for seq in 7..10 {
        tracker.on_encoded_for(seq, &evidence);
    }
    tokio::time::timeout(Duration::from_secs(8), work)
        .await
        .unwrap();
    let fallback = tx.borrow().selection.clone().unwrap();
    assert!(!fallback.verified);
    assert!(fallback.decoder.is_none());
}
