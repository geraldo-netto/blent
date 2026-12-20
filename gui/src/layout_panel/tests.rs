//! T2818. Verify the panel through a private display-control endpoint only.
use super::*;
use blent_config::{
    display_control::{self as control, Reply},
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

fn isolated() -> bool {
    if std::env::var_os("BLENT_T2818_CHILD").is_some() {
        return false;
    }
    let result = std::process::Command::new(std::env::current_exe().unwrap())
        .arg("t2818_panel_uses_private_layout_endpoint")
        .env("BLENT_T2818_CHILD", "1")
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    true
}

#[test]
fn t2818_panel_uses_private_layout_endpoint() {
    if isolated() {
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
