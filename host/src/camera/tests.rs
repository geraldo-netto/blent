use super::*;
use blent_config::connection::media::Invitation;
use clap::Parser;
use std::{os::unix::fs::PermissionsExt, path::Path, time::Duration};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// Shared software decoder choice; software failures never change it.
pub(super) static SOFTWARE: std::sync::LazyLock<Choice> =
    std::sync::LazyLock::new(Default::default);

pub(super) fn new_report() -> Report {
    Report::new(watch::channel(State::Starting).0, watch::channel(None).0)
}

#[test]
fn t974_camera_native_availability_matches_selected_build_without_acquiring_devices() {
    let capabilities = transport_capabilities();
    assert!(capabilities.adb);
    assert_eq!(capabilities.usb, cfg!(feature = "accessory-transport"));
    let peer = blent_config::connection::pairing::PeerId::parse("ab".repeat(32)).unwrap();
    assert_eq!(
        validate_transport(Some(Identity::UsbPeer(peer))).is_ok(),
        capabilities.usb
    );
    assert!(validate_transport(None).is_ok());
}

pub(super) fn options() -> CameraOptions {
    let cli = blent_config::cli::Cli::parse_from([
        "blent",
        "cameras",
        "--width",
        "160",
        "--height",
        "120",
        "--shadow-mode",
        "off",
    ]);
    let Some(blent_config::cli::Commands::Cameras(options)) = cli.command else {
        panic!()
    };
    options
}

