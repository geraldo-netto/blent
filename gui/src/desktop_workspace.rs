//! Native window structure. Media controllers stay owned by the application.
use crate::{media_session::Options, resource_workspace, tablet_media_draft, App, Status, Tab};
use blent_config::{
    tablets::Identity,
    workspace::{Catalog, Device, Resource, ResourceView},
};
use eframe::egui;
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Tool {
    Connections,
    Host,
    About,
}

impl Tool {
    fn title(self) -> &'static str {
        match self {
            Self::Connections => "Connect a device",
            Self::Host => "Host settings",
            Self::About => "About Blent",
        }
    }

    fn id(self) -> egui::ViewportId {
        egui::ViewportId::from_hash_of(("blent-tool", self))
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
enum DevicePage {
    #[default]
    Display,
    Camera,
    Audio,
}

impl DevicePage {
    fn title(self) -> &'static str {
        match self {
            Self::Display => "Display & input",
            Self::Camera => "Camera",
            Self::Audio => "Audio",
        }
    }
}

struct DeviceWindow {
    identity: Identity,
    name: String,
    page: DevicePage,
    layout: crate::layout_panel::Panel,
    media: tablet_media_draft::Draft,
}

impl DeviceWindow {
    fn id(&self) -> egui::ViewportId {
        egui::ViewportId::from_hash_of(("blent-tablet", &self.identity))
    }
}

#[derive(Default)]
pub(super) struct Windows {
    tablets: Vec<DeviceWindow>,
    tools: Vec<Tool>,
    host_page: Option<Tab>,
    focus: Option<egui::ViewportId>,
    pub(super) display_feedback: Option<Identity>,
}

impl Windows {
    fn manage(
        &mut self,
        device: &Device,
        store: &crate::ConfigStore,
        defaults: &blent_config::model::FileConfig,
    ) {
        if let Some(window) = self
            .tablets
            .iter()
            .find(|window| &window.identity == device.identity())
        {
            self.focus = Some(window.id());
        } else if self.tablets.len() < Catalog::MAX_DEVICES {
            let window = DeviceWindow {
                identity: device.identity().clone(),
                name: device.name().to_owned(),
                page: DevicePage::Display,
                layout: Default::default(),
                media: tablet_media_draft::Draft::load(store, device.identity(), defaults),
            };
            self.focus = Some(window.id());
            self.tablets.push(window);
        }
    }

    fn open(&mut self, tool: Tool) {
        if !self.tools.contains(&tool) {
            self.tools.push(tool);
        }
        self.focus = Some(tool.id());
    }

    fn camera_visible(&self, owner: Option<&Identity>) -> bool {
        self.tablets
            .iter()
            .any(|window| window.page == DevicePage::Camera && Some(&window.identity) == owner)
    }

    fn unsaved(&self) -> Option<egui::ViewportId> {
        self.tablets
            .iter()
            .find(|tablet| tablet.media.saving() || tablet.media.dirty())
            .map(DeviceWindow::id)
    }
}

