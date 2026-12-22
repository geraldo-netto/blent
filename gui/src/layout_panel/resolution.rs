use super::{App, FeedbackArea, Status, Target};
use blent_config::{
    display_control::Command,
    tablet_resolution::{Outcome, Pixels, View},
};
use eframe::egui;

type Draft = (egui::Id, Option<Pixels>);

impl App {
    pub(in crate::layout_panel) fn show_tablet_resolution(
        &mut self,
        ui: &mut egui::Ui,
        status: &Status,
        target: &Target,
    ) {
        ui.label("Tablet resolution (preview)");
        let Some(view) = tablet_modes(status, target) else {
            ui.small("Waiting for display modes from the tablet.");
            return;
        };
        ui.label(format!(
            "Active on Android · {}",
            label(Some(view.report.current))
        ));
        ui.small(outcome(view));
        if let Some(request) = view.pending {
            ui.small(format!("Requested · {}", label(request.resolution)));
        }
        if !view.report.available
            || (view.report.choices.len() < 2 && view.report.selected.is_none())
        {
            return;
        }
        let enabled =
            !self.busy() && view.pending.is_none() && view.report.result != Some(Outcome::Pending);
        ui.small("Apply requests this size on Android now. A stream matching the tablet size may reconfigure.");
        if let Some(resolution) = picker(ui, target, view, enabled) {
            let command = command(target, view, resolution);
            let pid = target.pid;
            self.run_action(FeedbackArea::Display, "Tablet resolution", move || {
                crate::platform::display_command(pid, &command)
            });
        }
    }
}

fn tablet_modes<'a>(status: &'a Status, target: &Target) -> Option<&'a View> {
    let snapshot = status.display.as_ref()?;
    snapshot
        .assignments
        .iter()
        .find(|entry| entry.target == target.tablet && entry.lease == target.lease)?
        .tablet_resolution
        .as_ref()
}

fn label(choice: Option<Pixels>) -> String {
    choice.map_or_else(
        || "System default".into(),
        |pixels| format!("{} × {}", pixels.width, pixels.height),
    )
}

fn outcome(view: &View) -> &'static str {
    if view.pending.is_some() {
        return "Waiting for Android to apply the requested resolution.";
    }
    if !view.report.available {
        return "Bring Blent to the foreground on the tablet to change its resolution.";
    }
    match view.report.result {
        Some(Outcome::Pending) => "Waiting for Android to apply the requested resolution.",
        Some(Outcome::Unapplied) => "Android did not confirm the requested resolution.",
        Some(Outcome::Rejected) => "The tablet rejected the resolution request.",
        Some(Outcome::Applied) => "Android confirmed the resolution preference.",
        None if view.report.choices.len() < 2 => "Android exposes one resolution.",
        None => "The resolution preference applies while Blent is in the foreground.",
    }
}

fn draft_key(target: &Target, view: &View) -> egui::Id {
    egui::Id::new((
        &target.owner,
        target.pid,
        target.lease.slot,
        target.lease.generation,
        view.controller,
        view.report.revision,
        view.report.id,
        view.report.selected.map(|p| (p.width, p.height)),
    ))
}

fn picker(
    ui: &mut egui::Ui,
    target: &Target,
    view: &View,
    enabled: bool,
) -> Option<Option<Pixels>> {
    let storage = ui.id().with("tablet_resolution_draft");
    let key = draft_key(target, view);
    let mut choice = ui
        .data_mut(|data| data.get_temp::<Draft>(storage))
        .filter(|(previous, _)| *previous == key)
        .map_or(view.report.selected, |(_, choice)| choice);
    let apply = ui
        .add_enabled_ui(enabled, |ui| {
            choices(ui, &mut choice, view);
            let retry = matches!(view.report.result, Some(Outcome::Unapplied));
            ui.add_enabled(
                (choice != view.report.selected || retry) && view.report.accepts(choice),
                egui::Button::new("Apply tablet resolution"),
            )
            .clicked()
        })
        .inner;
    ui.data_mut(|data| data.insert_temp(storage, (key, choice)));
    apply.then_some(choice)
}

fn choices(ui: &mut egui::Ui, choice: &mut Option<Pixels>, view: &View) {
    let response = egui::ComboBox::from_id_salt("tablet_resolution")
        .selected_text(label(*choice))
        .show_ui(ui, |ui| {
            ui.selectable_value(choice, None, "System default");
            for pixels in &view.report.choices {
                ui.selectable_value(choice, Some(*pixels), label(Some(*pixels)));
            }
        });
    response.response.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::WidgetType::ComboBox,
            ui.is_enabled(),
            "Tablet resolution",
        )
    });
}

fn command(target: &Target, view: &View, resolution: Option<Pixels>) -> Command {
    Command::TabletResolution {
        owner: target.owner.clone(),
        target: target.tablet.clone(),
        expected: target.lease,
        controller: view.controller,
        revision: view.report.revision,
        resolution,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use blent_config::{display_control::Lease, tablet_resolution::Report, tablets::Identity};

    #[test]
    fn t2847_request_and_draft_follow_the_selected_original_controller() {
        let mut target = Target {
            pid: 10,
            owner: "a".repeat(64),
            tablet: Identity::Adb("selected-device".into()),
            lease: Lease {
                slot: 1,
                generation: 3,
            },
        };
        let pixels = Pixels {
            width: 1280,
            height: 800,
        };
        let mut view = View {
            controller: 2,
            report: Report {
                revision: 1,
                current: pixels,
                choices: vec![pixels],
                available: true,
                selected: None,
                id: None,
                result: None,
            },
            pending: None,
        };
        let original = draft_key(&target, &view);
        let request = command(&target, &view, Some(pixels));
        assert!(request.validate().is_ok());
        let Command::TabletResolution {
            target: selected,
            expected,
            controller,
            resolution,
            ..
        } = request
        else {
            panic!("expected tablet command");
        };
        assert_eq!(
            (selected, expected, controller, resolution),
            (target.tablet.clone(), target.lease, 2, Some(pixels))
        );
        view.controller = 3;
        assert_ne!(original, draft_key(&target, &view));
        target.lease.generation += 1;
        view.controller = 2;
        assert_ne!(original, draft_key(&target, &view));
    }
}
