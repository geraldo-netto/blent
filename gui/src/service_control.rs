use super::{
    capabilities, connection_guidance, overview, platform_diagnostics, start_daemon, stop_daemon,
    App, FeedbackArea, Status,
};
use eframe::egui;

struct ServiceText {
    status: &'static str,
    button: &'static str,
    outcome: &'static str,
    operation: &'static str,
}

impl ServiceText {
    fn new(display: bool, running: bool) -> Self {
        let (status, button, outcome) = match (display, running) {
            (true, true) => (
                "Display service running",
                "Stop display service (all tablets)",
                "Display service stopped",
            ),
            (true, false) => (
                "Display service stopped",
                "Start display service (all tablets)",
                "Display service starting…",
            ),
            (false, true) => (
                "Blent daemon running",
                "Stop daemon",
                "Blent daemon stopped",
            ),
            (false, false) => (
                "Blent daemon stopped",
                "Start daemon",
                "Blent daemon starting…",
            ),
        };
        let operation = if running {
            "Stop Blent service"
        } else {
            "Start Blent service"
        };
        Self {
            status,
            button,
            outcome,
            operation,
        }
    }
}

fn change_service_state(running: bool, outcome: &'static str) -> String {
    let result = if running {
        stop_daemon()
    } else {
        start_daemon()
    };
    result.map(|_| outcome.into()).unwrap_or_else(|error| error)
}

fn status_dot(ui: &mut egui::Ui, on: bool, label: &str) {
    ui.horizontal(|ui| {
        let color = if on {
            egui::Color32::from_rgb(76, 175, 80)
        } else {
            egui::Color32::from_rgb(120, 120, 130)
        };
        let (rect, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
        ui.painter().circle_filled(rect.center(), 5.0, color);
        ui.label(egui::RichText::new(label).strong());
    });
}

impl App {
    pub(super) fn show_status(&mut self, ui: &mut egui::Ui, status: &Status) {
        let caps = capabilities();
        if !caps.display {
            platform_diagnostics::show(ui, status.diagnostics.as_deref(), caps);
        }
        egui::Frame::group(ui.style())
            .inner_margin(12.0)
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                status_dot(
                    ui,
                    status.daemon_running,
                    ServiceText::new(caps.display, status.daemon_running).status,
                );
                self.show_daemon_control(ui, status.daemon_running, caps);
                self.show_feedback(ui, FeedbackArea::Display);
            });
        if caps.display {
            overview::assignments(ui, &status.tablets);
            if status.tablets.is_empty() {
                connection_guidance::show(
                    ui,
                    crate::connection_settings::DIRECT_USB_SUPPORTED,
                    status.adb_ok,
                );
            }
        }
        ui.add_space(10.0);
    }

    pub(super) fn show_daemon_control(
        &mut self,
        ui: &mut egui::Ui,
        running: bool,
        caps: blent_config::platform::Capabilities,
    ) {
        if !caps.daemon {
            ui.add_enabled(false, egui::Button::new("Start (unavailable)"));
            return;
        }
        ui.horizontal(|ui| {
            let text = ServiceText::new(caps.display, running);
            if ui
                .add_enabled(!self.busy(), egui::Button::new(text.button))
                .clicked()
            {
                self.request_daemon_state(running, text);
            }
        });
    }

    fn request_daemon_state(&mut self, running: bool, text: ServiceText) {
        self.run_action(FeedbackArea::Display, text.operation, move || {
            change_service_state(running, text.outcome)
        });
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn t1268_service_labels_cover_running_and_unavailable_backends() {
        for (display, running, expected) in [
            (true, true, "Display service running"),
            (true, false, "Display service stopped"),
            (false, true, "Blent daemon running"),
            (false, false, "Blent daemon stopped"),
        ] {
            assert_eq!(super::ServiceText::new(display, running).status, expected);
        }
    }
}
