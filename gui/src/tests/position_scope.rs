//! T2118/T2185: the Position selector reports available placement automation.
use super::*;

const UNAVAILABLE: &str = "Default edge unavailable";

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
    assert!(!automatic.contains(UNAVAILABLE), "{automatic}");
    let manual = rendered(&mut app, false);
    // T2854: T2818 directs unavailable placement to the Display layout panel.
    assert!(manual.contains(UNAVAILABLE), "{manual}");
    assert!(manual.contains("Use Display layout"), "{manual}");
    assert!(
        !manual.contains("Applied when the display adapter"),
        "{manual}"
    );
}

#[cfg(target_os = "linux")]
mod placement_snapshot {
    use super::*;
    use std::{os::unix::fs::PermissionsExt, path::Path};

    const TEST: &str =
        "tests::position_scope::placement_snapshot::t2470_display_redraw_uses_refreshed_capability";

    fn run_isolated(root: &Path) {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", TEST, "--nocapture"])
            .env("BLENT_T2470_ROOT", root)
            .env("XDG_CURRENT_DESKTOP", "Fixture")
            .env("XDG_SESSION_TYPE", "wayland")
            .env("XDG_CONFIG_HOME", root)
            .env("XDG_RUNTIME_DIR", root)
            .env("PATH", root)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn assert_placement(app: &mut App, status: &Status, expected: &str) {
        let context = egui::Context::default();
        let labels = settings_test_frame(app, &context, vec![], |app, ui| {
            ui.vertical(|ui| app.show_display_settings(ui, status));
        });
        assert!(
            labels.iter().any(|(label, _)| label.contains(expected)),
            "{expected}: {labels:?}"
        );
    }

    #[test]
    fn t2470_display_redraw_uses_refreshed_capability() {
        let Some(root) = std::env::var_os("BLENT_T2470_ROOT") else {
            let directory = tempfile::tempdir().unwrap();
            run_isolated(directory.path());
            return;
        };
        let tool = Path::new(&root).join("kscreen-doctor");
        let (_test_root, mut app) = settings_test_app(Tab::Display);
        let mut poller = status_poll::StatusPoller::default();
        let before = poller.poll(true);
        assert_placement(&mut app, &before, UNAVAILABLE);

        std::fs::write(&tool, "#!/bin/sh\nexit 97\n").unwrap();
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_placement(&mut app, &before, UNAVAILABLE);
        let installed = poller.poll(true);
        assert_placement(
            &mut app,
            &installed,
            "Applied when the display adapter is available",
        );

        std::fs::remove_file(tool).unwrap();
        assert_placement(
            &mut app,
            &installed,
            "Applied when the display adapter is available",
        );
        assert_placement(&mut app, &poller.poll(true), UNAVAILABLE);
    }
}
