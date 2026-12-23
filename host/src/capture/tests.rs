use super::*;
use crate::media::Codec;
use blent_config::commands::OwnedChild as Child;
use std::path::Path;
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::process::Command;
fn manager_settings(manager: &CaptureManager) -> EncoderSettings {
    let c = &manager.config;
    EncoderSettings {
        encoder: c.encoder.clone(),
        geometry: c.geometry,
        bitrate: c.bitrate,
        quality: c.quality,
        geometry_ready: true,
        decoders: None,
        decoder_epoch: 0,
        selection: None,
    }
}

#[cfg(not(feature = "inproc-encoder"))]
#[test]
fn t484_decoder_only_change_restarts_encoder_without_restarting_helper() {
    let manager = test_manager();
    let mut selected = manager_settings(&manager);
    selected.encoder = "auto".into();
    let decoder = blent_config::negotiation::DecoderChoice {
        name: "vendor.avc".into(),
        stream: blent_config::negotiation::StreamProfile {
            codec: "h264".into(),
            format: blent_config::negotiation::Profile {
                profile: "baseline".into(),
                level: 31,
                depth: 8,
            },
        },
        low_latency: false,
        operating_rate: Some(120),
    };
    selected.selection = Some(crate::selection::Selected {
        workers: 0,
        key: selected.selection_key(),
        encoder: manager.config.encoder.clone(),
        reason: "T484 decoder-only trial".into(),
        verified: false,
        calibrating: false,
        decoder: Some(decoder),
    });
    assert!(!manager.helper_settings_changed(&manager.projected_stream(&selected)));
    assert!(
        manager.stream_settings_changed(&selected),
        "T484: changed decoder retained old encoder generation"
    );
}

#[test]
fn t474_helper_command_forwards_conversion_capacity() {
    let dir = tempfile::tempdir().unwrap();
    for count in [0, 1, 128] {
        let mut manager = test_manager();
        manager.config.edid_path = Some(dir.path().join("edid"));
        manager.config.conversion_threads = count;
        let command = manager
            .helper
            .command(&manager.config, &dir.path().join("fifo"))
            .unwrap();
        let args: Vec<_> = command
            .as_std()
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        let position = args
            .iter()
            .position(|arg| arg == "--conversion-threads")
            .unwrap();
        assert_eq!(args[position + 1], count.to_string());
    }
}

#[test]
fn t2917_helper_command_forwards_the_idle_read_interval() {
    let dir = tempfile::tempdir().unwrap();
    for (settings, expected) in [("", "1000"), ("idle_read_max_ms = 100", "100")] {
        let settings: blent_config::FileConfig = toml::from_str(settings).unwrap();
        let config = CaptureConfig::for_daemon(
            &settings,
            "/never/execute/helper".into(),
            Some(dir.path().join("edid")),
        );
        let command = test_manager()
            .helper
            .command(&config, &dir.path().join("fifo"))
            .unwrap();
        let args: Vec<_> = command.as_std().get_args().collect();
        let position = args
            .iter()
            .position(|arg| *arg == "--idle-read-max-ms")
            .unwrap();
        assert_eq!(args[position + 1], expected);
    }
}

