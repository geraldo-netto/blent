//! T2499: offline USB transports are reset after a delay, then with capped backoff.
use super::*;

fn serials(list: &[&str]) -> Vec<String> {
    list.iter().map(|serial| (*serial).to_owned()).collect()
}

#[test]
fn t2499_first_reset_waits_for_the_configured_delay() {
    let start = Instant::now();
    let mut recovery = Recovery::new(30);
    recovery.observe(&serials(&["USB"]), start);
    assert_eq!(recovery.take_due(start + Duration::from_secs(29)), None);
    assert_eq!(
        recovery.take_due(start + Duration::from_secs(30)),
        Some(("USB".into(), 1))
    );
    assert_eq!(recovery.take_due(start + Duration::from_secs(30)), None);
}

#[test]
fn t2499_retries_double_until_the_cap_while_offline() {
    let mut now = Instant::now();
    let mut recovery = Recovery::new(30);
    recovery.observe(&serials(&["USB"]), now);
    let mut gaps = Vec::new();
    let mut last = now;
    for attempt in 1..=8 {
        loop {
            now += Duration::from_secs(1);
            recovery.observe(&serials(&["USB"]), now);
            if let Some((serial, count)) = recovery.take_due(now) {
                assert_eq!((serial.as_str(), count), ("USB", attempt));
                break;
            }
        }
        gaps.push((now - last).as_secs());
        last = now;
    }
    assert_eq!(gaps, [30, 60, 120, 240, 480, 900, 900, 900]);
}

#[test]
fn t2499_recovered_or_absent_transports_restart_the_delay() {
    let start = Instant::now();
    let mut recovery = Recovery::new(10);
    recovery.observe(&serials(&["USB"]), start);
    assert!(recovery.take_due(start + Duration::from_secs(10)).is_some());
    recovery.observe(&[], start + Duration::from_secs(11));
    assert_eq!(recovery.take_due(start + Duration::from_secs(60)), None);
    recovery.observe(&serials(&["USB"]), start + Duration::from_secs(61));
    assert_eq!(recovery.take_due(start + Duration::from_secs(70)), None);
    assert_eq!(
        recovery.take_due(start + Duration::from_secs(71)),
        Some(("USB".into(), 1))
    );
}

#[test]
fn t2499_network_transports_and_disabled_recovery_never_reset() {
    let start = Instant::now();
    let later = start + Duration::from_secs(MAX_DELAY_SECONDS.into());
    let mut recovery = Recovery::new(1);
    recovery.observe(
        &serials(&["192.0.2.1:5555", "adb-x._adb-tls-connect._tcp"]),
        start,
    );
    assert_eq!(recovery.take_due(later), None);
    let mut disabled = Recovery::new(0);
    disabled.observe(&serials(&["USB"]), start);
    assert_eq!(disabled.take_due(later), None);
}

#[test]
fn t2499_delay_boundaries_are_clamped() {
    let start = Instant::now();
    for (configured, effective) in [
        (1, 1),
        (MAX_DELAY_SECONDS, MAX_DELAY_SECONDS),
        (MAX_DELAY_SECONDS + 1, MAX_DELAY_SECONDS),
        (u32::MAX, MAX_DELAY_SECONDS),
    ] {
        let mut recovery = Recovery::new(configured);
        recovery.observe(&serials(&["USB"]), start);
        let due = start + Duration::from_secs(effective.into());
        assert_eq!(recovery.take_due(due - Duration::from_millis(1)), None);
        assert!(recovery.take_due(due).is_some(), "{configured}");
        // Retries double; a delay longer than MAX_RETRY is its own cap.
        let cap = u64::from(effective).max(MAX_RETRY.as_secs());
        let next = due + Duration::from_secs((2 * u64::from(effective)).min(cap));
        assert_eq!(recovery.take_due(next - Duration::from_millis(1)), None);
        assert!(recovery.take_due(next).is_some(), "{configured}");
    }
}

#[test]
fn t2499_several_due_transports_are_taken_one_at_a_time() {
    let start = Instant::now();
    let mut recovery = Recovery::new(5);
    recovery.observe(&serials(&["B", "A"]), start);
    let due = start + Duration::from_secs(5);
    assert_eq!(recovery.take_due(due), Some(("A".into(), 1)));
    assert_eq!(recovery.take_due(due), Some(("B".into(), 1)));
    assert_eq!(recovery.take_due(due), None);
}
