//! T390: incremental per-transport identity/package observations.
//! Results publish independently; failed or slow checks do not form a barrier.
use crate::device_tasks::DeviceTasks;
use std::collections::HashMap;

use std::time::Duration;
use tokio::time::Instant;

pub const DEFAULT_PACKAGE_MS: usize = 10_000;

#[derive(Clone)]
struct PackageCheck {
    identity: String,
    expires: Instant,
}

struct Observation {
    installed: Option<PackageCheck>,
    epoch: u64,
    eligible: bool,
    identity: Option<String>,
    probed: bool,
}

impl Observation {
    fn update(&mut self, probe: Probe) -> Option<String> {
        // USB cache expiry controls probe frequency. Eligibility survives
        // uncertainty independently, only for the same verified tablet.
        if probe.identity.is_none() || probe.identity != self.identity {
            self.eligible = false;
        }
        self.probed = true;
        self.installed = probe.installed;
        self.identity.clone_from(&probe.identity);
        self.eligible = probe.eligible.unwrap_or(self.eligible);
        probe.identity
    }
}

struct Probe {
    installed: Option<PackageCheck>,
    epoch: u64,
    identity: Option<String>,
    eligible: Option<bool>,
}

pub(crate) struct Discovery {
    package_interval: Duration,
    inventory: Vec<String>,
    observed: HashMap<String, Observation>,
    work: DeviceTasks<Probe>,
    next_epoch: u64,
}

impl Discovery {
    pub fn new(package_interval: Duration) -> Self {
        Self {
            package_interval,
            inventory: Vec::new(),
            observed: HashMap::new(),
            work: DeviceTasks::new(4),
            next_epoch: 0,
        }
    }

    pub fn refresh(&mut self, devices: Vec<String>, adb: &str) {
        for serial in &self.inventory {
            if !devices.contains(serial) {
                self.work.cancel(serial);
            }
        }
        self.observed.retain(|serial, _| devices.contains(serial));
        self.inventory = devices;
        for serial in &self.inventory {
            let observation = self.observed.entry(serial.clone()).or_insert_with(|| {
                self.next_epoch += 1;
                Observation {
                    epoch: self.next_epoch,
                    installed: None,
                    eligible: false,
                    identity: None,
                    probed: false,
                }
            });
            schedule_probe(
                &mut self.work,
                serial,
                observation,
                adb,
                self.package_interval,
            );
        }
    }

    /// The transport can become usable again while the old routes settle.
    /// Never reuse a previous identity or schedule past the stop boundary.
    pub fn recheck_ineligible(&mut self, serial: &str, adb: &str) {
        let Some(state) = self.observed.get(serial) else {
            return;
        };
        if state.probed && !state.eligible {
            schedule_probe(&mut self.work, serial, state, adb, self.package_interval);
        }
    }

    pub fn eligible(&self) -> Vec<String> {
        self.inventory
            .iter()
            .filter(|serial| self.eligibility(serial) == Some(true))
            .cloned()
            .collect()
    }

    pub fn eligibility(&self, serial: &str) -> Option<bool> {
        let state = self.observed.get(serial)?;
        state.probed.then_some(state.eligible)
    }

    pub fn present(&self, serial: &str) -> bool {
        self.observed.contains_key(serial)
    }

    pub fn inventory(&self) -> &[String] {
        &self.inventory
    }

    /// Old launch aliases may be pruned once new routes have had their first
    /// bounded identity probe. This does not delay independent device preparation.
    pub fn initial_probes_finished(&self) -> bool {
        self.observed.values().all(|observation| observation.probed)
    }

    pub async fn next(&mut self) -> Option<(String, Option<String>)> {
        let (serial, result) = self.work.next().await;
        let result = result.ok()?;
        let observation = self.observed.get_mut(&serial)?;
        if observation.epoch != result.epoch {
            return None;
        }
        Some((serial, observation.update(result)))
    }

    pub async fn stop(&mut self) {
        self.work.stop().await;
        self.inventory.clear();
        self.observed.clear();
    }
}

fn schedule_probe(
    work: &mut DeviceTasks<Probe>,
    serial: &str,
    observation: &Observation,
    adb: &str,
    interval: Duration,
) {
    if work.contains(serial) {
        return;
    }
    work.schedule(
        serial.to_owned(),
        probe(
            serial.to_owned(),
            adb.to_owned(),
            observation.epoch,
            observation.installed.clone(),
            interval,
        ),
    );
}

async fn probe(
    serial: String,
    adb: String,
    epoch: u64,
    cached: Option<PackageCheck>,
    interval: Duration,
) -> Probe {
    // A stable endpoint string does not prove the same tablet still owns it.
    let identity = blent::usb::Adb::native(adb.as_str())
        .identity(&serial)
        .await;
    let (eligible, installed) =
        package_observation(&serial, &adb, identity.as_deref(), cached, interval).await;
    Probe {
        installed,
        epoch,
        identity,
        eligible,
    }
}

/// Synthetic transports may be supplied by the Linux daemon fixture.
pub(super) async fn installed(serial: &str, adb: &str) -> Option<bool> {
    if crate::is_fake_serial(serial) {
        return Some(true);
    }
    blent::usb::Adb::native(adb).installed(serial).await
}

/// Reuse only a positive package observation for this freshly verified USB identity.
/// An uncertain query leaves no reusable proof. A hit never extends the deadline.
async fn package_observation(
    serial: &str,
    adb: &str,
    identity: Option<&str>,
    cached: Option<PackageCheck>,
    interval: Duration,
) -> (Option<bool>, Option<PackageCheck>) {
    let usb = blent_config::adb::transport_of(serial) == blent_config::adb::Transport::Usb;
    let key = identity.filter(|_| usb);
    if let Some(check) =
        cached.filter(|p| Some(p.identity.as_str()) == key && Instant::now() < p.expires)
    {
        return (Some(true), Some(check));
    }
    let eligible = installed(serial, adb).await;
    let installed = key
        .filter(|_| eligible == Some(true))
        .map(|identity| PackageCheck {
            identity: identity.to_owned(),
            expires: Instant::now() + interval,
        });
    (eligible, installed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn t1546_hits_keep_the_original_deadline_and_expiry_requires_a_new_observation() {
        let interval = Duration::from_secs(10);
        let expires = Instant::now() + interval;
        let cached = Some(PackageCheck {
            identity: "id".into(),
            expires,
        });
        tokio::time::advance(interval - Duration::from_millis(1)).await;
        let (eligible, cached) =
            package_observation("USB", "/absent-adb", Some("id"), cached, interval).await;
        assert_eq!(eligible, Some(true));
        assert_eq!(cached.as_ref().unwrap().expires, expires);
        tokio::time::advance(Duration::from_millis(1)).await;
        let (eligible, cached) =
            package_observation("USB", "/absent-adb", Some("id"), cached, interval).await;
        assert_eq!(eligible, None);
        assert!(cached.is_none());
    }
}
