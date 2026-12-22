use super::*;
use blent_config::workspace::Presence;
use std::time::Instant;

fn device(name: &str) -> Device {
    Device::new(
        Identity::Adb(name.to_owned()),
        name.to_owned(),
        Presence::Connected,
        false,
    )
    .unwrap()
}

fn list_frame(
    app: &mut App,
    ctx: &egui::Context,
    events: Vec<egui::Event>,
) -> Vec<(String, egui::Rect)> {
    crate::tests::settings_test_frame(app, ctx, events, |app, ui| {
        app.device_rows(ui, &Status::default(), &[device("first"), device("second")]);
    })
}

fn devices_frame(
    app: &mut App,
    ctx: &egui::Context,
    events: Vec<egui::Event>,
) -> Vec<(String, egui::Rect)> {
    let output = ctx.run(
        egui::RawInput {
            events,
            ..Default::default()
        },
        |ctx| {
            app.show_device_list(ctx, &Status::default(), &[]);
        },
    );
    let mut text = Vec::new();
    for shape in output.shapes {
        crate::test_shapes::collect_text_rects(&shape.shape, &mut text);
    }
    text
}

#[test]
fn t2902_devices_toolbar_opens_connections_and_host_settings() {
    let (_directory, mut app) = crate::tests::settings_test_app(Tab::Overview);
    let ctx = egui::Context::default();
    for (label, tool) in [
        ("Connect a device", Tool::Connections),
        ("Host settings", Tool::Host),
    ] {
        crate::tests::click_settings_text(&mut app, &ctx, label, devices_frame);
        assert!(app.desktop.tools.contains(&tool));
        assert_eq!(app.desktop.focus, Some(tool.id()));
    }
    crate::tests::click_settings_text(&mut app, &ctx, "Refresh devices", devices_frame);
    assert_eq!(app.desktop.tools.len(), 2);
}

#[test]
fn t2900_unreadable_media_preferences_warn_and_failed_saves_keep_the_draft() {
    let (_directory, app) = crate::tests::settings_test_app(Tab::Overview);
    let identity = device("first").identity().clone();
    let path = app
        .store
        .path()
        .unwrap()
        .with_file_name("tablet-media.json");
    std::fs::write(&path, "invalid preferences").unwrap();
    let mut draft = tablet_media_draft::Draft::load(&app.store, &identity, &app.draft.saved);
    assert!(draft.message.contains("Unable to load"));
    draft.edited.camera.fps = 24;
    draft.save(app.store.clone(), identity);
    let start = Instant::now();
    while draft.saving() {
        draft.poll();
        assert!(start.elapsed() < Duration::from_secs(3));
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(draft.message.contains("Could not save"));
    assert!(draft.dirty());
    assert_eq!(
        std::fs::read_to_string(path).unwrap(),
        "invalid preferences"
    );
}

fn footer_frame(
    app: &mut App,
    ctx: &egui::Context,
    events: Vec<egui::Event>,
) -> Vec<(String, egui::Rect)> {
    let mut window = app.desktop.tablets.pop().unwrap();
    window.media.poll();
    let text = crate::tests::settings_test_frame(app, ctx, events, |app, ui| {
        app.tablet_save_actions(ui, &mut window);
    });
    app.desktop.tablets.push(window);
    text
}

#[test]
fn t2900_preserve_dirty_preferences_on_close_and_save_from_the_footer() {
    let (_directory, mut app) = crate::tests::settings_test_app(Tab::Overview);
    let first = device("first");
    app.desktop.manage(&first, &app.store, &app.draft.saved);
    let mut window = app.desktop.tablets.pop().unwrap();
    window.media.edited.camera.fps = 25;
    let ctx = egui::Context::default();
    let mut input = egui::RawInput::default();
    input
        .viewports
        .get_mut(&egui::ViewportId::ROOT)
        .unwrap()
        .events
        .push(egui::ViewportEvent::Close);
    let _ = ctx.run(input.clone(), |ctx| {
        assert!(!app.close_tablet(ctx, &mut window))
    });
    assert!(window.media.dirty());
    app.desktop.tablets.push(window);
    crate::tests::click_settings_text(&mut app, &ctx, "Discard changes", footer_frame);
    assert!(!app.desktop.tablets[0].media.dirty());
    app.desktop.tablets[0].media.edited.camera.fps = 25;
    crate::tests::click_settings_text(&mut app, &ctx, "Save preferences", footer_frame);
    let start = Instant::now();
    while app.desktop.tablets[0].media.saving() {
        footer_frame(&mut app, &ctx, vec![]);
        assert!(start.elapsed() < Duration::from_secs(3));
        std::thread::sleep(Duration::from_millis(2));
    }
    let mut window = app.desktop.tablets.pop().unwrap();
    let _ = ctx.run(input, |ctx| assert!(app.close_tablet(ctx, &mut window)));
    assert_eq!(
        tablet_media_draft::Draft::load(&app.store, first.identity(), &app.draft.saved)
            .edited
            .camera
            .fps,
        25
    );
}

#[test]
fn t2902_manage_button_opens_the_named_device() {
    let (_directory, mut app) = crate::tests::settings_test_app(Tab::Overview);
    crate::tests::click_settings_text(&mut app, &egui::Context::default(), "Manage", list_frame);
    assert_eq!(app.desktop.tablets.len(), 1);
    assert_eq!(app.desktop.tablets[0].identity, *device("first").identity());
}

#[test]
fn t2895_t2896_t2898_tablet_panels_expose_scoped_controls_at_compact_and_wide_sizes() {
    let (_directory, mut app) = crate::tests::settings_test_app(Tab::Overview);
    let first = device("first");
    app.desktop.manage(&first, &app.store, &app.draft.saved);
    let mut window = app.desktop.tablets.pop().unwrap();
    for (page, labels) in [
        (
            DevicePage::Display,
            ["Display session", "Host display settings"],
        ),
        (DevicePage::Camera, ["Preview", "Advanced camera settings"]),
        (DevicePage::Audio, ["Microphone", "Speakers"]),
    ] {
        window.page = page;
        for width in [460.0, 980.0] {
            let ctx = egui::Context::default();
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 720.0),
                    )),
                    ..Default::default()
                },
                |ctx| {
                    app.tablet_header(ctx, &mut window, Some(&first), "first");
                    app.tablet_footer(ctx, &Status::default(), &mut window);
                    scroll_page(ctx, page, |ui| {
                        app.tablet_page(ui, &Status::default(), &mut window)
                    });
                },
            );
            let mut text = Vec::new();
            for shape in output.shapes {
                crate::test_shapes::collect_text_rects(&shape.shape, &mut text);
            }
            for label in labels {
                assert!(
                    text.iter().any(|(actual, _)| actual == label),
                    "Missing {label} at {width}: {text:?}"
                );
            }
        }
    }
}

