use super::*;
use blent_config::workspace::Presence;
use std::time::Instant;

use std::sync::Arc;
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
        ("About", Tool::About),
    ] {
        crate::tests::click_settings_text(&mut app, &ctx, label, devices_frame);
        assert!(app.desktop.tools.contains(&tool));
        assert_eq!(app.desktop.focus, Some(tool.id()));
    }
    crate::tests::click_settings_text(&mut app, &ctx, "Refresh devices", devices_frame);
    crate::tests::click_settings_text(&mut app, &ctx, "About", devices_frame);
    assert_eq!(app.desktop.focus, Some(Tool::About.id()));
    assert_eq!(app.desktop.tools.len(), 3);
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
fn t2903_device_connection_distinguishes_network_usb_and_offline() {
    for (serial, presence, expected) in [
        ("tablet", Presence::Connected, "USB connected"),
        ("192.0.2.1:5555", Presence::Connected, "Network connected"),
        ("tablet", Presence::Offline, "ADB offline"),
    ] {
        let device = Device::new(
            Identity::Adb(serial.into()),
            "Tablet".into(),
            presence,
            false,
        )
        .unwrap();
        assert_eq!(device_connection(&device), expected);
    }
}

fn mode_frame(
    app: &mut App,
    ctx: &egui::Context,
    events: Vec<egui::Event>,
) -> Vec<(String, egui::Rect)> {
    crate::tests::settings_test_frame(app, ctx, events, |app, ui| {
        ui.vertical(|ui| app.tablet_mode(ui));
    })
}

#[test]
fn t2904_mode_tags_extended_display_and_links_to_shared_settings() {
    let (_directory, mut app) = crate::tests::settings_test_app(Tab::Overview);
    let ctx = egui::Context::default();
    position(
        &mode_frame(&mut app, &ctx, vec![]),
        "Extended display · Default",
    );
    app.draft.saved.pen_only = true;
    position(&mode_frame(&mut app, &ctx, vec![]), "Graphics tablet");
    crate::tests::click_settings_text(&mut app, &ctx, "Host display settings", mode_frame);
    assert!(matches!(app.desktop.host_page, Some(Tab::Display)));
    assert_eq!(app.desktop.focus, Some(Tool::Host.id()));
}

#[test]
fn t2904_t2905_tablet_groups_stack_at_compact_width_and_align_at_wide_width() {
    let (_directory, mut app) = crate::tests::settings_test_app(Tab::Overview);
    let first = device("first");
    app.desktop.manage(&first, &app.store, &app.draft.saved);
    let mut window = app.desktop.tablets.pop().unwrap();
    for (page, left, right) in [
        (DevicePage::Display, "Display arrangement", "Input"),
        (DevicePage::Camera, "Preview", "Capture"),
        (DevicePage::Audio, "Microphone", "Speakers"),
    ] {
        window.page = page;
        let compact = tablet_layout(&mut app, &mut window, &first, [460.0, 1400.0]);
        let wide = tablet_layout(&mut app, &mut window, &first, [980.0, 1200.0]);
        assert!(
            position(&compact, left).min.y < position(&compact, right).min.y,
            "Compact {left}/{right}: {compact:?}"
        );
        assert!(position(&wide, left).max.x < position(&wide, right).min.x);
        assert!((position(&wide, left).min.y - position(&wide, right).min.y).abs() < 12.0);
    }
    window.page = DevicePage::Camera;
    let wide = tablet_layout(&mut app, &mut window, &first, [980.0, 1200.0]);
    assert!(position(&wide, "Image adjustments").min.y > position(&wide, "Preview").min.y);
    assert!(position(&wide, "Advanced camera settings").min.y > position(&wide, "Capture").min.y);
    assert!(
        position(&wide, "Connection").min.y > position(&wide, "Advanced camera settings").min.y
    );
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
            let layout = tablet_layout(&mut app, &mut window, &first, [width, 1600.0]);
            for label in labels {
                position(&layout, label);
            }
        }
    }
}

#[test]
fn t2903_tablet_footer_keeps_controls_visible_at_desktop_height() {
    let (_directory, mut app) = crate::tests::settings_test_app(Tab::Overview);
    let first = device("first");
    app.desktop.manage(&first, &app.store, &app.draft.saved);
    let mut window = app.desktop.tablets.pop().unwrap();
    for (page, heading) in [
        (DevicePage::Display, "Mode"),
        (DevicePage::Camera, "Camera sharing"),
        (DevicePage::Audio, "Microphone"),
    ] {
        window.page = page;
        for width in [460.0, 980.0] {
            let layout = tablet_layout(&mut app, &mut window, &first, [width, 720.0]);
            assert!(position(&layout, heading).max.y < position(&layout, "Details").min.y);
            assert!(position(&layout, "Details").min.y >= 470.0);
            assert!(position(&layout, "Save preferences").max.y <= 720.0);
        }
    }
}

