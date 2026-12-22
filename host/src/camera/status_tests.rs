// Copyright (c) 2026 Geraldo Netto
use super::*;
use std::{sync::Arc, time::Duration};

#[test]
fn t2897_permission_updates_cannot_replace_streaming_or_stopping_state() {
    let report = Report::new(watch::channel(State::Waiting).0, watch::channel(None).0);
    report.update_permission_required(true);
    assert_eq!(report.state(), State::PermissionRequired);
    report.update_permission_required(false);
    assert_eq!(report.state(), State::Waiting);
    for state in [State::Streaming, State::Stopping] {
        report.update(state.clone());
        report.update_permission_required(true);
        assert_eq!(report.state(), state);
    }
}

struct Fixture {
    frames: [outputs::Frames; 2],
    report: Report,
    worker: tokio::task::JoinHandle<()>,
}

impl Fixture {
    async fn start(lens: blent_config::camera::Lens) -> Self {
        let options = CameraOptions {
            profile: CameraProfile {
                lens,
                width: 160,
                height: 120,
                ..Default::default()
            },
            ..Default::default()
        };
        let frames = [watch::channel(None).0, watch::channel(None).0];
        let report = Report::new(watch::channel(State::Waiting).0, watch::channel(None).0);
        let owned = frames.clone();
        let status = report.clone();
        let worker = tokio::spawn(async move { frame_status(&owned, &options, &status).await });
        tokio::task::yield_now().await;
        Self {
            frames,
            report,
            worker,
        }
    }

    async fn publish(&self, lens: usize) {
        self.frames[lens].send_replace(Some(outputs::Frame::new(Arc::new(vec![
            128;
            160 * 120 * 3 / 2
        ]))));
        tokio::task::yield_now().await;
    }

    async fn advance(&self, milliseconds: u64, expected: State) {
        tokio::time::advance(Duration::from_millis(milliseconds)).await;
        tokio::task::yield_now().await;
        assert_eq!(self.report.state(), expected, "T704 freshness boundary");
    }

    async fn stop(self) {
        self.worker.abort();
        assert!(self.worker.await.unwrap_err().is_cancelled());
        self.report.update(State::Stopped);
        tokio::time::advance(Duration::from_secs(3)).await;
        assert_eq!(self.report.state(), State::Stopped);
        assert!(self.report.preview().is_none());
    }
}

#[tokio::test(start_paused = true)]
async fn t2548_new_frames_refresh_expiry_without_republishing_streaming() {
    use futures_util::FutureExt;

    let options = CameraOptions {
        profile: CameraProfile {
            width: 160,
            height: 120,
            ..Default::default()
        },
        ..Default::default()
    };
    let frames = [watch::channel(None).0, watch::channel(None).0];
    let (state, mut observer) = watch::channel(State::Waiting);
    let report = Report::new(state.clone(), watch::channel(None).0);
    let scope = crate::report_scope::Owner::default();
    scope.begin();
    let attempt = report.scoped(scope.permit().unwrap());
    let mut work = Box::pin(frame_status(&frames, &options, &attempt));
    let pixels = Arc::new(vec![128; 160 * 120 * 3 / 2]);
    assert!(work.as_mut().now_or_never().is_none());

    frames[0].send_replace(Some(outputs::Frame::new(pixels.clone())));
    assert!(work.as_mut().now_or_never().is_none());
    assert!(observer.has_changed().unwrap());
    assert_eq!(*observer.borrow_and_update(), State::Streaming);
    assert!(report.preview().is_some());
    let mut repeated = 0;
    for _ in 0..32 {
        tokio::time::advance(Duration::from_millis(50)).await;
        frames[0].send_replace(Some(outputs::Frame::new(pixels.clone())));
        assert!(work.as_mut().now_or_never().is_none());
        repeated += usize::from(observer.has_changed().unwrap());
        assert_eq!(*observer.borrow_and_update(), State::Streaming);
    }
    assert_eq!(
        repeated, 0,
        "fresh frame count was published as state changes"
    );
    assert_eq!(*state.subscribe().borrow(), State::Streaming);

    tokio::time::advance(Duration::from_millis(1999)).await;
    assert!(work.as_mut().now_or_never().is_none());
    assert_eq!(*observer.borrow(), State::Streaming);
    tokio::time::advance(Duration::from_millis(1)).await;
    assert!(work.as_mut().now_or_never().is_none());
    assert!(observer.has_changed().unwrap());
    assert_eq!(*observer.borrow_and_update(), State::Waiting);
    assert!(report.preview().is_none());

    scope.revoke();
    report.update(State::Stopping);
    frames[0].send_replace(Some(outputs::Frame::new(pixels)));
    assert!(work.as_mut().now_or_never().is_none());
    assert_eq!(*observer.borrow(), State::Stopping);
    assert!(report.preview().is_none());
}