pub(super) fn script(root: &Path, name: &str, source: &str) -> PathBuf {
    let path = root.join(name);
    std::fs::write(&path, format!("#!/usr/bin/python3\n{source}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    path
}

#[tokio::test]
async fn t609_invitation_token_uses_stdin_not_process_arguments() {
    let root = tempfile::tempdir().unwrap();
    let adb = script(
        root.path(),
        "adb",
        &format!(
            r#"import sys, pathlib, json
root = pathlib.Path({:?})
(root/'argv').write_text(json.dumps(sys.argv[1:]))
(root/'stdin').write_text(sys.stdin.read())
print('Broadcast completed: result=1')"#,
            root.path()
        ),
    );
    let bridge = crate::adb_mapping::Target {
        adb,
        serial: "tablet ' ; $()".into(),
        remote: "tcp:34567".into(),
        local: "tcp:12345".into(),
    };
    let token = "a".repeat(64);
    bridge.invite(&token, &options()).await.unwrap();
    let argv = std::fs::read_to_string(root.path().join("argv")).unwrap();
    assert!(!argv.contains(&token), "T609 token exposed in ADB argv");
    let args: Vec<String> = serde_json::from_str(&argv).unwrap();
    assert_eq!(args, ["-s", &bridge.serial, "shell"]);
    let command = std::fs::read_to_string(root.path().join("stdin")).unwrap();
    assert_eq!(command, format!("am broadcast -n io.github.geraldo_netto.blent/com.blent.CameraReceiver --es token {token} --ei port 34567 --ei width 160 --ei height 120 --ei fps {} --ei lens 0 --ez background false --ei bitrate {} --ei freshness_ms {} --ez adaptive_bitrate {} --ei min_bitrate {}\n", options().fps, options().bitrate, options().freshness_ms, options().adaptive_bitrate, options().min_bitrate));
}

#[tokio::test]
async fn t1231_adb_invites_capture_size_without_changing_export_size() {
    let root = tempfile::tempdir().unwrap();
    let adb = script(root.path(), "adb", &format!(
        "import sys,pathlib\npathlib.Path({:?}).write_text(sys.stdin.read())\nprint('Broadcast completed: result=1')",
        root.path().join("invitation")
    ));
    let bridge = crate::adb_mapping::Target {
        adb,
        serial: "tablet-1231".into(),
        remote: "tcp:34567".into(),
        local: "tcp:12345".into(),
    };
    let mut profile = options();
    profile.width = 320;
    profile.height = 180;
    bridge.invite(&"a".repeat(64), &profile).await.unwrap();
    let invitation = std::fs::read_to_string(root.path().join("invitation")).unwrap();
    assert!(invitation.contains(" --ei width 320 --ei height 180 "));
    assert_eq!((profile.width, profile.height), (320, 180));
}

#[tokio::test]
async fn t539_graceful_output_stop_allows_final_blank_to_flush() {
    let root = tempfile::tempdir().unwrap();
    let marker = root.path().join("flushed");
    let tool = script(root.path(), "writer", &format!("import sys, pathlib, time\nsys.stdin.buffer.read()\ntime.sleep(0.02)\npathlib.Path({:?}).write_text('flushed')", marker));
    let mut child = blent_config::commands::OwnedChild::spawn(
        tokio::process::Command::new(tool).stdin(std::process::Stdio::piped()),
    )
    .unwrap();
    drop(child.stdin.take());
    // T1137 has no output child; keep the original EOF/flush regression on
    // the same child owner that still retires camera decoders.
    decoder::retire(child).await;
    assert!(
        marker.exists(),
        "T539 output killed before final frame was flushed"
    );
}

#[tokio::test]
async fn t539_real_h264_upload_decodes_only_to_selected_endpoint() {
    let profile = options();
    let ffmpeg = executable("ffmpeg").unwrap();
    let encoded = tokio::process::Command::new(&ffmpeg)
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=red:s=160x120:r=30",
            "-frames:v",
            "8",
            "-c:v",
            "libx264",
            "-threads",
            "1",
            "-tune",
            "zerolatency",
            "-f",
            "h264",
            "pipe:1",
        ])
        .output()
        .await
        .unwrap();
    assert!(encoded.status.success());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut client = tokio::net::TcpStream::connect(listener.local_addr().unwrap())
        .await
        .unwrap();
    let (server, _) = listener.accept().await.unwrap();
    let (front, mut front_rx) = watch::channel(None);
    let (rear, rear_rx) = watch::channel(None);
    let outputs: [outputs::Frames; 2] = [front, rear];
    let token = "a".repeat(64);
    let upload = async {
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
        let mut ack = [0; 2];
        client.read_exact(&mut ack).await.unwrap();
        assert_eq!(&ack, b"OK");
        client.write_all(&[0; 10]).await.unwrap();
        client.write_u32(encoded.stdout.len() as u32).await.unwrap();
        client.write_all(&encoded.stdout).await.unwrap();
        // T614: feedback acknowledges decoder-input acceptance, not presentation.
        let accepted = tokio::time::timeout(Duration::from_millis(500), client.read_u64())
            .await
            .expect("T614 missing bounded camera feedback")
            .unwrap();
        assert_eq!(accepted, 1);
        tokio::time::timeout(Duration::from_secs(3), front_rx.changed())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            front_rx.borrow().as_ref().unwrap().pixels.len(),
            profile.frame_bytes().unwrap()
        );
        assert!(rear_rx.borrow().is_none());
        client.shutdown().await.unwrap();
    };
    let (result, _) = tokio::join!(
        decoder::connection(
            server,
            &token,
            &ffmpeg,
            &profile.profile,
            &outputs,
            new_report(),
            &SOFTWARE
        ),
        upload
    );
    assert!(result.is_err());
    assert!(outputs[0].borrow().is_none());
}

#[tokio::test]
async fn t539_virtual_camera_writes_black_on_start_and_stop() {
    let root = tempfile::tempdir().unwrap();
    let capture = root.path().join("frames");
    let profile = options();
    let (frames, receiver) = watch::channel(None);
    let report = new_report();
    let (controller, native) = output_worker::start_with(
        Arc::new(std::fs::File::create(&capture).unwrap()),
        &output_worker::Output::new(&profile.profile).unwrap(),
        receiver,
        &report,
        output_device::configure_fixture,
    )
    .unwrap();
    let stop = async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        drop(frames);
    };
    let (result, _) = tokio::join!(controller, stop);
    report.wait_native().await;
    result.unwrap().unwrap();
    assert!(native.is_complete());
    let bytes = std::fs::read(capture).unwrap();
    assert!(bytes.len() >= profile.frame_bytes().unwrap() * 2);
    assert_eq!(
        &bytes[bytes.len() - profile.frame_bytes().unwrap()..],
        &outputs::blank(&profile).unwrap()
    );
}

