//! One original authenticated controller publishes read-only display demand.
use anyhow::Result;
use blent_config::{
    display_activity::{Projection, Signal},
    host_activity::Publication,
};
use tokio::sync::watch;
use tokio_tungstenite::tungstenite::Message;

pub(super) struct Observer {
    source: Option<watch::Receiver<Publication>>,
    projection: Projection,
    manual: Option<crate::display_quiescence::Source>,
    last_manual: Option<crate::display_quiescence::Manual>,
    release_input: bool,
}
impl Observer {
    pub(super) fn new(source: Option<watch::Receiver<Publication>>) -> Self {
        Self {
            source,
            projection: Projection::default(),
            manual: None,
            last_manual: None,
            release_input: false,
        }
    }
    pub(super) fn with_manual(mut self, lease: Option<&crate::attachment::Lease>) -> Self {
        self.manual = lease.and_then(crate::attachment::Lease::manual_source);
        self
    }
    pub(super) fn update(&mut self) -> Result<Option<Signal>> {
        if self.source.is_none() && self.manual.is_none() {
            return Ok(None);
        }
        let (paused, interrupted) = self.observe_manual();
        self.projection.observe_display(
            self.source.as_ref().map(|source| *source.borrow()),
            self.source
                .as_ref()
                .is_some_and(|source| source.has_changed().is_ok()),
            paused,
            interrupted,
        )
    }

    fn observe_manual(&mut self) -> (bool, bool) {
        let manual = self.manual.as_ref().map(|source| source.manual());
        let paused = manual.as_ref().is_some_and(|manual| manual.paused);
        let interrupted = manual
            .as_ref()
            .zip(self.last_manual.as_ref())
            .is_some_and(|(current, original)| !current.follows(original));
        self.release_input = interrupted || (paused && self.last_manual.is_none());
        self.last_manual = manual;
        (paused, interrupted)
    }
    pub(super) fn take_input_release(&mut self) -> bool {
        std::mem::take(&mut self.release_input)
    }
    pub(super) fn changed(&self) -> crate::activity_view::Change {
        let machine = crate::watch_notice::notice(self.source.as_ref());
        let manual = self.manual.as_ref().map(|source| source.changed());
        Box::pin(async move {
            match manual {
                Some(manual) => tokio::select! { _ = machine => {}, _ = manual => {} },
                None => machine.await,
            }
        })
    }
}
pub(super) fn message(signal: Signal) -> Result<Message> {
    Ok(Message::Text(
        serde_json::to_string(&super::wire::ActivityResponse {
            status: "display_activity",
            display_activity: signal,
        })?
        .into(),
    ))
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod socket_tests;