#[tokio::test(start_paused = true)]
async fn t704_streaming_expires_at_two_seconds_and_recovers_on_selected_frames() {
    let fixture = Fixture::start(blent_config::camera::Lens::Front).await;
    fixture.publish(0).await;
    fixture.advance(1999, State::Streaming).await;
    fixture.publish(1).await; // Another lens cannot extend the selected stream's lifetime.
    fixture.advance(1, State::Waiting).await;
    assert!(fixture.report.preview().is_none());
    fixture.publish(0).await;
    fixture.advance(1999, State::Streaming).await;
    fixture.publish(0).await; // A fresh selected frame renews the full interval.
    fixture.advance(1, State::Streaming).await;
    fixture.advance(1999, State::Waiting).await;
    fixture.stop().await;
}

#[tokio::test(start_paused = true)]
async fn t704_stop_and_lens_replacement_cannot_inherit_a_previous_deadline() {
    let front = Fixture::start(blent_config::camera::Lens::Front).await;
    front.publish(0).await;
    front.stop().await;
    let rear = Fixture::start(blent_config::camera::Lens::Rear).await;
    rear.publish(0).await;
    rear.advance(2000, State::Waiting).await;
    rear.publish(1).await;
    rear.advance(1999, State::Streaming).await;
    rear.frames[1].send_replace(None);
    rear.advance(0, State::Waiting).await;
    rear.publish(1).await;
    rear.advance(2000, State::Waiting).await;
    rear.stop().await;
}

#[tokio::test(start_paused = true)]
async fn t1457_delayed_status_observation_cannot_renew_frame_age() {
    use futures_util::FutureExt;
    let options = CameraOptions {
        profile: CameraProfile {
            width: 160,
            height: 120,
            ..Default::default()
        },
        ..Default::default()
    };
    let frames = [watch::channel(None).0, watch::channel(None).0];
    let report = Report::new(watch::channel(State::Waiting).0, watch::channel(None).0);
    let mut work = Box::pin(frame_status(&frames, &options, &report));
    assert!(work.as_mut().now_or_never().is_none());
    frames[0].send_replace(Some(outputs::Frame::new(Arc::new(vec![
        128;
        160 * 120 * 3 / 2
    ]))));
    tokio::time::advance(Duration::from_millis(1500)).await;
    assert!(work.as_mut().now_or_never().is_none());
    assert_eq!(report.state(), State::Streaming);
    tokio::time::advance(Duration::from_millis(500)).await;
    assert!(work.as_mut().now_or_never().is_none());
    assert_eq!(
        report.state(),
        State::Waiting,
        "T1457 status renewed stale publication"
    );
    assert!(report.preview().is_none());
}

#[tokio::test(start_paused = true)]
async fn t2540_cli_tracks_freshness_without_retaining_a_preview() {
    use futures_util::FutureExt;
    let options = CameraOptions {
        profile: CameraProfile {
            width: 160,
            height: 120,
            ..Default::default()
        },
        ..Default::default()
    };
    let frames = [watch::channel(None).0, watch::channel(None).0];
    let report = Report::cli();
    let mut work = Box::pin(frame_status(&frames, &options, &report));
    assert!(work.as_mut().now_or_never().is_none());
    frames[0].send_replace(Some(outputs::Frame::new(Arc::new(vec![128; 28800]))));
    let (progress, counts) = crate::allocation_probe::measure(|| work.as_mut().now_or_never());
    assert!(progress.is_none());
    assert!(counts.requested_bytes < 4096);
    assert_eq!(report.state(), State::Streaming);
    assert!(report.preview().is_none());
    tokio::time::advance(Duration::from_secs(2)).await;
    assert!(work.as_mut().now_or_never().is_none());
    assert_eq!(report.state(), State::Waiting);
}

fn preview_controller() -> (control::Controller, Report) {
    use blent_config::camera::CameraBackend;
    let (send, receive) = std::sync::mpsc::channel();
    let owner = control::Controller::new(move |_, mut stop, report| {
        let send = send.clone();
        async move {
            send.send(report).unwrap();
            let _ = stop.changed().await;
            Ok(())
        }
    })
    .unwrap();
    owner.start(CameraProfile::default()).unwrap();
    (owner, receive.recv_timeout(Duration::from_secs(2)).unwrap())
}

