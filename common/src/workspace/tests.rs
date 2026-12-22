use super::*;

#[test]
fn t1375_generic_labels_never_displace_available_descriptive_names() {
    for named_presence in [
        Presence::Unknown,
        Presence::Offline,
        Presence::Available,
        Presence::Connected,
    ] {
        for generic_presence in [
            Presence::Unknown,
            Presence::Offline,
            Presence::Available,
            Presence::Connected,
        ] {
            assert_named_merge(named_presence, generic_presence);
        }
    }
}

#[test]
fn t2590_only_the_exact_identity_label_is_generic_during_duplicate_merge() {
    let usb = crate::connection::pairing::PeerId::parse("ab".repeat(32)).unwrap();
    for identity in [id("adb-tablet"), Identity::UsbPeer(usb)] {
        let label = identity.label();
        let specific = format!("{label} Mini");
        let available = Device::new(identity.clone(), label, Presence::Connected, true).unwrap();
        let named = Device::new(identity, specific.clone(), Presence::Offline, false).unwrap();
        for observations in [[available.clone(), named.clone()], [named, available]] {
            let (catalog, result) = Catalog::from_devices(observations.into_iter().map(Ok));
            result.unwrap();
            assert_eq!(catalog.devices()[0].name(), specific);
            assert_eq!(catalog.devices()[0].presence(), Presence::Connected);
            assert!(catalog.devices()[0].display_assigned());
        }
    }
}

fn assert_named_merge(named_presence: Presence, generic_presence: Presence) {
    let identity =
        Identity::UsbPeer(crate::connection::pairing::PeerId::parse("ab".repeat(32)).unwrap());
    let named = Device::new(
        identity.clone(),
        "Zed Tablet (Maker)".into(),
        named_presence,
        false,
    )
    .unwrap();
    let generic = Device::new(identity.clone(), identity.label(), generic_presence, true).unwrap();
    for observations in [[named.clone(), generic.clone()], [generic, named]] {
        let mut catalog = Catalog::new(1).unwrap();
        for device in observations {
            catalog.insert(device).unwrap();
        }
        assert_eq!(catalog.devices()[0].name(), "Zed Tablet (Maker)", "T1375");
        assert_eq!(
            catalog.devices()[0].presence(),
            named_presence.max(generic_presence)
        );
        assert!(catalog.devices()[0].display_assigned());
        assert_eq!(catalog.devices()[0].identity(), &identity);
    }
}

fn id(value: &str) -> Identity {
    Identity::Adb(value.into())
}

#[test]
fn t1272_projection_exhausts_scope_capability_and_owner_states() {
    let selected = id("selected");
    let other = id("other");
    let states = [
        Activity::Unknown,
        Activity::Off,
        Activity::Starting,
        Activity::Waiting,
        Activity::InUse,
        Activity::Paused,
        Activity::Stopping,
        Activity::Failed,
    ];
    for supported in [false, true] {
        for state in states {
            for target in [None, Some(&selected), Some(&other)] {
                let view = project(
                    &selected,
                    supported,
                    Some(Observation {
                        target,
                        activity: state,
                    }),
                );
                let active = !matches!(state, Activity::Off | Activity::Failed);
                assert_eq!(view.can_stop(), active && target == Some(&selected));
                assert_eq!(view.can_start(), supported && !active);
                if active && target != Some(&selected) {
                    assert_eq!(view, ResourceView::Elsewhere(state));
                }
            }
        }
    }
}

#[test]
fn t2910_terminal_activity_requires_the_original_tablet() {
    let first = id("first");
    let second = id("second");
    for activity in [Activity::Off, Activity::Failed] {
        let owner = || {
            Some(Observation {
                target: Some(&first),
                activity,
            })
        };
        assert_eq!(project(&first, true, owner()), ResourceView::Here(activity));
        assert_eq!(project(&second, true, owner()), ResourceView::NotStarted);
        assert_eq!(project(&second, false, owner()), ResourceView::Unavailable);
    }
}

