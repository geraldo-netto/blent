//! Portable USB pairing widgets. Immutable views authorize commands; an independent
//! client owns native work and real retirement across GUI refresh/replacement.
use blent_config::connection::{
    control::{Command, State},
    control_client::{Client, Phase, Status, ViewWake},
    control_view::{same_snapshot, View},
    pairing::Ticket,
};
use eframe::egui;
use std::{collections::BTreeMap, time::Duration};
mod backend;
pub(crate) use backend::SUPPORTED as DIRECT_USB_SUPPORTED;
mod tablets;

use blent_config::workspace::Device;
use std::sync::Arc;

struct Choice {
    ticket: Ticket,
    remember: bool,
}
pub(super) struct Panel {
    source: Option<Box<dyn backend::Source>>,
    create: fn() -> Result<Box<dyn backend::Source>, String>,
    // Drop the subscription before the client closes. A wake in flight holds
    // only its own context clone and never borrows the panel or client.
    wake: Option<Arc<ViewWake>>,
    client: Option<Box<dyn Client>>,
    pending: Option<u64>,
    error: Option<String>,
    tablet_view: Option<View>,
    projected: Arc<[Device]>,
    choices: BTreeMap<u64, Choice>,
}
impl Default for Panel {
    fn default() -> Self {
        Self {
            source: None,
            create: backend::create,
            wake: None,
            client: None,
            pending: None,
            error: None,
            tablet_view: None,
            projected: Arc::default(),
            choices: BTreeMap::new(),
        }
    }
}
impl Panel {
    pub(super) fn tablets(&mut self) -> Arc<[Device]> {
        let view = self
            .refresh()
            .filter(|status| matches!(status.phase, Phase::Ready | Phase::Busy))
            .and_then(|status| status.view);
        if !same_snapshot(self.tablet_view.as_ref(), view.as_ref()) {
            self.projected = view.as_ref().map_or_else(Arc::default, |current| {
                let snapshot = current.snapshot();
                snapshot
                    .links()
                    .iter()
                    .filter_map(|(id, link)| tablets::project(snapshot, *id, link))
                    .collect()
            });
            self.tablet_view = view;
        }
        self.projected.clone()
    }
    pub(super) fn show(&mut self, ui: &mut egui::Ui) {
        let status = self.refresh();
        ui.heading("Direct USB");
        ui.label("Pair Blent with a tablet over USB without USB debugging.");
        self.controls(ui);
        if let Some(status) = &status {
            self.summary(ui, status);
        }
        if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        if self.pending.is_some() {
            ui.label("Waiting for command confirmation…");
        }
        if let Some(view) = status.and_then(|status| status.view) {
            self.devices(ui, &view);
            self.links(ui, &view);
            self.saved(ui, &view);
        }
        if self.client.as_ref().is_some_and(|client| !client.retired()) {
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        }
    }
    fn summary(&self, ui: &mut egui::Ui, status: &Status) {
        ui.label(phase_label(status.phase));
        if matches!(status.phase, Phase::Failed | Phase::Closed)
            && self.client.as_ref().is_some_and(|client| !client.retired())
        {
            ui.label("Waiting for native cleanup; retry unavailable.");
        }
    }
    fn refresh(&mut self) -> Option<Status> {
        let status = self.client.as_ref()?.status();
        if let Some(id) = self.pending {
            self.complete(&status, id);
        }
        if self.error.is_none() {
            self.error = status.message.clone();
        }
        self.choices.retain(|connection, choice| {
            status
                .view
                .as_ref()
                .and_then(|view| view.snapshot().links().get(connection))
                .is_some_and(|link| {
                    link.state == State::Pending && link.ticket.as_ref() == Some(&choice.ticket)
                })
        });
        Some(status)
    }
    fn complete(&mut self, status: &Status, id: u64) {
        if let Some(outcome) = status.outcome.as_ref().filter(|outcome| outcome.id == id) {
            self.pending = None;
            self.error = outcome.error.clone();
        } else if matches!(status.phase, Phase::Closing | Phase::Closed | Phase::Failed) {
            self.pending = None;
            self.error = Some(format!("Command result is unconfirmed. Reconnect and inspect current state before trying again. {}", status.message.as_deref().unwrap_or_default()));
        }
    }
    fn start(&mut self, context: &egui::Context) -> Result<(), String> {
        if self.client.as_ref().is_some_and(|client| !client.retired()) {
            return Err("Previous connection controls are still stopping.".into());
        }
        if self.source.is_none() {
            self.source = Some((self.create)()?);
        }
        let context = context.clone();
        let wake: Arc<ViewWake> = Arc::new(move || context.request_repaint());
        let client = self.source.as_mut().unwrap().start(Arc::downgrade(&wake))?;
        self.wake = Some(wake);
        self.client = Some(client);
        self.pending = None;
        self.choices.clear();
        Ok(())
    }
    fn send(&mut self, view: &View, command: Command) {
        if self.pending.is_some() {
            return;
        }
        let result = view
            .prepare(command)
            .map_err(|error| error.to_string())
            .and_then(|action| {
                self.client
                    .as_ref()
                    .ok_or("Connection controls are closed".to_string())?
                    .submit(action)
                    .map_err(|error| format!("Command not queued: {error:?}"))
            });
        match result {
            Ok(id) => {
                self.pending = Some(id);
                self.error = None;
            }
            Err(error) => self.error = Some(error),
        }
    }
    fn controls(&mut self, ui: &mut egui::Ui) {
        if !DIRECT_USB_SUPPORTED {
            ui.label("ADB-free USB connections are not supported on this operating system.");
        }
        let available = self.client.as_ref().is_none_or(|client| client.retired());
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    available && DIRECT_USB_SUPPORTED,
                    egui::Button::new("Find USB devices"),
                )
                .clicked()
            {
                self.error = self.start(ui.ctx()).err();
            }
            if ui
                .add_enabled(!available, egui::Button::new("Stop discovering"))
                .clicked()
            {
                if let Some(client) = &self.client {
                    client.close();
                }
            }
        });
        ui.small("Stopping discovery or closing this window leaves connected tablets running. Use Disconnect to stop a connection.");
    }
    fn devices(&mut self, ui: &mut egui::Ui, view: &View) {
        ui.separator();
        ui.strong("USB devices");
        if !view.snapshot().inventory_available() {
            ui.label("USB inventory unavailable. Existing connections and saved tablets remain manageable.");
            return;
        }
        if view.snapshot().devices().is_empty() {
            ui.label("No USB devices found. Connect your tablet and open Blent.");
            return;
        }
        let devices: Vec<_> = view.snapshot().devices().iter().collect();
        let count = device_columns(ui.available_width()).min(devices.len());
        for row in devices.chunks(count) {
            ui.columns(count, |columns| {
                for (column, (target, device)) in columns.iter_mut().zip(row) {
                    column.push_id(("device", target), |ui| {
                        ui.group(|ui| {
                            ui.set_min_width(ui.available_width());
                            self.device(ui, view, **target, device);
                        });
                    });
                }
            });
            ui.add_space(4.0);
        }
    }
    fn device(
        &mut self,
        ui: &mut egui::Ui,
        view: &View,
        target: u64,
        device: &blent_config::connection::control_view::Device,
    ) {
        device_description(ui, device);
        if let Some(connection) = device.connection {
            ui.strong(device_state_label(
                view.snapshot().links()[&connection].state,
            ));
        }
        device_availability(ui, device.availability);
        ui.horizontal_wrapped(|ui| {
            ui.small(format!(
                "USB {:04x}:{:04x} · Device {target}",
                device.vendor, device.product
            ));
            if ui
                .add_enabled(
                    self.pending.is_none()
                        && device.connection.is_none()
                        && device.availability
                            == blent_config::connection::control::Availability::Available,
                    egui::Button::new("Connect"),
                )
                .clicked()
            {
                self.send(
                    view,
                    Command::Connect {
                        revision: view.snapshot().revision(),
                        target,
                    },
                );
            }
        });
    }
    fn links(&mut self, ui: &mut egui::Ui, view: &View) {
        for (connection, link) in view.snapshot().links() {
            ui.push_id(("link", connection), |ui| {
                ui.separator();
                ui.label(format!(
                    "Connection {connection}: {}",
                    link_label(link.state)
                ));
                if let Some(ticket) = &link.ticket {
                    fingerprint(ui, "Computer", view.snapshot().computer().as_str());
                    fingerprint(ui, "Tablet", ticket.peer.as_str());
                    ui.label(if link.trusted {
                        "Tablet remembered"
                    } else {
                        "Tablet not remembered"
                    });
                    if link.state == State::Pending {
                        self.pair(ui, view, *connection, ticket);
                    }
                }
                if ui
                    .add_enabled(
                        self.pending.is_none()
                            && !matches!(link.state, State::Closing | State::Quarantined),
                        egui::Button::new("Disconnect"),
                    )
                    .clicked()
                {
                    self.send(
                        view,
                        Command::Disconnect {
                            connection: *connection,
                            ticket: link.ticket.clone(),
                        },
                    );
                }
            });
        }
    }
    fn pair(&mut self, ui: &mut egui::Ui, view: &View, connection: u64, ticket: &Ticket) {
        let choice = self.choices.entry(connection).or_insert_with(|| Choice {
            ticket: ticket.clone(),
            remember: true,
        });
        ui.label("Compare each fingerprint with the same label on the tablet. Approve only when both match.");
        ui.add_enabled(
            self.pending.is_none(),
            egui::Checkbox::new(&mut choice.remember, "Remember this tablet"),
        );
        let remember = choice.remember;
        ui.horizontal_wrapped(|ui| {
            for (label, allow) in [("Approve tablet", true), ("Deny", false)] {
                if ui
                    .add_enabled(self.pending.is_none(), egui::Button::new(label))
                    .clicked()
                {
                    self.send(
                        view,
                        Command::Decide {
                            connection,
                            ticket: ticket.clone(),
                            allow,
                            remember: allow && remember,
                        },
                    );
                }
            }
        });
    }
    fn saved(&mut self, ui: &mut egui::Ui, view: &View) {
        ui.separator();
        ui.strong("Remembered tablets");
        if view.snapshot().saved().is_empty() {
            ui.label("No tablets remembered.");
        }
        for peer in view.snapshot().saved().values() {
            ui.push_id(("saved", peer.as_str()), |ui| {
                fingerprint(ui, "Tablet", peer.as_str());
                if ui
                    .add_enabled(self.pending.is_none(), egui::Button::new("Forget tablet"))
                    .clicked()
                {
                    self.send(view, Command::Revoke { peer: peer.clone() });
                }
            });
        }
    }
}
// Match the workspace's row-of-columns layout; widths are egui logical points.
fn device_columns(width: f32) -> usize {
    if !width.is_finite() {
        return 1;
    }
    ((width / 280.0).floor() as usize).clamp(1, 8)
}