#[tokio::test]
async fn t347_helper_receives_the_original_edid_filename() {
    use std::os::unix::{ffi::OsStringExt, fs::PermissionsExt};
    let root = tempfile::tempdir().unwrap();
    let helper = root.path().join("read-edid");
    std::fs::write(&helper, "#!/bin/sh\nexec cat -- \"$2\"\n").unwrap();
    std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o700)).unwrap();
    let expected = crate::edid::make_edid(1280, 800, 60);
    for name in [
        b"custom edid.bin".as_slice(),
        b"custom \xff edid.bin".as_slice(),
    ] {
        let path = root
            .path()
            .join(std::ffi::OsString::from_vec(name.to_vec()));
        std::fs::write(&path, &expected).unwrap();
        let mut manager = test_manager();
        manager.config.helper_path = helper.clone();
        manager.config.edid_path = Some(path);
        let output = manager
            .helper
            .command(&manager.config, Path::new("unused-test-fifo"))
            .unwrap()
            .stderr(Stdio::piped())
            .output()
            .await
            .unwrap();
        assert!(
            output.status.success(),
            "T347: helper could not read the original EDID: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(output.stdout, expected);
    }
}
#[tokio::test]
async fn t223_initial_attach_waits_for_geometry_on_each_daemon_start() {
    for _ in 0..2 {
        t223_initial_attach().await;
    }
}
async fn t223_initial_attach() {
    assert_initial_geometry_gate(
        test_manager(),
        |s| {
            s.geometry.width = 1280;
            s.geometry.height = 800;
            s.geometry.width_mm = 220;
            s.geometry.height_mm = 138;
            s.geometry_ready = true;
        },
        (1280, 800, 220, 138),
    )
    .await;
}
#[tokio::test]
async fn t275_manual_geometry_opens_capture_gate_for_a_larger_native_panel() {
    let mut manager = test_manager();
    manager.config.geometry.width = 1920;
    manager.config.geometry.height = 1080;
    assert_initial_geometry_gate(
        manager,
        |current| {
            if let Some(next) =
                crate::input::negotiated_geometry(current, (5120, 3200), (220, 138), false)
            {
                *current = next;
            }
        },
        (1920, 1080, 220, 138),
    )
    .await;
}
async fn assert_initial_geometry_gate(
    manager: CaptureManager,
    negotiate: impl FnOnce(&mut EncoderSettings),
    expected: (u32, u32, u32, u32),
) {
    assert_geometry_gate(manager, |_| {}, negotiate, expected).await;
}

#[tokio::test]
async fn t281_replacement_cannot_start_helper_with_old_geometry() {
    assert_geometry_gate(
        test_manager(),
        |settings| {
            let tablet = crate::attachment::Attachment::new(settings.clone());
            let _presence = tablet.subscribe();
            tablet.begin(Some("previous".into()));
            settings.send_modify(|s| s.geometry_ready = true);
            tablet.send(true).unwrap();
            // No yielding: the capture consumer sees only the final presence.
            tablet.send(false).unwrap();
            tablet.begin(Some("replacement".into()));
            tablet.send(true).unwrap();
        },
        |s| {
            s.geometry.width = 1280;
            s.geometry.height = 800;
            s.geometry.width_mm = 240;
            s.geometry.height_mm = 150;
            s.geometry_ready = true;
        },
        (1280, 800, 240, 150),
    )
    .await;
}