impl App {
    pub(super) fn show_desktop(&mut self, ctx: &egui::Context) {
        self.maintain_media(ctx);
        if let Some(window) = self
            .desktop
            .unsaved()
            .filter(|_| ctx.input(|i| i.viewport().close_requested()))
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.desktop.focus = Some(window);
        } else {
            self.handle_close(ctx);
        }
        #[cfg(target_os = "linux")]
        self.placement.apply(ctx);
        self.poll_action();
        let status = self.status.lock().map(|s| s.clone()).unwrap_or_default();
        self.draft.refresh(status.config.as_ref());
        let devices = self.workspace_devices(&status);
        self.camera
            .maintain_preview(ctx, self.desktop.camera_visible(self.camera.target()));
        self.show_device_list(ctx, &status, &devices);
        self.show_child_windows(ctx, &status, &devices);
        self.show_close_dialog(ctx);
        if self.busy() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }

    fn show_device_list(&mut self, ctx: &egui::Context, status: &Status, devices: &[Device]) {
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.heading("Devices");
                if ui.button("Host settings").clicked() {
                    self.desktop.open(Tool::Host);
                }
                if ui.button("About").clicked() {
                    self.desktop.open(Tool::About);
                }
            });
            self.show_update_notice(ui);
            ui.horizontal_wrapped(|ui| {
                if ui.button("Connect a device").clicked() {
                    self.desktop.open(Tool::Connections);
                }
                if ui.button("Refresh devices").clicked() {
                    if let Some(worker) = &self._status_worker {
                        worker.refresh();
                    }
                }
            });
            self.device_rows(ui, status, devices);
        });
    }

    fn device_rows(&mut self, ui: &mut egui::Ui, status: &Status, devices: &[Device]) {
        if let Some(error) = &status.inventory_error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        } else if devices.is_empty() {
            ui.label("No tablets connected");
        }
        egui::ScrollArea::vertical().show(ui, |ui| {
            for device in devices {
                ui.push_id(device.identity(), |ui| {
                    ui.separator();
                    ui.horizontal_wrapped(|ui| {
                        ui.strong(device.name());
                        if ui.button("Manage").clicked() {
                            self.desktop.manage(device, &self.store, &self.draft.saved);
                        }
                    });
                    ui.small(resource_workspace::presence(device.presence()));
                    self.device_activity(ui, status, device.identity());
                });
            }
        });
    }

    fn device_activity(&mut self, ui: &mut egui::Ui, status: &Status, identity: &Identity) {
        for (resource, label) in [
            (Resource::Display, "Display"),
            (Resource::Camera, "Camera"),
            (Resource::Microphone, "Microphone"),
            (Resource::Speakers, "Speakers"),
        ] {
            let (view, _) = self.resource_view(status, identity, resource);
            if let ResourceView::Here(activity) = view {
                if activity.is_active() {
                    let state = if resource == Resource::Camera
                        && activity == blent_config::workspace::Activity::Waiting
                    {
                        self.camera.device_wait(identity).into()
                    } else {
                        resource_workspace::label(view)
                    };
                    ui.small(format!("{label} · {state}"));
                }
            }
        }
    }

    fn show_child_windows(&mut self, ctx: &egui::Context, status: &Status, devices: &[Device]) {
        let mut tools = std::mem::take(&mut self.desktop.tools);
        tools.retain(|tool| self.show_tool(ctx, status, *tool));
        self.desktop.tools = tools;
        let mut windows = std::mem::take(&mut self.desktop.tablets);
        windows.retain_mut(|window| self.show_tablet_window(ctx, status, devices, window));
        self.desktop.tablets = windows;
    }

    fn show_tool(&mut self, ctx: &egui::Context, status: &Status, tool: Tool) -> bool {
        let title = tool.title();
        let focus = take_focus(&mut self.desktop.focus, tool.id());
        show_child(ctx, tool.id(), title, [740.0, 620.0], focus, |ctx| {
            if ctx.input(|i| i.viewport().close_requested()) {
                return false;
            }
            if tool == Tool::Host {
                self.host_window(ctx, status);
                return true;
            }
            scroll_page(ctx, tool, |ui| match tool {
                Tool::Connections => !self.show_connection_panel(ui, status, "Open Devices"),
                Tool::About => {
                    self.show_about(ui, status);
                    true
                }
                Tool::Host => unreachable!(),
            })
        })
    }

    fn host_window(&mut self, ctx: &egui::Context, status: &Status) {
        let outer = std::mem::replace(
            &mut self.tab,
            self.desktop.host_page.unwrap_or(Tab::Settings),
        );
        egui::TopBottomPanel::top("host-pages").show(ctx, |ui| {
            ui.horizontal_wrapped(|ui| {
                for (page, label) in [
                    (Tab::Settings, "General"),
                    (Tab::Display, "Display & input"),
                    (Tab::Video, "Video"),
                ] {
                    ui.selectable_value(&mut self.tab, page, label);
                }
            });
        });
        self.show_footer(ctx, status);
        scroll_page(ctx, self.tab, |ui| match self.tab {
            Tab::Display => self.show_shared_display_settings(ui, status),
            Tab::Video => self.show_video_settings(ui, status),
            _ => self.show_general_settings(ui, status),
        });
        self.desktop.host_page = Some(std::mem::replace(&mut self.tab, outer));
    }

    fn show_tablet_window(
        &mut self,
        ctx: &egui::Context,
        status: &Status,
        devices: &[Device],
        window: &mut DeviceWindow,
    ) -> bool {
        let device = devices
            .iter()
            .find(|device| device.identity() == &window.identity);
        let name = device.map_or(window.name.as_str(), Device::name).to_owned();
        let title = format!("{name} — Blent");
        let focus = take_focus(&mut self.desktop.focus, window.id());
        show_child(ctx, window.id(), &title, [980.0, 720.0], focus, |ctx| {
            window.media.poll();
            if self.close_tablet(ctx, window) {
                return false;
            }
            self.tablet_header(ctx, window, device, &name);
            self.tablet_footer(ctx, status, window);
            scroll_page(ctx, window.page, |ui| self.tablet_page(ui, status, window));
            true
        })
    }

    fn tablet_header(
        &mut self,
        ctx: &egui::Context,
        window: &mut DeviceWindow,
        device: Option<&Device>,
        name: &str,
    ) {
        egui::TopBottomPanel::top("tablet-header").show(ctx, |ui| {
            ui.heading(name);
            ui.label(device.map_or("Connection unconfirmed", |d| {
                resource_workspace::presence(d.presence())
            }));
            if let Some(hint) = device.and_then(resource_workspace::offline_recovery) {
                ui.small(hint);
            }
            ui.horizontal_wrapped(|ui| {
                for page in [DevicePage::Display, DevicePage::Camera, DevicePage::Audio] {
                    let response = ui.selectable_value(&mut window.page, page, page.title());
                    crate::accessibility::selected(response, window.page == page);
                }
            });
        });
    }

    fn close_tablet(&mut self, ctx: &egui::Context, window: &mut DeviceWindow) -> bool {
        if !ctx.input(|input| input.viewport().close_requested()) {
            return false;
        }
        if !window.media.dirty() && !window.media.saving() {
            return true;
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        window.media.message = "Save or discard this tablet’s changes before closing.".into();
        false
    }

    fn tablet_footer(&mut self, ctx: &egui::Context, status: &Status, window: &mut DeviceWindow) {
        egui::TopBottomPanel::bottom("tablet-footer").show(ctx, |ui| {
            if ui.available_width() >= 700.0 {
                ui.columns(2, |cols| {
                    self.tablet_details(&mut cols[0], window);
                    self.tablet_save_actions(&mut cols[1], window);
                });
            } else {
                self.tablet_details(ui, window);
                self.tablet_save_actions(ui, window);
            }
            if window.page == DevicePage::Display && status.display.is_none() {
                ui.small("Display service status unconfirmed");
            }
        });
    }

    fn tablet_details(&mut self, ui: &mut egui::Ui, window: &DeviceWindow) {
        egui::CollapsingHeader::new("Details")
            .default_open(true)
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("details")
                    .max_height(138.0)
                    .show(ui, |ui| match window.page {
                        DevicePage::Display => {
                            ui.label(format!(
                                "Host capacity · {} tablets",
                                self.draft.saved.max_tablets
                            ));
                            ui.label(format!(
                                "Requested capture buffer · {} MiB",
                                self.draft.saved.pipe_capacity_mib
                            ));
                        }
                        DevicePage::Camera => self.camera.device_statistics(ui, &window.identity),
                        DevicePage::Audio => self.audio_details(ui, &window.identity),
                    });
            });
    }

    fn tablet_save_actions(&mut self, ui: &mut egui::Ui, window: &mut DeviceWindow) {
        let editable = window.media.dirty() && !window.media.saving();
        let valid = window.media.edited.validate();
        if let Err(error) = &valid {
            ui.colored_label(ui.visuals().error_fg_color, error.to_string());
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .add_enabled(
                    editable && valid.is_ok(),
                    egui::Button::new("Save preferences"),
                )
                .clicked()
            {
                window
                    .media
                    .save(self.store.clone(), window.identity.clone());
            }
            if ui
                .add_enabled(editable, egui::Button::new("Discard changes"))
                .clicked()
            {
                self.discard_tablet_media(window);
            }
        });
        if window.media.saving() {
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        }
        if !window.media.message.is_empty() {
            ui.small(&window.media.message);
        }
    }

    fn discard_tablet_media(&mut self, window: &mut DeviceWindow) {
        window.media.discard();
        let error = (self.camera.target() == Some(&window.identity))
            .then(|| self.camera.restore_adjustments(&window.media.edited.camera))
            .flatten();
        window.media.message = error.unwrap_or_default();
    }

    fn tablet_page(&mut self, ui: &mut egui::Ui, status: &Status, window: &mut DeviceWindow) {
        match window.page {
            DevicePage::Display => self.tablet_display(ui, status, window),
            DevicePage::Camera => self.tablet_camera(ui, window),
            DevicePage::Audio => self.tablet_audio(ui, window),
        }
    }

    fn tablet_display(&mut self, ui: &mut egui::Ui, status: &Status, window: &mut DeviceWindow) {
        let previous = self.selected.replace(window.identity.clone());
        self.tablet_display_session(ui, status, &window.identity);
        if self.desktop.display_feedback.as_ref() == Some(&window.identity) {
            self.show_feedback(ui, crate::FeedbackArea::Display);
        }
        std::mem::swap(&mut self.layout_panel, &mut window.layout);
        ui.heading("Display arrangement");
        ui.small("Apply layout moves this tablet’s output immediately.");
        self.show_monitors(ui, status);
        std::mem::swap(&mut self.layout_panel, &mut window.layout);
        self.selected = previous;
        ui.label(if self.draft.saved.pen_only {
            "Host mode · Graphics tablet"
        } else {
            "Host mode · Extended display (default)"
        });
        ui.small("Display mode, input and video settings apply to all displays on this host.");
        if ui.button("Host display settings").clicked() {
            self.desktop.host_page = Some(Tab::Display);
            self.desktop.open(Tool::Host);
        }
        self.nfc.card(ui, &window.identity);
    }

    fn tablet_camera(&mut self, ui: &mut egui::Ui, window: &mut DeviceWindow) {
        let mut options = window.media.edited.camera.clone();
        options.set_target(&window.identity);
        self.camera.show_device(ui, &window.identity, &mut options);
        options.serial = None;
        options.usb_peer = None;
        window.media.edited.camera = options;
    }

    fn tablet_audio(&mut self, ui: &mut egui::Ui, window: &mut DeviceWindow) {
        let mut mic = window.media.edited.audio.microphone.clone();
        let mut spk = window.media.edited.audio.speakers.clone();
        mic.set_target(&window.identity);
        spk.set_target(&window.identity);
        if ui.available_width() >= 700.0 {
            ui.columns(2, |cols| {
                self.microphone
                    .show_device(&mut cols[0], &window.identity, &mut mic);
                self.speakers
                    .show_device(&mut cols[1], &window.identity, &mut spk);
            });
        } else {
            self.microphone.show_device(ui, &window.identity, &mut mic);
            ui.separator();
            self.speakers.show_device(ui, &window.identity, &mut spk);
        }
        window.media.edited.audio.microphone.profile = mic.profile;
        window.media.edited.audio.speakers.profile = spk.profile;
    }

    fn audio_details(&mut self, ui: &mut egui::Ui, identity: &Identity) {
        ui.columns(2, |cols| {
            cols[0].strong("Microphone");
            cols[0].label(resource_workspace::label(self.microphone.view(identity)));
            cols[1].strong("Speakers");
            cols[1].label(resource_workspace::label(self.speakers.view(identity)));
        });
    }
}

