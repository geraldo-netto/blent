//! Stateless frame presentation; owners and native effects stay in their panels.
use crate::{App, AudioDirection, Status, Tab};
use blent_config::{
    connection::media::Transports,
    tablets::Identity,
    workspace::{Activity, Resource, ResourceView},
};
use blent_config::{
    display_control::{Assignment, Command as DisplayCommand, Phase as DisplayPhase, Snapshot},
    workspace::{Catalog, Device, Presence},
};
use eframe::egui;
use std::sync::Arc;

// Four resources stay in complete rows; widths are egui logical points.
fn resource_columns(width: f32) -> usize {
    if width >= 1280.0 {
        4
    } else if width >= 620.0 {
        2
    } else {
        1
    }
}

// Keep one immutable projection. All inputs are bounded by their source contracts.
pub(super) struct Projection {
    tablets: Arc<[Device]>,
    display: Option<Arc<blent_config::display_control::Snapshot>>,
    connected: Arc<[Device]>,
    targets: [Option<Identity>; 5],
    devices: Arc<[Device]>,
}

impl Projection {
    fn same_inventory(&self, status: &Status) -> bool {
        status.tablets == self.tablets && status.display == self.display
    }
}

impl App {
    pub(super) fn workspace_devices(&mut self, status: &Arc<Status>) -> Arc<[Device]> {
        let connected = self.connection.tablets();
        let targets = [
            self.camera.target(),
            self.microphone.target(),
            self.speakers.target(),
            self.nfc.target(),
            self.selected.as_ref(),
        ];
        if let Some(cache) = &self.workspace {
            if cache.same_inventory(status)
                && Arc::ptr_eq(&connected, &cache.connected)
                && cache.targets.each_ref().map(Option::as_ref) == targets
            {
                return cache.devices.clone();
            }
        }
        let (catalog, result) = collect_workspace_devices(status, &connected, targets);
        let devices: Arc<[Device]> = catalog.into_devices().into();
        if let Err(error) = result {
            self.workspace = None;
            self.message = format!("Tablet list incomplete: {error}");
            self.feedback_area = crate::FeedbackArea::Display;
        } else {
            self.workspace = Some(Projection {
                tablets: status.tablets.clone(),
                display: status.display.clone(),
                connected,
                targets: targets.map(|id| id.cloned()),
                devices: devices.clone(),
            });
        }
        devices
    }

    pub(super) fn reconcile_selection(&mut self, devices: &[Device]) {
        if self.selected.is_none() {
            self.selected = devices.first().map(|device| device.identity().clone());
        }
    }

    pub(super) fn tablet_selector(&mut self, ui: &mut egui::Ui, devices: &[Device]) {
        let compact = ui.ctx().screen_rect().width() < 860.0;
        if compact {
            let selected = devices
                .iter()
                .find(|device| Some(device.identity()) == self.selected.as_ref())
                .map_or("Choose tablet", |device| device.name());
            egui::ComboBox::from_id_salt("selected-tablet")
                .selected_text(selected)
                .width((ui.available_width() - 40.0).max(0.0))
                .wrap_mode(egui::TextWrapMode::Truncate)
                .show_ui(ui, |ui| self.tablet_choices(ui, devices));
        } else {
            self.tablet_choices(ui, devices);
        }
        if let Some(device) = devices
            .iter()
            .find(|device| Some(device.identity()) == self.selected.as_ref())
        {
            if compact {
                ui.small(presence(device.presence()));
            }
            if let Some(hint) = offline_recovery(device) {
                ui.small(hint);
            }
        }
        self.tablet_tools(ui);
    }

