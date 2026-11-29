//! Millisecond intervals for repeated discovery and native retirement observation.
//! Expiry schedules an observation. Only its original owner can settle a resource.
use anyhow::{ensure, Result};
use std::time::Duration;

pub const INVENTORY_MS: usize = 2000;
pub const OBSERVATION_MS: usize = 100;
pub const PRESENTATION_MS: usize = 500;
pub const MAX_MS: usize = 60_000;

pub fn interval(milliseconds: usize) -> Result<Duration> {
    ensure!(
        (1..=MAX_MS).contains(&milliseconds),
        "USB polling interval outside 1..=60000 ms"
    );
    Ok(Duration::from_millis(milliseconds as u64))
}

#[derive(Clone, Copy)]
pub struct ServerIntervals {
    inventory: Duration,
    observation: Duration,
}

impl ServerIntervals {
    pub fn new(inventory: usize, observation: usize) -> Result<Self> {
        Ok(Self {
            inventory: interval(inventory)?,
            observation: interval(observation)?,
        })
    }

    pub fn inventory(self) -> Duration {
        self.inventory
    }

    pub fn observation(self) -> Duration {
        self.observation
    }
}

impl Default for ServerIntervals {
    fn default() -> Self {
        Self {
            inventory: Duration::from_millis(INVENTORY_MS as u64),
            observation: Duration::from_millis(OBSERVATION_MS as u64),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn t1775_polling_bounds_and_defaults() {
        let defaults = ServerIntervals::default();
        assert_eq!(defaults.inventory(), Duration::from_millis(2000));
        assert_eq!(defaults.observation(), Duration::from_millis(100));
        for value in (0..=60_001).chain([usize::MAX]) {
            assert_eq!(interval(value).is_ok(), (1..=60_000).contains(&value));
        }
    }
}
