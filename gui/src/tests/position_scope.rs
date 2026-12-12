//! T2118/T2185: the Position selector reports available placement automation.
use super::*;

fn rendered(app: &mut App, automatic_placement: bool) -> String {
    let context = egui::Context::default();
    let output = context.run(egui::RawInput::default(), |context| {
        egui::CentralPanel::default()
            .show(context, |ui| app.setting_position(ui, automatic_placement));
    });
    let mut labels = Vec::new();
    for shape in output.shapes {
        collect_text_rects(&shape.shape, &mut labels);
    }
    labels
        .into_iter()
        .map(|(text, _)| text)
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn t2118_position_selector_names_desktop_scope() {
    let (_root, mut app) = settings_test_app(Tab::Display);
    let automatic = rendered(&mut app, true);
    assert!(
        automatic.contains("Right of the other screens"),
        "{automatic}"
    );
    assert!(
        automatic.contains("Applied when the display adapter is available"),
        "{automatic}"
    );
    let manual = rendered(&mut app, false);
    assert!(
        manual.contains("Automatic placement unavailable"),
        "{manual}"
    );
    assert!(manual.contains("display settings"), "{manual}");
}
