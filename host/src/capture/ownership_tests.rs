//! T429: capture cleanup must never unlink another manager's live FIFO.
use super::*;
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};

pub(super) fn isolated(name: &str) -> bool {
    if std::env::var_os("BLENT_T429_RUNTIME").is_none() {
        let root = tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", name, "--nocapture"])
            .env("BLENT_T429_RUNTIME", "1")
            .env("XDG_RUNTIME_DIR", root.path())
            .env("HOME", root.path())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "T429: {}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return true;
    }
    false
}

#[tokio::test]
async fn t429_unstarted_managers_preserve_live_fifo() {
    if isolated("capture::ownership_tests::t429_unstarted_managers_preserve_live_fifo") {
        return;
    }
    let path = fifo_path_for(0).unwrap();
    for explicit_shutdown in [false, true] {
        helper::ensure_fifo(&path).unwrap();
        let original = std::fs::symlink_metadata(&path).unwrap();
        let mut observer = CaptureManager::new(Default::default());
        if explicit_shutdown {
            observer.shutdown().await;
        }
        drop(observer);
        let retained = std::fs::symlink_metadata(&path)
            .expect("T429: an unstarted manager removed another capture's FIFO");
        assert!(retained.file_type().is_fifo());
        assert_eq!(
            (retained.dev(), retained.ino()),
            (original.dev(), original.ino())
        );
    }
}

async fn owner() -> CaptureManager {
    let root = crate::runtime::runtime_dir().unwrap();
    let helper = root.join("helper");
    std::fs::write(
        &helper,
        "#!/bin/sh\necho 'EVDI_CONNECTED card4294967295'\nexec sleep 60\n",
    )
    .unwrap();
    std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut manager = CaptureManager::new(CaptureConfig {
        encoder: "libx264".into(),
        helper_path: helper,
        edid_path: Some(root.join("unused.edid")),
        ..Default::default()
    });
    manager.start_helper().await.unwrap();
    manager
}

// T499 investigation: ensure_fifo already creates a distinct inode. Preserve
// that behavior across repeated helper starts; no production fix was needed.
#[tokio::test]
async fn t499_helper_restart_keeps_its_new_fifo() {
    use std::os::unix::fs::OpenOptionsExt;
    if isolated("capture::ownership_tests::t499_helper_restart_keeps_its_new_fifo") {
        return;
    }
    let path = fifo_path_for(0).unwrap();
    let mut manager = owner().await;
    for _ in 0..3 {
        let pin = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_PATH)
            .open(&path)
            .unwrap();
        manager.helper.terminate().await;
        manager.start_helper().await.unwrap();
        let current = std::fs::symlink_metadata(&path)
            .expect("T499: previous ownership unlinked the restarted helper's FIFO");
        assert!(current.file_type().is_fifo());
        assert_ne!(current.ino(), pin.metadata().unwrap().ino());
    }
    manager.shutdown().await;
    assert!(!path.exists());
}

#[tokio::test]
async fn t429_retired_owner_preserves_replacement_paths() {
    use std::os::unix::fs::{symlink, OpenOptionsExt};
    if isolated("capture::ownership_tests::t429_retired_owner_preserves_replacement_paths") {
        return;
    }
    let path = fifo_path_for(0).unwrap();
    for kind in 0..3 {
        let mut manager = owner().await;
        let pin = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_PATH)
            .open(&path)
            .unwrap();
        std::fs::remove_file(&path).unwrap();
        match kind {
            0 => helper::ensure_fifo(&path).unwrap(),
            1 => std::fs::write(&path, "replacement").unwrap(),
            _ => symlink("unrelated-target", &path).unwrap(),
        }
        let replacement = std::fs::symlink_metadata(&path).unwrap();
        manager.shutdown().await;
        drop(manager);
        let retained = std::fs::symlink_metadata(&path)
            .expect("T429: retired manager removed a replacement path");
        assert_eq!(
            (retained.dev(), retained.ino()),
            (replacement.dev(), replacement.ino())
        );
        drop(pin);
    }
}

#[tokio::test]
async fn t429_shutdown_releases_fifo_ownership_once() {
    if isolated("capture::ownership_tests::t429_shutdown_releases_fifo_ownership_once") {
        return;
    }
    let path = fifo_path_for(0).unwrap();
    let mut manager = owner().await;
    manager.shutdown().await;
    assert!(!path.exists(), "T429: owned FIFO was not cleaned up");
    helper::ensure_fifo(&path).unwrap();
    drop(manager);
    assert!(
        path.exists(),
        "T429: Drop removed the next owner's FIFO after shutdown"
    );
}

