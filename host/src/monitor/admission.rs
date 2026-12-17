//! T917: translate portable capacity decisions into existing ADB retirement.
use super::*;
impl Monitor {
    pub(super) fn preempt_for_usb(&mut self) {
        let DisplayPlan::Replace(ticket) = self.slots.plan() else {
            return;
        };
        let Some(DisplayOwner::Adb(serial)) = self.slots.owner(ticket).cloned() else {
            return;
        };
        if self.current.as_ref() == Some(&serial) {
            self.change_primary(&None);
        } else {
            self.remove_assignment(&serial);
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Gate {
    Probe,
    Ineligible,
    Disabled,
    AlternateTransport,
    Retiring(DisplayTicket),
    Pending,
    Backoff,
    UsbPriority(DisplayPlan),
    Reservation,
}

impl Monitor {
    fn preparation_gate(&self, serial: &str) -> Option<Gate> {
        if let Some((_, ticket)) = self.retiring_routes.get(serial) {
            return Some(Gate::Retiring(*ticket));
        }
        if self.mutations.contains(serial) {
            return Some(Gate::Pending);
        }
        self.forwarding
            .get(serial)
            .filter(|retry| !retry.ready(Instant::now()))
            .map(|_| Gate::Backoff)
    }

    pub(super) fn can_prepare(&self, serial: &str) -> bool {
        !self.ready.contains(serial) && self.preparation_gate(serial).is_none()
    }

    fn admission_gate(&self, serial: &String, eligible: &[String], devices: &[String]) -> Gate {
        match self.discovery.eligibility(serial) {
            None => Gate::Probe,
            Some(false) => Gate::Ineligible,
            Some(true) if !eligible.contains(serial) => Gate::Disabled,
            Some(true) if !devices.contains(serial) => Gate::AlternateTransport,
            Some(true) => self.preparation_gate(serial).unwrap_or_else(|| {
                if !self.slots.adb_allowed(0) {
                    Gate::UsbPriority(self.slots.plan())
                } else {
                    Gate::Reservation
                }
            }),
        }
    }

    // One entry per present, waiting transport. Do not retain credentials,
    // hardware identities or historical device names.
    pub(super) fn report_admission(&mut self, eligible: &[String], devices: &[String]) {
        self.waiting.retain(|serial, _| {
            let waiting = self.discovery.present(serial) && !self.ready.contains(serial);
            if !waiting {
                info!("ADB admission {serial} cleared");
            }
            waiting
        });
        for serial in self.discovery.inventory() {
            if self.ready.contains(serial) {
                continue;
            }
            let reason = self.admission_gate(serial, eligible, devices);
            if self.waiting.get(serial) != Some(&reason) {
                info!("ADB admission {serial} waiting {reason:?}");
                self.waiting.insert(serial.clone(), reason);
            }
        }
    }
}

#[cfg(test)]
mod tests;
