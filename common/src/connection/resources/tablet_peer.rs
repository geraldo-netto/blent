//! Test-only tablet policy over the same bounded slots and lifecycle transitions.
use super::*;

pub(super) struct Tablet {
    state: Resources,
    last_offers: [u64; Resource::COUNT],
}

impl Tablet {
    pub(super) fn new(connection: Ticket) -> Result<Self> {
        Ok(Self {
            state: Resources::new(connection)?,
            last_offers: [0; Resource::COUNT],
        })
    }

    pub(super) fn offer(&mut self, key: Key, owner: u64, now: i64, timeout: i64) -> Result<Lease> {
        let index = key.resource as usize - 1;
        ensure!(
            key.request > self.last_offers[index]
                && key.generation == self.state.generations[index],
            "stale offer"
        );
        let lease = self.state.insert(key, owner, now, timeout)?;
        self.last_offers[index] = key.request;
        Ok(lease)
    }

    pub(super) fn prepared(&mut self, lease: &Lease, now: i64) -> Result<bool> {
        self.state.online(lease)?.live(now)?;
        self.state.prepared(lease, now)
    }

    pub(super) fn permission_required(&mut self, lease: &Lease, now: i64) -> Result<bool> {
        self.state.online(lease)?.live(now)?;
        self.state.permission_required(lease, now)
    }

    pub(super) fn admitted(&mut self, lease: &Lease, now: i64) -> Result<bool> {
        self.state.online(lease)?.live(now)?;
        self.state.admitted(lease, now)
    }

    pub(super) fn reject(&mut self, lease: &Lease, outcome: Outcome) -> Result<()> {
        ensure!(!self.state.online(lease)?.closing, "local result revoked");
        self.state.reject(lease, outcome)
    }

    pub(super) fn commit(&mut self, lease: &Lease, now: i64) -> Result<Install> {
        let slot = self.state.online(lease)?;
        ensure!(
            slot.stage == Stage::Prepared && !slot.peer_revoke,
            "unexpected Commit"
        );
        slot.install(now)
    }

    pub(super) fn ready_to_ack(&mut self, lease: &Lease) -> Result<bool> {
        let slot = self.state.online(lease)?;
        Ok(slot.closing && slot.peer_revoke && slot.native_retired && slot.channels_retired)
    }

    pub(super) fn acknowledge(&mut self, lease: &Lease) -> Result<()> {
        ensure!(self.ready_to_ack(lease)?, "settlement not ready");
        self.state.online(lease)?.settled = true;
        Ok(())
    }

    pub(super) fn current(&self, lease: &Lease) -> bool {
        self.state.current(lease)
    }

    pub(super) fn revoke(&mut self, lease: &Lease) -> Result<bool> {
        self.state.revoke(lease)
    }

    pub(super) fn expire(&mut self, now: i64) -> Result<[Option<Lease>; Resource::COUNT]> {
        self.state.expire(now)
    }

    pub(super) fn peer_revoke(&mut self, lease: &Lease) -> Result<()> {
        self.state.peer_revoke(lease)
    }

    pub(super) fn native_retired(&mut self, lease: &Lease) -> Result<()> {
        self.state.native_retired(lease)
    }

    pub(super) fn channels_retired(&mut self, lease: &Lease) -> Result<()> {
        self.state.channels_retired(lease)
    }

    pub(super) fn finish(&mut self, lease: &Lease) -> Result<()> {
        self.state.finish(lease)
    }

    pub(super) fn disconnect(&mut self) {
        self.state.disconnect();
    }
}
