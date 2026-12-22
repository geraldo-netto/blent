//! T2818. Verify the panel through a private display-control endpoint only.
use super::*;
use blent_config::{
    display_control::{self as control, Phase, Reply},
    display_layout::{Assignment, Output, Rect},
    input_mapping::Rotation,
    linux::display_control::Server,
};
use std::time::{Duration, Instant};

fn assignment(index: u32) -> control::Assignment {
    control::Assignment {
        target: Identity::Adb(format!("tablet-{index}")),
        lease: Lease {
            slot: index,
            generation: 4,
        },
        phase: Phase::Assigned,
        tablet_resolution: None,
    }
}
fn view() -> control::Snapshot {
    control::Snapshot {
        owner: "a".repeat(64),
        assignments: vec![assignment(0)],
    }
}
fn status() -> Status {
    Status {
        daemon_pid: std::process::id(),
        display: Some(Arc::new(view())),
        ..Default::default()
    }
}

fn scene() -> Snapshot {
    let output = |key, x| Output {
        key,
        stable: None,
        label: format!("Screen {key}"),
        bounds: Rect {
            x,
            y: 0,
            width: 1280,
            height: 800,
        },
        pixels: (1280, 800),
        scale: (1, 1),
        rotation: Rotation::Identity,
        primary: key == 1,
        mirror: None,
    };
    Snapshot {
        revision: 1,
        outputs: vec![output(1, 0), output(2, 1280)],
        unavailable: None,
        assignment: Some(Assignment {
            tablet: assignment(0).target,
            generation: 4,
            output: 2,
        }),
    }
}

#[test]
fn t2818_selection_retires_stale_results() {
    let mut status = status();
    let first = Target::select(&status, None).unwrap();
    let mut panel = Panel::default();
    assert!(panel.select(Some(first.clone())));
    let previous = panel.result.clone();
    let list = &mut Arc::make_mut(status.display.as_mut().unwrap()).assignments;
    list.push(assignment(1));
    assert!(Target::select(&status, None).is_none());
    let second = Target::select(&status, Some(&assignment(1).target)).unwrap();
    assert!(panel.select(Some(second)));
    previous.set(Ok(scene())).unwrap();
    assert!(panel.result.get().is_none());
    assert!(Target::select(&status, Some(&assignment(2).target)).is_none());
    assert!(
        matches!(first.command(None),Command::Layout{expected,request:None,..} if expected==assignment(0).lease)
    );
}

fn server() -> std::thread::JoinHandle<()> {
    let (ready, rx) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let mut server = Server::bind(8).unwrap();
            ready.send(()).unwrap();
            for index in 0..4 {
                let call = tokio::time::timeout(Duration::from_secs(8), server.next())
                    .await
                    .unwrap()
                    .unwrap();
                let Command::Layout {
                    expected,
                    request,
                    target,
                    ..
                } = &call.command
                else {
                    panic!("unexpected command")
                };
                assert_eq!(*expected, assignment(0).lease);
                assert_eq!(*target, assignment(0).target);
                assert_eq!(request.is_some(), index == 1);
                let reply = Reply {
                    layout: (index < 2).then(scene),
                    snapshot: view(),
                    error: (index == 2).then(|| "Display changed.".into()),
                };
                server.respond(call, reply);
            }
            server.close().await;
        });
    });
    rx.recv().unwrap();
    worker
}

