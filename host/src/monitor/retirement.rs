//! Cancel producers and retire device routes before a port slot can be reused.
use super::*;

impl Monitor {
    // A confirmed absent-to-ready transition only interrupts the retry sleep.
    // The original worker still verifies the transport, identity and routes.
    pub(super) fn wake_returned_routes(&self, confirmed: &[String]) {
        for serial in self.retiring_routes.keys() {
            if !self.discovery.present(serial) && confirmed.contains(serial) {
                if let Some(route) = self.routes.get(serial) {
                    route.reappeared();
                }
            }
        }
    }

    pub(super) fn retire(
        &mut self,
        serial: String,
        instance: u32,
        session: Option<ExtraSession>,
        task: Option<tokio::task::JoinHandle<Mutation>>,
    ) {
        if let Some(session) = &session {
            let _ = session.tablet_tx.send(false);
        }
        let ticket = self
            .slots
            .ticket(&DisplayOwner::Adb(serial.clone()))
            .expect("assigned display ticket");
        assert_eq!(ticket.instance(), instance);
        self.slots.close(ticket).expect("current display ticket");
        self.attachments.remove(&serial);
        self.retiring_slots.insert(instance);
        let owner = serial.clone();
        let adb = self.config.adb.clone();
        let routes = self.routes.get(&serial).cloned();
        let job = self.retiring.spawn(async move {
            if let Some(task) = task {
                let _ = task.await;
            }
            let completion = match session {
                Some(session) => Some(session.stop().await),
                None => None,
            };
            if let Some(routes) = routes {
                routes.settle(&adb, &serial).await;
            }
            if let Some(completion) = completion {
                // Bounded logical stop can leave native workers quarantined.
                // Keep this instance reserved while other retirement jobs run.
                completion.settled().await;
            }
            (serial, instance, ticket)
        });
        self.retiring_routes.insert(owner, (job.id(), ticket));
    }

    pub(super) fn retirement_finished(
        &mut self,
        result: std::result::Result<RetiredDisplay, tokio::task::JoinError>,
    ) {
        match result {
            Ok(route) => self.retired(route),
            Err(error) => {
                // A failed join is never evidence of native retirement.
                let (serial, (_, ticket)) = self
                    .retiring_routes
                    .iter()
                    .find(|(_, (task, _))| *task == error.id())
                    .expect("tracked retirement task");
                let message = format!("ADB tablet {serial} slot {} generation {} retirement task {} failed; ownership unresolved",
                    ticket.instance(), ticket.lease().generation, error.id());
                tracing::error!("{message}");
                self.retirement_failure
                    .get_or_insert(blent::session_state::Failure {
                        worker: "ADB retirement",
                        message,
                    });
            }
        }
    }

    pub(super) fn retired(&mut self, (serial, instance, ticket): RetiredDisplay) {
        if ticket.instance() != instance
            || self.slots.owner(ticket) != Some(&DisplayOwner::Adb(serial.clone()))
        {
            return;
        }
        if self.slots.retired(ticket).is_err() {
            return;
        }
        self.routes.remove(&serial);
        self.retiring_routes.remove(&serial);
        self.retiring_slots.remove(&instance);
        self.discovery.recheck_ineligible(&serial, &self.config.adb);
    }

    pub(super) fn remove_assignment(&mut self, serial: &str) {
        let ready = self.ready.remove(serial);
        self.attachments.remove(serial);
        let task = self.mutations.retire(serial);
        self.tokens.forget(serial);
        let pending = self.pending.remove(serial);
        let assigned = ready || pending.is_some() || task.is_some();
        let session = pending
            .and_then(|pending| pending.session)
            .or_else(|| self.extras.remove(serial));
        let instance = self
            .slots
            .ticket(&DisplayOwner::Adb(serial.into()))
            .map_or(0, DisplayTicket::instance);
        if (assigned || session.is_some()) && !self.retiring_routes.contains_key(serial) {
            self.retire(serial.into(), instance, session, task);
        }
    }
}

#[cfg(test)]
mod attachment_tests;
#[cfg(test)]
mod tests;