fn position(labels: &[(String, egui::Rect)], label: &str) -> egui::Rect {
    labels
        .iter()
        .filter(|(text, _)| text == label)
        .min_by(|(_, a), (_, b)| a.min.y.total_cmp(&b.min.y))
        .unwrap_or_else(|| panic!("Missing {label}: {labels:?}"))
        .1
}

fn tablet_layout(
    app: &mut App,
    window: &mut DeviceWindow,
    device: &Device,
    size: [f32; 2],
) -> Vec<(String, egui::Rect)> {
    let ctx = egui::Context::default();
    crate::workspace_style::configure(&ctx);
    tablet_frame(app, window, device, size, &ctx, vec![])
}

fn tablet_frame(
    app: &mut App,
    window: &mut DeviceWindow,
    device: &Device,
    size: [f32; 2],
    ctx: &egui::Context,
    events: Vec<egui::Event>,
) -> Vec<(String, egui::Rect)> {
    let output = ctx.run(
        egui::RawInput {
            events,
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size.into())),
            ..Default::default()
        },
        |ctx| {
            app.tablet_header(ctx, window, Some(device), device.name());
            app.tablet_content(ctx, &Status::default(), window);
        },
    );
    let mut labels = Vec::new();
    for shape in output.shapes {
        crate::test_shapes::collect_text_rects(&shape.shape, &mut labels);
    }
    labels
}

#[test]
fn t2907_details_distinguish_saved_preferences_and_measured_capacity() {
    use blent_config::display_control::{Assignment, Lease, Phase, Snapshot};
    let (_directory, mut app) = crate::tests::settings_test_app(Tab::Overview);
    let target = Identity::Adb("first".into());
    app.draft.saved.conversion_threads = 0;
    app.draft.saved.encoder_workers = 7;
    app.draft.saved.pipe_capacity_mib = 2;
    let mut status = Status {
        display: Some(Arc::new(Snapshot {
            owner: "a".repeat(64),
            assignments: vec![Assignment {
                target: target.clone(),
                lease: Lease {
                    slot: 1,
                    generation: 3,
                },
                phase: Phase::Assigned,
                tablet_resolution: None,
            }],
        })),
        ..Default::default()
    };
    for (bytes, expected) in [
        (Some(2097152), "2 MiB"),
        (Some(65536), "64 KiB"),
        (None, "Awaiting measurement"),
    ] {
        status.pipe_capacities = vec![(0, Some(1048576)), (1, bytes)];
        let output = egui::Context::default().run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| app.display_details(ui, &status, &target));
        });
        let mut labels = Vec::new();
        for shape in output.shapes {
            crate::test_shapes::collect_text_rects(&shape.shape, &mut labels);
        }
        for (label, value) in [
            ("Saved conversion threads", "Automatic"),
            ("Saved encoder workers", "7"),
            ("Requested capture pipe", "2 MiB"),
            ("Effective capture pipe", expected),
        ] {
            let row = position(&labels, label);
            assert!(
                labels
                    .iter()
                    .any(|(s, rect)| s == value && rect.top() == row.top()),
                "{label} {labels:?}"
            );
        }
    }
}

#[test]
fn t2906_details_fields_remain_visible_after_clicking_the_heading() {
    let (_directory, mut app) = crate::tests::settings_test_app(Tab::Overview);
    let first = device("first");
    app.desktop.manage(&first, &app.store, &app.draft.saved);
    let mut window = app.desktop.tablets.pop().unwrap();
    for (page, last_field) in [
        (DevicePage::Display, "Effective capture pipe"),
        (DevicePage::Camera, "No connected camera"),
        (DevicePage::Audio, "Not started here"),
    ] {
        window.page = page;
        for width in [460.0, 980.0] {
            let ctx = egui::Context::default();
            crate::workspace_style::configure(&ctx);
            ctx.style_mut(|style| style.animation_time = 0.0);
            let mut draw =
                |events| tablet_frame(&mut app, &mut window, &first, [width, 720.0], &ctx, events);
            let pos = position(&draw(vec![]), "Details").center();
            for pressed in [true, false] {
                draw(vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ]);
            }
            let layout = draw(vec![]);
            let field = position(&layout, last_field);
            assert!(field.top() > position(&layout, "Details").bottom());
            assert!(field.right() <= width && field.bottom() <= 720.0);
        }
    }
}