fn frame(app: &mut App, status: &Status) {
    let _ = egui::Context::default().run(Default::default(), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| app.show_monitors(ui, status));
    });
}
fn settle(app: &mut App) {
    let start = Instant::now();
    while app.busy() {
        assert!(start.elapsed() < Duration::from_secs(5));
        app.poll_action();
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn t2818_panel_uses_private_layout_endpoint() {
    if crate::tests::isolated_display_owner() {
        return;
    }
    let worker = server();
    let (_dir, mut app) = crate::tests::settings_test_app(crate::Tab::Display);
    let status = status();
    let target = Target::select(&status, None).unwrap();
    frame(&mut app, &Status::default());
    frame(&mut app, &status);
    settle(&mut app);
    frame(&mut app, &status);
    assert!(app.message.contains("Monitors refreshed"));
    let request = scene().request(scene().snap(-1280, 0, 0).unwrap()).unwrap();
    app.query_layout(target.clone(), Some(request));
    frame(&mut app, &status);
    settle(&mut app);
    assert!(app.message.contains("session only"));
    app.query_layout(target.clone(), None);
    settle(&mut app);
    frame(&mut app, &status);
    assert!(app.message.contains("Display changed."));
    let command = target.command(None);
    assert!(crate::platform::monitor_layout(status.daemon_pid, &command)
        .unwrap_err()
        .contains("unavailable"));
    worker.join().unwrap();
    assert!(crate::platform::monitor_layout(u32::MAX, &command).is_err());
}

#[test]
fn t2818_selection_change_during_active_request_clears_previous_preview() {
    let (_dir, mut app) = crate::tests::settings_test_app(crate::Tab::Display);
    let status = status();
    app.run_action(FeedbackArea::Display, "Fixture", || "Ready".into());
    app.layout_panel.select(Target::select(&status, None));
    frame(&mut app, &status);
    app.layout_panel.result.set(Ok(scene())).unwrap();
    let mut next = status;
    Arc::make_mut(next.display.as_mut().unwrap()).assignments = vec![assignment(1)];
    frame(&mut app, &next);
    assert!(app.layout_panel.result.get().is_none());
    assert!(app.layout_panel.target.is_none());
    settle(&mut app);
}

fn tablet_resolution_status() -> Status {
    use blent_config::tablet_resolution::{Pixels, Report, View};
    let mut snapshot = view();
    let mut target = assignment(1);
    let native = Pixels {
        width: 1280,
        height: 800,
    };
    target.tablet_resolution = Some(View {
        controller: 2,
        report: Report {
            revision: 3,
            current: native,
            choices: vec![
                Pixels {
                    width: 960,
                    height: 600,
                },
                native,
            ],
            available: true,
            selected: None,
            id: None,
            result: None,
        },
        pending: None,
    });
    snapshot.assignments.push(target);
    Status {
        display: Some(Arc::new(snapshot)),
        ..status()
    }
}

fn tablet_resolution_frame(
    app: &mut App,
    ctx: &egui::Context,
    events: Vec<egui::Event>,
) -> Vec<(String, egui::Rect)> {
    let status = app.status.lock().unwrap().clone();
    crate::tests::settings_test_frame(app, ctx, events, |app, ui| {
        ui.vertical(|ui| app.show_monitors(ui, &status));
    })
}

#[test]
fn t2904_device_display_keeps_arrangement_and_resolution_in_separate_groups() {
    let (_directory, mut app) = crate::tests::settings_test_app(crate::Tab::Display);
    let status = tablet_resolution_status();
    app.selected = Some(assignment(1).target);
    app.layout_panel
        .select(Target::select(&status, app.selected.as_ref()));
    let ctx = egui::Context::default();
    let labels = crate::tests::settings_test_frame(&mut app, &ctx, vec![], |app, ui| {
        ui.vertical(|ui| app.device_monitors(ui, &status));
    });
    for label in [
        "Display arrangement",
        "Refresh monitors",
        "Tablet screen",
        "1280 × 800",
    ] {
        assert!(
            labels.iter().any(|(text, _)| text.contains(label)),
            "{labels:?}"
        );
    }
}

fn tablet_resolution_key(key: egui::Key) -> Vec<egui::Event> {
    [true, false]
        .into_iter()
        .map(|pressed| egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        })
        .collect()
}

fn apply_tablet_resolution_by_keyboard(app: &mut App, ctx: &egui::Context) {
    let labels = tablet_resolution_frame(app, ctx, vec![]);
    let button = labels
        .iter()
        .find(|(text, _)| text == "Apply tablet resolution")
        .unwrap()
        .1;
    for _ in 0..12 {
        tablet_resolution_frame(app, ctx, tablet_resolution_key(egui::Key::Tab));
        let focused = ctx
            .memory(|memory| memory.focused())
            .and_then(|id| ctx.read_response(id));
        if focused.is_some_and(|widget| widget.rect.contains(button.center())) {
            tablet_resolution_frame(app, ctx, tablet_resolution_key(egui::Key::Enter));
            return;
        }
    }
    panic!("tablet resolution Apply is unreachable by keyboard")
}

#[test]
fn t2847_desktop_picker_applies_to_the_selected_tablet_over_private_ipc() {
    if crate::tests::isolated_display_owner() {
        return;
    }
    let (ready, receive) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let mut server = Server::bind(8).unwrap();
            ready.send(()).unwrap();
            let call = tokio::time::timeout(Duration::from_secs(8), server.next()).await.unwrap().unwrap();
            assert!(matches!(&call.command, Command::TabletResolution {
                target, expected, controller: 2, revision: 3, resolution: Some(pixels), ..
            } if target == &assignment(1).target && *expected == assignment(1).lease && (pixels.width, pixels.height) == (960, 600)));
            server.respond(call, Reply {
                snapshot: tablet_resolution_status().display.as_deref().unwrap().clone(),
                error: None,
                layout: None,
            });
            server.close().await;
        });
    });
    receive.recv_timeout(Duration::from_secs(3)).unwrap();
    let (_dir, mut app) = crate::tests::settings_test_app(crate::Tab::Display);
    let status = tablet_resolution_status();
    *app.status.lock().unwrap() = Arc::new(status.clone());
    app.selected = Some(assignment(1).target);
    app.layout_panel
        .select(Target::select(&status, app.selected.as_ref()));
    app.layout_panel
        .result
        .set(Err("Fixture has no monitor adapter".into()))
        .unwrap();
    let ctx = egui::Context::default();
    crate::tests::click_settings_text(&mut app, &ctx, "System default", tablet_resolution_frame);
    crate::tests::click_settings_text(&mut app, &ctx, "960 × 600", tablet_resolution_frame);
    apply_tablet_resolution_by_keyboard(&mut app, &ctx);
    settle(&mut app);
    assert!(
        app.message.contains("waiting for tablet state"),
        "{}",
        app.message
    );
    worker.join().unwrap();
}