#[tokio::test]
async fn t539_bridge_invitation_and_mapping_ownership() {
    let root = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let adb = script(
        root.path(),
        "adb",
        &include_str!("../../tests/fixtures/adb_mapping.py").replace("original-tablet", "tablet"),
    );
    let mut observations = blent_config::retirement::observations::Observations::<1>::default();
    let bridge = crate::adb_mapping::Lease::create(
        adb.clone(),
        None,
        &listener,
        observations.reserve().unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(bridge.target().serial, "tablet");
    bridge
        .invite(&"b".repeat(64), &options().profile)
        .await
        .unwrap();
    bridge.close().await.unwrap();
    std::fs::write(
        root.path().join("inventory"),
        "List of devices attached\nselected\tdevice\n",
    )
    .unwrap();
    let explicit = crate::adb_mapping::Lease::create(
        adb,
        Some("selected"),
        &listener,
        observations.reserve().unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(explicit.target().serial, "selected");
    explicit.close().await.unwrap();
    let bad = script(
        root.path(),
        "bad",
        "import sys\nprint('failed',file=sys.stderr)\nsys.exit(1)",
    );
    assert!(crate::adb_mapping::Lease::create(
        bad,
        None,
        &listener,
        observations.reserve().unwrap()
    )
    .await
    .is_err());
}

#[test]
fn t539_rotation_and_mirroring_are_bounded_filter_choices() {
    let mut profile = options();
    for rotation in [0, 90, 180, 270] {
        profile.rotation = rotation;
        profile.mirror = true;
        assert!(decoder::filters(&profile.profile).starts_with("scale="));
        assert!(!decoder::filters(&profile.profile).contains("transpose"));
    }
    assert!(executable("blent-t539-missing-executable").is_err());
}

#[tokio::test]
async fn t539_rejects_encoded_dimensions_above_negotiated_profile() {
    let profile = options();
    let ffmpeg = executable("ffmpeg").unwrap();
    let encoded = tokio::process::Command::new(&ffmpeg)
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=red:s=320x240:r=30",
            "-frames:v",
            "8",
            "-c:v",
            "libx264",
            "-threads",
            "1",
            "-tune",
            "zerolatency",
            "-f",
            "h264",
            "pipe:1",
        ])
        .output()
        .await
        .unwrap();
    assert!(encoded.status.success());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut client = tokio::net::TcpStream::connect(listener.local_addr().unwrap())
        .await
        .unwrap();
    let (server, _) = listener.accept().await.unwrap();
    let (front, mut received) = watch::channel(None);
    let (rear, _) = watch::channel(None);
    let outputs: [outputs::Frames; 2] = [front, rear];
    let token = "a".repeat(64);
    let upload = async {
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
        client.read_exact(&mut [0; 2]).await.unwrap();
        client.write_all(&[0; 10]).await.unwrap();
        client.write_u32(encoded.stdout.len() as u32).await.unwrap();
        client.write_all(&encoded.stdout).await.unwrap();
        tokio::time::timeout(Duration::from_secs(6), received.changed())
            .await
            .unwrap()
            .unwrap();
        assert!(
            received.borrow().is_none(),
            "T539 oversized H.264 frame accepted despite negotiated profile"
        );
        let _ = client.shutdown().await;
    };
    let (result, _) = tokio::join!(
        decoder::connection(
            server,
            &token,
            &ffmpeg,
            &profile.profile,
            &outputs,
            new_report(),
            &SOFTWARE
        ),
        upload
    );
    assert!(result.is_err());
}

#[tokio::test]
async fn t539_stalled_decoder_cannot_hold_camera_session_forever() {
    let root = tempfile::tempdir().unwrap();
    let decoder = script(root.path(), "stalled", "import time\ntime.sleep(30)");
    let profile = options();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut client = tokio::net::TcpStream::connect(listener.local_addr().unwrap())
        .await
        .unwrap();
    let (server, _) = listener.accept().await.unwrap();
    let (front, _) = watch::channel(None);
    let (rear, _) = watch::channel(None);
    let frames: [outputs::Frames; 2] = [front, rear];
    let token = "a".repeat(64);
    let upload = async {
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
        client.read_exact(&mut [0; 2]).await.unwrap();
        client.write_all(&[0; 10]).await.unwrap();
        client.write_u32(protocol::MAX_PACKET as u32).await.unwrap();
        client
            .write_all(&vec![0; protocol::MAX_PACKET])
            .await
            .unwrap();
        client.shutdown().await.unwrap();
    };
    let completed = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(
            decoder::connection(
                server,
                &token,
                &decoder,
                &profile.profile,
                &frames,
                new_report(),
                &SOFTWARE
            ),
            upload
        )
    })
    .await;
    assert!(
        completed.is_ok(),
        "T539 decoder blocked past camera session deadline"
    );
    assert!(completed.unwrap().0.is_err());
}