#[test]
fn t2906_live_camera_details_include_the_last_measurement_and_explanation() {
    let (_directory, mut app) = crate::tests::settings_test_app(Tab::Overview);
    let first = device("first");
    app.desktop.manage(&first, &app.store, &app.draft.saved);
    let mut window = app.desktop.tablets.pop().unwrap();
    window.page = DevicePage::Camera;
    app.camera
        .attach_statistics_fixture(first.identity().clone());
    for width in [460.0, 980.0] {
        let layout = tablet_layout(&mut app, &mut window, &first, [width, 720.0]);
        let decoder = position(&layout, "Decoder · not selected");
        let note = position(
            &layout,
            "Skipped IDs include earlier pool drops. Meet delivery is unknown.",
        );
        assert!(decoder.bottom() <= note.top());
        assert!(note.right() <= width && note.bottom() <= 720.0);
    }
}

#[test]
fn t2906_short_window_scroll_reaches_details_and_save_actions() {
    let (_directory, mut app) = crate::tests::settings_test_app(Tab::Overview);
    let first = device("first");
    app.desktop.manage(&first, &app.store, &app.draft.saved);
    let mut window = app.desktop.tablets.pop().unwrap();
    let ctx = egui::Context::default();
    crate::workspace_style::configure(&ctx);
    let mut draw =
        |events| tablet_frame(&mut app, &mut window, &first, [360.0, 330.0], &ctx, events);
    let layout = draw(vec![]);
    assert!(position(&layout, "Mode").bottom() < 330.0);
    for _ in 0..15 {
        draw(vec![
            egui::Event::PointerMoved(egui::pos2(230.0, 205.0)),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, -300.0),
                modifiers: egui::Modifiers::NONE,
            },
        ]);
    }
    let layout = draw(vec![]);
    let last = position(&layout, "Effective capture pipe");
    let save = position(&layout, "Save preferences");
    assert!(last.top() > position(&layout, "Display & input").bottom());
    assert!(last.bottom() < save.top() && save.bottom() < 330.0);
}

