//! Bounded descriptive projection of one immutable, validated broker snapshot.
//! Connection IDs join names; only the authenticated peer supplies identity.
use blent_config::{
    connection::{
        control::{DeviceNames, State},
        control_view::{Limits, Link, Snapshot},
    },
    tablets::Identity,
    workspace::{Device, Presence},
};
use std::sync::Arc;

pub(super) fn project(snapshot: &Snapshot) -> Arc<[Device]> {
    let authenticated = snapshot
        .links()
        .iter()
        .filter(|(_, link)| link.state == State::Authenticated);
    // The snapshot admits at most MAX_LINKS ordered links. Descriptor borrows
    // last only until this projection has built its owned tablet entries.
    let mut names = [(0, None); Limits::MAX_LINKS];
    let mut count = 0;
    for (&connection, _) in authenticated.clone() {
        names[count].0 = connection;
        count += 1;
    }
    let names = &mut names[..count];
    resolve_names(
        names,
        snapshot
            .devices()
            .values()
            .filter_map(|device| device.connection.map(|id| (id, &device.names))),
    );
    authenticated
        .zip(names.iter())
        .filter_map(|((_, link), (_, names))| project_link(link, *names))
        .collect()
}

fn resolve_names<'a>(
    names: &mut [(u64, Option<&'a DeviceNames>)],
    devices: impl Iterator<Item = (u64, &'a DeviceNames)>,
) {
    let mut remaining = names.len();
    if remaining == 0 {
        return;
    }
    for (connection, descriptor) in devices {
        let Ok(index) = names.binary_search_by_key(&connection, |(id, _)| *id) else {
            continue;
        };
        let slot = &mut names[index].1;
        if slot.is_some() {
            continue;
        }
        *slot = Some(descriptor);
        remaining -= 1;
        if remaining == 0 {
            break;
        }
    }
}

fn project_link(link: &Link, names: Option<&DeviceNames>) -> Option<Device> {
    let identity = Identity::UsbPeer(link.ticket.as_ref()?.peer.clone());
    let name = names.map_or_else(String::new, label);
    Device::new(identity, name, Presence::Connected, false).ok()
}

// Each validated descriptor is at most 256 bytes; the result is at most 515.
fn label(names: &DeviceNames) -> String {
    match (names.model(), names.manufacturer()) {
        ("", "") => String::new(),
        (model, "") => model.to_owned(),
        ("", maker) => format!("USB tablet ({maker})"),
        (model, maker) => format!("{model} ({maker})"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn t2436_borrowed_lookup_keeps_first_match_and_missing_slots() {
        let first = DeviceNames::new("Maker".into(), "First".into()).unwrap();
        let second = DeviceNames::new("Maker".into(), "Second".into()).unwrap();
        let mut names = [(3, None), (6, None), (8, None)];
        resolve_names(
            &mut names,
            [(2, &first), (3, &first), (3, &second), (8, &second)].into_iter(),
        );
        assert_eq!(names, [(3, Some(&first)), (6, None), (8, Some(&second))]);
    }

    #[test]
    fn t1375_missing_descriptors_have_explicit_bounded_fallbacks() {
        for (model, maker, expected) in [
            ("", "", ""),
            ("Tablet", "", "Tablet"),
            ("", "Maker", "USB tablet (Maker)"),
            ("Tablet", "Maker", "Tablet (Maker)"),
        ] {
            let names = DeviceNames::new(maker.into(), model.into()).unwrap();
            assert_eq!(label(&names), expected);
        }
        let names = DeviceNames::new("m".repeat(256), "x".repeat(256)).unwrap();
        assert_eq!(label(&names).len(), 515);
    }
}