    fn tablet_tools(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            if ui.button("Connect tablet").clicked() {
                self.tab = Tab::Connections;
            }
            if ui.button("Refresh tablets").clicked() {
                if let Some(worker) = &self._status_worker {
                    worker.refresh();
                }
            }
        });
    }

    fn tablet_choices(&mut self, ui: &mut egui::Ui, devices: &[Device]) {
        for device in devices {
            let selected = ui
                .push_id(identity_key(device.identity()), |ui| {
                    ui.selectable_label(
                        self.selected.as_ref() == Some(device.identity()),
                        device.name(),
                    )
                    .on_hover_text(device.identity().label())
                    .clicked()
                })
                .inner;
            if selected {
                self.selected = Some(device.identity().clone());
            }
            ui.small(presence(device.presence()));
        }
    }

    pub(super) fn show_resources(&mut self, ui: &mut egui::Ui, status: &Status) {
        if let Some(error) = &status.inventory_error {
            ui.colored_label(
                ui.visuals().error_fg_color,
                format!("Tablet discovery: {error}"),
            );
        }
        let Some(selected) = self.selected.clone() else {
            ui.heading("Connect your first tablet");
            ui.label("Use your tablet as a display, camera, microphone or speakers.");
            if ui.button("Open Connections").clicked() {
                self.tab = Tab::Connections;
            }
            crate::connection_guidance::show(
                ui,
                crate::connection_settings::DIRECT_USB_SUPPORTED,
                status.adb_ok,
            );
            return;
        };
        ui.small(format!("Selected tablet: {}", selected.label()));
        ui.small("Start/Stop affects only this tablet and resource. Close minimizes during camera/audio sharing.");
        self.show_feedback(ui, crate::FeedbackArea::Display);
        let resources = [
            Resource::Display,
            Resource::Camera,
            Resource::Microphone,
            Resource::Speakers,
        ];
        let columns = resource_columns(ui.available_width());
        for row in resources.chunks(columns) {
            ui.columns(columns, |columns| {
                for (column, resource) in columns.iter_mut().zip(row) {
                    self.resource_card(column, status, &selected, *resource);
                }
            });
            ui.add_space(12.0);
        }
        self.nfc.card(ui, &selected);
        ui.add_space(12.0);
        ui.small("Saving preferences never starts camera or audio. External media activity may be unconfirmed.");
    }

    fn resource_card(
        &mut self,
        ui: &mut egui::Ui,
        status: &Status,
        selected: &Identity,
        resource: Resource,
    ) {
        let (view, error) = self.resource_view(status, selected, resource);
        if resource == Resource::Display && !status.daemon_running {
            ui.small("Display service stopped. Start service in Settings; it discovers all eligible tablets.");
        }
        let enabled = self.resource_buttons_enabled(status, resource);
        let action = ui
            .push_id(identity_key(selected), |ui| {
                let phase = (resource == Resource::Display)
                    .then(|| display_assignment(status.display.as_deref()?, selected))
                    .flatten()
                    .map(|assignment| assignment.phase);
                card(ui, resource, view, enabled, error.as_deref(), phase)
            })
            .inner;
        if let Some(action) = action {
            self.resource_action(status, selected, resource, action);
        }
        if resource != Resource::Display && view.can_stop() {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(100));
        }
    }

    fn resource_buttons_enabled(&self, status: &Status, resource: Resource) -> bool {
        resource != Resource::Display || (!self.busy() && status.display.is_some())
    }

    pub(super) fn resource_view(
        &mut self,
        status: &Status,
        selected: &Identity,
        resource: Resource,
    ) -> (ResourceView, Option<String>) {
        if let Some(mut media) = self.media(resource) {
            media.view(selected)
        } else {
            (display_view(status, selected), status.display_error.clone())
        }
    }

    pub(super) fn tablet_display_session(
        &mut self,
        ui: &mut egui::Ui,
        status: &Status,
        selected: &Identity,
    ) {
        let view = display_view(status, selected);
        let phase = status
            .display
            .as_deref()
            .and_then(|snapshot| display_assignment(snapshot, selected))
            .map(|assignment| assignment.phase);
        crate::workspace_style::group(ui, "Display session", |ui| {
            let description = if view == ResourceView::Here(Activity::InUse) {
                "Display assigned · video not verified".into()
            } else {
                label(view)
            };
            ui.label(description);
            let controls = ui.horizontal_wrapped(|ui| {
                display_buttons(
                    ui,
                    view,
                    self.resource_buttons_enabled(status, Resource::Display),
                    phase,
                )
            });
            if let Some(action) = controls.inner {
                self.resource_action(status, selected, Resource::Display, action);
            }
            display_pause_detail(ui, phase.filter(|_| view.can_stop()));
        });
    }

    fn resource_action(
        &mut self,
        status: &Status,
        selected: &Identity,
        resource: Resource,
        action: Action,
    ) {
        match action {
            Action::Configure => self.configure_resource(status, selected, resource),
            Action::Start => self.start_resource(status, selected, resource),
            Action::Stop => self.stop_resource(status, selected, resource),
            Action::Pause(paused) => self.display_pause(status, selected, paused),
        }
    }

    fn configure_resource(&mut self, status: &Status, selected: &Identity, resource: Resource) {
        if resource == Resource::Camera {
            let name = status
                .tablets
                .iter()
                .find(|device| device.identity() == selected)
                .map_or_else(
                    || selected.label().to_owned(),
                    |device| device.name().to_owned(),
                );
            self.camera.configure_target(selected.clone(), name);
        }
        self.tab = resource_tab(resource);
    }

    fn start_resource(&mut self, status: &Status, selected: &Identity, resource: Resource) {
        if let Some(mut media) = self.media(resource) {
            media.start_for(selected);
        } else {
            self.display_action(status, selected, true);
        }
    }

    fn stop_resource(&mut self, status: &Status, selected: &Identity, resource: Resource) {
        if let Some(mut media) = self.media(resource) {
            media.stop();
        } else {
            self.display_action(status, selected, false);
        }
    }

    fn media(&mut self, resource: Resource) -> Option<Media<'_>> {
        let options = &self.draft.edited;
        match resource {
            Resource::Display => None,
            Resource::Camera => Some(Media::Camera(&mut self.camera, &options.camera.options)),
            Resource::Microphone => Some(Media::Audio(
                &mut self.microphone,
                &options.audio.microphone,
            )),
            Resource::Speakers => Some(Media::Audio(&mut self.speakers, &options.audio.speakers)),
        }
    }

    pub(super) fn display_action(&mut self, status: &Status, selected: &Identity, enabled: bool) {
        let Some(snapshot) = &status.display else {
            return;
        };
        let target = selected.clone();
        let expected = display_assignment(snapshot, selected).map(|assignment| assignment.lease);
        let command = blent_config::display_control::Command::Set {
            owner: snapshot.owner.clone(),
            target,
            enabled,
            expected: if enabled { None } else { expected },
        };
        let pid = status.daemon_pid;
        self.run_action(
            crate::FeedbackArea::Display,
            &format!(
                "{} display for {}",
                if enabled { "Start" } else { "Disconnect" },
                selected.label()
            ),
            move || crate::platform::display_command(pid, &command),
        );
    }

    fn display_pause(&mut self, status: &Status, selected: &Identity, paused: bool) {
        let Some(snapshot) = status.display.as_ref() else {
            return;
        };
        let Some(assignment) = display_assignment(snapshot, selected) else {
            return;
        };
        let command = DisplayCommand::Pause {
            owner: snapshot.owner.clone(),
            target: selected.clone(),
            expected: assignment.lease,
            paused,
        };
        let pid = status.daemon_pid;
        self.run_action(
            crate::FeedbackArea::Display,
            pause_label(paused),
            move || crate::platform::display_command(pid, &command),
        );
    }
}

