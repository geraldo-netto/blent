use super::*;

fn snapshot() -> Snapshot {
    Snapshot {
        owner: "a".repeat(64),
        assignments: vec![Assignment {
            target: Identity::Adb("tablet".into()),
            lease: Lease {
                slot: 0,
                generation: 1,
            },
            phase: Phase::Assigned,
        }],
    }
}

#[test]
fn t1272_display_contract_round_trips_without_backend_types() {
    let mut snapshot = snapshot();
    snapshot.assignments.push(Assignment {
        target: Identity::UsbPeer(
            crate::connection::pairing::PeerId::parse("b".repeat(64)).unwrap(),
        ),
        lease: Lease {
            slot: 1,
            generation: 2,
        },
        phase: Phase::Stopping,
    });
    snapshot.validate().unwrap();
    let bytes = serde_json::to_vec(&snapshot).unwrap();
    let decoded: Snapshot = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(snapshot, decoded);
    for assignment in &decoded.assignments {
        let wire = serde_json::to_value(&assignment.target).unwrap();
        assert_eq!(
            serde_json::from_value::<Identity>(wire).unwrap(),
            assignment.target
        );
    }
    Command::Inspect {}.validate().unwrap();
    for enabled in [false, true] {
        let command = Command::Set {
            owner: snapshot.owner.clone(),
            target: Identity::Adb("tablet".into()),
            enabled,
            expected: (!enabled).then_some(Lease {
                slot: 0,
                generation: 1,
            }),
        };
        command.validate().unwrap();
        let encoded = serde_json::to_vec(&command).unwrap();
        assert_eq!(
            serde_json::from_slice::<Command>(&encoded).unwrap(),
            command
        );
    }
}

#[test]
fn t1272_display_contract_rejects_malformed_and_stale_lease_shapes() {
    for slot in [0, 3, 4, u32::MAX] {
        for generation in [0, 1, u64::MAX] {
            assert_eq!(
                Lease { slot, generation }.validate().is_ok(),
                slot < 4 && generation != 0
            );
        }
    }
    for target in [
        Identity::Adb(String::new()),
        Identity::Adb("x".repeat(1025)),
        Identity::Adb("a\nb".into()),
    ] {
        assert!(target.validate().is_err());
        assert!(serde_json::to_string(&target).is_err());
    }
    for value in ["x".repeat(64), "b".repeat(63)] {
        assert!(serde_json::from_value::<Identity>(serde_json::json!({"peer":value})).is_err());
    }
    let valid = snapshot();
    for enabled in [false, true] {
        let command = Command::Set {
            owner: valid.owner.clone(),
            target: Identity::Adb("tablet".into()),
            enabled,
            expected: enabled.then_some(Lease {
                slot: 0,
                generation: 1,
            }),
        };
        assert!(command.validate().is_err());
    }
    assert!(serde_json::from_str::<Command>(r#"{"command":"inspect","unexpected":true}"#).is_err());
}

#[test]
fn t1272_display_snapshots_reject_ambiguous_targets_and_unbounded_inputs() {
    let original = snapshot();
    let mut duplicate = original.clone();
    duplicate.assignments.push(duplicate.assignments[0].clone());
    assert!(duplicate.validate().is_err());
    duplicate.assignments[1].target = Identity::Adb("other".into());
    assert!(duplicate.validate().is_err());
    let mut oversized = original.clone();
    oversized.assignments = vec![oversized.assignments[0].clone(); 5];
    assert!(oversized.validate().is_err());
    for length in [0, 63, 65, 1024] {
        let mut invalid = original.clone();
        invalid.owner = "a".repeat(length);
        assert!(invalid.validate().is_err());
        assert!(Command::Set {
            owner: invalid.owner,
            target: Identity::Adb("x".into()),
            enabled: true,
            expected: None
        }
        .validate()
        .is_err());
    }
}

#[test]
fn t2589_snapshot_validation_keeps_the_first_error() {
    for (serial, slot, generation, expected) in [
        ("tablet", 0, 0, "invalid display lease"),
        ("\n", 0, 1, "invalid ADB identity"),
        ("tablet", 0, 1, "duplicate display target"),
        ("tablet", 1, 1, "duplicate display target"),
        ("other", 0, 1, "duplicate display slot"),
    ] {
        let mut candidate = snapshot();
        candidate.assignments.push(Assignment {
            target: Identity::Adb(serial.into()),
            lease: Lease { slot, generation },
            phase: Phase::Starting,
        });
        assert_eq!(candidate.validate().unwrap_err().to_string(), expected);
    }
    let mut candidate = snapshot();
    let mut invalid = candidate.assignments[0].clone();
    invalid.lease.generation = 0;
    candidate.assignments = vec![invalid; 5];
    assert_eq!(
        candidate.validate().unwrap_err().to_string(),
        "display snapshot capacity exceeded"
    );
    candidate.owner.clear();
    assert_eq!(
        candidate.validate().unwrap_err().to_string(),
        "invalid display owner"
    );
}

#[test]
fn t2818_layout_request_is_bound_to_the_selected_target() {
    let assignment = snapshot().assignments.remove(0);
    let mut command = Command::Layout {
        owner: snapshot().owner,
        target: assignment.target.clone(),
        expected: assignment.lease,
        request: Some(crate::display_layout::Request {
            revision: 1,
            assignment: crate::display_layout::Assignment {
                tablet: assignment.target,
                generation: 2,
                output: 7,
            },
            placement: crate::display_layout::Placement {
                anchor: 1,
                edge: crate::Position::Left,
                offset: 1,
            },
        }),
    };
    command.validate().unwrap();
    let bytes = serde_json::to_vec(&command).unwrap();
    assert_eq!(command, serde_json::from_slice(&bytes).unwrap());
    if let Command::Layout { target, .. } = &mut command {
        *target = Identity::Adb("other".into());
    }
    assert!(command.validate().is_err());
}
