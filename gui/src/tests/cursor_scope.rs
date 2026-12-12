//! T2129: the pointer scope is a saved setting with a control only where the
//! host draws its own pointer overlay.
use super::*;
use blent_config::{cursor::Scope, desktop::Desktop};

fn rendered(app: &mut App, desktop: Desktop) -> String {
    let context = egui::Context::default();
    let output = context.run(egui::RawInput::default(), |context| {
        egui::CentralPanel::default().show(context, |ui| {
            cursor_settings::show(ui, &mut app.draft.edited.cursor_scope, desktop)
        });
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
fn t2129_pointer_control_exists_only_where_the_host_draws_the_pointer() {
    let (_root, mut app) = settings_test_app(Tab::Display);
    let x11 = rendered(&mut app, Desktop::detect("X-Cinnamon", "x11"));
    assert!(x11.contains("Pointer"), "{x11}");
    assert!(x11.contains("Drawn by Blent on every screen"), "{x11}");
    assert!(x11.contains("Save & restart all displays"), "{x11}");
    for (desktops, session) in [("KDE", "wayland"), ("GNOME", "wayland"), ("", "")] {
        let other = rendered(&mut app, Desktop::detect(desktops, session));
        assert!(other.is_empty(), "{desktops} {session}: {other}");
    }
}

#[test]
fn t2129_pointer_control_shows_the_saved_choice_and_requires_a_restart() {
    let (_root, mut app) = settings_test_app(Tab::Display);
    assert_eq!(app.draft.edited.cursor_scope, Scope::Continuous);
    let saved = app.draft.edited.clone();
    for scope in [Scope::Surface, Scope::Native] {
        app.draft.edited.cursor_scope = scope;
        let text = rendered(&mut app, Desktop::X11);
        assert!(text.contains(cursor_settings::label(scope)), "{text}");
        assert!(app.draft.edited.requires_restart_from(&saved));
    }
    let labels = Scope::ALL.map(cursor_settings::label);
    assert!(labels[0] != labels[1] && labels[1] != labels[2] && labels[0] != labels[2]);
}

#[test]
fn t2141_pointer_choice_selects_the_requested_scope() {
    let (_root, mut app) = settings_test_app(Tab::Display);
    let ctx = egui::Context::default();
    let frame = |app: &mut App, ctx: &egui::Context, events: Vec<egui::Event>| {
        settings_test_frame(app, ctx, events, |app, ui| {
            cursor_settings::show(
                ui,
                &mut app.draft.edited.cursor_scope,
                Desktop::detect("", "x11"),
            );
        })
    };
    click_settings_text(
        &mut app,
        &ctx,
        cursor_settings::label(Scope::Continuous),
        frame,
    );
    click_settings_text(&mut app, &ctx, cursor_settings::label(Scope::Native), frame);
    assert_eq!(app.draft.edited.cursor_scope, Scope::Native);
}