fn pause_label(paused: bool) -> &'static str {
    if paused {
        "Pause display"
    } else {
        "Resume display"
    }
}

enum Media<'a> {
    Camera(
        &'a mut crate::camera_settings::Panel,
        &'a blent_config::camera::CameraProfile,
    ),
    Audio(
        &'a mut crate::audio_settings::Panel,
        &'a blent_config::audio::AudioOptions,
    ),
}

impl Media<'_> {
    fn view(&mut self, selected: &Identity) -> (ResourceView, Option<String>) {
        match self {
            Self::Camera(panel, _) => (
                panel.view(selected),
                panel.error_for(selected).map(str::to_owned),
            ),
            Self::Audio(panel, _) => (
                panel.view(selected),
                panel.error_for(selected).map(str::to_owned),
            ),
        }
    }

    fn start_for(&mut self, selected: &Identity) {
        match self {
            Self::Camera(panel, options) => panel.start_for(selected, options),
            Self::Audio(panel, options) => panel.start_for(selected, options),
        }
    }

    fn stop(&mut self) {
        match self {
            Self::Camera(panel, _) => panel.stop(),
            Self::Audio(panel, _) => panel.stop(),
        }
    }
}

fn identity_key(identity: &Identity) -> (&'static str, &str) {
    match identity {
        Identity::Adb(serial) => ("adb", serial),
        Identity::UsbPeer(peer) => ("usb", peer.as_str()),
    }
}

pub(super) fn presence(presence: Presence) -> &'static str {
    match presence {
        Presence::Connected => "Connected",
        Presence::Available => "Available to connect",
        Presence::Offline => "ADB offline",
        Presence::Unknown => "Connection unconfirmed",
    }
}

pub(super) fn offline_recovery(device: &Device) -> Option<&'static str> {
    use blent_config::adb::{transport_of, Transport};
    if device.presence() != Presence::Offline {
        return None;
    }
    let serial = device.identity().adb_serial()?;
    Some(match transport_of(serial) {
        Transport::Usb => "Reconnect the USB cable or toggle USB debugging on the tablet.",
        Transport::Network => {
            "Check the tablet's network connection, then reconnect in Connections."
        }
    })
}