#[test]
fn t2847_picker_reports_android_outcomes_and_unavailable_modes() {
    use blent_config::tablet_resolution::Outcome;
    let (_dir, mut app) = crate::tests::settings_test_app(crate::Tab::Display);
    let status = tablet_resolution_status();
    app.selected = Some(assignment(1).target);
    app.layout_panel
        .select(Target::select(&status, app.selected.as_ref()));
    app.layout_panel
        .result
        .set(Err("Fixture has no monitor adapter".into()))
        .unwrap();
    let ctx = egui::Context::default();
    for (available, count, result, text) in [
        (false, 2, None, "Bring Blent to the foreground"),
        (true, 1, None, "Android exposes one resolution."),
        (true, 2, Some(Outcome::Pending), "Waiting for Android"),
        (true, 2, Some(Outcome::Applied), "Android confirmed"),
        (true, 2, Some(Outcome::Unapplied), "Android did not confirm"),
        (true, 2, Some(Outcome::Rejected), "The tablet rejected"),
    ] {
        let mut current = status.clone();
        let assignment = &mut Arc::make_mut(current.display.as_mut().unwrap()).assignments[1];
        let report = &mut assignment.tablet_resolution.as_mut().unwrap().report;
        report.available = available;
        report.choices.truncate(count);
        report.result = result;
        report.id = result.map(|_| 1);
        *app.status.lock().unwrap() = Arc::new(current);
        let labels = tablet_resolution_frame(&mut app, &ctx, vec![]);
        assert!(
            labels.iter().any(|(label, _)| label.starts_with(text)),
            "{labels:?}"
        );
        assert!(!app.busy());
    }
}
