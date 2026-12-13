//! T2499: when to reset the USB link of a tablet whose ADB transport stays
//! offline while it remains listed. Platform adapters perform the reset.
use crate::adb::{transport_of, Transport};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

pub const DEFAULT_DELAY_SECONDS: u32 = 30;
pub const MAX_DELAY_SECONDS: u32 = 3600;
/// Retries double from the delay up to this interval, or the delay if longer.
pub const MAX_RETRY: Duration = Duration::from_secs(900);

struct Attempt {
    due: Instant,
    retry: Duration,
    count: u32,
}

pub struct Recovery {
    delay: Option<Duration>,
    pending: BTreeMap<String, Attempt>,
}

impl Recovery {
    /// Zero disables recovery; larger values are clamped to `MAX_DELAY_SECONDS`.
    pub fn new(delay_seconds: u32) -> Self {
        let seconds = delay_seconds.min(MAX_DELAY_SECONDS);
        Self {
            delay: (seconds > 0).then(|| Duration::from_secs(seconds.into())),
            pending: BTreeMap::new(),
        }
    }

    /// Track the offline USB transports of one confirmed listing. A transport
    /// that recovers or disappears restarts its delay if it goes offline again.
    pub fn observe(&mut self, offline: &[String], now: Instant) {
        let Some(delay) = self.delay else {
            return;
        };
        self.pending.retain(|serial, _| offline.contains(serial));
        for serial in offline {
            if transport_of(serial) == Transport::Usb {
                self.pending.entry(serial.clone()).or_insert(Attempt {
                    due: now + delay,
                    retry: delay,
                    count: 0,
                });
            }
        }
    }

    /// Take one due reset and schedule the next attempt with doubled backoff.
    pub fn take_due(&mut self, now: Instant) -> Option<(String, u32)> {
        let cap = MAX_RETRY.max(self.delay?);
        let (serial, attempt) = self.pending.iter_mut().find(|(_, a)| a.due <= now)?;
        attempt.count += 1;
        attempt.retry = (attempt.retry * 2).min(cap);
        attempt.due = now + attempt.retry;
        Some((serial.clone(), attempt.count))
    }
}

#[cfg(test)]
mod tests;