// T620: shared harness must stop even when a producer dies before handshake.
async fn fixture_outcome(
    server: impl std::future::Future<Output = Result<()>>,
    clients: impl std::future::Future<Output = ()>,
) -> (Result<()>, bool) {
    tokio::pin!(server, clients);
    tokio::time::timeout(Duration::from_secs(5), async {
        tokio::select! {
            result = &mut server => (result, false),
            _ = &mut clients => (server.await, true),
        }
    })
    .await
    .expect("T620 camera fixture exceeded its total deadline")
}

#[tokio::test]
async fn t620_early_producer_exit_cancels_pending_handshake() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut client = tokio::net::TcpStream::connect(listener.local_addr().unwrap())
        .await
        .unwrap();
    let outcome = tokio::time::timeout(
        Duration::from_millis(250),
        fixture_outcome(
            async { anyhow::bail!("fixture producer retired before accept") },
            async {
                client.read_exact(&mut [0; 2]).await.unwrap();
            },
        ),
    )
    .await
    .expect("T620 fixture hung waiting for handshake after server retirement");
    assert!(outcome.0.is_err());
    assert!(
        !outcome.1,
        "T620 an unfinished handshake cannot count as completed"
    );
}

#[tokio::test]
async fn t539_producer_failure_retires_session_and_rejects_foreign_clients() {
    let root = tempfile::tempdir().unwrap();
    let adb = script(root.path(), "adb", "print('Broadcast completed: result=1')");
    let ffmpeg = script(
        root.path(),
        "decoder",
        "import sys\nsys.stdin.buffer.read()",
    );
    let gate = std::fs::File::create(root.path().join("gate")).unwrap();
    use std::os::fd::AsRawFd;
    assert_eq!(unsafe { libc::flock(gate.as_raw_fd(), libc::LOCK_EX) }, 0);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let bridge = crate::adb_mapping::Target {
        adb,
        serial: "tablet".into(),
        remote: "tcp:34567".into(),
        local: "tcp:12345".into(),
    };
    let token = "a".repeat(64);
    let mut profile = options();
    profile.lens = blent_config::camera::Lens::Rear;
    let clients = async {
        let mut foreign = tokio::net::TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        foreign.write_all(&[0; 74]).await.unwrap();
        assert_eq!(foreign.read(&mut [0]).await.unwrap(), 0);
        let mut client = tokio::net::TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        client
            .write_all(
                &[
                    protocol::MAGIC.as_slice(),
                    token.as_bytes(),
                    &[1, 0],
                    &protocol::tests::CAPS,
                    &protocol::tests::SMALL,
                    protocol::tests::ENCODER,
                ]
                .concat(),
            )
            .await
            .unwrap();
        let mut ack = [0; 2];
        client.read_exact(&mut ack).await.unwrap();
        assert_eq!(&ack, b"OK");
        client.shutdown().await.unwrap();
        drop(gate); // Original producer configuration fails only after client checks.
    };
    let (_stop, mut stopped) = watch::channel(false);
    let (status, _) = watch::channel(State::Starting);
    let status = Report::new(status, watch::channel(None).0);
    let (result, clients_finished) = fixture_outcome(
        serve_with(
            Session {
                listener: &listener,
                invitation: &bridge,
                token: &token,
                ffmpeg: &ffmpeg,
                options: &profile,
                decoder: &Default::default(),
            },
            &mut stopped,
            &status,
            &[
                Arc::new(std::fs::File::create(root.path().join("front")).unwrap()),
                Arc::new(std::fs::File::create(root.path().join("rear")).unwrap()),
            ],
            fail_after_clients,
        ),
        clients,
    )
    .await;
    assert!(clients_finished);
    assert!(result.is_err());
    let mut invalid = profile;
    invalid.front_device = root.path().join("missing");
    assert!(run(&invalid, watch::channel(false).1).await.is_err());
}

