//! Tablet display placement, mode and input settings.
#[cfg(windows)]
use super::direct_input_settings;
use super::{
    capabilities, capacity_guidance, cursor_settings, display_capacity, settings_grid, App, Status,
    Tab,
};
use eframe::egui;

impl App {
    pub(super) fn setting_tablets(&mut self, ui: &mut egui::Ui, status: &Status) {
        ui.label("Tablets");
        ui.vertical(|ui| {
            ui.add(
                egui::Slider::new(
                    &mut self.draft.edited.max_tablets,
                    blent_config::model::TABLET_COUNTS,
                )
                .text("at once"),
            );
            let note = if capabilities().system_setup {
                capacity_guidance::tablets_note(display_capacity(status, &self.draft.edited))
            } else {
                "Each tablet becomes its own screen.".into()
            };
            ui.label(egui::RichText::new(note).small().weak());
        });
        ui.end_row();
    }

    pub(super) fn setting_position(&mut self, ui: &mut egui::Ui, automatic_placement: bool) {
        let label = ui.label("Default position").id;
        ui.vertical(|ui| {
            self.position_selector(ui, label);
            let scope = if automatic_placement {
                "Applied when the display adapter is available."
            } else {
                "Default edge unavailable. Use Display layout when supported."
            };
            ui.label(egui::RichText::new(scope).small().weak());
        });
        ui.end_row();
    }

    fn position_selector(&mut self, ui: &mut egui::Ui, label: egui::Id) {
        crate::accessibility::choice(
            ui,
            label,
            "position",
            match self.draft.edited.position.as_str() {
                "left" => "Left of the other screens",
                "above" => "Above the other screens",
                "below" => "Below the other screens",
                _ => "Right of the other screens",
            },
            |ui| {
                for (v, label) in [
                    ("right", "Right of the other screens"),
                    ("left", "Left of the other screens"),
                    ("above", "Above the other screens"),
                    ("below", "Below the other screens"),
                ] {
                    ui.selectable_value(&mut self.draft.edited.position, v.to_string(), label);
                }
            },
        );
    }

    pub(super) fn setting_mode(&mut self, ui: &mut egui::Ui) {
        if cfg!(windows) {
            ui.label("Input preview uses the selected host monitor; no video.");
            ui.end_row();
            return;
        }
        let next_pen_only = !self.draft.edited.pen_only;
        let mode_available = !self
            .draft
            .edited
            .input_devices
            .missing_required_pen(next_pen_only);
        ui.label("Mode");
        ui.vertical(|ui| {
            // T2854: a fixed width widens the grid column past narrow windows.
            ui.set_min_width(ui.available_width().min(250.0));
            ui.add_enabled(
                mode_available,
                egui::Checkbox::new(
                    &mut self.draft.edited.pen_only,
                    "Graphics tablet instead of a second screen",
                ),
            );
            ui.label(
                egui::RichText::new(
                    "This mode requires Pen. Disable this mode before disabling Pen.",
                )
                .weak()
                .size(11.0),
            );
            ui.label(
                egui::RichText::new(
                    "Nothing is streamed: the pen drives this machine's own \
                     screen, so there is no display latency. Pen pressure, tilt \
                     and eraser events are forwarded when your tablet reports them; \
                     support depends on the device and the app.",
                )
                .weak()
                .size(11.0),
            );
        });
        ui.end_row();
    }

    pub(super) fn setting_input_devices(&mut self, ui: &mut egui::Ui) {
        #[cfg(windows)]
        {
            let snapshot = self.monitors.read();
            direct_input_settings::show(ui, &mut self.draft.edited, snapshot.monitors());
            if let Some(notice) = snapshot.notice(std::time::Instant::now()) {
                ui.label(notice);
            }
            ui.end_row();
            return;
        }
        #[cfg(not(windows))]
        self.setting_legacy_input_devices(ui);
    }

    #[cfg(not(windows))]
    fn setting_legacy_input_devices(&mut self, ui: &mut egui::Ui) {
        ui.label("Input devices");
        ui.vertical(|ui| {
            ui.checkbox(
                &mut self.draft.edited.input_devices.touch,
                "Touchscreen (taps on the tablet)",
            );
            ui.add_enabled(
                !self.draft.edited.pen_only || !self.draft.edited.input_devices.pen,
                egui::Checkbox::new(
                    &mut self.draft.edited.input_devices.pen,
                    "Pen tablet (stylus, pressure, tilt)",
                ),
            );
            // Preserve the dormant preference. The daemon creates a pointer
            // only when both pen and pointer are enabled.
            ui.add_enabled(
                self.draft.edited.input_devices.pen,
                egui::Checkbox::new(
                    &mut self.draft.edited.input_devices.pointer,
                    "Pointer that stays where the pen lifted",
                ),
            );
            ui.label(
                egui::RichText::new(
                    "Each one is a virtual input device the desktop sees while a \
                     tablet is attached. Turn off what you do not use: on \
                     Cinnamon/GNOME under X11 a touchscreen device can make the \
                     mouse cursor hide. Restart the daemon to apply.",
                )
                .weak()
                .size(11.0),
            );
        });
        ui.end_row();
    }

    pub(super) fn show_display_settings(&mut self, ui: &mut egui::Ui, status: &Status) {
        self.show_monitors(ui, status);
        self.show_shared_display_settings(ui, status);
    }

    pub(super) fn show_shared_display_settings(&mut self, ui: &mut egui::Ui, status: &Status) {
        ui.small("These display preferences apply to all tablets on this host.");
        settings_grid(ui, ("settings", Tab::Display), |ui| {
            self.setting_tablets(ui, status);
            let desktop = blent_config::desktop::Desktop::current();
            self.setting_position(ui, status.position_adapter_available);
            cursor_settings::show(ui, &mut self.draft.edited.cursor_scope, desktop);
            self.setting_mode(ui);
            self.setting_input_devices(ui);
        });
    }
}
