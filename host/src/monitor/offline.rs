//! T2498: ADB transports listed as offline are reported once per transition.
use super::*;

#[derive(Default)]
pub(super) struct OfflineTransports(std::collections::BTreeSet<String>);

impl OfflineTransports {
    /// Replace the set from one confirmed inventory and return the serials
    /// that became offline and those no longer listed offline.
    fn observe(&mut self, current: Vec<String>) -> (Vec<String>, Vec<String>) {
        let current: std::collections::BTreeSet<_> = current.into_iter().collect();
        let appeared = current.difference(&self.0).cloned().collect();
        let cleared = self.0.difference(&current).cloned().collect();
        self.0 = current;
        (appeared, cleared)
    }

    #[cfg(test)]
    pub(super) fn serials(&self) -> Vec<String> {
        self.0.iter().cloned().collect()
    }
}

impl Monitor {
    /// An unconfirmed inventory (`None`) keeps the previous observation.
    pub(super) fn observe_offline(&mut self, offline: Option<Vec<String>>) {
        let Some(offline) = offline else {
            return;
        };
        let (appeared, cleared) = self.offline.observe(offline);
        for serial in appeared {
            warn!("Tablet {serial}: ADB connection offline; the tablet no longer answers over USB");
        }
        for serial in cleared {
            info!("Tablet {serial}: ADB connection no longer offline");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn t2498_transitions_are_reported_once() {
        let mut offline = OfflineTransports::default();
        assert_eq!(
            offline.observe(vec!["B".into(), "A".into()]),
            (vec!["A".into(), "B".into()], vec![])
        );
        assert_eq!(
            offline.observe(vec!["A".into(), "B".into()]),
            (vec![], vec![])
        );
        assert_eq!(
            offline.observe(vec!["C".into(), "A".into()]),
            (vec!["C".into()], vec!["B".into()])
        );
        assert_eq!(offline.serials(), ["A", "C"]);
        assert_eq!(
            offline.observe(vec![]),
            (vec![], vec!["A".into(), "C".into()])
        );
        assert!(offline.serials().is_empty());
    }
}