fn device_availability(
    ui: &mut egui::Ui,
    availability: blent_config::connection::control::Availability,
) {
    use blent_config::connection::control::Availability;
    match availability {
        Availability::Available => {}
        Availability::Debugging => {
            ui.strong("Reserved for USB debugging");
            ui.small("Use Tablets for display sharing. Turn USB debugging off to use this connection mode.");
        }
        Availability::Unknown => {
            ui.strong("USB availability unknown");
            ui.small("Refresh discovery before connecting.");
        }
    }
}

fn device_state_label(state: State) -> &'static str {
    match state {
        State::Discovering => "Connecting",
        State::Pending => "Awaiting approval",
        State::Approved => "Verifying connection",
        State::Authenticated => "Connected",
        State::Closing => "Disconnecting",
        State::Quarantined => "Cleanup pending",
    }
}
fn device_description(ui: &mut egui::Ui, device: &blent_config::connection::control_view::Device) {
    let model = device.names.model();
    ui.strong(if model.is_empty() {
        "Model unavailable"
    } else {
        model
    });
    let manufacturer = device.names.manufacturer();
    if manufacturer.is_empty() {
        ui.label("Manufacturer unavailable");
    } else {
        ui.label(format!("Manufacturer: {manufacturer}"));
    }
    ui.small(if device.accessory {
        "Android accessory mode"
    } else {
        "Tablet support unconfirmed"
    });
}
fn fingerprint(ui: &mut egui::Ui, label: &str, value: &str) {
    ui.label(format!("{label} fingerprint (SHA-256)"));
    // Fixed-sized digest is displayed in full and remains selectable/copyable.
    ui.add(
        egui::Label::new(egui::RichText::new(value).monospace())
            .wrap()
            .selectable(true),
    );
}
fn phase_label(phase: Phase) -> &'static str {
    match phase {
        Phase::Connecting => "Connecting to USB service…",
        Phase::Ready => "USB status ready",
        Phase::Busy => "Refreshing USB status…",
        Phase::Closing => "Stopping discovery; waiting for cleanup…",
        Phase::Closed => "Discovery stopped",
        Phase::Failed => "USB connection controls failed",
    }
}
fn link_label(state: State) -> &'static str {
    match state {
        State::Discovering => "identifying tablet",
        State::Pending => "approval required",
        State::Approved => "verifying secure connection",
        State::Authenticated => "secure connection established",
        State::Closing => "disconnecting",
        State::Quarantined => "cleanup incomplete; replacement unavailable",
    }
}
#[cfg(test)]
mod tests;
