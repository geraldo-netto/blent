//! T1041: capture observes original grants, never a copied capability flag.
use super::*;
use crate::capture_contract::{PacketOutput, ViewerActivity};
use tokio::{
    io::AsyncReadExt,
    time::{timeout, Duration},
};

async fn ready(viewers: &dyn ViewerActivity) {
    timeout(Duration::from_millis(100), async {
        loop {
            let changed = viewers.changed();
            if viewers.membership().liveness_ready {
                return;
            }
            changed.await;
        }
    })
    .await
    .expect("T1041 negotiated viewer capability did not reach capture");
}

#[tokio::test]
async fn t1041_capture_observes_original_grant_and_denies_unmanaged_or_closed_sources() {
    let (video, raw) = crate::video_queue::channel(8, Default::default(), Default::default());
    let viewers = video.viewers();
    assert_eq!(viewers.epoch(), 0);
    let (grant, capability) = presence::channel();
    let original = video.subscribe(Some(Arc::new(capability))).unwrap();
    assert_eq!(viewers.epoch(), 1);
    assert_eq!(video.viewer_activity().epoch(), 1);
    grant.send_replace(true);
    assert!(
        !viewers.membership().liveness_ready,
        "T1041 unmanaged consumer was ignored"
    );
    drop(raw);
    ready(viewers.as_ref()).await;
    drop(grant);
    assert!(
        !viewers.membership().liveness_ready,
        "T1041 closed grant remained eligible"
    );
    drop(original);
    assert!(!viewers.membership().liveness_ready);
}

#[tokio::test]
async fn t1041_authenticated_socket_presence_reaches_capture_and_peer_loss_revokes_it() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut peer = TcpStream::connect(listener.local_addr().unwrap())
        .await
        .unwrap();
    let (socket, _) = listener.accept().await.unwrap();
    let (video, raw) = crate::video_queue::channel(8, Default::default(), Default::default());
    drop(raw);
    let viewers = video.viewers();
    let owner = tokio::spawn(StreamServer::handle_client(
        socket,
        video.clone(),
        CodecConfig::new(Some(Bytes::from_static(b"csd"))),
        Some("a".repeat(64)),
        Default::default(),
    ));
    peer.write_all("a".repeat(64).as_bytes()).await.unwrap();
    peer.read_exact(&mut [0; 8]).await.unwrap();
    assert!(viewers.membership().liveness_ready);
    ready(viewers.as_ref()).await;
    drop(peer);
    let _ = owner.await.unwrap();
    assert_eq!(video.receiver_count(), 0);
    assert!(!viewers.membership().liveness_ready);
}

#[tokio::test]
async fn t1041_armed_original_grant_notice_cannot_lose_closure_before_first_poll() {
    let (grant, capability) = presence::channel();
    grant.send_replace(true);
    let original: &dyn crate::capture_contract::LivenessCapability = &capability;
    let changed = original.changed();
    assert!(original.supported());
    drop(grant);
    timeout(Duration::from_millis(20), changed)
        .await
        .expect("T1041 closure between arm and first poll was lost");
}

#[tokio::test]
async fn t1041_mixed_original_viewers_wake_on_presence_and_unmanaged_departure() {
    let (video, initial) = crate::video_queue::channel(8, Default::default(), Default::default());
    drop(initial);
    let viewers = video.viewers();
    let (first, capability) = presence::channel();
    let _first = video.subscribe(Some(Arc::new(capability))).unwrap();
    first.send_replace(true);
    assert!(viewers.membership().liveness_ready);
    let added = viewers.changed();
    let (second, capability) = presence::channel();
    second.send_replace(false); // Deliberate revoked-source control.
    let second_reader = video.subscribe(Some(Arc::new(capability))).unwrap();
    assert!(!viewers.membership().liveness_ready);
    timeout(Duration::from_millis(100), added).await.unwrap();
    let acknowledged = viewers.changed();
    second.send_replace(true);
    timeout(Duration::from_millis(100), acknowledged)
        .await
        .unwrap();
    assert!(viewers.membership().liveness_ready);
    let unmanaged = video.subscribe(None).unwrap();
    let departed = viewers.changed();
    assert!(!viewers.membership().liveness_ready);
    drop(unmanaged);
    timeout(Duration::from_millis(100), departed).await.unwrap();
    assert!(viewers.membership().liveness_ready);
    let lost = viewers.changed();
    drop(second);
    timeout(Duration::from_millis(100), lost).await.unwrap();
    assert!(!viewers.membership().liveness_ready);
    drop(second_reader);
    assert!(viewers.membership().liveness_ready);
}

