//! T923: bounded status snapshots and atomic assignment publication.
use super::*;

struct LiveSnapshot {
    root: tempfile::TempDir,
    _child: snapshot_owner::Child,
    snapshot: SessionSnapshot,
}
impl LiveSnapshot {
    fn new() -> Self {
        let owner = snapshot_owner::Fixture::new();
        let child = owner.start(&[]);
        let snapshot = SessionSnapshot {
            owner: crate::process_stamped_file::ProcessStamp {
                pid: child.pid(),
                start_ticks: process_start(child.pid()).unwrap(),
            },
            value: session_ledger::Sessions {
                sessions: vec![session(0)],
            },
        };
        Self {
            root: owner.root,
            _child: child,
            snapshot,
        }
    }
    fn path(&self) -> PathBuf {
        self.root.path().join("sessions.json")
    }
    fn bytes(&self) -> Vec<u8> {
        serde_json::to_vec(&self.snapshot).unwrap()
    }
}
fn session(instance: u32) -> TabletSession {
    TabletSession {
        identity: crate::tablets::Identity::Adb(format!("tablet-{instance}")),
        instance,
        video_port: 19000,
        input_port: 19100,
    }
}

#[test]
fn t923_reader_rejects_oversized_valid_json_at_exact_byte_boundary() {
    let fixture = LiveSnapshot::new();
    for length in [65_535, 65_536, 65_537, 131_072] {
        let mut bytes = fixture.bytes();
        bytes.resize(length, b' ');
        std::fs::write(fixture.path(), bytes).unwrap();
        assert_eq!(
            load_sessions(&fixture.path()).is_some(),
            length <= 65_536,
            "T923 snapshot length {length}"
        );
    }
}

#[test]
fn t923_reader_rejects_duplicate_and_excessive_records() {
    let mut fixture = LiveSnapshot::new();
    for count in 2..=8 {
        fixture.snapshot.value.sessions = vec![session(0); count];
        std::fs::write(fixture.path(), fixture.bytes()).unwrap();
        assert!(
            load_sessions(&fixture.path()).is_none(),
            "T923 count {count}"
        );
    }
}

#[test]
fn t923_publisher_rejects_invalid_batches_without_changing_file_or_state() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("sessions.json");
    let mut ledger = SessionLedger::new(path.clone()).unwrap();
    let duplicate = session(0);
    ledger.update_views([duplicate.view()]).unwrap();
    let previous = std::fs::read(&path).unwrap();
    for count in 2..=8 {
        assert!(
            ledger
                .update_views(std::iter::repeat_n(duplicate.view(), count))
                .is_err(),
            "T923 count {count}"
        );
        assert_eq!(std::fs::read(&path).unwrap(), previous);
        assert_eq!(ledger.record.value.sessions, vec![session(0)]);
    }
}

#[test]
fn t923_failed_publication_preserves_original_state_and_allows_retry() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("sessions.json");
    let mut ledger = SessionLedger::new(path.clone()).unwrap();
    ledger.update_views([session(0).view()]).unwrap();
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    assert!(ledger.update_views([session(1).view()]).is_err());
    assert_eq!(ledger.record.value.sessions, vec![session(0)]);
    std::fs::remove_dir(&path).unwrap();
    ledger.update_views([session(1).view()]).unwrap();
    let snapshot: SessionSnapshot = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(snapshot.value.sessions, vec![session(1)]);
}

#[test]
fn t2712_borrowed_assignments_skip_equal_rows_and_retry_unpublished_changes() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("sessions.json");
    let mut ledger = SessionLedger::new(path.clone()).unwrap();
    let adb = session(0);
    let mut usb = session(2);
    usb.identity = crate::tablets::Identity::UsbPeer(
        crate::connection::pairing::PeerId::parse("ab".repeat(32)).unwrap(),
    );
    ledger.update_views([usb.view(), adb.view()]).unwrap();
    assert_eq!(ledger.record.value.sessions, [adb.clone(), usb.clone()]);

    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    ledger.update_views([adb.view(), usb.view()]).unwrap();
    assert!(ledger
        .update_views([adb.view(), adb.view()])
        .unwrap_err()
        .to_string()
        .contains("duplicate display instance"));
    assert!(ledger
        .update_views([adb.view(); 5])
        .unwrap_err()
        .to_string()
        .contains("too many display assignments"));

    let mut changed = usb.clone();
    changed.video_port += 1;
    assert!(ledger.update_views([adb.view(), changed.view()]).is_err());
    assert_eq!(ledger.record.value.sessions, [adb.clone(), usb]);
    std::fs::remove_dir(&path).unwrap();

    ledger.update_views([changed.view(), adb.view()]).unwrap();
    let snapshot: SessionSnapshot = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(snapshot.value.sessions, [adb, changed.clone()]);
    ledger.update_views([changed.view()]).unwrap();
    assert_eq!(ledger.record.value.sessions, [changed]);
}