async fn assert_geometry_gate(
    mut manager: CaptureManager,
    prepare: impl FnOnce(&watch::Sender<EncoderSettings>),
    negotiate: impl FnOnce(&mut EncoderSettings),
    expected: (u32, u32, u32, u32),
) {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let helper = root.path().join("helper");
    std::fs::write(&helper, "#!/bin/sh\necho attach >> \"$0.log\"\nsleep 0.1\necho 'EVDI_CONNECTED card4294967295'\nexec sleep 60\n").unwrap();
    std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o700)).unwrap();
    manager.config.helper_path = helper.to_str().unwrap().into();
    manager.config.edid_path = Some(root.path().join("test.edid"));
    let mut initial = manager_settings(&manager);
    initial.geometry_ready = false;
    let (settings, settings_rx) = watch::channel(initial);
    prepare(&settings);
    let (_display, display) = watch::channel(true);
    let (shutdown, stop) = watch::channel(false);
    let (video, _) = crate::video_queue::channel(8, Default::default(), Default::default());
    let task = tokio::spawn(async move {
        manager
            .stream_frames(video.into(), settings_rx, display, stop)
            .await
            .unwrap();
        manager.config.clone()
    });
    tokio::time::sleep(std::time::Duration::from_millis(80)).await;
    let premature = helper.with_extension("log").exists();
    settings.send_modify(negotiate);
    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    shutdown.send(true).unwrap();
    let config = task.await.unwrap();
    assert!(
        !premature,
        "T223: attached default mode before tablet metadata"
    );
    assert_eq!(
        (
            config.geometry.width,
            config.geometry.height,
            config.geometry.width_mm,
            config.geometry.height_mm
        ),
        expected
    );
    assert_eq!(
        std::fs::read_to_string(helper.with_extension("log")).unwrap(),
        "attach\n"
    );
}
#[tokio::test]
async fn t223_setup_observes_settings_without_hotplug_for_encoder_only_changes() {
    let manager = test_manager();
    let (tx, mut settings) = watch::channel(manager_settings(&manager));
    let (_display, mut display) = watch::channel(true);
    let (_shutdown, mut shutdown) = watch::channel(false);
    let update = async {
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        tx.send_modify(|s| s.bitrate += 1000);
    };
    let (result, _) = tokio::join!(
        CaptureManager::while_settings_current(
            &mut settings,
            &mut display,
            &mut shutdown,
            tokio::time::sleep(std::time::Duration::from_millis(40)),
            true
        ),
        update
    );
    assert!(
        result.is_some(),
        "T223: encoder settings must not cancel the attaching helper"
    );
    assert!(
        settings.has_changed().unwrap(),
        "T223: apply new encoder settings before encoding"
    );
    settings.borrow_and_update();
    let update = async {
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        tx.send_modify(|s| s.geometry.width = 1280);
    };
    let (result, _) = tokio::join!(
        CaptureManager::while_settings_current(
            &mut settings,
            &mut display,
            &mut shutdown,
            std::future::pending::<()>(),
            true
        ),
        update
    );
    assert!(
        result.is_none(),
        "T223: geometry change must interrupt stale helper setup"
    );
}
#[tokio::test]
async fn t091_shutdown_interrupts_real_capture_retry() {
    let mut manager = test_manager();
    let root = tempfile::tempdir().unwrap();
    manager.config.edid_path = Some(root.path().join("test.edid"));
    let (_settings, settings) = watch::channel(manager_settings(&manager));
    let (_display, display) = watch::channel(true);
    let (shutdown, stop) = watch::channel(false);
    let (video, _) = crate::video_queue::channel(8, Default::default(), Default::default());
    let mut task = tokio::spawn(async move {
        manager
            .stream_frames(video.into(), settings, display, stop)
            .await
    });
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    shutdown.send(true).unwrap();
    let stopped = tokio::time::timeout(std::time::Duration::from_millis(300), &mut task).await;
    task.abort();
    assert!(matches!(stopped, Ok(Ok(Ok(())))), "retry ignores shutdown");
}
#[test]
fn t2735_setup_cancellation_is_independent_of_path() {
    use std::os::unix::fs::PermissionsExt;
    let private = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "capture::tests::t091_setup_stages_cancel_on_shutdown_or_detach",
        ])
        .env("XDG_RUNTIME_DIR", private.path())
        .env("PATH", private.path())
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "{stdout}"
    );
}