#[tokio::test]
async fn t1041_late_original_notices_never_grant_replacement_membership() {
    let (video, initial) = crate::video_queue::channel(8, Default::default(), Default::default());
    drop(initial);
    let viewers = video.viewers();
    for _ in 0..1000 {
        let (old, capability) = presence::channel();
        let old_reader = video.subscribe(Some(Arc::new(capability))).unwrap();
        old.send_replace(true);
        let retained_notice = viewers.changed();
        drop(old_reader);
        let (new, capability) = presence::channel();
        new.send_replace(false); // A stale publisher cannot grant this replacement.
        let replacement = video.subscribe(Some(Arc::new(capability))).unwrap();
        old.send_replace(true);
        timeout(Duration::from_millis(100), retained_notice)
            .await
            .unwrap();
        assert!(!viewers.membership().liveness_ready);
        new.send_replace(true);
        assert!(viewers.membership().liveness_ready);
        drop(replacement);
        assert_eq!(video.receiver_count(), 0);
        assert!(!viewers.membership().liveness_ready);
    }
}

#[tokio::test]
async fn t1041_read_only_wait_is_idle_and_closed_sources_do_not_spin() {
    let (video, initial) = crate::video_queue::channel(8, Default::default(), Default::default());
    drop(initial);
    let viewers = video.viewers();
    assert!(timeout(Duration::from_millis(10), viewers.changed())
        .await
        .is_err());
    let (grant, capability) = presence::channel();
    grant.send_replace(true);
    let original = video.subscribe(Some(Arc::new(capability))).unwrap();
    drop(grant);
    assert!(!viewers.membership().liveness_ready);
    assert!(timeout(Duration::from_millis(10), viewers.changed())
        .await
        .is_err());
    drop(original);
    let unsupported = std::sync::atomic::AtomicU64::new(0);
    assert!(!unsupported.membership().liveness_ready);
    assert!(timeout(Duration::from_millis(10), unsupported.changed())
        .await
        .is_err());
}

#[tokio::test]
async fn t1177_exhausted_socket_rejects_without_requesting_encoder_work() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let peer = TcpStream::connect(listener.local_addr().unwrap())
        .await
        .unwrap();
    let (socket, _) = listener.accept().await.unwrap();
    let (video, raw) = crate::video_queue::channel(8, Default::default(), Default::default());
    drop(raw);
    video.set_viewer_epoch_for_test(u64::MAX);
    let idr = Arc::new(crate::media::KeyframeRequests::default());
    drop(peer);
    let result = StreamServer::handle_client(
        socket,
        video.clone(),
        CodecConfig::new(None),
        None,
        idr.clone(),
    )
    .await;
    assert!(!idr.take(), "T1177: denied socket requested encoder work");
    assert!(result
        .unwrap_err()
        .to_string()
        .contains("viewer epochs exhausted"));
    assert_eq!(video.receiver_count(), 0);
    assert_eq!(video.viewer_activity().epoch(), u64::MAX);
}

#[tokio::test]
async fn t1494_attached_viewer_wakes_encoder_and_retires_on_route_loss() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut viewer = TcpStream::connect(listener.local_addr().unwrap())
        .await
        .unwrap();
    let (socket, _) = listener.accept().await.unwrap();
    let keyframes = Arc::new(crate::media::KeyframeRequests::default());
    let (video, raw) = crate::video_queue::channel(8, keyframes.clone(), Default::default());
    drop(raw);
    let settings = tokio::sync::watch::channel(crate::display_test_support::settings()).0;
    let token = "d".repeat(64);
    let attachment = crate::attachment::Attachment::with_token(settings, Some(token.clone()));
    let server = tokio::spawn(StreamServer::handle_attached_client(
        socket,
        video.clone(),
        CodecConfig::default(),
        None,
        keyframes.clone(),
        Some(attachment.lease()),
    ));
    viewer.write_all(token.as_bytes()).await.unwrap();
    timeout(Duration::from_secs(5), keyframes.next())
        .await
        .unwrap();
    assert_eq!(video.receiver_count(), 1);
    attachment.retire();
    timeout(Duration::from_secs(5), server)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(video.receiver_count(), 0);
}
