//! Peer simulation for paired resource and mux tests.
use super::*;

impl Resources {
    pub(super) fn new_tablet(connection: Ticket) -> Result<Self> {
        let mut resources = Self::new(connection)?;
        resources.tablet_peer = true;
        Ok(resources)
    }

    pub(super) fn offer(&mut self, key: Key, owner: u64, now: i64, timeout: i64) -> Result<Lease> {
        ensure!(self.tablet_peer, "only tablet accepts offers");
        let index = key.resource as usize - 1;
        ensure!(
            key.request > self.last_offers[index] && key.generation == self.generations[index],
            "stale offer"
        );
        let lease = self.insert(key, owner, now, timeout)?;
        self.last_offers[index] = key.request;
        Ok(lease)
    }

    pub(super) fn receive_tablet_commit(&mut self, lease: &Lease, now: i64) -> Result<Install> {
        let slot = self.online(lease)?;
        ensure!(
            slot.stage == Stage::Prepared && !slot.peer_revoke,
            "unexpected Commit"
        );
        slot.install(now)
    }

    pub(super) fn tablet_ready_to_ack(&mut self, lease: &Lease) -> Result<bool> {
        let slot = self.online(lease)?;
        Ok(slot.closing && slot.peer_revoke && slot.native_retired && slot.channels_retired)
    }
}
