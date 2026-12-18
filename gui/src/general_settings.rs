use super::{
    capabilities, set_autostart, settings_grid, workspace_style, App, FeedbackArea, Status, Tab,
};
use eframe::egui;

impl App {
    fn setting_security(&mut self, ui: &mut egui::Ui) {
        ui.label("Security");
        ui.label("Connections require authentication. Approved fingerprints are remembered.");
        ui.end_row();
    }

    fn setting_updates(&mut self, ui: &mut egui::Ui) {
        ui.label("Updates");
        ui.checkbox(
            &mut self.draft.edited.check_updates,
            "Check for a newer release on start",
        );
        ui.end_row();
    }

    #[cfg(target_os = "linux")]
    fn setting_adb_recovery(&mut self, ui: &mut egui::Ui) {
        use blent_config::adb_offline::MAX_DELAY_SECONDS;
        let label = ui.label("USB recovery delay").id;
        let description = "Reset the USB link when ADB stays offline. 0 disables automatic reset. Restart required.";
        ui.vertical(|ui| {
            let editor = crate::accessibility::numeric_editor(
                &mut self.draft.edited.adb_offline_reset_seconds,
                0..=MAX_DELAY_SECONDS,
                1.0,
            )
            .suffix(" s");
            crate::accessibility::field(ui.add(editor), label, description);
            ui.small(description);
        });
        ui.end_row();
    }

    pub(super) fn setting_plug_and_play(&mut self, ui: &mut egui::Ui, status: &Status) {
        ui.label("Plug & play");
        ui.vertical(|ui| {
            ui.checkbox(
                &mut self.draft.edited.auto_launch_app,
                "Open the app when a tablet attaches",
            );
            self.login_startup_control(ui, status.autostart);
        });
        ui.end_row();
    }

    fn login_startup_control(&mut self, ui: &mut egui::Ui, observed: Option<bool>) {
        let mut auto = observed.unwrap_or(false);
        let supported = capabilities().autostart;
        if supported && observed.is_none() {
            ui.small("Login startup status unavailable");
        }
        if ui
            .add_enabled(
                supported && observed.is_some() && !self.busy(),
                egui::Checkbox::new(&mut auto, "Start Blent with the desktop"),
            )
            .changed()
        {
            self.change_login_startup(auto);
        }
    }

    fn change_login_startup(&mut self, auto: bool) {
        self.run_action(
            FeedbackArea::Settings,
            "Change login startup preference",
            move || {
                // T1974: report only login startup; opening the tablet app is separate.
                set_autostart(auto)
                    .map(|_| {
                        if auto {
                            "Blent will start with the desktop".into()
                        } else {
                            "Blent will not start with the desktop".into()
                        }
                    })
                    .unwrap_or_else(|e| e)
            },
        );
    }

    pub(super) fn show_general_settings(&mut self, ui: &mut egui::Ui, status: &Status) {
        self.show_setup(ui, status);
        settings_grid(ui, ("settings", Tab::Settings), |ui| {
            self.setting_updates(ui);
            self.setting_plug_and_play(ui, status);
            #[cfg(target_os = "linux")]
            self.setting_adb_recovery(ui);
            self.setting_security(ui);
        });
        ui.separator();
        self.show_status(ui, status);
        egui::CollapsingHeader::new("Advanced app settings")
            .id_salt("app-advanced")
            .show(ui, |ui| {
                settings_grid(ui, "app-advanced-grid", |ui| self.setting_scheduling(ui));
                workspace_style::appearance_info(ui);
            });
    }

    pub(super) fn setting_scheduling(&mut self, ui: &mut egui::Ui) {
        use blent_config::scheduling::Priority;
        let label = ui.label("CPU scheduling").id;
        ui.vertical(|ui| {
            crate::accessibility::choice(ui, label, "scheduling-priority", &format!("{:?}", self.draft.edited.scheduling_priority), |ui| {
                    for priority in [Priority::High, Priority::Normal] {
                        ui.selectable_value(&mut self.draft.edited.scheduling_priority, priority, format!("{priority:?}"));
                    }
                });
            ui.small("High requests more CPU time under load. OS permissions can limit it; smoother playback is not guaranteed. Reopen settings to update this window's priority.");
            ui.small(&self.scheduling_status);
        });
        ui.end_row();
    }
}
