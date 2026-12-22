//! Descriptive tablet/resource views. No observation authorizes native effects,
//! grants consent, or proves cleanup. Adapters revalidate every actual action.
use crate::tablets::Identity;
use anyhow::{ensure, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Presence {
    Unknown,
    Offline,
    Available,
    Connected,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    identity: Identity,
    name: String,
    presence: Presence,
    display_assigned: bool,
}

impl Device {
    pub fn new(
        identity: Identity,
        name: String,
        presence: Presence,
        display_assigned: bool,
    ) -> Result<Self> {
        identity.validate()?;
        ensure!(
            name.is_empty() || crate::connection::control::names::valid_identity(&name),
            "invalid tablet name"
        );
        let name = if name.is_empty() {
            identity.label()
        } else {
            name
        };
        Ok(Self {
            identity,
            name,
            presence,
            display_assigned,
        })
    }

    pub fn identity(&self) -> &Identity {
        &self.identity
    }
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn presence(&self) -> Presence {
        self.presence
    }
    /// Reuse descriptive metadata when projecting it with a different evidence level.
    pub fn with_presence(mut self, presence: Presence) -> Self {
        self.presence = presence;
        self
    }

    pub fn display_assigned(&self) -> bool {
        self.display_assigned
    }

    fn merge(&mut self, other: Self) {
        self.display_assigned |= other.display_assigned;
        if other.name_rank() > self.name_rank() {
            self.name = other.name;
        }
        self.presence = self.presence.max(other.presence);
    }

    // Borrow only this frame's bounded name. Generic identity labels carry no
    // model information, even when their source has stronger presence evidence.
    fn name_rank(&self) -> (bool, Presence, std::cmp::Reverse<&str>) {
        (
            !self.identity.matches_label(&self.name),
            self.presence,
            std::cmp::Reverse(&self.name),
        )
    }
}

/// One bounded projection assembled from current source views. This is not a
/// persistent connection registry. Rebuild it when source evidence changes.
pub struct Catalog {
    devices: Vec<Device>,
    positions: std::collections::HashMap<Identity, usize>,
    limit: usize,
}

impl Catalog {
    pub const MAX_DEVICES: usize = 1024;

    /// Keep devices accepted before the first invalid entry or capacity error.
    pub fn from_devices(devices: impl IntoIterator<Item = Result<Device>>) -> (Self, Result<()>) {
        let mut catalog = Self::new(Self::MAX_DEVICES).expect("fixed tablet capacity");
        let result = devices
            .into_iter()
            .try_for_each(|device| catalog.insert(device?));
        (catalog, result)
    }

    pub fn new(limit: usize) -> Result<Self> {
        ensure!(
            (1..=Self::MAX_DEVICES).contains(&limit),
            "invalid workspace capacity"
        );
        Ok(Self {
            devices: Vec::new(),
            positions: Default::default(),
            limit,
        })
    }

    pub fn insert(&mut self, device: Device) -> Result<()> {
        if let Some(&index) = self.positions.get(&device.identity) {
            self.devices[index].merge(device);
            return Ok(());
        }
        ensure!(
            self.devices.len() < self.limit,
            "workspace capacity exhausted"
        );
        self.positions
            .insert(device.identity.clone(), self.devices.len());
        self.devices.push(device);
        Ok(())
    }

    pub fn contains(&self, identity: &Identity) -> bool {
        self.positions.contains_key(identity)
    }

    pub fn devices(&self) -> &[Device] {
        &self.devices
    }
    pub fn into_devices(self) -> Vec<Device> {
        self.devices
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resource {
    Display,
    Camera,
    Microphone,
    Speakers,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Activity {
    Unknown,
    Off,
    Starting,
    Waiting,
    InUse,
    Paused,
    Stopping,
    Failed,
}

impl Activity {
    pub fn is_active(self) -> bool {
        !matches!(self, Self::Off | Self::Failed)
    }
}

/// Borrowed descriptive metadata from the existing resource owner. An absent
/// target means unresolved/automatic selection, never the selected GUI tablet.
pub struct Observation<'a> {
    pub target: Option<&'a Identity>,
    pub activity: Activity,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResourceView {
    Unavailable,
    NotStarted,
    Here(Activity),
    Elsewhere(Activity),
}

impl ResourceView {
    /// UI affordance only. The actual owner must validate admission and cleanup.
    pub fn can_start(self) -> bool {
        matches!(
            self,
            Self::NotStarted | Self::Here(Activity::Off | Activity::Failed)
        )
    }

    pub fn can_stop(self) -> bool {
        matches!(self, Self::Here(activity) if activity.is_active())
    }
}

pub fn project(
    selected: &Identity,
    supported: bool,
    owner: Option<Observation<'_>>,
) -> ResourceView {
    if let Some(owner) = owner {
        if owner.activity.is_active() {
            return if owner.target == Some(selected) {
                ResourceView::Here(owner.activity)
            } else {
                ResourceView::Elsewhere(owner.activity)
            };
        }
        if supported && owner.target == Some(selected) {
            return ResourceView::Here(owner.activity);
        }
    }
    if supported {
        ResourceView::NotStarted
    } else {
        ResourceView::Unavailable
    }
}

#[cfg(test)]
mod tests;