fn collect_workspace_devices(
    status: &Status,
    connected: &[Device],
    targets: [Option<&Identity>; 5],
) -> (Catalog, Result<(), String>) {
    let devices = status.tablets.iter().chain(connected).cloned().map(Ok);
    let (mut catalog, result) = Catalog::from_devices(devices);
    let result = result
        .map_err(|error| error.to_string())
        .and_then(|()| add_workspace_targets(&mut catalog, status, targets));
    (catalog, result)
}

fn add_workspace_targets(
    catalog: &mut Catalog,
    status: &Status,
    targets: [Option<&Identity>; 5],
) -> Result<(), String> {
    if let Some(display) = &status.display {
        add_display_devices(catalog, display)?;
    }
    for target in targets.into_iter().flatten() {
        if !catalog.contains(target) {
            let device = Device::new(target.clone(), target.label(), Presence::Unknown, false)
                .map_err(|error| error.to_string())?;
            catalog.insert(device).map_err(|error| error.to_string())?;
        }
    }
    Ok(())
}

fn add_display_devices(
    catalog: &mut Catalog,
    snapshot: &blent_config::display_control::Snapshot,
) -> Result<(), String> {
    snapshot.validate().map_err(|error| error.to_string())?;
    for assignment in &snapshot.assignments {
        let identity = &assignment.target;
        let device = Device::new(
            identity.clone(),
            identity.label(),
            Presence::Unknown,
            assignment.phase.assigned(),
        )
        .map_err(|error| error.to_string())?;
        catalog.insert(device).map_err(|error| error.to_string())?;
    }
    Ok(())
}

fn resource_tab(resource: Resource) -> Tab {
    match resource {
        Resource::Display => Tab::Display,
        Resource::Camera => Tab::Camera,
        Resource::Microphone => Tab::Audio(AudioDirection::Microphone),
        Resource::Speakers => Tab::Audio(AudioDirection::Speakers),
    }
}

pub(super) fn display_assignment<'a>(
    snapshot: &'a Snapshot,
    selected: &Identity,
) -> Option<&'a Assignment> {
    snapshot
        .assignments
        .iter()
        .find(|assignment| &assignment.target == selected)
}

fn display_view(status: &Status, selected: &Identity) -> ResourceView {
    use blent_config::display_control::Phase;
    if !crate::capabilities().display || !status.daemon_running {
        return ResourceView::Unavailable;
    }
    let Some(snapshot) = &status.display else {
        return ResourceView::Here(Activity::Unknown);
    };
    let Some(assignment) = display_assignment(snapshot, selected) else {
        return ResourceView::NotStarted;
    };
    ResourceView::Here(match assignment.phase {
        Phase::Starting => Activity::Starting,
        Phase::Assigned | Phase::PauseReady => Activity::InUse,
        Phase::Pausing | Phase::PauseFailed => Activity::Waiting,
        Phase::Paused => Activity::Paused,
        Phase::Stopping => Activity::Stopping,
    })
}

pub(super) fn set_target(
    selected: &Identity,
    serial: &mut Option<String>,
    peer: &mut Option<String>,
) {
    match selected {
        Identity::Adb(value) => {
            *serial = Some(value.clone());
            *peer = None;
        }
        Identity::UsbPeer(value) => {
            *serial = None;
            *peer = Some(value.as_str().to_owned());
        }
    }
}

pub(super) fn supports(transports: Transports, selected: &Identity) -> bool {
    match selected {
        Identity::Adb(_) => transports.adb,
        Identity::UsbPeer(_) => transports.usb,
    }
}

pub(super) fn title(resource: Resource) -> &'static str {
    match resource {
        Resource::Display => "Display & input",
        Resource::Camera => "Camera",
        Resource::Microphone => "Microphone",
        Resource::Speakers => "Speakers",
    }
}

fn activity(value: Activity) -> &'static str {
    match value {
        Activity::Unknown => "Activity unconfirmed · open Configure to check status",
        Activity::Off => "Stopped here",
        Activity::Starting => "Starting…",
        Activity::Waiting => "Waiting for tablet permission or video",
        Activity::InUse => "In use",
        Activity::Paused => "Waiting for host availability",
        Activity::Stopping => "Stopping · waiting for cleanup",
        Activity::Failed => "Unavailable · open Configure for recovery details",
    }
}

