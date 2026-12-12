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
        !self.entries.iter().any(|entry| {
            let Identity::Adb(original) = &entry.owner else {
                return false;
            };
            match (entry.physical.as_deref(), physical) {
                (Some(stopped), Some(current)) => stopped == current,
                _ => original == serial,
            }
        })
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
        let policy = requested(&owner, enabled);
        if let Some(index) = self
            .entries
            .iter()
            .position(|entry| match entry.physical.as_deref() {
                Some(stopped) => Some(stopped) == physical,
                None => entry.owner == owner,
            })
        {
            match policy {
                Some(policy) => self.entries[index].policy = policy,
                None => {
                    self.entries.swap_remove(index);
                }
            }
        } else if let Some(policy) = policy {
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

fn requested(owner: &Identity, enabled: bool) -> Option<Policy> {
    if !enabled {
        return Some(Policy::Suppressed);
    }
    match owner {
        Identity::UsbPeer(_) => Some(Policy::Cooperative),
        Identity::Adb(_) => None,
    }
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