#[test]
fn t2910_audio_failure_is_visible_only_on_its_tablet_after_retirement() {
    use blent_config::audio::{AudioOptions, AudioState, Direction};
    use blent_config::workspace::Activity;
    let (_directory, mut app) = crate::tests::settings_test_app(Tab::Overview);
    let first = device("first");
    let second = device("second");
    let workers = blent::control_workers::WorkerPool::new(2).unwrap();
    for (panel, direction) in [
        (&mut app.microphone, Direction::Microphone),
        (&mut app.speakers, Direction::Speakers),
    ] {
        let backend =
            blent::audio_control::Controller::with_pool(workers.clone(), |_, _, _| async {
                Err(std::io::Error::other("tablet A audio failure").into())
            })
            .unwrap();
        panel.backend = Some(Box::new(backend));
        panel.start_for(first.identity(), &AudioOptions::new(direction));
        let deadline = Instant::now() + Duration::from_secs(3);
        while panel.observe().1.state != AudioState::Failed {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(panel.view(second.identity()), ResourceView::NotStarted);
        panel.maintain_start(&egui::Context::default());
        while panel.view(first.identity()) == ResourceView::Here(Activity::Stopping) {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(
            panel.view(first.identity()),
            ResourceView::Here(Activity::Failed)
        );
        assert_eq!(panel.view(second.identity()), ResourceView::NotStarted);
    }
    for device in [&second, &first] {
        app.desktop.manage(device, &app.store, &app.draft.saved);
        let mut window = app.desktop.tablets.pop().unwrap();
        window.page = DevicePage::Audio;
        let labels = tablet_layout(&mut app, &mut window, device, [980.0, 900.0]);
        let count = labels
            .iter()
            .filter(|(s, _)| s.contains("tablet A audio failure"))
            .count();
        assert_eq!(
            count,
            if device.identity() == first.identity() {
                2
            } else {
                0
            }
        );
        assert!(!labels.iter().any(|(s, _)| s.contains("Configure")));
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

struct Native {
    app: App,
    started: Instant,
    closing_about: bool,
    completed: std::rc::Rc<std::cell::Cell<bool>>,
}

impl eframe::App for Native {
    fn update(&mut self, context: &egui::Context, _: &mut eframe::Frame) {
        self.app.show_desktop(context);
        let titles = desktop_windows();
        let about = titles
            .iter()
            .find(|(_, name)| name == "About Blent")
            .map(|(id, _)| *id);
        if self.closing_about {
            if about.is_none() && !self.app.desktop.tools.contains(&Tool::About) {
                assert!(
                    titles.iter().any(|(_, name)| name == "first — Blent"),
                    "{titles:?}"
                );
                assert!(
                    titles.iter().any(|(_, name)| name == "second — Blent"),
                    "{titles:?}"
                );
                self.completed.set(true);
                context.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        } else if let Some(window) = about {
            assert!(
                titles.iter().any(|(_, name)| name == "first — Blent"),
                "{titles:?}"
            );
            assert!(
                titles.iter().any(|(_, name)| name == "second — Blent"),
                "{titles:?}"
            );
            self.closing_about = true;
            self.app.desktop.host_page = Some(Tab::Video);
            request_close(window);
        }
        assert!(
            self.started.elapsed() < Duration::from_secs(8),
            "Unexpected windows: {titles:?}, closing: {}, still tracked: {}",
            self.closing_about,
            self.app.desktop.tools.contains(&Tool::About)
        );
        context.request_repaint_after(Duration::from_millis(20));
    }
}

fn desktop_windows() -> Vec<(u32, String)> {
    use x11rb::{
        connection::Connection,
        protocol::xproto::{AtomEnum, ConnectionExt},
    };
    let (connection, screen) = x11rb::connect(None).unwrap();
    let atom = connection
        .intern_atom(false, b"_NET_WM_NAME")
        .unwrap()
        .reply()
        .unwrap()
        .atom;
    let root = connection.setup().roots[screen].root;
    connection
        .query_tree(root)
        .unwrap()
        .reply()
        .unwrap()
        .children
        .into_iter()
        .filter_map(|window| {
            connection
                .get_property(false, window, atom, AtomEnum::ANY, 0, 256)
                .ok()?
                .reply()
                .ok()
                .and_then(|property| String::from_utf8(property.value).ok())
                .map(|name| (window, name))
        })
        .collect()
}

fn request_close(window: u32) {
    use x11rb::{
        connection::Connection,
        protocol::xproto::{ClientMessageEvent, ConnectionExt, EventMask},
    };
    let (connection, _) = x11rb::connect(None).unwrap();
    let protocol = connection
        .intern_atom(false, b"WM_PROTOCOLS")
        .unwrap()
        .reply()
        .unwrap()
        .atom;
    let close = connection
        .intern_atom(false, b"WM_DELETE_WINDOW")
        .unwrap()
        .reply()
        .unwrap()
        .atom;
    let event = ClientMessageEvent::new(32, window, protocol, [close, 0, 0, 0, 0]);
    connection
        .send_event(false, window, EventMask::NO_EVENT, event)
        .unwrap()
        .check()
        .unwrap();
    connection.flush().unwrap();
}

fn run_native() {
    use winit::platform::x11::EventLoopBuilderExtX11;
    let (_directory, mut app) = crate::tests::settings_test_app(Tab::Overview);
    app.draft.edited = app.draft.saved.clone();
    let devices = [device("first"), device("second")];
    Arc::make_mut(&mut app.status.lock().unwrap()).tablets = devices.clone().into();
    for device in &devices {
        app.desktop.manage(device, &app.store, &app.draft.saved);
    }
    app.desktop.open(Tool::About);
    app.desktop.open(Tool::Host);
    app.desktop.open(Tool::Connections);
    app.desktop.host_page = Some(Tab::Display);
    let completed = std::rc::Rc::new(std::cell::Cell::new(false));
    let observed = completed.clone();
    let options = eframe::NativeOptions {
        event_loop_builder: Some(Box::new(|builder| {
            builder.with_x11().with_any_thread(true);
        })),
        ..crate::native_options()
    };
    eframe::run_native(
        "Blent test",
        options,
        Box::new(|_| {
            Ok(Box::new(Native {
                app,
                started: Instant::now(),
                closing_about: false,
                completed,
            }))
        }),
    )
    .unwrap();
    assert!(observed.get());
}

#[test]
fn t2899_t2902_about_and_two_tablets_are_independent_native_windows() {
    if std::env::var_os("BLENT_T2902_PRIVATE").is_some() {
        run_native();
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let output = std::process::Command::new("xvfb-run")
        .args(["-a", "-s", "-screen 0 1536x864x24 -nolisten tcp"])
        .arg(std::env::current_exe().unwrap())
        .args([
            "--exact",
            std::thread::current().name().unwrap(),
            "--nocapture",
        ])
        .env("BLENT_T2902_PRIVATE", "1")
        .env("XDG_RUNTIME_DIR", root.path())
        .env_remove("WAYLAND_DISPLAY")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
