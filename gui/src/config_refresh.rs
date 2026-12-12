//! Bounded observations are produced by the existing status worker.
use blent_config::model::FileConfig;
use std::sync::Arc;
use std::time::Instant;

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub started: Instant,
    pub config: Arc<FileConfig>,
}

impl PartialEq for Snapshot {
    fn eq(&self, other: &Self) -> bool {
        self.config == other.config
    }
}

impl Snapshot {
    pub fn read(
        source: &impl blent_config::persistence_contract::ObservedSnapshots,
    ) -> Option<Self> {
        let started = Instant::now();
        source.observe().ok().map(|config| Self {
            started,
            config: Arc::new(config),
        })
    }
}
