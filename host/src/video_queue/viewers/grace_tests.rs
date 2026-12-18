//! T2505: a short viewer reconnect keeps the original viewer group and its
//! display work; expiry, zero grace and unadmitted receivers do not.
use super::*;
use crate::{display_work::View, video_queue};
use futures_util::FutureExt;
use std::time::Duration;

const GRACE: Duration = Duration::from_secs(30);
const TICK: Duration = Duration::from_millis(1);

fn video(grace: Duration) -> video_queue::VideoSender {
    let (video, initial) = video_queue::channel(8, Default::default(), grace);
    drop(initial);
    video
}

#[tokio::test(start_paused = true)]
async fn t2505_reconnect_within_grace_keeps_the_original_viewer_group() {
    let video = video(GRACE);
    assert!(
        !video.viewers.presence().unwrap().present(),
        "T2505: the unadmitted initial receiver started a grace period"
    );
    let first = video.subscribe(None).unwrap();
    let original = video.viewers.presence().unwrap();
    drop(first);
    let held = video.viewers.membership();
    assert!(
        held.presence.unwrap().continues(&original),
        "T2505: viewer loss ended the group"
    );
    assert!(!held.liveness_ready);
    assert_eq!(video.receiver_count(), 0);
    tokio::time::advance(GRACE - TICK).await;
    let second = video.subscribe(None).unwrap();
    assert!(
        video.viewers.presence().unwrap().continues(&original),
        "T2505: reconnect within the grace period restarted the group"
    );
    drop(second);
    tokio::time::advance(GRACE - TICK).await;
    assert!(
        video.viewers.presence().unwrap().continues(&original),
        "T2505: a later departure did not renew the grace period"
    );
    tokio::time::advance(TICK).await;
    assert!(!video.viewers.presence().unwrap().present());
    let third = video.subscribe(None).unwrap();
    let renewed = video.viewers.presence().unwrap();
    assert!(renewed.present());
    assert!(
        !renewed.continues(&original),
        "T2505: expired group revived"
    );
    drop(third);
}

#[tokio::test(start_paused = true)]
async fn t2505_grace_expiry_wakes_observers_exactly_at_the_deadline() {
    let video = video(GRACE);
    let viewer = video.subscribe(None).unwrap();
    drop(viewer);
    let mut notice = video.viewers.changed();
    assert!((&mut notice).now_or_never().is_none());
    tokio::time::advance(GRACE - TICK).await;
    assert!((&mut notice).now_or_never().is_none());
    assert!(video.viewers.presence().unwrap().present());
    tokio::time::advance(TICK).await;
    tokio::time::timeout(TICK, notice)
        .await
        .expect("T2505: grace expiry did not wake observers");
    assert!(!video.viewers.presence().unwrap().present());
    let settled = video.viewers.changed();
    assert!(
        tokio::time::timeout(GRACE, settled).await.is_err(),
        "T2505: an expired grace period kept waking observers"
    );
}

#[tokio::test(start_paused = true)]
async fn t2505_zero_grace_ends_the_group_when_the_last_viewer_leaves() {
    let video = video(Duration::ZERO);
    let first = video.subscribe(None).unwrap();
    let original = video.viewers.presence().unwrap();
    drop(first);
    assert!(!video.viewers.presence().unwrap().present());
    let second = video.subscribe(None).unwrap();
    assert!(!video.viewers.presence().unwrap().continues(&original));
    drop(second);
}

#[tokio::test(start_paused = true)]
async fn t2505_display_work_survives_a_reconnect_only_within_grace() {
    let video = video(GRACE);
    let work = View::new(None, Some(video.viewer_activity()), true);
    assert!(work.begin().is_none());
    let first = video.subscribe(None).unwrap();
    let original = work.begin().unwrap();
    drop(first);
    assert!(
        work.permits(&original),
        "T2505: viewer loss paused display work"
    );
    tokio::time::advance(GRACE / 2).await;
    let second = video.subscribe(None).unwrap();
    assert!(
        work.permits(&original),
        "T2505: reconnect paused display work"
    );
    drop(second);
    tokio::time::advance(GRACE).await;
    assert!(
        !work.permits(&original),
        "T2505: expired grace kept display work"
    );
    assert!(work.begin().is_none());
}

#[tokio::test(start_paused = true)]
async fn t2505_bounded_departure_and_reconnect_gaps_preserve_the_deadline() {
    for gap_ms in [0_u64, 1, 29_999, 30_000, 30_001, 600_000] {
        let video = video(GRACE);
        let first = video.subscribe(None).unwrap();
        let original = video.viewers.presence().unwrap();
        drop(first);
        tokio::time::advance(Duration::from_millis(gap_ms)).await;
        let next = video.subscribe(None).unwrap();
        let within = Duration::from_millis(gap_ms) < GRACE;
        assert_eq!(
            video.viewers.presence().unwrap().continues(&original),
            within,
            "T2505: gap {gap_ms} ms"
        );
        drop(next);
    }
}
