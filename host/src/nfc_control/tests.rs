//! T1668: one-shot controller admission, Stop and completion ownership.
use super::*;
use blent_config::nfc::{Record, Status, Tag, Tnf, NDEF_TECHNOLOGY};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

fn wait(condition: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(3);
    while !condition() {
        assert!(Instant::now() < end, "T1668 bounded controller wait");
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn read() -> Outcome {
    let record = Record::new(Tnf::WellKnown, b"T".to_vec(), vec![], b"\x02enhi".to_vec());
    Outcome::Read(Tag::new(vec![1], NDEF_TECHNOLOGY, vec![record.unwrap()]).unwrap())
}

fn pool() -> crate::control_workers::WorkerPool {
    crate::control_workers::WorkerPool::new(1).unwrap()
}

#[test]
fn t1668_one_shot_read_finishes_once_and_releases_admission() {
    let runs = Arc::new(AtomicUsize::new(0));
    let counted = runs.clone();
    let controller = Controller::with_pool(pool(), move |profile, _, report: Report| {
        counted.fetch_add(1, Ordering::SeqCst);
        async move {
            assert_eq!(profile.serial.as_deref(), Some("selected-tablet"));
            report.update(NfcState::Waiting, "waiting");
            Ok(Some(read()))
        }
    })
    .unwrap();
    assert_eq!(controller.status().detail, "Ready");
    let profile = NfcProfile {
        serial: Some("selected-tablet".into()),
        ..NfcProfile::default()
    };
    for completion in 1..=2 {
        let start = controller.start(profile.clone()).unwrap();
        wait(|| controller.status().completion == completion);
        let status = controller.status();
        assert_eq!(status.state, NfcState::Finished);
        assert_eq!(status.detail, "Read 1 record.");
        assert_eq!(status.outcome.as_deref(), Some(&read()));
        assert_eq!(
            start.outcome(),
            blent_config::media_start::Outcome::Acknowledged
        );
    }
    assert_eq!(
        runs.load(Ordering::SeqCst),
        2,
        "T1668 completion replayed a read"
    );
    controller.stop();
    wait(|| controller.start(profile.clone()).is_ok());
}

#[test]
fn t1668_stop_cancels_a_pending_read_without_an_outcome() {
    let controller = Controller::with_pool(pool(), |_, mut stop, report: Report| async move {
        report.update(NfcState::Waiting, "waiting");
        crate::camera_control::cancelled(&mut stop).await;
        Ok(None)
    })
    .unwrap();
    controller.start(NfcProfile::default()).unwrap();
    wait(|| controller.status().state == NfcState::Waiting);
    assert!(
        controller.start(NfcProfile::default()).is_err(),
        "T1668 second read admitted while active"
    );
    controller.stop();
    wait(|| controller.status().state == NfcState::Idle);
    let status = controller.status();
    assert_eq!((status.detail.as_str(), status.completion), ("Stopped", 0));
    assert!(status.outcome.is_none());
    wait(|| controller.start(NfcProfile::default()).is_ok());
}

fn simulated_outcome(mode: usize) -> Result<Option<Outcome>> {
    match mode {
        0 => Err(anyhow::anyhow!("adb unavailable")),
        1 => Ok(Some(Outcome::refused(Status::Disabled)?)),
        _ => panic!("T1668 backend panic"),
    }
}

#[test]
fn t1668_failures_and_refusals_are_explicit_and_release_admission() {
    let mode = Arc::new(AtomicUsize::new(0));
    let selected = mode.clone();
    let controller = Controller::with_pool(pool(), move |_, _, _| {
        let mode = selected.load(Ordering::SeqCst);
        async move { simulated_outcome(mode) }
    })
    .unwrap();
    controller.start(NfcProfile::default()).unwrap();
    wait(|| controller.status().state == NfcState::Failed);
    assert_eq!(controller.status().detail, "adb unavailable");
    assert_eq!(controller.status().completion, 0);
    mode.store(1, Ordering::SeqCst);
    wait(|| controller.start(NfcProfile::default()).is_ok());
    wait(|| controller.status().state == NfcState::Finished);
    assert!(controller.status().detail.contains("NFC is off"));
    mode.store(2, Ordering::SeqCst);
    wait(|| controller.start(NfcProfile::default()).is_ok());
    wait(|| controller.status().state == NfcState::Failed);
    assert!(controller.status().outcome.is_none());
}

#[test]
fn t1668_invalid_profiles_are_rejected_before_admission() {
    let (commands, receiver) = watch::channel(None);
    let (_status, status) = watch::channel(NfcStatus::default());
    let controller = Controller {
        commands: Some(commands),
        status,
        worker: None,
        admitted: Arc::new(Mutex::new(false)),
    };
    for profile in [
        NfcProfile {
            wait_seconds: 121,
            ..NfcProfile::default()
        },
        NfcProfile {
            serial: Some("tablet".into()),
            usb_peer: Some("a".repeat(64)),
            ..NfcProfile::default()
        },
    ] {
        assert!(controller.start(profile).is_err());
    }
    assert!(receiver.borrow().is_none());
    assert!(!*controller.admitted.lock().unwrap());
}

#[test]
fn t1668_stop_before_observation_rejects_start_and_releases_admission() {
    let (commands, receiver) = watch::channel(None);
    let admitted = Mutex::new(true);
    let (request, start) = Request::new(NfcProfile::default());
    commands.send_replace(Some(request));
    commands.send_replace(None);
    idle(&receiver, &admitted);
    assert!(!*admitted.lock().unwrap());
    assert_eq!(
        start.outcome(),
        blent_config::media_start::Outcome::Rejected
    );
    let (request, _start) = Request::new(NfcProfile::default());
    commands.send_replace(Some(request));
    let admitted = Mutex::new(true);
    idle(&receiver, &admitted);
    assert!(*admitted.lock().unwrap(), "T1668 released a newer Start");
}

#[test]
fn t1668_completion_waits_for_retained_native_cleanup_and_capacity() {
    let native = blent_config::retirement::Pool::new(2).unwrap();
    let owner = native.reserve().unwrap();
    let report = Report::new(watch::channel(NfcStatus::default()).0);
    report.reserve_native().unwrap().bind(owner.completion());
    let second = native.reserve().unwrap();
    assert!(
        report.reserve_native().is_err(),
        "T1668 replaced live proof"
    );
    assert!(!report.native_retired());
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let waiting = report.clone();
    let released = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(50));
        drop(owner);
    });
    runtime.block_on(waiting.wait_native());
    assert_eq!(report.status().state, NfcState::Stopping);
    assert!(report.native_retired());
    report.reserve_native().unwrap().bind(second.completion());
    released.join().unwrap();
}

#[test]
fn t1668_close_returns_the_original_worker_fence() {
    let controller = Controller::with_pool(pool(), |_, _, _| async { Ok(None) }).unwrap();
    let fence = Box::new(controller).close();
    let end = Instant::now() + Duration::from_secs(3);
    while !fence.is_complete() {
        assert!(
            Instant::now() < end,
            "T1668 controller worker did not retire"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    let controller = Controller::new(|_, _, _| async { Ok(None) }).unwrap();
    drop(controller.shutdown());
}
