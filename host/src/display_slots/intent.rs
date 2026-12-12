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
            .find(|entry| &entry.owner == owner)
            .map(|entry| entry.policy)
    }
    pub(super) fn enabled(&self, owner: &Identity) -> bool {
        self.policy(owner) != Some(Policy::Suppressed)
    }
    pub(super) fn preempts(&self, owner: &Identity) -> bool {
        self.policy(owner) != Some(Policy::Cooperative)
    }

    pub(super) fn set_enabled(&mut self, owner: Identity, enabled: bool) -> Result<()> {
        owner.validate()?;
        let policy = requested(&owner, enabled);
        if let Some(index) = self.entries.iter().position(|entry| entry.owner == owner) {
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
            self.entries.push(Entry { owner, policy });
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