#[test]
fn t2902_manage_reuses_exact_identity_without_retargeting_an_open_window() {
    let (_directory, app) = crate::tests::settings_test_app(Tab::Overview);
    let mut windows = Windows::default();
    let first = device("first");
    let second = device("second");
    windows.manage(&first, &app.store, &app.draft.saved);
    windows.tablets[0].page = DevicePage::Camera;
    windows.tablets[0].media.edited.camera.fps = 25;
    windows.manage(&second, &app.store, &app.draft.saved);
    let second_id = windows.tablets[1].id();
    assert_eq!(windows.focus, Some(second_id));
    assert_ne!(windows.tablets[1].media.edited.camera.fps, 25);
    windows.manage(&first, &app.store, &app.draft.saved);
    assert_eq!(windows.tablets.len(), 2);
    assert_eq!(windows.tablets[0].identity, *first.identity());
    assert_eq!(windows.tablets[1].identity, *second.identity());
    assert_eq!(windows.tablets[0].media.edited.camera.fps, 25);
    assert!(windows.camera_visible(Some(first.identity())));
    assert!(!windows.camera_visible(Some(second.identity())));
    assert!(take_focus(&mut windows.focus, windows.tablets[0].id()));
    assert!(!take_focus(&mut windows.focus, second_id));
}

#[test]
fn t2900_media_save_and_discard_keep_original_tablet_scope() {
    let (_directory, app) = crate::tests::settings_test_app(Tab::Overview);
    let first = device("first");
    let second = device("second");
    let mut a = tablet_media_draft::Draft::load(&app.store, first.identity(), &app.draft.saved);
    let mut b = tablet_media_draft::Draft::load(&app.store, second.identity(), &app.draft.saved);
    a.edited.camera.fps = 25;
    b.edited.camera.fps = 24;
    a.save(app.store.clone(), first.identity().clone());
    let deadline = Instant::now() + Duration::from_secs(3);
    while a.saving() {
        a.poll();
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(a.message, "Tablet preferences saved.");
    assert!(!a.dirty());
    b.discard();
    assert!(!b.dirty());
    assert_ne!(b.edited.camera.fps, a.edited.camera.fps);
    assert_eq!(
        blent_config::tablet_media::load(&app.store, first.identity()).unwrap(),
        Some(a.edited)
    );
    assert_eq!(
        blent_config::tablet_media::load(&app.store, second.identity()).unwrap(),
        None
    );
}
