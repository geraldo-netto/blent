use super::{
    capabilities, capacity_guidance, run_system_setup, workspace_style, App, FeedbackArea, Status,
};
use blent_config::model::FileConfig;
use eframe::egui;

pub(super) fn display_capacity(
    status: &Status,
    config: &FileConfig,
) -> blent_config::display_capacity::Assessment {
    blent_config::display_capacity::Assessment::new(config.max_tablets, status.evdi)
}

pub(super) fn needs_system_setup(status: &Status, config: &FileConfig) -> bool {
    capabilities().system_setup
        && (display_capacity(status, config).needs_setup()
            || ((config.input_touch || config.input_pen) && !status.uinput_ok))
}

impl App {
    fn show_missing_packages(&mut self, ui: &mut egui::Ui) {
        ui.label("Display streaming needs ffmpeg. Install it with your package manager.");
    }

    pub(super) fn show_system_setup(&mut self, ui: &mut egui::Ui, status: &Status) {
        let capacity = display_capacity(status, &self.draft.edited);
        ui.label(capacity_guidance::setup_reason(capacity));
        if let Some(note) = capacity_guidance::setup_note(capacity) {
            ui.label(egui::RichText::new(note).small().weak());
        }
        if ui
            .add_enabled(
                !self.busy(),
                egui::Button::new("Set up display and input (asks for password)"),
            )
            .clicked()
        {
            let max_tablets = self.draft.edited.max_tablets;
            self.run_action(FeedbackArea::Setup, "Set up display and input", move || {
                run_system_setup(max_tablets)
                    .map(|outcome| capacity_guidance::setup_message(&outcome))
                    .unwrap_or_else(|e| e)
            });
        }
        self.show_feedback(ui, FeedbackArea::Setup);
    }

    pub(super) fn show_setup(&mut self, ui: &mut egui::Ui, status: &Status) {
        #[cfg(windows)]
        if !capabilities().system_setup {
            ui.label("Windows preview: touch/mouse input is opt-in; physical acceptance pending. Streaming and stylus unavailable.");
            ui.label(if status.daemon_binary {
                "Host executable found"
            } else {
                "Host executable not found"
            });
            return;
        }
        let needs_setup = needs_system_setup(status, &self.draft.edited);
        let missing_pkgs = !status.ffmpeg_ok;
        if needs_setup || missing_pkgs {
            let background = ui.visuals().panel_fill;
            let heading = workspace_style::readable(ui.visuals().warn_fg_color, background);
            egui::Frame::group(ui.style())
                .fill(background)
                .inner_margin(12.0)
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.label(egui::RichText::new("Setup needed").strong().color(heading));
                    if missing_pkgs {
                        self.show_missing_packages(ui);
                    }
                    if needs_setup {
                        self.show_system_setup(ui, status);
                    }
                });
            ui.add_space(10.0);
        }
        if !status.adb_ok {
            ui.small("ADB is optional for direct USB. Install android-tools (adb) for ADB connections, including camera or audio when ADB is selected.");
        }
    }
}