#[tokio::test]
async fn t543_host_reports_frames_and_rejects_unselected_lens() {
    let profile = options();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut client = tokio::net::TcpStream::connect(listener.local_addr().unwrap())
        .await
        .unwrap();
    let (server, _) = listener.accept().await.unwrap();
    let (front, _) = watch::channel(None);
    let (rear, _) = watch::channel(None);
    let frames = [front, rear];
    let token = "a".repeat(64);
    client
        .write_all(
            &[
                protocol::MAGIC.as_slice(),
                token.as_bytes(),
                &[1, 0],
                &protocol::tests::CAPS,
                &protocol::tests::SMALL,
                protocol::tests::ENCODER,
            ]
            .concat(),
        )
        .await
        .unwrap();
    let result = decoder::connection(
        server,
        &token,
        Path::new("/missing-ffmpeg"),
        &profile.profile,
        &frames,
        new_report(),
        &SOFTWARE,
    )
    .await;
    assert!(result.unwrap_err().to_string().contains("selected by host"));
    let (status, mut state) = watch::channel(State::Waiting);
    let status = Report::new(status, watch::channel(None).0);
    let monitor = frame_status(&frames, &profile, &status);
    tokio::pin!(monitor);
    let checks = async {
        tokio::task::yield_now().await;
        frames[0].send_replace(Some(outputs::Frame::new(std::sync::Arc::new(
            outputs::blank(&profile).unwrap(),
        ))));
        state.wait_for(|s| *s == State::Streaming).await.unwrap();
        assert!(status.preview().is_some());
        frames[0].send_replace(None);
        state.wait_for(|s| *s == State::Waiting).await.unwrap();
        assert!(status.preview().is_none());
    };
    tokio::select! { _ = &mut monitor => panic!(), _ = checks => {} }
}

#[tokio::test]
async fn t543_embedded_adapter_rejects_invalid_profile_before_native_work() {
    let (_stop, stopped) = watch::channel(false);
    let (status, _) = watch::channel(State::Stopped);
    let status = Report::new(status, watch::channel(None).0);
    let profile = CameraProfile {
        fps: 0,
        ..Default::default()
    };
    assert!(run_controlled(profile, stopped, status)
        .await
        .unwrap_err()
        .to_string()
        .contains("FPS"));
}

#[test]
fn t543_desktop_rotation_combines_sensor_orientation_before_mirroring() {
    let mut profile = options();
    for host in [0, 90, 180, 270] {
        profile.rotation = host;
        profile.mirror = true;
        for sensor in 0..4 {
            let image = blent_config::camera::adjustments::Image::from_profile(&profile.profile)
                .oriented(sensor)
                .unwrap();
            assert_eq!(image.rotation, (host + u16::from(sensor) * 90) % 360);
            assert!(image.mirror);
        }
    }
    assert!(
        blent_config::camera::adjustments::Image::from_profile(&profile.profile)
            .oriented(4)
            .is_err()
    );
}

async fn transformed_test_frame(
    encoded: &[u8],
    profile: &CameraOptions,
) -> std::sync::Arc<Vec<u8>> {
    let ffmpeg = executable("ffmpeg").unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut client = tokio::net::TcpStream::connect(listener.local_addr().unwrap())
        .await
        .unwrap();
    let (server, _) = listener.accept().await.unwrap();
    let (front, mut received) = watch::channel(None);
    let frames = [front, watch::channel(None).0];
    let token = "a".repeat(64);
    let upload = async {
        client
            .write_all(
                &[
                    protocol::MAGIC.as_slice(),
                    token.as_bytes(),
                    &[0, 0],
                    &protocol::tests::CAPS,
                    &protocol::tests::dimensions(profile.width as u16, profile.height as u16),
                    protocol::tests::ENCODER,
                ]
                .concat(),
            )
            .await
            .unwrap();
        client.read_exact(&mut [0; 2]).await.unwrap();
        client.write_all(&[0; 10]).await.unwrap();
        client.write_u32(encoded.len() as u32).await.unwrap();
        client.write_all(encoded).await.unwrap();
        tokio::time::timeout(
            Duration::from_secs(3),
            received.wait_for(|image| image.is_some()),
        )
        .await
        .unwrap()
        .unwrap()
        .clone()
        .unwrap()
    };
    let choice = Default::default();
    tokio::select! {
        result = decoder::connection(server, &token, &ffmpeg, &profile.profile, &frames, new_report(), &choice) => panic!("{result:?}"),
        frame = upload => frame.pixels,
    }
}

