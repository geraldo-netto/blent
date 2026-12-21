#[test]
fn t1552_external_snapshot_rebases_draft_and_discard_baseline() {
    let (_directory, mut app) = settings_test_app(Tab::Video);
    let edited_width = app.draft.edited.width;
    let mut external = app.draft.saved.clone();
    external.height += 8;
    external.fps = 47;
    app.store.save_edits(&external, &app.draft.saved).unwrap();
    std::sync::Arc::make_mut(&mut app.status.lock().unwrap()).config = Some(crate::config_refresh::Snapshot {
        started: std::time::Instant::now(),
        config: Arc::new(app.store.load()),
    });
    let ctx = egui::Context::default();
    window_test_frame(&mut app, &ctx, vec![]);
    assert_eq!(app.draft.edited.width, edited_width, "T1552 unsaved local edit lost");
    assert_eq!(app.draft.edited.height, external.height, "T1552 external height remained stale");
    assert_eq!(app.draft.edited.fps, 47);
    assert_eq!(app.draft.saved, external, "T1552 Discard must use the new baseline");
}

#[test]
fn t1552_save_completion_rejects_earlier_observations() {
    let (_directory, mut app) = settings_test_app(Tab::Video);
    app.store.save_edits(&app.draft.saved, &FileConfig::default()).unwrap();
    let stale = crate::config_refresh::Snapshot::read(&app.store).unwrap();
    app.apply(false);
    app.draft.refresh(Some(&stale));
    assert_ne!(app.draft.edited, *stale.config);
    while !app.draft.pending.as_ref().unwrap().is_finished() {
        std::thread::sleep(Duration::from_millis(1));
    }
    app.poll_save();
    let saved = app.draft.saved.clone();
    app.draft.refresh(Some(&stale));
    assert_eq!(app.draft.saved, saved, "T1552 old read overwrote a completed save");
    assert_eq!(app.draft.edited, saved);
    let current = crate::config_refresh::Snapshot::read(&app.store).unwrap();
    app.draft.refresh(Some(&current));
    assert_eq!(app.draft.edited, saved);
    assert_eq!(app.draft.observed_after, Some(current.started));
}

#[test]
fn t1552_invalid_snapshot_keeps_draft_and_snapshot_times_do_not_repaint() {
    let (_directory, mut app) = settings_test_app(Tab::Video);
    let original = app.draft.edited.clone();
    app.store.save_edits(&app.draft.saved, &FileConfig::default()).unwrap();
    let first = crate::config_refresh::Snapshot::read(&app.store).unwrap();
    let second = crate::config_refresh::Snapshot::read(&app.store).unwrap();
    assert_eq!(first, second, "T1552 timestamps cause idle repaint");
    std::fs::write(app.store.path().unwrap(), "invalid = [").unwrap();
    let bad = crate::config_refresh::Snapshot::read(&app.store);
    assert!(bad.is_none());
    app.draft.refresh(bad.as_ref());
    assert_eq!(app.draft.edited, original);
}

#[test]
fn t1552_repeated_observation_preserves_new_edits_and_discard_is_current() {
    let (_directory, mut app) = settings_test_app(Tab::Video);
    let external = FileConfig { fps: 45, ..app.draft.saved.clone() };
    app.store.save_edits(&external, &app.draft.saved).unwrap();
    let current = crate::config_refresh::Snapshot::read(&app.store).unwrap();
    std::sync::Arc::make_mut(&mut app.status.lock().unwrap()).config = Some(current.clone());
    app.draft.refresh(Some(&current));
    app.draft.edited.fps = 30;
    app.draft.refresh(Some(&current));
    assert_eq!(app.draft.edited.fps, 30);
    let ctx = egui::Context::default();
    window_test_frame(&mut app, &ctx, vec![]);
    click_settings_text(&mut app, &ctx, "Discard", window_test_frame);
    assert_eq!(app.draft.edited, external);
}

#[test]
fn t1945_unchanged_observations_advance_cutoff_without_rebuilding_draft() {
    let (_directory, mut app) = settings_test_app(Tab::Video);
    let observed = Arc::new(app.draft.saved.clone());
    for draft in [
        app.draft.saved.clone(),
        FileConfig {
            fps: 1,
            ..app.draft.edited.clone()
        },
    ] {
        app.draft.edited = draft.clone();
        for _ in 0..16 {
            let snapshot = crate::config_refresh::Snapshot {
                started: std::time::Instant::now(),
                config: Arc::clone(&observed),
            };
            app.draft.refresh(Some(&snapshot));
            assert_eq!(app.draft.observed_after, Some(snapshot.started));
            assert_eq!(app.draft.edited, draft);
        }
    }
}

