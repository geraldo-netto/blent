//! T2112: one display-capacity assessment shared by host settings and
//! diagnostics. The configured tablet limit is policy; the device count is
//! adapter evidence. Assessment performs no native work.
use crate::model::clamp_tablet_count;

/// Display devices observed by a platform adapter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Observation {
    /// The adapter has not inspected device capacity yet.
    #[default]
    Pending,
    /// The adapter observed that the display driver is absent.
    NotLoaded,
    /// The adapter could not establish device capacity or driver absence.
    Unavailable,
    Devices(u32),
}

/// Requested slots compared with the observed devices.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Assessment {
    Ready { requested: u32, devices: u32 },
    Short { requested: u32, devices: u32 },
    Pending { requested: u32 },
    NotLoaded { requested: u32 },
    Unavailable { requested: u32 },
}

impl Assessment {
    /// Clamp the configured limit to the supported 1..=4 slots and compare it
    /// with the observation.
    pub fn new(configured_tablets: u32, observation: Observation) -> Self {
        let requested = clamp_tablet_count(configured_tablets);
        match observation {
            Observation::Pending => Self::Pending { requested },
            Observation::NotLoaded => Self::NotLoaded { requested },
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
            | Self::Pending { requested }
            | Self::NotLoaded { requested }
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
        use Observation::{Devices, NotLoaded, Pending, Unavailable};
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
            (2, NotLoaded, Assessment::NotLoaded { requested: 2 }),
            (3, Pending, Assessment::Pending { requested: 3 }),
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
        assert_eq!(Observation::default(), Pending);
    }
}
