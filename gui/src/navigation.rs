use super::{accessibility, audio_settings, workspace_style, App, AudioDirection, Status};
use eframe::egui;

/// The settings are more than fit in one column, so they are grouped.
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
pub(super) enum Tab {
    #[default]
    Overview,
    /// Encoder, quality, bitrate, frame rate, colour depth, resolution, scale.
    Video,
    /// Where the screen goes, which mode, how many tablets, input devices.
    Display,
    /// Security, updates, plug & play.
    Settings,
    Camera,
    Audio(AudioDirection),
    Connections,
    About,
}

impl Tab {
    pub(super) const ALL: [Self; 9] = [
        Self::Overview,
        Self::Connections,
        Self::About,
        Self::Settings,
        Self::Video,
        Self::Display,
        Self::Camera,
        Self::Audio(AudioDirection::Microphone),
        Self::Audio(AudioDirection::Speakers),
    ];

    pub(super) fn section(self) -> Self {
        match self {
            Self::Overview | Self::Connections | Self::About => self,
            _ => Self::Settings,
        }
    }

    pub(super) fn maximum_width(self, available: f32) -> f32 {
        match self {
            Self::Overview => 1960.0,
            Self::Camera => 1280.0,
            Self::About => available,
            _ => workspace_style::FORM_WIDTH,
        }
    }

    pub(super) fn title(self) -> &'static str {
        match self {
            Self::Overview => "Tablet resources",
            Self::Connections => "Connections",
            Self::About => "About",
            Self::Video => "Video",
            Self::Display => "Display & input",
            Self::Camera => "Cameras",
            Self::Audio(direction) => audio_settings::label(direction),
            Self::Settings => "General",
        }
    }
}

impl App {
    pub(super) fn show_workspace_navigation(
        &mut self,
        ctx: &egui::Context,
        devices: &[blent_config::workspace::Device],
    ) {
        egui::TopBottomPanel::top("navigation").show(ctx, |ui| {
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
            self.show_header(ui);
            self.show_sections(ui);
            if matches!(self.tab, Tab::Overview) && ctx.screen_rect().width() < 860.0 {
                self.tablet_selector(ui, devices);
            }
            ui.add_space(4.0);
        });
        if self.tab == Tab::Overview && ctx.screen_rect().width() >= 860.0 {
            egui::SidePanel::left("tablets")
                .exact_width(220.0)
                .resizable(false)
                .show(ctx, |ui| {
                    ui.heading("Tablets");
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        self.tablet_selector(ui, devices);
                    });
                });
        }
    }

    fn show_sections(&mut self, ui: &mut egui::Ui) {
        let mut section = self.tab.section();
        ui.horizontal_wrapped(|ui| {
            let response = ui.selectable_value(&mut section, Tab::Overview, "Tablets");
            accessibility::selected(response, section == Tab::Overview);
            let response = ui.selectable_value(&mut section, Tab::Connections, "Connections");
            accessibility::selected(response, section == Tab::Connections);
            let response = ui.selectable_value(&mut section, Tab::Settings, "Settings");
            accessibility::selected(response, section == Tab::Settings);
            let response = ui.selectable_value(&mut section, Tab::About, "About");
            accessibility::selected(response, section == Tab::About);
        });
        if section != self.tab.section() {
            self.tab = section;
        }
    }

    pub(super) fn show_header(&mut self, ui: &mut egui::Ui) {
        ui.add_space(6.0);
        ui.heading(egui::RichText::new("Blent").size(26.0));
        ui.label(egui::RichText::new("Your tablet’s display, camera and audio").weak());
        self.show_update_notice(ui);
        ui.add_space(6.0);
    }

    pub(super) fn show_page(&mut self, ui: &mut egui::Ui, status: &Status) {
        ui.heading(self.tab.title());
        if matches!(self.tab, Tab::Video | Tab::Display) {
            ui.small("Display preferences · all tablets");
        }
        if !matches!(self.tab, Tab::Overview | Tab::Connections | Tab::About) {
            self.show_navigation(ui);
        }
        ui.add_space(8.0);
        self.show_page_content(ui, status);
    }

    fn show_page_content(&mut self, ui: &mut egui::Ui, status: &Status) {
        match self.tab {
            Tab::Overview => self.show_overview(ui, status),
            Tab::Video => self.show_video_settings(ui, status),
            Tab::Connections => self.show_connections(ui, status),
            Tab::About => self.show_about(ui, status),
            Tab::Audio(direction) => self.show_audio_settings(ui, direction),
            Tab::Camera => self.camera.show(ui, &mut self.draft.edited.camera.options),
            Tab::Display => self.show_display_settings(ui, status),
            Tab::Settings => self.show_general_settings(ui, status),
        }
    }

    fn show_navigation(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            for tab in Tab::ALL
                .into_iter()
                .filter(|tab| !matches!(tab, Tab::Overview | Tab::Connections | Tab::About))
            {
                let response = ui.selectable_value(&mut self.tab, tab, tab.title());
                accessibility::selected(response, self.tab == tab);
            }
        });
    }
}