#[test]
fn t429_ownership_does_not_hold_fifo_endpoints_open() {
    use std::{io::Read, os::unix::fs::OpenOptionsExt};
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("frames");
    let owned = fifo::Owned::create(&path).unwrap();
    let error = std::fs::OpenOptions::new()
        .write(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(&path)
        .expect_err("T429: ownership must not count as a FIFO reader");
    assert_eq!(error.raw_os_error(), Some(libc::ENXIO));
    let mut reader = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(&path)
        .unwrap();
    assert_eq!(
        reader.read(&mut [0u8; 1]).unwrap(),
        0,
        "T429: ownership must not count as a FIFO writer or hide EOF"
    );
    drop(owned);
    assert!(!path.exists(), "T429: owned FIFO leaked on Drop");
}

pub(super) fn restart_run(manager: &CaptureManager) -> CaptureRun {
    let config = &manager.config;
    let settings = EncoderSettings {
        encoder: config.encoder.clone(),
        geometry: config.geometry,
        bitrate: config.bitrate,
        quality: config.quality,
        geometry_ready: true,
        decoders: None,
        decoder_epoch: 0,
        selection: None,
    };
    CaptureRun {
        settings_rx: watch::channel(settings).1,
        display_rx: watch::channel(true).1,
        shutdown_rx: watch::channel(false).1,
        mode_rx: manager.helper.mode_rx.clone(),
        stream_rx: manager.helper.stream_rx.clone(),
        fifo_reset_rx: manager.helper.fifo_reset_rx.clone(),
        retry: blent_config::backoff::Backoff::new(
            std::time::Duration::ZERO,
            std::time::Duration::from_secs(30),
        )
        .unwrap(),
        explained_evdi: false,
        pipeline_started_at: Instant::now(),
        encoder_mode: Some((1280, 800)),
    }
}

#[tokio::test]
async fn t814_capture_replacement_requires_confirmed_retirement() {
    let pool = blent_config::retirement::Pool::new(1).unwrap();
    for encoder in [false, true] {
        let mut manager = CaptureManager::new(Default::default());
        let slot = pool.reserve().unwrap();
        let ticket = slot.completion();
        let pending = if encoder {
            &mut manager.encoder.pending
        } else {
            &mut manager.helper.pending
        };
        *pending = Some(ticket.clone());
        if encoder {
            assert!(manager
                .start_session_encoder()
                .await
                .unwrap_err()
                .to_string()
                .contains("still retiring"));
        } else {
            assert!(manager
                .start_helper()
                .await
                .unwrap_err()
                .to_string()
                .contains("still retiring"));
        }
        let mut run = restart_run(&manager);
        let changes = SessionChanges {
            settings_changed: false,
            mode_changed: false,
            fifo_reset: false,
        };
        assert!(manager
            .finish_encoder_session(changes, &mut run)
            .await
            .is_err());
        assert_eq!(run.encoder_mode, Some((1280, 800)));
        drop(slot);
        assert!(ticket.is_complete());
        super::process::ensure_retired(&Some(ticket)).unwrap();
    }
    super::process::ensure_retired(&None).unwrap();
}

#[tokio::test]
async fn t814_synchronous_stop_retains_process_tickets_and_fifo_ownership() {
    if isolated("capture::ownership_tests::t814_synchronous_stop_retains_process_tickets_and_fifo_ownership") {
        return;
    }
    let mut manager = owner().await;
    let path = fifo_path_for(0).unwrap();
    let helper_pid = manager.helper.child.as_ref().unwrap().id().unwrap();
    manager.encoder.child = Some(
        blent_config::commands::OwnedChild::spawn(tokio::process::Command::new("sleep").arg("60"))
            .unwrap(),
    );
    let encoder_pid = manager.encoder.child.as_ref().unwrap().id().unwrap();
    manager.stop();
    assert!(manager.helper.child.is_none() && manager.encoder.child.is_none());
    assert!(
        path.exists(),
        "T814: stop discarded the manager's FIFO ownership"
    );
    let helper = manager.helper.pending.clone().unwrap();
    let encoder = manager.encoder.pending.clone().unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        while !helper.is_complete() || !encoder.is_complete() {
            tokio::time::sleep(std::time::Duration::from_millis(1)).await;
        }
    })
    .await
    .unwrap();
    for pid in [helper_pid, encoder_pid] {
        assert!(!std::path::Path::new(&format!("/proc/{pid}")).exists());
    }
    drop(manager);
    assert!(!path.exists());
}

