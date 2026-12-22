//! The backend owns verification and persistence. Results belong to one selected lease only.
use super::{App, FeedbackArea, Status};
use blent_config::{
    display_control::{Command, Lease},
    display_layout::{Request, Snapshot},
    tablets::Identity,
};
use eframe::egui;
use std::sync::{Arc, OnceLock};

#[derive(Clone, PartialEq, Eq)]
struct Target {
    pid: u32,
    owner: String,
    tablet: Identity,
    lease: Lease,
}
impl Target {
    fn select(status: &Status, selected: Option<&Identity>) -> Option<Self> {
        let view = status.display.as_ref()?;
        let mut assigned = view
            .assignments
            .iter()
            .filter(|a| a.phase.can_arrange() && selected.is_none_or(|id| id == &a.target));
        let assignment = assigned.next()?;
        if assigned.next().is_some() {
            return None;
        }
        Some(Self {
            pid: status.daemon_pid,
            owner: view.owner.clone(),
            tablet: assignment.target.clone(),
            lease: assignment.lease,
        })
    }
    fn command(self, request: Option<Request>) -> Command {
        Command::Layout {
            owner: self.owner,
            target: self.tablet,
            expected: self.lease,
            request,
        }
    }
}
type ResultSlot = Arc<OnceLock<Result<Snapshot, String>>>;
#[derive(Default)]
pub(super) struct Panel {
    target: Option<Target>,
    editor: crate::display_layout::Editor,
    result: ResultSlot,
}
impl Panel {
    fn select(&mut self, target: Option<Target>) -> bool {
        if self.target == target {
            return false;
        }
        self.editor.reset();
        self.target = target;
        self.result = Default::default();
        true
    }
    fn session_only(&self, request: &Request) -> bool {
        self.result
            .get()
            .and_then(|r| r.as_ref().ok())
            .and_then(|s| s.output(request.placement.anchor))
            .is_some_and(|o| o.stable.is_none())
    }

    fn draw(&mut self, ui: &mut egui::Ui) -> Option<Request> {
        match self.result.get() {
            Some(Ok(scene)) => self.editor.show(ui, scene),
            Some(Err(message)) => {
                ui.label(message);
                None
            }
            None => {
                ui.label("Reading monitors…");
                None
            }
        }
    }
}
impl App {
    pub(super) fn show_monitors(&mut self, ui: &mut egui::Ui, status: &Status) {
        let Some(target) = self.layout_target(ui, status) else {
            return;
        };
        self.show_tablet_resolution(ui, status, &target);
        ui.separator();
        self.arrangement_controls(ui, target);
        ui.separator();
    }

    pub(super) fn device_monitors(&mut self, ui: &mut egui::Ui, status: &Status) {
        let target = crate::workspace_style::group(ui, "Display arrangement", |ui| {
            let target = self.layout_target(ui, status)?;
            self.arrangement_controls(ui, target.clone());
            ui.small("Apply layout moves this tablet’s output immediately.");
            Some(target)
        });
        ui.add_space(6.0);
        crate::workspace_style::group(ui, "Tablet screen", |ui| {
            if let Some(target) = target {
                self.show_tablet_resolution(ui, status, &target);
            } else {
                ui.label("Display assignment required to read tablet screen modes.");
            }
        });
        ui.add_space(6.0);
    }

    fn layout_target(&mut self, ui: &mut egui::Ui, status: &Status) -> Option<Target> {
        let Some(target) = Target::select(status, self.selected.as_ref()) else {
            self.layout_panel.select(None);
            ui.label("Select a tablet with an active extended display to arrange monitors.");
            return None;
        };
        if self.busy() && self.layout_panel.target.as_ref() != Some(&target) {
            self.layout_panel.select(None);
            ui.label("Waiting for the current operation to finish.");
            return None;
        }
        Some(target)
    }

    fn arrangement_controls(&mut self, ui: &mut egui::Ui, target: Target) {
        let enabled = !self.busy();
        ui.add_enabled_ui(enabled, |ui| {
            ui.label(format!("Tablet · {}", target.tablet.label()));
            let refresh = ui.button("Refresh monitors").clicked();
            if enabled && (self.layout_panel.select(Some(target.clone())) || refresh) {
                self.query_layout(target, None);
            } else if let Some(request) = self.layout_panel.draw(ui) {
                self.query_layout(target, Some(request));
            }
        });
    }

    fn query_layout(&mut self, target: Target, request: Option<Request>) {
        let pid = target.pid;
        let applying = request.is_some();
        let session_only = request
            .as_ref()
            .is_some_and(|r| self.layout_panel.session_only(r));
        let command = target.command(request);
        self.layout_panel.editor.reset();
        self.layout_panel.result = Default::default();
        let result = self.layout_panel.result.clone();
        self.run_action(FeedbackArea::Display, "Monitor layout", move || {
            let reply = crate::platform::monitor_layout(pid, &command);
            let message = match &reply {
                Ok(_) if session_only => {
                    "Placement verified for this session only. The anchor has no stable identity."
                        .to_owned()
                }
                Ok(_) if applying => "Placement verified.".to_owned(),
                Ok(_) => "Monitors refreshed.".to_owned(),
                Err(error) => error.clone(),
            };
            let _ = result.set(reply);
            message
        });
    }
}

mod resolution;

#[cfg(all(test, target_os = "linux"))]
mod tests;