#[tokio::test]
async fn t1231_tablet_sized_180p_and_360p_streams_decode_into_exact_outputs() {
    let ffmpeg = executable("ffmpeg").unwrap();
    for (width, height) in [(320, 180), (640, 360)] {
        let encoded = tokio::process::Command::new(&ffmpeg)
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                &format!("color=red:s={width}x{height}:r=30"),
                "-frames:v",
                "8",
                "-c:v",
                "libx264",
                "-threads",
                "1",
                "-tune",
                "zerolatency",
                "-f",
                "h264",
                "pipe:1",
            ])
            .output()
            .await
            .unwrap();
        assert!(encoded.status.success());
        let mut profile = options();
        profile.width = width;
        profile.height = height;
        let frame = transformed_test_frame(&encoded.stdout, &profile).await;
        assert_eq!(frame.len(), (width * height * 3 / 2) as usize);
        assert!(
            frame[0] > 16,
            "T1231 decoded camera must carry the red source, not blank output"
        );
    }
}

#[tokio::test]
async fn t543_real_output_and_preview_rotate_the_same_asymmetric_picture() {
    let encoded = tokio::process::Command::new(executable("ffmpeg").unwrap())
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=red:s=160x120:r=30,drawbox=x=0:y=60:w=160:h=60:color=blue:t=fill",
            "-frames:v",
            "8",
            "-c:v",
            "libx264",
            "-threads",
            "1",
            "-tune",
            "zerolatency",
            "-f",
            "h264",
            "pipe:1",
        ])
        .output()
        .await
        .unwrap();
    assert!(encoded.status.success());
    // A clockwise quarter-turn moves the red top half to the right.
    for (rotation, red, blue) in [
        (0, (80, 30), (80, 90)),
        (90, (115, 60), (45, 60)),
        (180, (80, 90), (80, 30)),
        (270, (45, 60), (115, 60)),
    ] {
        let mut profile = options();
        profile.rotation = rotation;
        let bytes = transformed_test_frame(&encoded.stdout, &profile).await;
        let preview = blent_config::camera::CameraPreview::from_yuv420(
            profile.lens,
            profile.width,
            profile.height,
            &bytes,
            std::time::Instant::now(),
        )
        .unwrap();
        let channel = |point: (usize, usize), c: usize| {
            i16::from(preview.rgba()[(point.1 * 160 + point.0) * 4 + c])
        };
        assert!(
            channel(red, 0) - channel(red, 2) > 100,
            "T543 red quadrant wrong at {rotation}°"
        );
        assert!(
            channel(blue, 2) - channel(blue, 0) > 100,
            "T543 blue quadrant wrong at {rotation}°"
        );
    }
}

#[tokio::test]
async fn t609_rejects_shell_input_and_redacts_adb_diagnostics() {
    let root = tempfile::tempdir().unwrap();
    let adb = script(root.path(), "adb", "import sys\ncommand=sys.stdin.read()\nprint(command, file=sys.stderr)\nprint('Broadcast completed: result=0')");
    let mut bridge = crate::adb_mapping::Target {
        adb,
        serial: "tablet".into(),
        remote: "tcp:1234".into(),
        local: "tcp:5678".into(),
    };
    let token = "b".repeat(64);
    let mut profile = options();
    profile.lens = blent_config::camera::Lens::Rear;
    profile.background = true;
    let error = bridge
        .invite(&token, &profile)
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("did not accept"));
    assert!(!error.contains(&token));
    script(
        root.path(),
        "adb",
        "import sys\nprint(sys.stdin.read(),file=sys.stderr)\nsys.exit(1)",
    );
    assert_eq!(
        bridge
            .invite(&token, &profile)
            .await
            .unwrap_err()
            .to_string(),
        "ADB camera invitation failed"
    );
    for invalid in ["", "short", "$(id)", "a;id", "a\nexit", "'", "\"", "\0"] {
        assert!(bridge
            .invite(invalid, &profile)
            .await
            .unwrap_err()
            .to_string()
            .contains("invalid camera token"));
    }
    for byte in 0u8..=127 {
        if byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte) {
            continue;
        }
        let mut value = token.clone().into_bytes();
        value[31] = byte;
        assert!(bridge
            .invite(std::str::from_utf8(&value).unwrap(), &profile)
            .await
            .unwrap_err()
            .to_string()
            .contains("invalid camera token"));
    }
    for remote in ["", "tcp:", "tcp:0", "tcp:65536", "udp:12", "tcp:12;id"] {
        bridge.remote = remote.into();
        assert!(bridge.invite(&token, &profile).await.is_err());
    }
}

