//! T1904: one-click NFC tag read for the selected tablet. The host controller
//! owns the attempt; this panel admits it, shows its status and copies a
//! completed read to the operating system clipboard exactly once.
use blent_config::{
    connection::media::Transports,
    nfc::{
        control::{NfcController, NfcState, NfcStatus},
        text::clipboard_text,
        NfcProfile, Outcome,
    },
    tablets::Identity,
    workspace::{Activity, ResourceView},
};
use eframe::egui;
use std::sync::Arc;

/// The last finished outcome stays attached to the tablet that produced it.
struct Delivered {
    target: Option<Identity>,
    outcome: Arc<Outcome>,
    detail: String,
}

pub(super) struct Panel {
    owner: crate::media_owner::Owner,
    pub(super) backend: Option<Box<dyn NfcController>>,
    error: Option<String>,
    pending: Option<NfcProfile>,
    handled: u64,
    delivered: Option<Delivered>,
    create: fn() -> Result<Box<dyn NfcController>, String>,
    transports: fn() -> Transports,
}

impl Default for Panel {
    fn default() -> Self {
        Self {
            owner: Default::default(),
            backend: None,
            error: None,
            pending: None,
            handled: 0,
            delivered: None,
            create: factory,
            transports: transport_capabilities,
        }
    }
}

impl Panel {
    pub(super) fn is_active(&mut self) -> bool {
        self.status().state.is_active()
    }

    fn status(&mut self) -> NfcStatus {
        let backend = &self.backend;
        let mut status = NfcStatus::default();
        self.owner.activity(|| {
            status = backend
                .as_ref()
                .map_or_else(NfcStatus::default, |b| b.status());
            activity(status.state)
        });
        status
    }

    /// Copies a newly finished read once; refusals are shown, never copied.
    pub(super) fn maintain(&mut self, context: &egui::Context) {
        if let Some(profile) = self.owner.take_ready(&mut self.pending) {
            self.error = self.start(profile).err();
        }
        let status = self.status();
        if status.state.is_active() {
            context.request_repaint_after(std::time::Duration::from_millis(100));
        }
        let Some(outcome) = status.outcome.filter(|_| status.completion > self.handled) else {
            return;
        };
        self.handled = status.completion;
        let mut detail = status.detail;
        if let Outcome::Read(tag) = outcome.as_ref() {
            let text = clipboard_text(tag);
            if text.is_empty() {
                detail.push_str(" The records contain no text to copy.");
            } else {
                context.copy_text(text);
                detail.push_str(" Copied to the clipboard.");
            }
        }
        self.delivered = Some(Delivered {
            target: self.owner.target().cloned(),
            outcome,
            detail,
        });
    }

    pub(super) fn view(&mut self, selected: &Identity) -> ResourceView {
        use blent_config::workspace::{project, Observation};
        let backend = &self.backend;
        let activity = self.owner.activity(|| {
            activity(
                backend
                    .as_ref()
                    .map_or(NfcState::Idle, |b| b.status().state),
            )
        });
        let owner =
            (self.backend.is_some() || activity == Activity::Stopping).then_some(Observation {
                target: self.owner.target(),
                activity,
            });
        let supported = crate::resource_workspace::supports((self.transports)(), selected);
        project(selected, supported, owner)
    }

    /// The selected identity is copied at click time; later selection changes
    /// cannot retarget this attempt.
    pub(super) fn start_for(&mut self, selected: &Identity) {
        let mut profile = NfcProfile::default();
        crate::resource_workspace::set_target(selected, &mut profile.serial, &mut profile.usb_peer);
        self.error = self.start(profile).err();
    }

    /// Rejects invalid profiles and connections this host cannot read through,
    /// even when a caller bypasses the disabled button.
    fn admissible(&self, profile: &NfcProfile) -> Result<Option<Identity>, String> {
        profile.validate().map_err(|e| e.to_string())?;
        let target = crate::media_owner::identity(profile.target().map_err(|e| e.to_string())?);
        let transports = (self.transports)();
        let supported = |selected| crate::resource_workspace::supports(transports, selected);
        if !target.as_ref().map_or(transports.adb, supported) {
            return Err("NFC reading is unavailable for this connection.".into());
        }
        Ok(target)
    }

