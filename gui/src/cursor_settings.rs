//! T2129: who draws the pointer over the virtual display. Shown only where
//! the host has its own overlay; other desktops keep their cursor.
use blent_config::{cursor::Scope, desktop::Desktop};
use eframe::egui;

const NOTE: &str = "Every screen keeps video smooth when the pointer crosses between the tablet \
                    and a monitor. Tablet only limits Blent's pointer to the tablet screen. \
                    Desktop leaves the pointer to the display server. \
                    Save & restart all displays to change.";

pub(super) fn label(scope: Scope) -> &'static str {
    match scope {
        Scope::Continuous => "Drawn by Blent on every screen",
        Scope::Surface => "Drawn by Blent on the tablet only",
        Scope::Native => "Drawn by the desktop",
    }
}

pub(super) fn show(ui: &mut egui::Ui, scope: &mut Scope, desktop: Desktop) {
    if !desktop.draws_cursor() {
        return;
    }
    ui.label("Pointer");
    ui.vertical(|ui| {
        egui::ComboBox::from_id_salt("cursor-scope")
            .selected_text(label(*scope))
            .show_ui(ui, |ui| {
                for choice in Scope::ALL {
                    ui.selectable_value(scope, choice, label(choice));
                }
            });
        ui.label(egui::RichText::new(NOTE).small().weak());
    });
    ui.end_row();
}