#[tokio::test(start_paused = true)]
async fn t2541_hidden_frames_skip_conversion_until_fresh_return() {
    use blent_config::camera::CameraBackend;
    use futures_util::FutureExt;
    let (owner, report) = preview_controller();
    let options = CameraOptions {
        profile: CameraProfile {
            width: 1920,
            height: 1080,
            lens: blent_config::camera::Lens::Front,
            ..Default::default()
        },
        ..Default::default()
    };
    let frames = [watch::channel(None).0, watch::channel(None).0];
    let pixels = Arc::new(vec![128; 1920 * 1080 * 3 / 2]);
    let mut work = Box::pin(frame_status(&frames, &options, &report));
    assert!(work.as_mut().now_or_never().is_none());
    for visible in [false, true, false, true] {
        assert!(owner.preview().is_none());
        let mut cpu = 0;
        for _ in 0..24 {
            frames[0].send_replace(Some(outputs::Frame::new(pixels.clone())));
            let start = crate::allocation_probe::cpu_ns();
            let (poll, counts) = crate::allocation_probe::measure(|| work.as_mut().now_or_never());
            cpu += crate::allocation_probe::cpu_ns() - start;
            assert!(poll.is_none());
            assert_eq!(report.state(), State::Streaming);
            assert_eq!(counts.requested_bytes >= 640 * 360 * 4, visible);
            assert_eq!(owner.preview().is_some(), visible);
            tokio::time::advance(Duration::from_millis(201)).await;
        }
        eprintln!(
            "T2541 visible={visible} thread CPU ns per poll {}",
            cpu / 24
        );
        owner.set_preview_wake(None);
        assert!(owner.preview().is_none());
        tokio::time::advance(Duration::from_secs(2)).await;
        assert!(work.as_mut().now_or_never().is_none());
        assert_eq!(report.state(), State::Waiting);
        owner.set_preview_wake(if visible { None } else { Some(Arc::new(|| {})) });
    }
    owner.stop();
}

#[test]
fn t2541_hide_and_stop_cut_off_inflight_publication() {
    use blent_config::camera::{CameraBackend, CameraPreview, Lens};
    let (owner, report) = preview_controller();
    let frame = Arc::new(CameraPreview::new(Lens::Front, [2, 2], vec![0; 16]).unwrap());
    assert!(!report.publish_preview(|| panic!("hidden")));
    owner.set_preview_wake(Some(Arc::new(|| {})));
    assert!(report.publish_preview(|| {
        owner.set_preview_wake(None);
        owner.set_preview_wake(Some(Arc::new(|| {})));
        Some(frame.clone())
    }));
    assert!(owner.preview().is_none());
    assert!(report.publish_preview(|| {
        owner.stop();
        let limit = std::time::Instant::now() + Duration::from_secs(2);
        while owner.state() != State::Stopped {
            assert!(std::time::Instant::now() < limit);
            std::thread::yield_now();
        }
        Some(frame.clone())
    }));
    assert!(owner.preview().is_none());
    assert!(!report.publish_preview(|| panic!("revoked")));
}

#[tokio::test(start_paused = true)]
async fn t2755_visible_720p_preview_tracks_30fps_without_replaying_a_backlog() {
    use futures_util::FutureExt;
    let options = CameraOptions {
        profile: CameraProfile {
            width: 1280,
            height: 720,
            fps: 30,
            lens: blent_config::camera::Lens::Front,
            ..Default::default()
        },
        ..Default::default()
    };
    let frames = [watch::channel(None).0, watch::channel(None).0];
    let (preview, mut observer) = watch::channel(None);
    let report = Report::new(watch::channel(State::Waiting).0, preview);
    let mut work = Box::pin(frame_status(&frames, &options, &report));
    assert!(work.as_mut().now_or_never().is_none());
    let pixels = Arc::new(vec![128; 1280 * 720 * 3 / 2]);
    for index in 0..30 {
        tokio::time::advance(Duration::from_millis([33, 33, 34][index % 3])).await;
        frames[0].send_replace(Some(outputs::Frame::new(pixels.clone())));
        assert!(work.as_mut().now_or_never().is_none());
        assert!(observer.has_changed().unwrap(), "missed frame {index}");
        assert_eq!(
            observer.borrow_and_update().as_ref().unwrap().size(),
            [640, 360]
        );
    }
    for _ in 0..6 {
        tokio::time::advance(Duration::from_millis(34)).await;
        frames[0].send_replace(Some(outputs::Frame::new(pixels.clone())));
    }
    assert!(work.as_mut().now_or_never().is_none());
    assert!(observer.has_changed().unwrap());
    observer.borrow_and_update();
    tokio::time::advance(Duration::from_millis(100)).await;
    assert!(work.as_mut().now_or_never().is_none());
    assert!(!observer.has_changed().unwrap());
}

#[test]
fn t2755_repaint_only_after_visible_publication() {
    use blent_config::camera::{CameraBackend, CameraPreview, Lens};
    let (owner, report) = preview_controller();
    let (tx, rx) = std::sync::mpsc::channel();
    let observed = report.clone();
    owner.set_preview_wake(Some(Arc::new(move || {
        tx.send(observed.preview().unwrap().size()).unwrap();
    })));
    let publish = || {
        Some(Arc::new(
            CameraPreview::new(Lens::Front, [2, 2], vec![0; 16]).unwrap(),
        ))
    };
    assert!(report.publish_preview(publish));
    assert_eq!(rx.try_recv().unwrap(), [2, 2]);
    assert!(report.publish_preview(|| {
        owner.set_preview_wake(None);
        publish()
    }));
    assert!(rx.try_recv().is_err());
    owner.stop();
}
