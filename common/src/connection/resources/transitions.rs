use super::*;
impl Resources {
    fn result_slot(
        &mut self,
        lease: &Lease,
        now: i64,
        unexpected: &'static str,
        accepts: impl FnOnce(&Slot) -> bool,
    ) -> Result<&mut Slot> {
        #[cfg(test)]
        let tablet = self.tablet_peer;
        let slot = self.online(lease)?;
        ensure!(accepts(slot), unexpected);
        #[cfg(test)]
        if tablet {
            slot.live(now)?;
        }
        ensure!(now >= 0, "invalid monotonic time");
        Ok(slot)
    }

    /// The peer reports Prepared after local consent and preparation.
    /// Receiving it grants no media access.
    pub fn prepared(&mut self, lease: &Lease, now: i64) -> Result<bool> {
        let slot = self.result_slot(lease, now, "unexpected Prepared", |slot| {
            slot.stage == Stage::Offered && !slot.rejected
        })?;
        slot.closing |= now >= slot.deadline;
        slot.stage = Stage::Prepared;
        Ok(!slot.closing)
    }
    pub fn permission_required(&mut self, lease: &Lease, now: i64) -> Result<bool> {
        let slot = self.result_slot(lease, now, "unexpected permission result", |slot| {
            slot.stage == Stage::Offered && !slot.permission_reported && !slot.rejected
        })?;
        slot.permission_reported = true;
        slot.closing |= now >= slot.deadline;
        Ok(!slot.closing)
    }
    /// Pre-Prepared failures only. Later failure uses Revoke. Revoked is
    /// reserved exclusively for the terminal acknowledgement, never rejection.
    pub fn reject(&mut self, lease: &Lease, outcome: Outcome) -> Result<()> {
        ensure!(
            matches!(
                outcome,
                Outcome::Unavailable | Outcome::PermissionDenied | Outcome::Busy | Outcome::Failed
            ),
            "not a rejection"
        );
        #[cfg(test)]
        let tablet = self.tablet_peer;
        let slot = self.online(lease)?;
        ensure!(
            slot.stage == Stage::Offered && !slot.rejected,
            "unexpected rejection"
        );
        #[cfg(test)]
        ensure!(!tablet || !slot.closing, "local result revoked");
        slot.rejected = true;
        slot.closing = true;
        Ok(())
    }
    /// Reserve output before this call. Cancellation cannot remove/reorder a
    /// started Commit; process its whole-record completion before host Revoke.
    pub fn start_commit(&mut self, lease: &Lease, now: i64) -> Result<()> {
        #[cfg(test)]
        ensure!(!self.tablet_peer, "only host commits");
        let slot = self.online(lease)?;
        slot.live(now)?;
        ensure!(slot.stage == Stage::Prepared, "resource not prepared");
        slot.stage = Stage::Committing;
        Ok(())
    }
    /// The whole Commit was written before processing subsequent peer events.
    /// Install Drain closes an inactive generation without granting authority.
    pub fn commit(&mut self, lease: &Lease, now: i64) -> Result<Install> {
        #[cfg(test)]
        if self.tablet_peer {
            return self.receive_tablet_commit(lease, now);
        }
        let slot = self.online(lease)?;
        ensure!(slot.stage == Stage::Committing, "unexpected Commit");
        slot.install(now)
    }
    /// Tablet commits Result(Admitted) to FIFO after preparation; host consumes
    /// it. This grants a lease, not proof that a media stream actually works.
    pub fn admitted(&mut self, lease: &Lease, now: i64) -> Result<bool> {
        let slot = self.result_slot(lease, now, "unexpected admission", |slot| {
            slot.stage == Stage::Committed
        })?;
        slot.closing |= now >= slot.deadline;
        slot.stage = Stage::Admitted;
        Ok(!slot.closing)
    }
    pub fn peer_revoke(&mut self, lease: &Lease) -> Result<()> {
        let slot = self.online(lease)?;
        ensure!(!slot.peer_revoke, "duplicate peer revoke");
        slot.peer_revoke = true;
        slot.closing = true;
        Ok(())
    }
    /// Host's terminal coordination record, ordered after any Commit. Tablet
    /// replies only after its own actual retirement, never merely kill request.
    pub fn revoke_written(&mut self, lease: &Lease) -> Result<()> {
        #[cfg(test)]
        ensure!(!self.tablet_peer, "only host coordinates settlement");
        let slot = self.online(lease)?;
        ensure!(
            slot.closing && slot.stage != Stage::Committing && !slot.revoke_written,
            "revoke barrier unavailable"
        );
        slot.revoke_written = true;
        Ok(())
    }
    /// Tablet: call after whole Result(Revoked) record finishes. Host: call on
    /// receipt, behind revoke_written. Tablet must check ready_to_ack BEFORE
    /// queuing the ACK; this method checks again before releasing the tombstone.
    pub fn acknowledge(&mut self, lease: &Lease) -> Result<()> {
        ensure!(self.ready_to_ack(lease)?, "settlement not ready");
        self.online(lease)?.settled = true;
        Ok(())
    }
    pub fn ready_to_ack(&mut self, lease: &Lease) -> Result<bool> {
        #[cfg(test)]
        if self.tablet_peer {
            return self.tablet_ready_to_ack(lease);
        }
        let slot = self.online(lease)?;
        Ok(slot.closing && slot.revoke_written)
    }
}

impl Slot {
    pub(super) fn install(&mut self, now: i64) -> Result<Install> {
        ensure!(now >= 0, "unexpected Commit");
        self.closing |= now >= self.deadline;
        self.stage = Stage::Committed;
        self.installed = true;
        self.channels_retired = false;
        Ok(if self.closing {
            Install::Drain
        } else {
            Install::Activate
        })
    }
}
