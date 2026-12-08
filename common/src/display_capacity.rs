//! T2112: one display-capacity assessment shared by host settings and
//! diagnostics. The configured tablet limit is policy; the device count is
//! adapter evidence. Assessment performs no native work.
use crate::tablets::MAX_SESSIONS;

/// Display devices observed by a platform adapter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Observation {
    /// The adapter could not observe devices, for example because the driver
    /// is not loaded or its count is unreadable.
    #[default]
    Unavailable,
    Devices(u32),
}

/// Requested slots compared with the observed devices.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Assessment {
    Ready { requested: u32, devices: u32 },
    Short { requested: u32, devices: u32 },
    Unavailable { requested: u32 },
}

impl Assessment {
    /// Clamp the configured limit to the supported 1..=4 slots and compare it
    /// with the observation.
    pub fn new(configured_tablets: u32, observation: Observation) -> Self {
        let requested = configured_tablets.clamp(1, MAX_SESSIONS as u32);
        match observation {
            Observation::Unavailable => Self::Unavailable { requested },
            Observation::Devices(devices) if devices >= requested => {
                Self::Ready { requested, devices }
            }
            Observation::Devices(devices) => Self::Short { requested, devices },
        }
    }

    pub fn requested(self) -> u32 {
        match self {
            Self::Ready { requested, .. }
            | Self::Short { requested, .. }
            | Self::Unavailable { requested } => requested,
        }
    }

    pub fn needs_setup(self) -> bool {
        !matches!(self, Self::Ready { .. })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn t2112_assessment_clamps_requests_and_compares_observed_devices() {
        use Observation::{Devices, Unavailable};
        let cases = [
            (
                1,
                Devices(1),
                Assessment::Ready {
                    requested: 1,
                    devices: 1,
                },
            ),
            (
                2,
                Devices(1),
                Assessment::Short {
                    requested: 2,
                    devices: 1,
                },
            ),
            (
                1,
                Devices(0),
                Assessment::Short {
                    requested: 1,
                    devices: 0,
                },
            ),
            (1, Unavailable, Assessment::Unavailable { requested: 1 }),
            (
                0,
                Devices(1),
                Assessment::Ready {
                    requested: 1,
                    devices: 1,
                },
            ),
            (
                0,
                Devices(0),
                Assessment::Short {
                    requested: 1,
                    devices: 0,
                },
            ),
            (
                4,
                Devices(4),
                Assessment::Ready {
                    requested: 4,
                    devices: 4,
                },
            ),
            (
                5,
                Devices(4),
                Assessment::Ready {
                    requested: 4,
                    devices: 4,
                },
            ),
            (
                u32::MAX,
                Devices(3),
                Assessment::Short {
                    requested: 4,
                    devices: 3,
                },
            ),
            (
                2,
                Devices(u32::MAX),
                Assessment::Ready {
                    requested: 2,
                    devices: u32::MAX,
                },
            ),
            (
                u32::MAX,
                Unavailable,
                Assessment::Unavailable { requested: 4 },
            ),
        ];
        for (configured, observed, expected) in cases {
            let assessment = Assessment::new(configured, observed);
            assert_eq!(assessment, expected, "{configured} {observed:?}");
            assert_eq!(assessment.requested(), configured.clamp(1, 4));
            assert_eq!(
                assessment.needs_setup(),
                !matches!(expected, Assessment::Ready { .. })
            );
        }
        assert_eq!(Observation::default(), Unavailable);
    }
}
