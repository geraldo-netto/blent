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
            ui.horizontal(|ui| {
                ui.heading("Devices");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("About").clicked() {
                        self.desktop.open(Tool::About);
                    }
                    if ui.button("Host settings").clicked() {
                        self.desktop.open(Tool::Host);
                    }
                });
            });
            self.show_update_notice(ui);
            self.device_toolbar(ui);
            self.device_rows(ui, status, devices);
        });
    }

    fn device_toolbar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            let connect = egui::Button::new("Connect a device").selected(true);
            if ui.add(connect).clicked() {
                self.desktop.open(Tool::Connections);
            }
            if ui.button("Refresh devices").clicked() {
                if let Some(worker) = &self._status_worker {
                    worker.refresh();
                }
            }
        });
        ui.add_space(6.0);
    }

    fn device_rows(&mut self, ui: &mut egui::Ui, status: &Status, devices: &[Device]) {
        if let Some(error) = &status.inventory_error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        } else if devices.is_empty() {
            ui.label("No tablets connected");
        }
        egui::ScrollArea::vertical().show(ui, |ui| {
            for device in devices {
                ui.push_id(device.identity(), |ui| self.device_row(ui, status, device));
            }
        });
    }

    fn device_row(&mut self, ui: &mut egui::Ui, status: &Status, device: &Device) {
        ui.separator();
        let width = ui.available_width();
        if width >= 200.0 {
            ui.horizontal_top(|ui| {
                ui.allocate_ui([width - 100.0, 0.0].into(), |ui| {
                    self.device_summary(ui, status, device);
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                    self.manage_button(ui, device);
                });
            });
        } else {
            self.device_summary(ui, status, device);
            self.manage_button(ui, device);
        }
        ui.add_space(5.0);
    }

    fn device_summary(&mut self, ui: &mut egui::Ui, status: &Status, device: &Device) {
        ui.vertical(|ui| {
            ui.strong(device.name());
            ui.small(device_connection(device));
            self.device_activity(ui, status, device.identity());
        });
    }

    fn manage_button(&mut self, ui: &mut egui::Ui, device: &Device) {
        if ui.button("Manage").clicked() {
            self.desktop.manage(device, &self.store, &self.draft.saved);
        }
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
                    if state == "Approve camera on tablet" {
                        ui.strong(state);
                    } else {
                        ui.small(format!("{label} · {state}"));
                    }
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
            self.tablet_content(ctx, status, window);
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
            ui.add_space(6.0);
            ui.label(egui::RichText::new(name).heading().strong());
            ui.label(device.map_or("Connection unconfirmed", device_connection));
            if let Some(hint) = device.and_then(resource_workspace::offline_recovery) {
                ui.small(hint);
            }
            ui.horizontal_wrapped(|ui| {
                for page in [DevicePage::Display, DevicePage::Camera, DevicePage::Audio] {
                    let selected = window.page == page;
                    let response = ui.add(egui::Button::new(page.title()).selected(selected));
                    if response.clicked() {
                        window.page = page;
                    }
                    crate::accessibility::selected(response, window.page == page);
                }
            });
            ui.add_space(2.0);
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

    fn tablet_content(&mut self, ctx: &egui::Context, status: &Status, window: &mut DeviceWindow) {
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
            let id = ui.make_persistent_id(("footer-height", window.id(), window.page));
            let height = ui
                .data_mut(|data| data.get_temp::<f32>(id))
                .unwrap_or_default();
            let available = ui.available_height();
            let body_height = available - height - ui.spacing().item_spacing.y;
            // Keep the footer in the page flow when pinning it would crowd out the form.
            let pinned = body_height >= 160.0;
            let mut measured = 0.0;
            egui::ScrollArea::vertical()
                .id_salt(window.page)
                .max_height(if pinned { body_height } else { available })
                .auto_shrink([false; 2])
                .show(ui, |ui| {
                    self.tablet_page(ui, status, window);
                    if !pinned {
                        measured = self.tablet_footer(ui, status, window);
                    }
                });
            if pinned {
                measured = self.tablet_footer(ui, status, window);
            }
            if (height - measured).abs() > 0.5 {
                ui.data_mut(|data| data.insert_temp(id, measured));
                ctx.request_discard("Tablet footer size changed");
            }
        });
    }

    fn tablet_footer(
        &mut self,
        ui: &mut egui::Ui,
        status: &Status,
        window: &mut DeviceWindow,
    ) -> f32 {
        ui.vertical(|ui| {
            ui.separator();
            if ui.available_width() >= 700.0 {
                ui.columns(2, |cols| {
                    self.tablet_details(&mut cols[0], status, window);
                    self.tablet_save_actions(&mut cols[1], window);
                });
            } else {
                self.tablet_details(ui, status, window);
                self.tablet_save_actions(ui, window);
            }
        })
        .response
        .rect
        .height()
    }

    fn tablet_details(&mut self, ui: &mut egui::Ui, status: &Status, window: &DeviceWindow) {
        ui.vertical(|ui| {
            ui.strong("Details");
            ui.spacing_mut().item_spacing.y = 3.0;
            match window.page {
                DevicePage::Display => self.display_details(ui, status, &window.identity),
                DevicePage::Camera => self.camera.device_statistics(ui, &window.identity),
                DevicePage::Audio => self.audio_details(ui, &window.identity),
            }
        });
    }

    fn display_details(&self, ui: &mut egui::Ui, status: &Status, identity: &Identity) {
        let config = &self.draft.saved;
        let assignment = status
            .display
            .as_ref()
            .and_then(|view| resource_workspace::display_assignment(view, identity));
        let effective = assignment.map_or_else(
            || "Unavailable".into(),
            |row| crate::pipe_settings::effective_label(status, row.lease.slot),
        );
        for (label, value) in [
            ("Saved tablet limit", config.max_tablets.to_string()),
            (
                "Saved conversion threads",
                automatic_count(config.conversion_threads),
            ),
            (
                "Saved encoder workers",
                automatic_count(config.encoder_workers),
            ),
            (
                "Requested capture pipe",
                format!("{} MiB", config.pipe_capacity_mib),
            ),
            ("Effective capture pipe", effective),
        ] {
            ui.columns(2, |cols| {
                cols[0].label(label);
                cols[1].label(value);
            });
        }
    }

    fn tablet_save_actions(&mut self, ui: &mut egui::Ui, window: &mut DeviceWindow) {
        let editable = window.media.dirty() && !window.media.saving();
        let valid = window.media.edited.validate();
        let can_save = editable && valid.is_ok();
        if let Err(error) = &valid {
            ui.colored_label(ui.visuals().error_fg_color, error.to_string());
        }
        self.tablet_save_buttons(ui, window, can_save, editable);
        if window.media.saving() {
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        }
        if !window.media.message.is_empty() {
            ui.small(&window.media.message);
        }
        tablet_action_effect(ui, window.page);
    }

    fn tablet_save_buttons(
        &mut self,
        ui: &mut egui::Ui,
        window: &mut DeviceWindow,
        can_save: bool,
        editable: bool,
    ) {
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add_enabled(
                        can_save,
                        egui::Button::new("Save preferences").selected(can_save),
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
            })
        });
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
        crate::workspace_style::two_columns(ui, |ui, column| {
            if column == 0 {
                self.tablet_mode(ui);
            } else {
                self.tablet_display_session(ui, status, &window.identity);
            }
        });
        if self.desktop.display_feedback.as_ref() == Some(&window.identity) {
            self.show_feedback(ui, crate::FeedbackArea::Display);
        }
        if status.display.is_none() {
            ui.small("Display service status unconfirmed");
        }
        ui.add_space(6.0);
        crate::workspace_style::two_columns(ui, |ui, column| {
            if column == 0 {
                std::mem::swap(&mut self.layout_panel, &mut window.layout);
                self.device_monitors(ui, status);
                std::mem::swap(&mut self.layout_panel, &mut window.layout);
                self.nfc.card(ui, &window.identity);
            } else {
                self.tablet_host_fields(ui);
            }
        });
        self.selected = previous;
    }

    fn tablet_mode(&mut self, ui: &mut egui::Ui) {
        crate::workspace_style::group(ui, "Mode", |ui| {
            ui.strong(if self.draft.saved.pen_only {
                "Graphics tablet"
            } else {
                "Extended display · Default"
            });
            ui.small("Mode, input and video are shared host settings.");
            if ui.button("Host display settings").clicked() {
                self.desktop.host_page = Some(Tab::Display);
                self.desktop.open(Tool::Host);
            }
        });
    }

    fn tablet_host_fields(&self, ui: &mut egui::Ui) {
        let config = &self.draft.saved;
        show_input_readback(ui, config);
        ui.add_space(6.0);
        show_video_readback(ui, config);
        ui.add_space(6.0);
        show_advanced_readback(ui, config);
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
            for (column, panel, name) in [
                (0, &mut self.microphone, "Microphone"),
                (1, &mut self.speakers, "Speakers"),
            ] {
                cols[column].strong(name);
                let view = panel.view(identity);
                if view == ResourceView::Here(blent_config::workspace::Activity::Failed) {
                    cols[column].label(format!("Failed · See {name} above"));
                } else {
                    cols[column].label(resource_workspace::label(view));
                }
            }
        });
    }
}

