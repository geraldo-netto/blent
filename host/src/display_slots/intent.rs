//! Bounded policy exceptions, owned by Slots for one daemon lifetime. Manual USB
//! Start is cooperative; original automatic discovery retains its priority rule.
use super::Identity;
use anyhow::{ensure, Result};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Policy {
    Suppressed,
    Cooperative,
}
struct Entry {
    owner: Identity,
    physical: Option<String>,
    policy: Policy,
}
impl Entry {
    fn suppresses_adb(&self, serial: &str, physical: Option<&str>) -> bool {
        let Identity::Adb(original) = &self.owner else {
            return false;
        };
        match (self.physical.as_deref(), physical) {
            (Some(stopped), Some(current)) => stopped == current,
            _ => original == serial,
        }
    }
}
#[derive(Default)]
pub(super) struct Intents {
    entries: Vec<Entry>,
}

impl Intents {
    fn policy(&self, owner: &Identity) -> Option<Policy> {
        self.entries
            .iter()
            .find(|entry| entry.physical.is_none() && &entry.owner == owner)
            .map(|entry| entry.policy)
    }
    pub(super) fn enabled(&self, owner: &Identity) -> bool {
        self.policy(owner) != Some(Policy::Suppressed)
    }
    pub(super) fn preempts(&self, owner: &Identity) -> bool {
        self.policy(owner) != Some(Policy::Cooperative)
    }

    pub(super) fn adb_enabled(&self, serial: &str, physical: Option<&str>) -> bool {
        !self
            .entries
            .iter()
            .any(|entry| entry.suppresses_adb(serial, physical))
    }

    fn start_adb(&mut self, serial: &str, physical: Option<&str>) -> Result<()> {
        // An address can be reused. Do not clear even a serial-only stop until
        // every known suppression at this address can be distinguished.
        if physical.is_none() {
            ensure!(
                !self.entries.iter().any(|entry| {
                    entry.physical.is_some() && entry.suppresses_adb(serial, None)
                }),
                "Tablet identity unavailable. Refresh tablet state and retry Start."
            );
        }
        self.entries
            .retain(|entry| !entry.suppresses_adb(serial, physical));
        Ok(())
    }

    pub(super) fn set_enabled(
        &mut self,
        owner: Identity,
        enabled: bool,
        physical: Option<&str>,
    ) -> Result<()> {
        owner.validate()?;
        if let Some(identity) = physical {
            ensure!(
                blent_config::adb::physical_identity(identity.as_bytes()) == Some(identity),
                "invalid tablet identity"
            );
        }
        if let (Identity::Adb(serial), true) = (&owner, enabled) {
            return self.start_adb(serial, physical);
        }
        let policy = if enabled {
            Policy::Cooperative
        } else {
            Policy::Suppressed
        };
        self.record(owner, physical, policy)
    }

    fn record(&mut self, owner: Identity, physical: Option<&str>, policy: Policy) -> Result<()> {
        if let Some(index) = self
            .entries
            .iter()
            .position(|entry| match entry.physical.as_deref() {
                Some(stopped) => Some(stopped) == physical,
                None => entry.owner == owner,
            })
        {
            self.entries[index].policy = policy;
        } else {
            ensure!(
                self.entries.len() < 1024,
                "display intent capacity exceeded"
            );
            self.entries.push(Entry {
                owner,
                physical: physical.map(str::to_owned),
                policy,
            });
        }
        Ok(())
    }
}

#[test]
fn t2422_start_requires_resolving_a_known_stop_at_the_same_address() {
    let mut intents = Intents::default();
    let peer = blent_config::connection::pairing::PeerId::parse("e".repeat(64)).unwrap();
    let sibling = Identity::UsbPeer(peer);
    intents.set_enabled(sibling.clone(), false, None).unwrap();
    let address = "192.0.2.1:5555";
    let owner = Identity::Adb(address.into());
    for physical in ["first", "replacement"] {
        intents
            .set_enabled(owner.clone(), false, Some(physical))
            .unwrap();
    }
    assert!(intents.set_enabled(owner.clone(), true, None).is_err());
    assert!(!intents.adb_enabled(address, None));
    assert!(!intents.adb_enabled("USB1", Some("first")));
    assert!(!intents.adb_enabled(address, Some("replacement")));
    intents
        .set_enabled(owner.clone(), true, Some("replacement"))
        .unwrap();
    assert!(intents.adb_enabled(address, Some("replacement")));
    assert!(!intents.adb_enabled(address, Some("first")));
    intents
        .set_enabled(Identity::Adb("USB1".into()), true, Some("first"))
        .unwrap();
    assert!(intents.adb_enabled(address, None));
    intents.set_enabled(owner.clone(), false, None).unwrap();
    intents.set_enabled(owner, true, None).unwrap();
    assert!(intents.adb_enabled(address, None));
    assert!(!intents.enabled(&sibling));
}

#[test]
fn t2343_known_stop_does_not_follow_address_reuse() {
    let mut intents = Intents::default();
    let owner = Identity::Adb("192.0.2.1:5555".into());
    intents
        .set_enabled(owner.clone(), false, Some("first"))
        .unwrap();
    intents
        .set_enabled(owner.clone(), false, Some("next"))
        .unwrap();
    assert!(!intents.adb_enabled("192.0.2.1:5555", None));
    assert!(!intents.adb_enabled("USB1", Some("first")));
    assert!(!intents.adb_enabled("USB2", Some("next")));
    assert!(intents.adb_enabled("192.0.2.1:5555", Some("other")));
    assert!(intents.adb_enabled("unrelated", None));
    intents
        .set_enabled(Identity::Adb("USB1".into()), true, Some("first"))
        .unwrap();
    assert!(intents.adb_enabled("192.0.2.1:5555", Some("first")));
    assert!(!intents.adb_enabled("USB2", Some("next")));
    for identity in ["", "invalid\0value", "\n", "unknown"] {
        assert!(intents
            .set_enabled(owner.clone(), false, Some(identity))
            .is_err());
    }
}