pub(super) fn label(view: ResourceView) -> String {
    match view {
        ResourceView::Unavailable => "Unavailable on this backend or connection".into(),
        ResourceView::NotStarted => "Not started here".into(),
        ResourceView::Here(value) => activity(value).into(),
        ResourceView::Elsewhere(value) => {
            format!("Reserved for another tablet · {}", activity(value))
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Action {
    Start,
    Stop,
    Pause(bool),
    Configure,
}

pub(super) fn card(
    ui: &mut egui::Ui,
    resource: Resource,
    view: ResourceView,
    enabled: bool,
    error: Option<&str>,
    phase: Option<DisplayPhase>,
) -> Option<Action> {
    let response = ui.push_id(title(resource), |ui| {
        let frame = egui::Frame::group(ui.style()).inner_margin(16.0);
        frame.show(ui, |ui| {
            ui.set_min_width((ui.available_width() - 2.0).max(0.0));
            ui.heading(title(resource));
            let status =
                if resource == Resource::Display && view == ResourceView::Here(Activity::InUse) {
                    "Display assigned · video not verified".into()
                } else {
                    label(view)
                };
            ui.label(status);
            if let Some(error) = error {
                resource_error(ui, error);
            }
            ui.add_space(8.0);
            let controls =
                ui.horizontal_wrapped(|ui| resource_buttons(ui, resource, view, enabled, phase));
            if resource == Resource::Display {
                display_pause_detail(ui, phase.filter(|_| view.can_stop()));
            } else {
                ui.small(
                    "Open Blent on tablet to allow this resource. Pairing grants no media access.",
                );
            }
            controls.inner
        })
    });
    response.inner.inner
}

fn resource_buttons(
    ui: &mut egui::Ui,
    resource: Resource,
    view: ResourceView,
    enabled: bool,
    phase: Option<DisplayPhase>,
) -> Option<Action> {
    let action = if resource == Resource::Display {
        display_buttons(ui, view, enabled, phase)
    } else {
        media_button(ui, resource, view, enabled)
    };
    if ui
        .button(format!("Configure {}", title(resource).to_lowercase()))
        .clicked()
    {
        return Some(Action::Configure);
    }
    action
}

fn display_buttons(
    ui: &mut egui::Ui,
    view: ResourceView,
    enabled: bool,
    phase: Option<DisplayPhase>,
) -> Option<Action> {
    let assigned = view.can_stop();
    let available = enabled && (assigned || view.can_start());
    let action = display_primary(assigned, phase).and_then(|(label, action)| {
        ui.push_id(label, |ui| {
            ui.add_enabled(available, egui::Button::new(label).selected(available))
        })
        .inner
        .clicked()
        .then_some(action)
    });
    if assigned
        && crate::workspace_style::resource_stop(ui, "Disconnect display & input", enabled)
            .clicked()
    {
        return Some(Action::Stop);
    }
    action
}

fn display_primary(assigned: bool, phase: Option<DisplayPhase>) -> Option<(&'static str, Action)> {
    match (assigned, phase) {
        (false, _) => Some(("Start display & input", Action::Start)),
        (true, Some(DisplayPhase::PauseReady)) => Some((pause_label(true), Action::Pause(true))),
        (true, Some(DisplayPhase::Paused | DisplayPhase::PauseFailed)) => {
            Some((pause_label(false), Action::Pause(false)))
        }
        _ => None,
    }
}

fn display_pause_detail(ui: &mut egui::Ui, phase: Option<DisplayPhase>) {
    let message = match phase {
        Some(DisplayPhase::Pausing) => "Pausing display…",
        Some(DisplayPhase::Paused) => {
            "Tablet output still occupies desktop space and a display slot."
        }
        Some(DisplayPhase::PauseFailed) => "The tablet output disconnected while paused.",
        _ => return,
    };
    ui.small(message);
}

fn media_button(
    ui: &mut egui::Ui,
    resource: Resource,
    view: ResourceView,
    enabled: bool,
) -> Option<Action> {
    let stopping = view.can_stop();
    let (verb, action) = if stopping {
        ("Stop", Action::Stop)
    } else {
        ("Start", Action::Start)
    };
    let available = enabled && (stopping || view.can_start());
    let label = format!("{verb} {}", title(resource).to_lowercase());
    let response = if stopping {
        crate::workspace_style::resource_stop(ui, label, available)
    } else {
        ui.add_enabled(available, egui::Button::new(label).selected(available))
    };
    response.clicked().then_some(action)
}

#[cfg(all(test, target_os = "linux"))]
mod tests;

/// Frame-local presentation borrows existing bounded backend diagnostics.
fn resource_error(ui: &mut egui::Ui, error: &str) {
    ui.label("Open Configure to check permissions and connection status.");
    ui.collapsing("Details", |ui| {
        egui::ScrollArea::vertical()
            .id_salt("resource-error")
            .max_height(64.0)
            .show(ui, |ui| {
                ui.colored_label(ui.visuals().error_fg_color, error);
            });
    });
}