#[tokio::test]
async fn t498_encoder_restart_retires_reader_and_queued_frame_suffix() {
    use std::{
        io::{Read, Write},
        os::unix::fs::OpenOptionsExt,
    };
    for cause in 0..3 {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("frames");
        let mut manager = CaptureManager::new(Default::default());
        manager.helper.fifo = Some(fifo::Owned::create(&path).unwrap());
        // Keep both old endpoints alive so unread bytes cannot disappear by luck.
        let mut old = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&path)
            .unwrap();
        old.write_all(&[128; 4096]).unwrap();
        let old_inode = old.metadata().unwrap().ino();
        let child = blent_config::commands::OwnedChild::spawn(
            tokio::process::Command::new("sleep")
                .arg("60")
                .kill_on_drop(true),
        )
        .unwrap();
        let pid = child.id().unwrap();
        manager.encoder.child = Some(child);
        let mut run = restart_run(&manager);
        let _ = manager
            .finish_encoder_session(
                SessionChanges {
                    settings_changed: cause == 0,
                    mode_changed: cause == 1,
                    fifo_reset: cause == 2,
                },
                &mut run,
            )
            .await;
        let mut fresh = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&path)
            .unwrap();
        assert_ne!(
            old_inode,
            fresh.metadata().unwrap().ino(),
            "T498: a new encoder could consume a retired frame suffix"
        );
        assert_eq!(fresh.read(&mut [0; 4096]).unwrap(), 0);
        assert!(
            !std::path::Path::new(&format!("/proc/{pid}")).exists(),
            "T498: old encoder must be reaped before a new reader starts"
        );
        assert_eq!(run.encoder_mode, None);
        manager.shutdown().await;
    }
}

#[tokio::test]
async fn t727_live_encoder_updates_cannot_escape_the_selected_gpu_policy() {
    for policy in [
        blent_config::gpu::Policy::Software,
        blent_config::gpu::Policy::Pinned(blent_config::encoding::Backend::Vaapi),
    ] {
        let mut manager = CaptureManager::new(CaptureConfig {
            encoder: "libx264".into(),
            gpu_policy: policy,
            ..Default::default()
        });
        let mut run = restart_run(&manager);
        let mut settings = run.settings_rx.borrow().clone();
        settings.encoder = "h264_nvenc".into();
        assert!(
            !manager.helper_settings_changed(&manager.projected_stream(&settings)),
            "T727 rejected GPU request changed raw transport"
        );
        assert!(
            !manager.stream_settings_changed(&settings),
            "T727 rejected GPU request escaped software fallback"
        );
        run.settings_rx = watch::channel(settings).1;
        manager.apply_stream_settings(&mut run).await;
        assert_eq!(manager.config.encoder, "libx264");
    }
}

async fn t1685_reader(
    failure: bool,
    idle: Option<blent_config::retirement::Completion>,
) -> encoding::EncoderTask {
    let handle = blent::owned_task::Task::spawn(async move {
        anyhow::ensure!(!failure, "T1685 encoder output failure");
        Ok(())
    })
    .unwrap();
    while !handle.is_finished() {
        tokio::task::yield_now().await;
    }
    encoding::EncoderTask::new(handle, idle)
}

#[tokio::test]
async fn t1685_completed_reader_retires_in_both_ready_branch_orders() {
    for failure in [false, true] {
        for joined in [false, true] {
            let mut manager = CaptureManager::new(Default::default());
            let mut reader = t1685_reader(failure, None).await;
            if joined {
                reader.join().await;
            }
            manager
                .finish_session_reader(&mut reader)
                .await
                .unwrap_or_else(|error| {
                    panic!("T1685 joined={joined}, failure={failure}: {error}")
                });
        }
    }
}

#[tokio::test]
async fn t1685_deliberate_cancellation_retires_the_reader() {
    let mut manager = CaptureManager::new(Default::default());
    let handle = blent::owned_task::Task::spawn(std::future::pending()).unwrap();
    let mut reader = encoding::EncoderTask::new(handle, None);
    manager.finish_session_reader(&mut reader).await.unwrap();
    assert!(reader.handle.is_joined());
}

#[tokio::test(start_paused = true)]
async fn t1685_session_reader_waits_for_original_retirement() {
    let pool = blent_config::retirement::Pool::new(1).unwrap();
    let original = pool.reserve().unwrap();
    let completion = original.completion();
    let mut reader = t1685_reader(true, Some(completion.clone())).await;
    reader.join().await;
    let mut manager = CaptureManager::new(Default::default());
    assert!(
        tokio::time::timeout(
            std::time::Duration::from_millis(10),
            manager.finish_session_reader(&mut reader)
        )
        .await
        .is_err(),
        "T1685 reader retired before its original idle work"
    );
    assert!(!completion.is_complete());
    drop(original);
    manager.finish_session_reader(&mut reader).await.unwrap();
    manager.finish_session_reader(&mut reader).await.unwrap();
}

#[tokio::test]
async fn t2818_closed_demand_cannot_publish_layout() {
    if isolated("capture::ownership_tests::t2818_closed_demand_cannot_publish_layout") {
        return;
    }
    let mut manager = owner().await;
    let mut run = restart_run(&manager);
    assert!(!manager.prepare_capture_pipeline(&mut run).await);
    let (_settings, settings_rx) = watch::channel(run.settings_rx.borrow().clone());
    run.settings_rx = settings_rx;
    assert!(!manager.prepare_capture_pipeline(&mut run).await);
    assert!(manager.layout.is_none());
    manager.shutdown().await;
}
