use super::*;
use blent_config::commands::SyncCommandExt;

#[test]
fn t919_retiring_slot_waits_for_native_exit_in_isolated_process() {
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "monitor::retirement::tests::t919_blocked_native_fixture",
            "--nocapture",
        ])
        .env("BLENT_T919_FIXTURE", "1")
        .env("BLENT_SESSION_STOP_MS", "10")
        .env("BLENT_REAP_TIMEOUT_MS", "10")
        .output_timeout(Duration::from_secs(8))
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed; 0 failed"));
}
#[tokio::test]
async fn t919_blocked_native_fixture() {
    if std::env::var_os("BLENT_T919_FIXTURE").is_none() {
        return;
    }
    let mut state = super::super::tests::fixture();
    let (release, hold) = std::sync::mpsc::channel();
    let (started, entered) = tokio::sync::oneshot::channel();
    let admission = blent::session::Workers::reserve().unwrap();
    let capture = tokio::task::spawn_blocking(move || {
        started.send(()).unwrap();
        hold.recv_timeout(Duration::from_secs(4)).unwrap();
        Ok(())
    });
    entered.await.unwrap();
    let (stop, _) = watch::channel(false);
    let runtime = session::Runtime::from_workers(
        1,
        state.config.tablet.clone(),
        Default::default(),
        stop,
        blent::session::Workers::new(admission, capture, vec![]),
        (0, 0),
    );
    let completion = runtime.retirement.clone();
    state
        .slots
        .reserve(DisplayOwner::Adb("blocked".into()), 1)
        .unwrap();
    state.retire("blocked".into(), 1, Some(runtime), None);
    let early = tokio::time::timeout(Duration::from_millis(100), state.retiring.join_next()).await;
    let premature = early.is_ok();
    if let Ok(Some(Ok(retired))) = early {
        state.retired(retired);
    }
    let held = state.available_slot().is_none();
    assert!(!completion.is_complete());
    state
        .slots
        .reserve(DisplayOwner::Adb("sibling".into()), 0)
        .unwrap();
    state.retire("sibling".into(), 0, None, None);
    let sibling = tokio::time::timeout(Duration::from_secs(1), state.retiring.join_next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(sibling.0, "sibling");
    state.retired(sibling);
    release.send(()).unwrap();
    if !premature {
        let retired = tokio::time::timeout(Duration::from_secs(1), state.retiring.join_next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        state.retired(retired);
    }
    assert!(
        !premature,
        "T919 monitor freed slot before native capture exited"
    );
    assert!(held, "T919 retiring instance was reusable");
    assert!(completion.is_complete());
    assert_eq!(state.available_slot(), Some(1));
    state.stop().await;
}

#[tokio::test]
async fn t2683_failed_retirement_reports_exact_owner_without_refunding_it() {
    let mut state = super::super::tests::fixture();
    let owner = DisplayOwner::Adb("failed".into());
    let ticket = state.slots.reserve(owner.clone(), 1).unwrap();
    state.retire("failed".into(), 1, None, None);
    // No yield since spawn on this single-threaded executor.
    state.retiring.abort_all();
    let failed = state.retiring.join_next().await;
    assert!(matches!(&failed, Some(Err(error)) if error.is_cancelled()));
    state
        .slots
        .reserve(DisplayOwner::Adb("other".into()), 0)
        .unwrap();
    state.retire("other".into(), 0, None, None);
    apply_event(&mut state, Event::Retired(failed)).await;
    let (report, failure) = watch::channel(None);
    assert!(
        state.report_failure(&report),
        "T2683 silent retirement failure"
    );
    let message = failure.borrow().as_ref().unwrap().message.clone();
    assert!(
        message.contains("failed") && message.contains("slot 1"),
        "{message}"
    );
    let other = state.retiring.join_next().await;
    apply_event(&mut state, Event::Retired(other)).await;
    assert!(state.can_prepare("other"));
    assert!(!state.can_prepare("failed"));
    assert_eq!(state.slots.owner(ticket), Some(&owner));
    assert!(state
        .slots
        .reserve(DisplayOwner::Adb("new".into()), 1)
        .is_err());
    assert!(!state.retiring_slots.contains(&0));
    assert!(state.retiring_slots.contains(&1));
    state.stop().await;
}