#[test]
fn t938_invalid_black_frame_dimensions_are_rejected_before_allocation() {
    let mut profile = options();
    profile.width = u32::MAX;
    let result = std::panic::catch_unwind(|| outputs::blank(&profile));
    assert!(
        result.is_ok(),
        "T938 invalid black frame panicked before rejection"
    );
    assert!(
        result.unwrap().is_err(),
        "T938 allocated unsupported black frame"
    );
}

fn fail_after_clients(
    lease: Arc<std::fs::File>,
    profile: &output_worker::Output,
    frames: watch::Receiver<Option<outputs::Frame>>,
    report: &Report,
) -> Result<(
    crate::owned_task::Task,
    blent_config::retirement::Completion,
)> {
    output_worker::start_with(lease, profile, frames, report, reject_after_gate)
}
fn reject_after_gate(
    file: std::fs::File,
    _: output_device::Spec,
) -> Result<output_device::ConfiguredOutput> {
    use std::os::fd::AsRawFd;
    let path = std::fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd()))?;
    let gate = std::fs::File::open(path.parent().unwrap().join("gate"))?;
    anyhow::ensure!(
        unsafe { libc::flock(gate.as_raw_fd(), libc::LOCK_SH) } == 0,
        "T539 gate failure"
    );
    anyhow::bail!("T539 intentional original producer configuration failure")
}

#[tokio::test]
async fn t1205_camera_requires_exact_single_current_broadcast_acknowledgement() {
    let root = tempfile::tempdir().unwrap();
    for (stdout, expected) in crate::adb_command::broadcast_tests::cases() {
        let bridge = crate::adb_mapping::Target {
            adb: crate::adb_command::broadcast_tests::fixture(root.path(), &stdout, true),
            serial: "private-test".into(),
            remote: "tcp:34567".into(),
            local: "tcp:12345".into(),
        };
        let accepted = bridge.invite(&"ab".repeat(32), &options()).await.is_ok();
        assert_eq!(
            accepted, expected,
            "T1205 camera acknowledgement {stdout:?}"
        );
    }
}

#[tokio::test]
async fn t1450_real_decoder_exports_brightened_pixels_to_preview() {
    let encoded = tokio::process::Command::new(executable("ffmpeg").unwrap())
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=0x202020:s=160x120:r=30",
            "-frames:v",
            "8",
            "-c:v",
            "libx264",
            "-threads",
            "1",
            "-tune",
            "zerolatency",
            "-f",
            "h264",
            "pipe:1",
        ])
        .output()
        .await
        .unwrap();
    assert!(encoded.status.success());
    let mut profile = options();
    let original = transformed_test_frame(&encoded.stdout, &profile).await;
    profile.shadow_mode = blent_config::camera::ShadowMode::Auto;
    let adjusted = transformed_test_frame(&encoded.stdout, &profile).await;
    assert!(adjusted[0] > original[0]);
    assert_eq!(&adjusted[19200..], &original[19200..]);
    let preview = |bytes: &[u8]| {
        blent_config::camera::CameraPreview::from_yuv420(
            profile.lens,
            profile.width,
            profile.height,
            bytes,
            std::time::Instant::now(),
        )
        .unwrap()
    };
    assert!(preview(&adjusted).rgba()[0] > preview(&original).rgba()[0]);
}

mod color;

#[tokio::test]
async fn t1919_camera_retries_native_accept_exhaustion_before_a_valid_peer() {
    if crate::test_logging::isolated(
        "camera::tests::t1919_camera_retries_native_accept_exhaustion_before_a_valid_peer",
    ) {
        return;
    }
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut client = tokio::net::TcpStream::connect(listener.local_addr().unwrap())
        .await
        .unwrap();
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
    let temp = tempfile::tempdir().unwrap();
    let decoder = script(
        temp.path(),
        "decoder",
        "import sys\nsys.stdin.buffer.read()",
    );
    let frames = [watch::channel(None).0, watch::channel(None).0];
    let status = new_report();
    let options = options();
    let mut session = Box::pin(sessions(
        &listener,
        &token,
        &decoder,
        (&options, &SOFTWARE),
        &frames,
        &status,
    ));
    assert!(
        crate::listener_retry::fixtures::survives_exhausted_accept(&mut session).await,
        "T1919 native accept failure terminated an active invitation",
    );
    let mut acknowledgement = [0; 2];
    tokio::select! {
        result = &mut session => panic!("camera invitation exited: {result:?}"),
        result = tokio::time::timeout(Duration::from_secs(3), client.read_exact(&mut acknowledgement)) => {
            result.unwrap().unwrap();
        }
    }
    assert_eq!(&acknowledgement, b"OK");
    drop(session);
    status.wait_native().await;
}