#[test]
fn t923_reader_rejects_truncation_corruption_and_stale_owners() {
    let mut fixture = LiveSnapshot::new();
    let bytes = fixture.bytes();
    for length in 0..bytes.len() {
        std::fs::write(fixture.path(), &bytes[..length]).unwrap();
        assert!(
            load_sessions(&fixture.path()).is_none(),
            "T923 prefix {length}"
        );
    }
    for malformed in [b"null".as_slice(), b"{}", b"[]", b"\xff", b"{}{}"] {
        std::fs::write(fixture.path(), malformed).unwrap();
        assert!(load_sessions(&fixture.path()).is_none());
    }
    fixture.snapshot.owner.start_ticks += 1;
    std::fs::write(fixture.path(), fixture.bytes()).unwrap();
    assert!(load_sessions(&fixture.path()).is_none());
}

#[test]
fn t923_unique_sparse_and_full_batches_round_trip_in_slot_order() {
    let fixture = LiveSnapshot::new();
    let mut ledger = SessionLedger::new(fixture.path()).unwrap();
    for mask in 0u32..16 {
        let mut sessions: Vec<_> = (0..4)
            .filter(|slot| mask & (1 << slot) != 0)
            .map(session)
            .collect();
        sessions.reverse();
        ledger
            .update_views(sessions.iter().map(TabletSession::view))
            .unwrap();
        sessions.reverse();
        assert_eq!(ledger.record.value.sessions, sessions);
        // The publisher belongs to this test process; load only after assigning
        // the independently live fixture's PID/start-time owner.
        let mut snapshot: SessionSnapshot =
            serde_json::from_slice(&std::fs::read(fixture.path()).unwrap()).unwrap();
        snapshot.owner = fixture.snapshot.owner;
        std::fs::write(fixture.path(), serde_json::to_vec(&snapshot).unwrap()).unwrap();
        assert_eq!(load_sessions(&fixture.path()), Some(sessions));
    }
}

#[test]
fn t923_reader_and_publisher_reject_invalid_slots_and_ports() {
    let fixture = LiveSnapshot::new();
    let mut ledger = SessionLedger::new(fixture.path()).unwrap();
    for instance in [4, 5, 255, u32::MAX] {
        assert!(ledger.update_views([session(instance).view()]).is_err());
    }
    for (video, input) in [(0, 19100), (19000, 0), (19000, 19000)] {
        let mut invalid = session(0);
        invalid.video_port = video;
        invalid.input_port = input;
        assert!(ledger.update_views([invalid.view()]).is_err());
        let value = serde_json::json!({"pid": fixture.snapshot.owner.pid,
            "start_ticks": fixture.snapshot.owner.start_ticks,
            "sessions": [{"serial": "tablet", "instance": 0,
                "video_port": video, "input_port": input}]});
        std::fs::write(fixture.path(), serde_json::to_vec(&value).unwrap()).unwrap();
        assert!(load_sessions(&fixture.path()).is_none());
    }
}

#[test]
fn t923_reader_rejects_fifth_record_before_decoding_its_fields() {
    let fixture = LiveSnapshot::new();
    let mut value: serde_json::Value = serde_json::from_slice(&fixture.bytes()).unwrap();
    let sessions = value["sessions"].as_array_mut().unwrap();
    sessions.clear();
    sessions.extend((0..4).map(|slot| serde_json::to_value(session(slot)).unwrap()));
    sessions.push(serde_json::json!({"not": "a display record"}));
    let error = serde_json::from_value::<SessionSnapshot>(value)
        .err()
        .unwrap();
    assert!(
        error.to_string().contains("invalid length 5"),
        "T923: {error}"
    );
}

#[test]
fn t923_reader_caps_actual_reads_and_handles_io_failure() {
    let root = tempfile::tempdir().unwrap();
    let oversized = root.path().join("oversized.json");
    std::fs::write(&oversized, vec![b' '; 65_537]).unwrap();
    assert!(
        crate::file_storage::read_regular_file_with_owner(&oversized, 65_536, unsafe {
            libc::geteuid()
        },)
        .is_err()
    );
    assert!(load_sessions(&PathBuf::from("/definitely-absent-t923")).is_none());
    assert!(load_sessions(root.path()).is_none());
}

#[test]
fn t923_malformed_snapshot_cannot_remove_another_publishers_file() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("sessions.json");
    let ledger = SessionLedger::new(path.clone()).unwrap();
    let oversized = vec![b' '; 65_537];
    std::fs::write(&path, &oversized).unwrap();
    drop(ledger);
    assert_eq!(std::fs::read(&path).unwrap(), oversized);
}

#[test]
fn t2772_snapshot_fixture_remains_a_live_named_owner() {
    let fixture = LiveSnapshot::new();
    std::thread::sleep(std::time::Duration::from_millis(50));
    assert!(crate::daemon_is_running(fixture.snapshot.owner.pid));
    let owner = snapshot_owner::Fixture::new();
    let other = owner.start_named("unrelated", &[]);
    assert!(!crate::daemon_is_running(other.pid()));
}