#[test]
fn t1272_no_owner_is_not_global_proof_that_a_resource_is_off() {
    assert_eq!(project(&id("one"), true, None), ResourceView::NotStarted);
    assert_eq!(project(&id("one"), false, None), ResourceView::Unavailable);
    assert!(!ResourceView::Unavailable.can_start());
    assert!(!ResourceView::NotStarted.can_stop());
}

#[test]
fn t1272_catalog_uses_identity_and_merges_only_current_evidence() {
    let mut catalog = Catalog::new(2).unwrap();
    catalog
        .insert(Device::new(id("one"), "Same name".into(), Presence::Unknown, true).unwrap())
        .unwrap();
    catalog
        .insert(Device::new(id("two"), "Same name".into(), Presence::Available, false).unwrap())
        .unwrap();
    catalog
        .insert(
            Device::new(
                id("one"),
                "Paired tablet".into(),
                Presence::Connected,
                false,
            )
            .unwrap(),
        )
        .unwrap();
    assert_eq!(catalog.devices().len(), 2);
    let device = &catalog.devices()[0];
    assert_eq!(device.identity(), &id("one"));
    assert_eq!(device.name(), "Paired tablet");
    assert_eq!(device.presence(), Presence::Connected);
    assert!(device.display_assigned());
    assert!(catalog
        .insert(Device::new(id("three"), "Third".into(), Presence::Unknown, false).unwrap())
        .is_err());
    assert_eq!(catalog.into_devices().len(), 2);
    assert!(Catalog::new(2).unwrap().devices().is_empty());
}

#[test]
fn t1272_device_validation_rejects_boundaries_and_control_characters() {
    for length in [0, 1, 1023, 1024, 1025] {
        let identity = id(&"x".repeat(length));
        assert_eq!(
            Device::new(identity, "Tablet".into(), Presence::Available, false).is_ok(),
            (1..=1024).contains(&length)
        );
        assert_eq!(
            Device::new(id("valid"), "x".repeat(length), Presence::Unknown, false).is_ok(),
            length <= 1024
        );
    }
    for code in 0u8..=127 {
        let text = format!("tablet{}", char::from(code));
        let valid = !char::from(code).is_control();
        assert_eq!(
            Device::new(id(&text), "Tablet".into(), Presence::Unknown, false).is_ok(),
            valid
        );
        assert_eq!(
            Device::new(id("valid"), text, Presence::Unknown, false).is_ok(),
            valid
        );
    }
    for capacity in [0, 1, 64, 1024, 1025, usize::MAX] {
        assert_eq!(
            Catalog::new(capacity).is_ok(),
            (1..=1024).contains(&capacity)
        );
    }
}

#[test]
fn t1272_labels_and_merge_order_do_not_change_identity_or_evidence() {
    let peer = crate::connection::pairing::PeerId::parse("ab".repeat(32)).unwrap();
    let device = Device::new(
        Identity::UsbPeer(peer.clone()),
        String::new(),
        Presence::Connected,
        false,
    )
    .unwrap();
    assert_eq!(device.name(), "USB tablet (abababababab)");
    assert_eq!(device.identity(), &Identity::UsbPeer(peer));
    let observations = [
        Device::new(id("one"), "Zulu".into(), Presence::Connected, false).unwrap(),
        Device::new(id("one"), "Alpha".into(), Presence::Connected, true).unwrap(),
        Device::new(id("one"), "Earlier".into(), Presence::Available, false).unwrap(),
    ];
    let mut forward = Catalog::new(1).unwrap();
    let mut reverse = Catalog::new(1).unwrap();
    for device in observations.iter().cloned() {
        forward.insert(device).unwrap();
    }
    for device in observations.into_iter().rev() {
        reverse.insert(device).unwrap();
    }
    assert_eq!(forward.devices(), reverse.devices());
    assert_eq!(forward.devices()[0].name(), "Alpha");
}
