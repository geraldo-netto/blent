//! Controller generation, attachment admission and device release.
use super::{backend::InputSink, diagnostics, settings::SessionSettings};
use crate::media::EncoderSettings;
use std::sync::Arc;
use tokio::sync::watch;

pub(super) struct Controllers {
    pub(super) devices: Arc<dyn InputSink>,
    pub(super) generation: watch::Sender<u64>,
    pub(super) invalid: diagnostics::Invalid,
}
impl Controllers {
    pub(super) fn new(devices: Arc<dyn InputSink>) -> Self {
        Self {
            devices,
            generation: watch::channel(0).0,
            invalid: diagnostics::Invalid::default(),
        }
    }
    #[cfg(test)]
    pub(super) fn claim(self: &Arc<Self>) -> ControllerLease {
        self.claim_with(|| {}).expect("test controller admission")
    }

    pub(super) fn claim_with(
        self: &Arc<Self>,
        initialize: impl FnOnce(),
    ) -> Option<ControllerLease> {
        let mut id = None;
        self.generation.send_if_modified(|generation| {
            let Some(next) = generation.checked_add(1) else {
                return false;
            };
            initialize();
            self.devices.release_all();
            *generation = next;
            id = Some(next);
            true
        });
        id.map(|id| ControllerLease {
            controllers: self.clone(),
            id,
            settings: None,
        })
    }
}
pub(super) struct ControllerLease {
    controllers: Arc<Controllers>,
    pub(super) id: u64,
    settings: Option<watch::Sender<EncoderSettings>>,
}
impl Drop for ControllerLease {
    fn drop(&mut self) {
        // Keep the generation read lock through release, so a new claim cannot
        // interleave after the ownership check and before device cleanup.
        let generation = self.controllers.generation.borrow();
        if *generation == self.id {
            self.controllers.devices.release_all();
            if let Some(settings) = &self.settings {
                settings.send_modify(EncoderSettings::clear_decoders);
            }
        }
    }
}

pub(super) fn claim_controller(
    controllers: &Arc<Controllers>,
    attachment: Option<&crate::attachment::Lease>,
    settings: &SessionSettings<'_>,
) -> Option<ControllerLease> {
    apply_if_current(attachment, || {
        let mut claimed = controllers.claim_with(|| settings.forget_decoders())?;
        claimed.settings = settings.sender();
        Some(claimed)
    })
    .flatten()
}

pub(super) fn apply_if_current<T>(
    attachment: Option<&crate::attachment::Lease>,
    action: impl FnOnce() -> T,
) -> Option<T> {
    match attachment {
        None => Some(action()),
        Some(lease) => {
            let mut result = None;
            lease.apply(|| result = Some(action()));
            result
        }
    }
}
