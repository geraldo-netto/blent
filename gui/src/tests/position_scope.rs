//! T2118: the Position selector states that only KDE Plasma Wayland applies it.
use super::*;
use blent_config::desktop::Desktop;

fn rendered(app: &mut App, desktop: Desktop) -> String {
    let context = egui::Context::default();
    let output = context.run(egui::RawInput::default(), |context| {
        egui::CentralPanel::default().show(context, |ui| app.setting_position(ui, desktop));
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
    let kde = rendered(&mut app, Desktop::detect("KDE", "wayland"));
    assert!(kde.contains("Right of the other screens"), "{kde}");
    assert!(kde.contains("Applied on KDE Plasma Wayland"), "{kde}");
    assert!(!kde.contains("Not applied"), "{kde}");
    let cinnamon = rendered(&mut app, Desktop::detect("X-Cinnamon", "x11"));
    assert!(
        cinnamon.contains("Not applied on this desktop"),
        "{cinnamon}"
    );
    assert!(cinnamon.contains("display settings"), "{cinnamon}");
}