#[tokio::test]
async fn t091_setup_stages_cancel_on_shutdown_or_detach() {
    for shutdown in [false, true] {
        for stage in 0..3 {
            assert_setup_stage_cancels(stage, shutdown).await;
        }
    }
}
async fn assert_setup_stage_cancels(stage: u8, shutdown: bool) {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let helper = root.path().join("helper");
    std::fs::write(
        &helper,
        "#!/bin/sh\necho $$ > \"$0.pid\"\nexec /bin/sleep 30\n",
    )
    .unwrap();
    std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut manager = test_manager();
    manager.config.helper_path = helper.clone();
    manager.config.edid_path = Some(root.path().join("test.edid"));
    let (display_tx, mut display) = watch::channel(true);
    let (shutdown_tx, mut stop) = watch::channel(false);
    let operation = async {
        match stage {
            0 => {
                let result = manager.start_helper().await;
                panic!(
                    "T2735 helper returned before cancellation, shutdown={shutdown}: {result:?}"
                );
            }
            1 => manager.helper.wait_stream_size(&manager.config).await,
            _ => tokio::time::sleep(std::time::Duration::from_secs(30)).await,
        }
    };
    let cancel = async {
        wait_for_setup_stage(stage, &helper, shutdown).await;
        if shutdown {
            shutdown_tx.send(true).unwrap();
        } else {
            display_tx.send(false).unwrap();
        }
    };
    let result = tokio::time::timeout(std::time::Duration::from_millis(1200), async {
        tokio::join!(
            CaptureManager::while_active(&mut display, &mut stop, operation),
            cancel
        )
        .0
    })
    .await;
    assert!(
        matches!(result, Ok(None)),
        "T2735 stage {stage}, shutdown={shutdown}, expected cancellation, got {result:?}"
    );
    if stage == 0 {
        let pid = std::fs::read_to_string(helper.with_extension("pid")).unwrap();
        tokio::time::timeout(std::time::Duration::from_millis(300), async {
            while std::path::Path::new(&format!("/proc/{}", pid.trim())).exists() {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("cancelled helper not reaped");
    }
}

async fn wait_for_setup_stage(stage: u8, helper: &Path, shutdown: bool) {
    if stage != 0 {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        return;
    }
    // T2735: PID publication precedes exec. Require the original process to
    // reach the blocking command before exercising either cancellation path.
    let sleeper = std::fs::canonicalize("/bin/sleep").unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(1), async {
        while setup_helper_executable(helper).as_ref() != Some(&sleeper) {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("T2735 helper not ready before shutdown={shutdown}"));
}

fn setup_helper_executable(helper: &Path) -> Option<std::path::PathBuf> {
    let record = std::fs::read_to_string(helper.with_extension("pid")).ok()?;
    let pid = record.strip_suffix('\n')?.parse::<u32>().ok()?;
    std::fs::read_link(format!("/proc/{pid}/exe")).ok()
}

#[cfg(not(feature = "inproc-encoder"))]
#[tokio::test]
async fn t116_idle_stream_provides_regular_decodable_join_points() {
    use tokio::io::AsyncWriteExt;
    for fps in [60, 90] {
        let mut manager = test_manager();
        manager.config.geometry.width = 32;
        manager.config.geometry.height = 32;
        manager.config.geometry.fps = fps;
        let scope = manager.encoder.begin_generation().unwrap();
        manager
            .encoder
            .start_with(
                &manager.config,
                manager.active_mode(),
                true,
                scope,
                |command| {
                    let mut args: Vec<_> =
                        command.as_std().get_args().map(|a| a.to_owned()).collect();
                    let input = args.iter().position(|a| a == "-i").unwrap() + 1;
                    args[input] = "pipe:0".into();
                    Child::spawn(
                        Command::new("ffmpeg")
                            .args(args)
                            .stdin(Stdio::piped())
                            .stdout(Stdio::piped())
                            .stderr(Stdio::null())
                            .kill_on_drop(true),
                    )
                },
            )
            .unwrap();
        let child = manager.encoder.child.as_mut().unwrap();
        let mut input = child.stdin.take().unwrap();
        let output = child.stdout.take().unwrap();
        let started = Instant::now();
        let writer = async move {
            let frame = vec![128; 32 * 32 * 3 / 2];
            for _ in 0..18 {
                input.write_all(&frame).await.unwrap();
                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            }
        };
        let reader = collect_idle_join_points(output, started);
        let (_, keyframes) = tokio::time::timeout(std::time::Duration::from_secs(6), async {
            tokio::join!(writer, reader)
        })
        .await
        .unwrap();
        assert!(child.wait().await.unwrap().success());
        assert!(
            keyframes.len() >= 3,
            "{fps} fps target produced only {} idle join points",
            keyframes.len()
        );
        for pair in keyframes.windows(2) {
            assert!(pair[1].0 - pair[0].0 < std::time::Duration::from_millis(1600));
        }
        assert!(
            started.elapsed() - keyframes.last().unwrap().0
                < std::time::Duration::from_millis(1600)
        );
        // Every join point must carry current SPS/PPS and decode independently.
        for (_, data) in keyframes {
            let mut decoder = Command::new("ffmpeg")
                .args([
                    "-v",
                    "error",
                    "-f",
                    "h264",
                    "-i",
                    "pipe:0",
                    "-frames:v",
                    "1",
                    "-f",
                    "rawvideo",
                    "pipe:1",
                ])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .kill_on_drop(true)
                .spawn()
                .unwrap();
            decoder
                .stdin
                .take()
                .unwrap()
                .write_all(&data)
                .await
                .unwrap();
            let decoded = decoder.wait_with_output().await.unwrap();
            assert!(
                decoded.status.success(),
                "{}",
                String::from_utf8_lossy(&decoded.stderr)
            );
            assert_eq!(decoded.stdout.len(), 32 * 32 * 3 / 2);
        }
    }
}
#[cfg(not(feature = "inproc-encoder"))]
async fn collect_idle_join_points(
    output: tokio::process::ChildStdout,
    started: Instant,
) -> Vec<(std::time::Duration, Bytes)> {
    let mut output = BufReader::new(output);
    let mut parser = super::cli_encoder::Packetizer::new(Codec::H264, Default::default());
    let mut keyframes = Vec::new();
    loop {
        let (n, packets) = parser.read_from(&mut output).await.unwrap();
        if let Some(packet) = packets.filter(|packet| packet.is_idr) {
            keyframes.push((started.elapsed(), packet.data));
        }
        if n == 0 {
            break;
        }
    }
    keyframes
}
fn test_manager() -> CaptureManager {
    static INSTANCE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(100_000);
    let mut manager = CaptureManager::new(CaptureConfig {
        encoder: "libx264".into(),
        helper_path: "/nonexistent/blent-test-helper".into(),
        instance: INSTANCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        ..CaptureConfig::default()
    });
    // Never address a real connector, even on a machine running Blent.
    manager.helper.card = Some(u32::MAX);
    manager
}
async fn fake_helper() -> (Child, BufReader<tokio::process::ChildStdout>) {
    let mut child = Child::spawn(
        Command::new("sh")
            .args([
                "-c",
                "trap 'echo stopped; exit 0' TERM; echo ready; while :; do sleep 0.02; done",
            ])
            .stdout(Stdio::piped())
            .kill_on_drop(true),
    )
    .unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut ready = String::new();
    output.read_line(&mut ready).await.unwrap();
    assert_eq!(ready, "ready\n");
    (child, output)
}
fn fake_encoder(duration: &str) -> Child {
    Child::spawn(
        Command::new("sleep")
            .arg(duration)
            .stdout(Stdio::piped())
            .kill_on_drop(true),
    )
    .unwrap()
}
async fn drive_session(manager: &mut CaptureManager, display: bool, change_mode: bool) {
    let c = &manager.config;
    let settings = EncoderSettings {
        encoder: c.encoder.clone(),
        geometry: crate::media::CaptureGeometry {
            fps: c.geometry.fps + u32::from(change_mode),
            width: c.geometry.width,
            height: c.geometry.height,
            width_mm: c.geometry.width_mm,
            height_mm: c.geometry.height_mm,
            stream_scale: c.geometry.stream_scale,
        },
        bitrate: c.bitrate,
        quality: c.quality,
        geometry_ready: true,
        decoders: None,
        decoder_epoch: 0,
        selection: None,
    };
    let (_settings_tx, settings_rx) = watch::channel(settings);
    let (_display_tx, display_rx) = watch::channel(display);
    let (_shutdown_tx, shutdown_rx) = watch::channel(false);
    let (tx, _rx) = crate::video_queue::channel(8, Default::default(), Default::default());
    let _ = tokio::time::timeout(
        std::time::Duration::from_millis(200),
        manager.stream_frames(tx.into(), settings_rx, display_rx, shutdown_rx),
    )
    .await;
}
#[tokio::test]
async fn t018_waits_past_stale_none_until_stream_dimensions_arrive() {
    let manager = test_manager();
    manager.helper.stream_tx.send(None).unwrap();
    assert!(
        tokio::time::timeout(
            std::time::Duration::from_millis(20),
            manager.helper.wait_stream_size(&manager.config)
        )
        .await
        .is_err(),
        "a stale None is not a negotiated mode"
    );
    let send = async {
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        manager.helper.stream_tx.send(Some((1280, 720))).unwrap();
    };
    let (result, _) = tokio::join!(
        tokio::time::timeout(
            std::time::Duration::from_millis(100),
            manager.helper.wait_stream_size(&manager.config)
        ),
        send
    );
    assert!(result.is_ok());
    assert_eq!(manager.active_mode(), (1280, 720));
}
#[tokio::test]
async fn t019_encoder_setup_failure_preserves_live_helper() {
    let mut manager = test_manager();
    let (child, _output) = fake_helper().await;
    let pid = child.id();
    manager.helper.child = Some(child);
    manager.config.encoder = "invalid-encoder".into();
    assert!(manager.start_session_encoder().await.is_err());
    assert_eq!(manager.helper.child.as_ref().and_then(Child::id), pid);
    assert!(manager
        .helper
        .child
        .as_mut()
        .unwrap()
        .try_wait()
        .unwrap()
        .is_none());
    manager.shutdown().await;
}
#[tokio::test]
async fn t020_encoder_records_the_dimensions_passed_to_its_process() {
    let mut manager = test_manager();
    manager.helper.stream_tx.send(Some((1280, 720))).unwrap();
    let stream_tx = manager.helper.stream_tx.clone();
    let scope = manager.encoder.begin_generation().unwrap();
    let used = manager
        .encoder
        .start_with(
            &manager.config,
            manager.active_mode(),
            true,
            scope,
            |command| {
                let args: Vec<_> = command.as_std().get_args().collect();
                assert!(args.windows(2).any(|pair| pair == ["-s", "1280x720"]));
                // A helper announcement races with spawning the encoder.
                stream_tx.send(Some((1920, 1080))).unwrap();
                Ok(fake_encoder("5"))
            },
        )
        .unwrap();
    manager.shutdown().await;
    assert_eq!(used, (1280, 720));
}
#[tokio::test]
async fn t054_vaapi_uses_the_configured_render_node() {
    let mut manager = test_manager();
    manager.config.encoder = "h264_vaapi".into();
    manager.config.vaapi_device = "/dev/dri/renderD129".into();
    let mut args = Vec::new();
    let scope = manager.encoder.begin_generation().unwrap();
    manager
        .encoder
        .start_with(
            &manager.config,
            manager.active_mode(),
            true,
            scope,
            |command| {
                args = command
                    .as_std()
                    .get_args()
                    .map(|a| a.to_string_lossy().into_owned())
                    .collect();
                Ok(fake_encoder("5"))
            },
        )
        .unwrap();
    manager.shutdown().await;
    assert!(args
        .windows(2)
        .any(|p| p == ["-vaapi_device", "/dev/dri/renderD129"]));
}
#[tokio::test]
async fn t055_hevc_vaapi_supports_eight_and_ten_bit_output() {
    for ten_bit in [false, true] {
        let mut manager = test_manager();
        manager.config.encoder = "hevc_vaapi".into();
        manager.config.ten_bit = ten_bit;
        let mut args = Vec::new();
        let scope = manager.encoder.begin_generation().unwrap();
        let result = manager.encoder.start_with(
            &manager.config,
            manager.active_mode(),
            true,
            scope,
            |command| {
                args = command
                    .as_std()
                    .get_args()
                    .map(|a| a.to_string_lossy().into_owned())
                    .collect();
                Ok(fake_encoder("5"))
            },
        );
        manager.shutdown().await;
        result.unwrap();
        assert!(args.windows(2).any(|p| p == ["-c:v", "hevc_vaapi"]));
        assert!(args.windows(2).any(|p| p == ["-f", "tee"]));
        assert_eq!(
            args.last().map(String::as_str),
            Some(blent_config::encoding::TEE_OUTPUT)
        );
        let filters: Vec<_> = args
            .windows(2)
            .filter(|p| p[0] == "-vf")
            .map(|p| p[1].as_str())
            .collect();
        let format = if ten_bit { "p010le" } else { "nv12" };
        let timing = crate::ffmpeg_args::CAPTURE_TIMING;
        assert_eq!(filters, [format!("{timing},format={format},hwupload")]);
    }
}
#[tokio::test]
async fn t021_helper_exit_restarts_session_while_encoder_is_still_alive() {
    let mut manager = test_manager();
    manager.helper.stream_tx.send(Some((1280, 720))).unwrap();
    manager.helper.child = Some(fake_encoder("0.02"));
    manager.encoder.child = Some(fake_encoder("5"));
    drive_session(&mut manager, true, false).await;
    let restarted = manager.encoder.child.is_none();
    manager.shutdown().await;
    assert!(
        restarted,
        "a dead helper must end the session before the encoder exits"
    );
}
#[tokio::test]
async fn t022_helper_disconnects_cleanly_on_display_off_mode_change_and_crash() {
    for (display, change_mode) in [(false, false), (false, true), (true, false)] {
        let mut manager = test_manager();
        let (child, mut output) = fake_helper().await;
        manager.helper.child = Some(child);
        manager.helper.stream_tx.send(Some((1280, 720))).unwrap();
        if display {
            manager.encoder.child = Some(fake_encoder("0.02"));
        }
        drive_session(&mut manager, display, change_mode).await;
        manager.shutdown().await;
        let mut messages = String::new();
        output.read_to_string(&mut messages).await.unwrap();
        assert_eq!(
            messages, "stopped\n",
            "display={display}, change_mode={change_mode}"
        );
    }
}

#[test]
fn t432_capability_metadata_restarts_only_when_effective_stream_changes() {
    let mut manager = test_manager();
    manager.config.encoder = CaptureConfig::default().encoder;
    let mut settings = manager_settings(&manager);
    settings.decoders = Some(crate::media::DecoderCapabilities {
        protocol: 2,
        scope: settings.decoder_scope(),
        width: settings.geometry.width,
        height: settings.geometry.height,
        fps: settings.geometry.fps,
        codecs: vec!["h264".into()],
        hardware: vec![],
        ..Default::default()
    });
    assert!(!manager.stream_settings_changed(&settings));
    settings.encoder = "libvpx-vp9".into();
    assert!(manager.stream_settings_changed(&settings));
}

#[test]
fn t436_capture_fixtures_survive_shared_umask() {
    let mut failures = Vec::new();
    for name in [
        "capture::fifo_tests::t226_partial_frame_recovers_without_display_hotplug",
        "capture::card_allocation_tests::t330_daemon_slots_share_free_card_leases_across_restarts",
        "capture::native_path_tests::t348_native_runtime_paths_agree_across_capture_resources",
    ] {
        let output = std::process::Command::new("/bin/sh")
            .args(["-c", "umask 0002; exec \"$@\"", "blent-t436"])
            .arg(std::env::current_exe().unwrap())
            .args(["--exact", name, "--nocapture"])
            .output()
            .unwrap();
        if !output.status.success() {
            failures.push(format!(
                "{name}: {}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            ));
        }
    }
    assert!(failures.is_empty(), "T436: {}", failures.join("\n"));
}

#[cfg(not(feature = "inproc-encoder"))]
#[test]
fn t612_budget_restarts_only_encoder_and_expires_with_geometry_or_peer() {
    let manager = test_manager();
    let mut selected = manager_settings(&manager);
    selected.encoder = "auto".into();
    let before = selected.clone();
    selected.selection = Some(crate::selection::Selected {
        workers: 2,
        key: selected.selection_key(),
        encoder: manager.config.encoder.clone(),
        reason: "T612 worker trial".into(),
        verified: false,
        calibrating: false,
        decoder: None,
    });
    assert_eq!(selected.selected_workers(), 2);
    assert!(!selected.same_stream(&before));
    assert!(!manager.helper_settings_changed(&manager.projected_stream(&selected)));
    assert!(manager.stream_settings_changed(&selected));
    let mut resized = selected.clone();
    resized.geometry.width += 2;
    assert_eq!(resized.selected_workers(), 0);
    selected.clear_decoders();
    assert_eq!(selected.selected_workers(), 0);
}

#[test]
fn t612_capture_budget_prefers_manual_and_falls_back_to_one() {
    let mut config = CaptureConfig::default();
    assert_eq!(config.worker_count(), 1);
    config.selected_workers = 2;
    assert_eq!(config.worker_count(), 2);
    config.encoder_workers = 7;
    assert_eq!(config.worker_count(), 7);
}

#[test]
fn t1027_capture_manager_retains_only_the_original_read_only_activity_view() {
    let mut manager = test_manager();
    assert!(manager.activity.is_none());
    let (published, view) = watch::channel(blent_config::host_activity::Publication::Pending);
    manager.bind_activity(Some(view.clone()));
    assert!(manager.activity.as_ref().unwrap().same_channel(&view));
    published.send_replace(blent_config::host_activity::Publication::Failed);
    assert_eq!(
        *manager.activity.as_ref().unwrap().borrow(),
        blent_config::host_activity::Publication::Failed
    );
    manager.bind_activity(None);
    assert!(manager.activity.is_none());
}

#[tokio::test]
async fn t2180_geometry_change_settles_the_original_helper_before_applying_the_new_mode() {
    if crate::test_logging::isolated("capture::tests::t2180_geometry_change_settles_the_original_helper_before_applying_the_new_mode") {
        return;
    }
    let mut manager = test_manager();
    let mut run = super::ownership_tests::restart_run(&manager);
    let mut settings = manager_settings(&manager);
    settings.geometry.width += 2;
    settings.quality += 1;
    let (_settings, receiver) = watch::channel(settings.clone());
    run.settings_rx = receiver;
    let (child, mut messages) = fake_helper().await;
    manager.helper.child = Some(child);

    manager.apply_stream_settings(&mut run).await;
    let mut stopped = String::new();
    messages.read_to_string(&mut stopped).await.unwrap();
    assert_eq!(stopped, "stopped\n");
    assert!(!manager.helper.is_running());
    assert!(crate::test_logging::text().contains("Capture helper configuration change"));
    assert_eq!(manager.config.geometry.width, settings.geometry.width);
    assert_eq!(manager.config.quality, settings.quality);
    assert!(!manager.stream_settings_changed(&settings));
    manager.shutdown().await;
}

#[cfg(not(feature = "inproc-encoder"))]
#[test]
fn t2803_auto_disconnect_keeps_verified_avc_until_fresh_selection() {
    let mut m = test_manager();
    let mut s = manager_settings(&m);
    s.encoder = "auto".into();
    s.geometry.width = 640;
    s.geometry.height = 480;
    s.geometry.fps = 60;
    s.decoder_epoch = 7;
    s.decoders = Some(
        serde_json::from_str(include_str!(
            "../../../testdata/decoder-capabilities-v2.json"
        ))
        .unwrap(),
    );
    let stream = blent_config::negotiation::StreamProfile {
        codec: "h264".into(),
        format: blent_config::negotiation::Profile {
            profile: "baseline".into(),
            level: 31,
            depth: 8,
        },
    };
    let choice = s.decoders.as_ref().unwrap().choose(&stream, true).unwrap();
    let selected = crate::selection::Selected {
        workers: 1,
        key: s.selection_key(),
        encoder: "libx264".into(),
        reason: "verified".into(),
        verified: true,
        calibrating: false,
        decoder: Some(choice.clone()),
    };
    s.selection = Some(selected.clone());
    m.config.apply_stream_key(&s.stream_key());
    let evidence = m.latency.encoder_started_with_budget(
        "libx264",
        selected.key.format,
        Some(choice.clone()),
        1,
        None,
    );
    for seq in 0..3 {
        m.latency.on_encoded_for(seq, &evidence);
        m.latency.on_rendered_from(seq, 0, Some(&choice.receipt()));
    }
    assert!(!m.stream_settings_changed(&s));
    let mut caps = s.decoders.clone().unwrap();
    s.clear_decoders();
    assert!(s.decoder_choice().is_none());
    assert!(
        !m.stream_settings_changed(&s),
        "T2803 disconnect restarted verified AVC"
    );
    s.clear_decoders();
    caps.scope = s.decoder_scope();
    s.decoders = Some(caps);
    assert!(!m.stream_settings_changed(&s));
    let mut changed = s.clone();
    changed.decoders.as_mut().unwrap().details.clear();
    assert!(m.stream_settings_changed(&changed));
    for edit in [
        (|s: &mut EncoderSettings| s.geometry.width_mm += 1) as fn(&mut EncoderSettings),
        |s| s.bitrate += 1,
        |s| s.quality += 1,
        |s| s.decoder_epoch = u64::MAX,
        |s| s.encoder = "libx264".into(),
        |s| s.geometry_ready = false,
    ] {
        let mut changed = s.clone();
        edit(&mut changed);
        assert!(m.stream_settings_changed(&changed));
    }
    s.selection = Some(crate::selection::Selected {
        key: s.selection_key(),
        verified: false,
        calibrating: true,
        ..selected
    });
    assert!(!m.stream_settings_changed(&s));
    s.selection.as_mut().unwrap().workers = 2;
    assert!(m.stream_settings_changed(&s));
}