/// One tablet connection carrying `encoded`; returns whether the front lens published.
async fn t2809_connection(
    ffmpeg: &Path,
    encoded: &[u8],
    outputs: &[outputs::Frames; 2],
    choice: &Choice,
) -> (Result<()>, bool) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut client = tokio::net::TcpStream::connect(listener.local_addr().unwrap())
        .await
        .unwrap();
    let (server, _) = listener.accept().await.unwrap();
    let token = "a".repeat(64);
    let mut published = outputs[0].subscribe();
    let profile = options();
    let upload = async {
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
        let mut ack = [0; 2];
        client.read_exact(&mut ack).await.unwrap();
        assert_eq!(&ack, b"OK");
        client.write_all(&[0; 10]).await.unwrap();
        client.write_u32(encoded.len() as u32).await.unwrap();
        client.write_all(encoded).await.unwrap();
        let frame = tokio::time::timeout(Duration::from_secs(3), published.changed()).await;
        let decoded = frame.is_ok_and(|changed| changed.is_ok()) && published.borrow().is_some();
        client.shutdown().await.unwrap();
        decoded
    };
    tokio::join!(
        decoder::connection(
            server,
            &token,
            ffmpeg,
            &profile.profile,
            outputs,
            new_report(),
            choice
        ),
        upload
    )
}

#[tokio::test]
async fn t2809_failed_hardware_decoder_recovers_to_software_on_reconnect() {
    use blent_config::camera::decoding::{
        Decoder, DecoderPreference, HardwareApi, HardwareDecoder, Selection,
    };
    let ffmpeg = executable("ffmpeg").unwrap();
    let encoded = tokio::process::Command::new(&ffmpeg)
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=red:s=160x120:r=30",
            "-frames:v",
            "8",
        ])
        .args([
            "-c:v",
            "libx264",
            "-threads",
            "1",
            "-tune",
            "zerolatency",
            "-f",
            "h264",
            "pipe:1",
        ])
        .output()
        .await
        .unwrap();
    assert!(encoded.status.success());
    let missing = Decoder::Hardware(HardwareDecoder {
        api: HardwareApi::Vaapi,
        device: "/nonexistent/renderD999".into(),
        label: "missing GPU".into(),
    });
    let mut selection = Selection::software(DecoderPreference::Auto);
    selection.decoder = missing.clone();
    let choice = Choice::new(selection);
    let outputs: [outputs::Frames; 2] = [watch::channel(None).0, watch::channel(None).0];
    let (result, decoded) = t2809_connection(&ffmpeg, &encoded.stdout, &outputs, &choice).await;
    assert!(result.is_err());
    assert!(!decoded, "the failed hardware decoder published a frame");
    assert_eq!(
        choice.current(),
        Decoder::Software,
        "T2809 hardware failure kept hardware"
    );
    let status = choice.status();
    assert!(status
        .recovered
        .as_deref()
        .unwrap()
        .starts_with("missing GPU: "));
    assert!(status.summary().contains("hardware failed, using software"));
    let (_, decoded) = t2809_connection(&ffmpeg, &encoded.stdout, &outputs, &choice).await;
    assert!(
        decoded,
        "T2809 software recovery did not decode the reconnected stream"
    );
    // A tablet disconnect with a working decoder never changes the choice.
    let mut selection = Selection::software(DecoderPreference::Auto);
    selection.decoder = Decoder::Software;
    let kept = Choice::new(selection);
    let (result, decoded) = t2809_connection(&ffmpeg, &encoded.stdout, &outputs, &kept).await;
    assert!(result.is_err() && decoded);
    assert!(kept.status().recovered.is_none());
}