fn take_focus(pending: &mut Option<egui::ViewportId>, id: egui::ViewportId) -> bool {
    if *pending != Some(id) {
        return false;
    }
    pending.take();
    true
}

fn show_child(
    ctx: &egui::Context,
    id: egui::ViewportId,
    title: &str,
    size: [f32; 2],
    focus: bool,
    mut show: impl FnMut(&egui::Context) -> bool,
) -> bool {
    let builder = egui::ViewportBuilder::default()
        .with_title(title)
        .with_app_id("blent")
        .with_inner_size(size)
        .with_min_inner_size([360.0, 330.0]);
    ctx.show_viewport_immediate(id, builder, |ctx, class| {
        if class == egui::ViewportClass::Embedded {
            return false;
        }
        if focus {
            crate::activation::show(ctx);
        }
        show(ctx)
    })
}

fn scroll_page<T>(
    ctx: &egui::Context,
    id: impl std::hash::Hash,
    draw: impl FnOnce(&mut egui::Ui) -> T,
) -> T {
    egui::CentralPanel::default()
        .show(ctx, |ui| {
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
            egui::ScrollArea::vertical()
                .id_salt(id)
                .auto_shrink([false; 2])
                .show(ui, draw)
                .inner
        })
        .inner
}

#[cfg(all(test, target_os = "linux"))]
mod tests;
