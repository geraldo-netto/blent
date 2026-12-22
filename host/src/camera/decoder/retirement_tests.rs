//! T1126: one original decoder admission, before subprocess creation.
use super::*;
use crate::camera::{
    protocol,
    tests::{new_report, options as new_options, script},
};
use crate::camera_control::NativeResource;
use futures_util::FutureExt;
use tokio::io::AsyncWriteExt;

#[tokio::test]
async fn t1126_pending_original_decoder_rejects_native_replacement_before_spawn() {
    let root = tempfile::tempdir().unwrap();
    let marker = root.path().join("created");
    let ffmpeg = script(
        root.path(),
        "decoder",
        &format!("open({marker:?}, 'w').close()"),
    );
    let report = new_report();
    let reserved = report.reserve_native(NativeResource::Decoder).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut client = TcpStream::connect(listener.local_addr().unwrap())
        .await
        .unwrap();
    let (socket, _) = listener.accept().await.unwrap();
    let token = "ab".repeat(32);
    client
        .write_all(
            &[
                protocol::MAGIC.as_slice(),
                token.as_bytes(),
                &[0, 0],
                &protocol::tests::CAPS,
                &protocol::tests::SMALL,
                protocol::tests::ENCODER,
            ]
            .concat(),
        )
        .await
        .unwrap();
    client.shutdown().await.unwrap();
    let frames = [
        tokio::sync::watch::channel(None).0,
        tokio::sync::watch::channel(None).0,
    ];
    let result = connection(
        socket,
        &token,
        &ffmpeg,
        &new_options().profile,
        &frames,
        report.clone(),
        &Default::default(),
    )
    .await;
    drop(reserved);
    report.wait_native().await;
    assert!(result.is_err());
    assert!(
        !marker.exists(),
        "T1126 replacement decoder started before original retirement"
    );
}

#[tokio::test]
async fn t1126_live_decoder_is_observed_until_its_cancelled_future_retires() {
    let root = tempfile::tempdir().unwrap();
    let marker = root.path().join("created");
    let ffmpeg = script(
        root.path(),
        "decoder",
        &format!("import sys\nopen({marker:?}, 'w').close()\nsys.stdin.buffer.read()"),
    );
    let live = crate::camera_live::Session::new(new_options().profile);
    let mut report = new_report();
    report.live = Some(live.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut client = TcpStream::connect(listener.local_addr().unwrap())
        .await
        .unwrap();
    let (socket, _) = listener.accept().await.unwrap();
    let token = "ab".repeat(32);
    client
        .write_all(
            &[
                protocol::MAGIC.as_slice(),
                token.as_bytes(),
                &[0, 0],
                &protocol::tests::CAPS,
                &protocol::tests::SMALL,
                protocol::tests::ENCODER,
            ]
            .concat(),
        )
        .await
        .unwrap();
    let frames = [
        tokio::sync::watch::channel(None).0,
        tokio::sync::watch::channel(None).0,
    ];
    let options = new_options();
    let choice = Default::default();
    let mut work = Box::pin(connection(
        socket,
        &token,
        &ffmpeg,
        &options.profile,
        &frames,
        report.clone(),
        &choice,
    ));
    let ready = tokio::select! {
        _ = &mut work => false,
        result = tokio::time::timeout(std::time::Duration::from_secs(5), created(&marker)) => result.is_ok(),
    };
    let retained = report.wait_native().now_or_never().is_none();
    assert!(live.status().geometry.is_some());
    drop(work);
    assert!(live.status().geometry.is_none());
    tokio::time::timeout(std::time::Duration::from_secs(3), report.wait_native())
        .await
        .unwrap();
    assert!(
        ready && retained,
        "T1126 live decoder original proof was not retained"
    );
}
async fn created(path: &std::path::Path) {
    loop {
        if path.exists() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(1)).await;
    }
}

#[tokio::test]
async fn t1846_closed_session_rejects_late_rear_capabilities_before_decoder_creation() {
    let profile = CameraProfile {
        lens: blent_config::camera::Lens::Rear,
        image_mode: blent_config::camera::ImageMode::Auto,
        ..Default::default()
    };
    let frames = [
        tokio::sync::watch::channel(None).0,
        tokio::sync::watch::channel(None).0,
    ];
    for closed in [false, true] {
        let session = crate::camera_live::Session::new(profile.clone());
        let mut report = new_report();
        report.live = Some(session.clone());
        if closed {
            session.close();
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (server, _) = listener.accept().await.unwrap();
        let token = "a".repeat(64);
        let header = [
            protocol::MAGIC.as_slice(),
            token.as_bytes(),
            &[1, 0],
            &protocol::tests::CAPS,
            &protocol::tests::dimensions(profile.width as u16, profile.height as u16),
            protocol::tests::ENCODER,
        ]
        .concat();
        client.write_all(&header).await.unwrap();
        let error = connection(
            server,
            &token,
            Path::new("/missing-blent-test-ffmpeg"),
            &profile,
            &frames,
            report,
            &Default::default(),
        )
        .await
        .unwrap_err()
        .to_string();
        let expected = if closed {
            "stopping or stopped"
        } else {
            "start camera decoder"
        };
        assert!(error.contains(expected), "{error}");
    }
}

#[tokio::test]
async fn t1935_post_greeting_decoder_failure_retires_only_peer_state() {
    let profile = new_options().profile;
    let live = crate::camera_live::Session::new(profile.clone());
    let mut report = new_report();
    report.live = Some(live.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut client = TcpStream::connect(listener.local_addr().unwrap())
        .await
        .unwrap();
    let (socket, _) = listener.accept().await.unwrap();
    let token = "ab".repeat(32);
    client
        .write_all(
            &[
                protocol::MAGIC.as_slice(),
                token.as_bytes(),
                &[0, 0],
                &protocol::tests::CAPS,
                &protocol::tests::SMALL,
                protocol::tests::ENCODER,
            ]
            .concat(),
        )
        .await
        .unwrap();
    let frames = [
        tokio::sync::watch::channel(None).0,
        tokio::sync::watch::channel(None).0,
    ];
    let missing = tempfile::tempdir().unwrap().path().join("decoder");
    let error = connection(
        socket,
        &token,
        &missing,
        &profile,
        &frames,
        report,
        &Default::default(),
    )
    .await
    .unwrap_err();
    assert_eq!(error.to_string(), "start camera decoder");
    let status = live.status();
    assert!(status.capabilities.is_none() && status.geometry.is_none());
    assert!(status.error.is_none());
    let mut requested = profile;
    requested.sensor.exposure = 100;
    assert!(live.update(&requested).unwrap().error.is_none());
    assert_eq!(live.command().unwrap().sensor.exposure, 100);
}