#[test]
fn t2308_refresh_publishes_an_immutable_new_status() {
    let (_directory, app) = settings_test_app(Tab::Overview);
    let status = app.status.clone();
    let original = status.lock().unwrap().clone();
    let (observed, polls) = std::sync::mpsc::channel();
    let worker = start_status_worker(app.store.clone(), status.clone(), egui::Context::default(), move |force| {
        observed.send(force).ok();
        Status { daemon_pid: 123, ..Default::default() }
    });
    assert!(polls.recv_timeout(Duration::from_secs(5)).unwrap());
    worker.refresh();
    assert!(polls.recv_timeout(Duration::from_secs(5)).unwrap());
    let latest = status.lock().unwrap().clone();
    assert_eq!(latest.daemon_pid, 123);
    assert_ne!(original.daemon_pid, latest.daemon_pid);
    assert!(!Arc::ptr_eq(&original, &latest));
}

#[test]
fn t2592_equal_poll_shares_views_and_publishes_fresh_configuration() {
    let (_directory, app) = settings_test_app(Tab::Overview);
    app.store
        .save_edits(&app.draft.saved, &FileConfig::default())
        .unwrap();
    let repaint = egui::Context::default();
    let (requested, requests) = std::sync::mpsc::channel();
    repaint.set_request_repaint_callback(move |request| {
        let _ = requested.send(request.delay);
    });
    let status = app.status.clone();
    let mut sample = 0;
    let worker = start_status_worker(
        app.store.clone(),
        status.clone(),
        repaint.clone(),
        move |_| {
            sample += 1;
            if sample == 3 {
                Status {
                    display_error: Some("display query failed".into()),
                    ..t2592_status(None)
                }
            } else {
                t2592_status(Some(if sample > 3 { "second" } else { "first" }))
            }
        },
    );
    let first = t2592_repainted_status(&repaint, &requests, &status);
    worker.refresh();
    let equal = t2592_repainted_status(&repaint, &requests, &status);
    assert!(!Arc::ptr_eq(&first, &equal));
    assert!(equal.config.as_ref().unwrap().started > first.config.as_ref().unwrap().started);
    assert_eq!(first.tablets.as_ptr(), equal.tablets.as_ptr());
    assert_eq!(
        first.display.as_ref().unwrap().owner.as_ptr(),
        equal.display.as_ref().unwrap().owner.as_ptr()
    );

    worker.refresh();
    let failed = t2592_repainted_status(&repaint, &requests, &status);
    assert!(failed.display.is_none());
    assert_eq!(
        failed.display_error.as_deref(),
        Some("display query failed")
    );
    worker.refresh();
    let recovered = t2592_repainted_status(&repaint, &requests, &status);
    assert!(recovered.display_error.is_none());
    assert_eq!(
        recovered.display.as_ref().unwrap().assignments[0].target,
        blent_config::tablets::Identity::Adb("second".into())
    );
    assert_eq!(
        first.display.as_ref().unwrap().assignments[0].target,
        blent_config::tablets::Identity::Adb("first".into())
    );
}

fn t2592_status(target: Option<&str>) -> Status {
    use blent_config::{
        display_control::{Assignment, Lease, Phase, Snapshot},
        tablets::Identity,
        workspace::{Device, Presence},
    };
    Status {
        tablets: [Device::new(
            Identity::Adb("tablet".into()),
            "Observed Tablet".into(),
            Presence::Available,
            false,
        )
        .unwrap()]
        .into(),
        display: target.map(|serial| {
            Arc::new(Snapshot {
                owner: "a".repeat(64),
                assignments: vec![Assignment {
                    target: Identity::Adb(serial.into()),
                    lease: Lease {
                        slot: 0,
                        generation: 1,
                    },
                    phase: Phase::Assigned,
                    tablet_resolution: None,
                }],
            })
        }),
        ..Default::default()
    }
}

fn t2592_repainted_status(
    repaint: &egui::Context,
    requests: &std::sync::mpsc::Receiver<Duration>,
    status: &Mutex<Arc<Status>>,
) -> Arc<Status> {
    assert_eq!(
        requests.recv_timeout(Duration::from_secs(5)).unwrap(),
        Duration::ZERO
    );
    let current = status.lock().unwrap().clone();
    for _ in 0..4 {
        let _ = repaint.run(Default::default(), |_| {});
    }
    assert!(!repaint.has_requested_repaint());
    requests.try_iter().for_each(drop);
    current
}