fn tablet_action_effect(ui: &mut egui::Ui, page: DevicePage) {
    let effect = match page {
        DevicePage::Display => {
            "Display arrangement and tablet resolution apply from their own controls."
        }
        DevicePage::Camera => {
            "Image adjustments apply live. Restart camera applies capture changes."
        }
        DevicePage::Audio => "Preferences apply the next time each audio direction starts.",
    };
    ui.label(egui::RichText::new(effect).small());
}

fn show_input_readback(ui: &mut egui::Ui, config: &blent_config::model::FileConfig) {
    crate::workspace_style::group(ui, "Input", |ui| {
        crate::settings_grid(ui, "tablet-input-readback", |ui| {
            readback(
                ui,
                "Touch target",
                if config.pen_only {
                    "Host display"
                } else {
                    "Tablet display"
                },
            );
            readback(ui, "Touchscreen", enabled(config.input_devices.touch));
            readback(ui, "Pen tablet", enabled(config.input_devices.pen));
            readback(
                ui,
                "Pointer at pen lift",
                enabled(config.input_devices.pointer),
            );
            readback(
                ui,
                "Cursor rendering",
                crate::cursor_settings::label(config.cursor_scope),
            );
        });
    });
}

fn show_video_readback(ui: &mut egui::Ui, config: &blent_config::model::FileConfig) {
    crate::workspace_style::group(ui, "Video", |ui| {
        crate::settings_grid(ui, "tablet-video-readback", |ui| {
            readback(
                ui,
                "Encoder",
                if config.encoder == "auto" {
                    "Automatic"
                } else {
                    &config.encoder
                },
            );
            readback(
                ui,
                "Encoding GPU",
                if config.encoding_gpu.is_empty() {
                    "Automatic"
                } else {
                    &config.encoding_gpu
                },
            );
            readback(ui, "Stream frame rate", format!("{} fps", config.fps));
            let resolution = if config.auto_resolution {
                "Match the tablet".into()
            } else {
                format!("{} × {}", config.width, config.height)
            };
            readback(ui, "Virtual desktop resolution", resolution);
        });
    });
}