    fn start(&mut self, profile: NfcProfile) -> Result<(), String> {
        let target = self.admissible(&profile)?;
        let backend = &self.backend;
        let observed = || {
            activity(
                backend
                    .as_ref()
                    .map_or(NfcState::Idle, |b| b.status().state),
            )
        };
        if self.owner.needs_release(&target, observed) {
            // A finished read for another tablet retires before this one starts.
            self.stop();
            self.pending = Some(profile);
            return Ok(());
        }
        self.owner.prepare(&target)?;
        if self.backend.is_none() {
            self.backend = Some((self.create)()?);
        }
        let backend = self.backend.as_ref().unwrap();
        let start = backend.start(profile).map_err(|e| format!("{e:#}"))?;
        self.owner.admit(target, start);
        Ok(())
    }

    pub(super) fn stop(&mut self) {
        self.pending = None;
        if let Some(backend) = self.backend.take() {
            self.owner.release(backend.close());
        }
    }

    pub(super) fn target(&self) -> Option<&Identity> {
        self.owner.target()
    }

    /// Shows status and the last result only for the selected tablet.
    pub(super) fn card(&mut self, ui: &mut egui::Ui, selected: &Identity) {
        let view = self.view(selected);
        let status = self.status();
        egui::Frame::group(ui.style()).inner_margin(16.0).show(ui, |ui| {
            ui.set_min_width((ui.available_width() - 2.0).max(0.0));
            ui.heading("NFC tag");
            ui.label(describe(view, &status));
            if let Some(error) = &self.error {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
            ui.horizontal_wrapped(|ui| self.buttons(ui, selected, view));
            self.result(ui, selected, view);
            ui.small("Reads one tag held to the tablet and copies its text. Blent never writes tags or opens their contents.");
        });
    }

    fn buttons(&mut self, ui: &mut egui::Ui, selected: &Identity, view: ResourceView) {
        if view.can_stop() {
            if crate::workspace_style::resource_stop(ui, "Stop NFC read", true).clicked() {
                self.stop();
            }
        } else if ui
            .add_enabled(view.can_start(), egui::Button::new("Read NFC tag"))
            .clicked()
        {
            self.start_for(selected);
        }
    }

    fn result(&self, ui: &mut egui::Ui, selected: &Identity, view: ResourceView) {
        let Some(delivered) = &self.delivered else {
            return;
        };
        if delivered.target.as_ref() != Some(selected) || view.can_stop() {
            return;
        }
        ui.label(&delivered.detail);
        if let Outcome::Read(tag) = delivered.outcome.as_ref() {
            let technologies: Vec<_> = tag.technology_names().collect();
            ui.small(format!("Technologies: {}", technologies.join(", ")));
        }
    }
}

fn describe(view: ResourceView, status: &NfcStatus) -> String {
    match view {
        ResourceView::Here(activity) if activity.is_active() || activity == Activity::Failed => {
            status.detail.clone()
        }
        ResourceView::Here(_) | ResourceView::NotStarted => "Ready to read one tag.".into(),
        ResourceView::Elsewhere(_) => "Reading for another tablet.".into(),
        ResourceView::Unavailable => "NFC reading is unavailable for this connection.".into(),
    }
}

fn activity(state: NfcState) -> Activity {
    match state {
        NfcState::Idle | NfcState::Finished => Activity::Off,
        NfcState::Starting => Activity::Starting,
        NfcState::Waiting => Activity::Waiting,
        NfcState::Stopping => Activity::Stopping,
        NfcState::Failed => Activity::Failed,
    }
}

fn transport_capabilities() -> Transports {
    #[cfg(target_os = "linux")]
    return blent::nfc::transport_capabilities();
    #[cfg(not(target_os = "linux"))]
    Transports::default()
}

fn factory() -> Result<Box<dyn NfcController>, String> {
    #[cfg(target_os = "linux")]
    return blent::nfc_control::Controller::new(blent::nfc::run)
        .map(|controller| Box::new(controller) as Box<dyn NfcController>)
        .map_err(|e| e.to_string());
    #[cfg(not(target_os = "linux"))]
    Err("NFC reading is not implemented on this operating system".into())
}

#[cfg(test)]
mod tests;