fn show_advanced_readback(ui: &mut egui::Ui, config: &blent_config::model::FileConfig) {
    crate::workspace_style::group(ui, "Advanced video", |ui| {
        crate::settings_grid(ui, "tablet-advanced-video-readback", |ui| {
            readback(ui, "Quality", config.quality.to_string());
            readback(ui, "Bitrate", format!("{} kbit/s", config.bitrate));
            readback(
                ui,
                "Colour depth",
                if config.ten_bit { "10-bit" } else { "8-bit" },
            );
            readback(
                ui,
                "Stream detail",
                format!("{}× downscale", config.stream_scale),
            );
            readback(ui, "Adaptive idle capture", enabled(config.adaptive_idle));
        });
    });
}

fn readback(ui: &mut egui::Ui, label: &str, value: impl Into<egui::WidgetText>) {
    ui.label(label);
    ui.label(value);
    ui.end_row();
}

pub(super) fn media_connection(ui: &mut egui::Ui, identity: &Identity) {
    crate::settings_grid(ui, ("tablet-connection", identity), |ui| match identity {
        Identity::Adb(serial) => {
            readback(
                ui,
                "Transport",
                blent_config::adb::transport_of(serial).label(),
            );
            readback(ui, "ADB serial", serial);
        }
        Identity::UsbPeer(peer) => {
            readback(ui, "Transport", "Direct USB");
            readback(ui, "Tablet fingerprint", peer.as_str());
        }
    });
}
fn enabled(value: bool) -> &'static str {
    if value {
        "On"
    } else {
        "Off"
    }
}

fn automatic_count(value: u32) -> String {
    if value == 0 {
        "Automatic".into()
    } else {
        value.to_string()
    }
}
fn device_connection(device: &Device) -> &'static str {
    use blent_config::adb::{transport_of, Transport};
    use blent_config::workspace::Presence;
    if device.presence() != Presence::Connected {
        return resource_workspace::presence(device.presence());
    }
    match device.identity().adb_serial().map(transport_of) {
        None | Some(Transport::Usb) => "USB connected",
        Some(Transport::Network) => "Network connected",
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
