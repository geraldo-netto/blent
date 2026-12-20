#[tokio::test]
async fn t2136_invalid_home_rejects_pid_status() {
    if std::env::var_os("BLENT_T2136_STATUS_CHILD").is_some() {
        assert!(
            super::show_status().await.is_err(),
            "T2136 invalid PID directory accepted"
        );
        return;
    }
    let root = tempfile::tempdir().unwrap();
    for home in ["", "relative"] {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "cli_tests::t2136_invalid_home_rejects_pid_status",
            ])
            .current_dir(root.path())
            .env("HOME", home)
            .env("BLENT_T2136_STATUS_CHILD", "1")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
    }
}

#[test]
fn t250_activity_and_token_targets_use_fork_package_and_original_classes() {
    let with_token = super::app_launch_command(Some(&"a".repeat(64)));
    assert!(with_token.contains("io.github.geraldo_netto.blent/com.blent.TokenActivity"));
    assert!(super::app_launch_command(None)
        .contains("io.github.geraldo_netto.blent/com.blent.MainActivity"));
    assert!(super::token_delivery_command(None)
        .contains("io.github.geraldo_netto.blent/com.blent.TokenReceiver"));
}

#[tokio::test]
async fn t250_discovery_requires_the_fork_even_when_upstream_is_installed() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let adb = root.path().join("adb");
    std::fs::write(&adb, r#"#!/bin/sh
if [ "$6" = com.blent ]; then echo package:/upstream/base.apk; exit 0; fi
if [ "$6" = io.github.geraldo_netto.blent ] && [ "$2" = FORK ]; then echo package:/fork/base.apk; exit 0; fi
exit 1
"#).unwrap();
    std::fs::set_permissions(&adb, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(
        super::discovery::installed("UPSTREAM", adb.to_str().unwrap()).await,
        Some(false)
    );
    assert_eq!(
        super::discovery::installed("FORK", adb.to_str().unwrap()).await,
        Some(true)
    );
}

#[test]
fn t321_explicit_cli_low_clock_is_not_silently_repaired() {
    use clap::Parser;
    let cli = super::Cli::parse_from(["blent", "--width", "640", "--height", "480", "--fps", "10"]);
    let config = super::effective_config(&cli, &Default::default());
    assert_eq!(config.fps, 10);
    assert!(
        config.validate().is_err(),
        "T321: invalid explicit mode accepted"
    );
}

#[test]
fn t612_cli_worker_override_preserves_saved_preference() {
    use super::*;
    let saved = config::FileConfig {
        encoder_workers: 64,
        ..Default::default()
    };
    assert_eq!(
        effective_config(&Cli::try_parse_from(["blent"]).unwrap(), &saved).encoder_workers,
        64
    );
    for (value, expected) in [("auto", 0), ("2", 2), ("128", 128)] {
        let cli = Cli::try_parse_from(["blent", "--encoder-workers", value]).unwrap();
        assert_eq!(effective_config(&cli, &saved).encoder_workers, expected);
    }
    assert_eq!(saved.encoder_workers, 64);
}

#[test]
fn t474_cli_overrides_saved_capacity_and_reaches_every_slot() {
    use super::*;
    let saved = config::FileConfig {
        conversion_threads: 64,
        ..Default::default()
    };
    assert_eq!(
        effective_config(&Cli::try_parse_from(["blent"]).unwrap(), &saved).conversion_threads,
        64
    );
    for (value, expected) in [("auto", 0), ("1", 1), ("128", 128)] {
        let cli = Cli::try_parse_from(["blent", "--conversion-threads", value]).unwrap();
        let effective = effective_config(&cli, &saved);
        assert_eq!(effective.conversion_threads, expected);
        let template = capture::CaptureConfig {
            conversion_threads: effective.conversion_threads,
            ..Default::default()
        };
        for instance in 0..4 {
            assert_eq!(
                slot_capture_config(template.clone(), instance).conversion_threads,
                expected
            );
        }
    }
    assert_eq!(
        saved.conversion_threads, 64,
        "T474: CLI must not persist the override"
    );
}
#[test]
fn t474_conversion_capacity_cli_accepts_auto_and_bounds() {
    use super::*;
    for value in ["auto", "0", "1", "64", "128"] {
        assert!(
            Cli::try_parse_from(["blent", "--conversion-threads", value]).is_ok(),
            "T474: {value}"
        );
    }
    for value in ["129", "-1", "garbage", "4294967296"] {
        assert!(
            Cli::try_parse_from(["blent", "--conversion-threads", value]).is_err(),
            "T474: {value}"
        );
    }
}
// Configuration writers are exercised only in child processes with a private XDG tree.
fn isolated_config_test(name: &str) -> bool {
    if std::env::var_os("BLENT_CONFIG_TEST_CHILD").is_some() {
        return false;
    }
    let dir = tempfile::tempdir().unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture"])
        .env("BLENT_CONFIG_TEST_CHILD", "1")
        .env("XDG_CONFIG_HOME", dir.path())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    true
}

#[tokio::test]
async fn t332_start_rejects_cli_and_saved_invalid_modes_before_resources() {
    use super::*;
    if isolated_config_test(
        "cli_tests::t332_start_rejects_cli_and_saved_invalid_modes_before_resources",
    ) {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    std::env::set_var("XDG_RUNTIME_DIR", dir.path());
    let path = config::config_path().unwrap();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    for saved_fps in [60, 90] {
        std::fs::write(
            &path,
            format!("width = 3840\nheight = 2160\nfps = {saved_fps}\n"),
        )
        .unwrap();
        let mut cli =
            Cli::try_parse_from(["blent", "--helper", "/nonexistent-t332-helper"]).unwrap();
        if saved_fps == 60 {
            cli.fps = Some(90);
        }
        let error = run_daemon(cli, &mut daemon_shutdown::Lifetime::default())
            .await
            .unwrap_err()
            .to_string();
        assert!(error.contains("655.35 MHz"), "T332: {error}");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }
}

#[tokio::test]
async fn t288_start_rejects_cli_and_saved_pen_mode_before_resources() {
    use super::*;
    if isolated_config_test("cli_tests::t288_start_rejects_cli_and_saved_pen_mode_before_resources")
    {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    std::env::set_var("XDG_RUNTIME_DIR", dir.path());
    let path = config::config_path().unwrap();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    for saved_mode in [false, true] {
        std::fs::write(
            &path,
            format!("input_pen = false\npen_only = {saved_mode}\n"),
        )
        .unwrap();
        let mut cli =
            Cli::try_parse_from(["blent", "--helper", "/nonexistent-t288-helper"]).unwrap();
        cli.pen_only = !saved_mode;
        let error = run_daemon(cli, &mut daemon_shutdown::Lifetime::default())
            .await
            .unwrap_err()
            .to_string();
        assert!(error.contains("requires Pen"), "T288: {error}");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }
}

#[cfg(feature = "inproc-encoder")]
#[tokio::test]
async fn t284_start_rejects_vaapi_before_runtime_or_helper_setup() {
    use super::*;
    if isolated_config_test("cli_tests::t284_start_rejects_vaapi_before_runtime_or_helper_setup") {
        return;
    }
    for encoder in ["h264_vaapi", "hevc_vaapi"] {
        for explicit in [false, true] {
            let saved = config::FileConfig {
                encoder: if explicit { "libx264" } else { encoder }.into(),
                ..Default::default()
            };
            blent_config::storage::ConfigStore::default()
                .update(|latest| {
                    *latest = saved.clone();
                    Ok(())
                })
                .unwrap();
            let mut args = vec!["blent", "--helper", "/nonexistent-t284-helper"];
            if explicit {
                args.extend(["--encoder", encoder]);
            }
            let error = run_daemon(
                Cli::try_parse_from(args).unwrap(),
                &mut daemon_shutdown::Lifetime::default(),
            )
            .await
            .unwrap_err();
            assert!(
                error
                    .to_string()
                    .contains("VAAPI is unavailable in this in-process build"),
                "T284: {error:#}"
            );
        }
    }
}

async fn assert_persistence_keeps_runtime_responsive(
    writer: impl std::future::Future<Output = ()> + Send + 'static,
) {
    blent_config::storage::ConfigStore::default()
        .update(|_| Ok(()))
        .unwrap();
    let lock = std::fs::File::open(config::config_path().unwrap().with_extension("lock")).unwrap();
    lock.lock().unwrap();
    let (release, wait) = std::sync::mpsc::channel();
    let holder = std::thread::spawn(move || {
        let _ = wait.recv_timeout(std::time::Duration::from_secs(2));
        drop(lock);
    });
    let started = std::time::Instant::now();
    let task = tokio::spawn(writer);
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    let elapsed = started.elapsed();
    let _ = release.send(());
    holder.join().unwrap();
    task.await.unwrap();
    assert!(
        elapsed < std::time::Duration::from_millis(200),
        "T385: config lock blocked the current-thread runtime for {elapsed:?}"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn t385_mode_persistence_does_not_block_runtime() {
    if isolated_config_test("cli_tests::t385_mode_persistence_does_not_block_runtime") {
        return;
    }
    blent_config::storage::ConfigStore::default()
        .update(|cfg| {
            cfg.input_devices.pen = true;
            Ok(())
        })
        .unwrap();
    let (sender, persistence) = mode_channel(false);
    sender.send(true).unwrap();
    drop(sender);
    assert_persistence_keeps_runtime_responsive(persistence.run()).await;
    assert!(
        blent_config::storage::ConfigStore::default()
            .load()
            .pen_only
    );
}

#[tokio::test(flavor = "current_thread")]
async fn t385_settings_persistence_does_not_block_runtime() {
    if isolated_config_test("cli_tests::t385_settings_persistence_does_not_block_runtime") {
        return;
    }
    let initial = media::EncoderSettings {
        encoder: "h264_nvenc".into(),
        geometry: crate::media::CaptureGeometry {
            fps: 60,
            width: 1920,
            height: 1080,
            width_mm: 310,
            height_mm: 194,
            stream_scale: 1,
        },
        bitrate: 20000,
        quality: 20,
        geometry_ready: false,
        decoders: None,
        decoder_epoch: 0,
        selection: None,
    };
    let (sender, receiver) = watch::channel(initial.clone());
    let cli = Cli::try_parse_from(["blent"]).unwrap();
    let writer = persist_settings(receiver, CliOverrides::new(&cli));
    sender
        .send(media::EncoderSettings {
            geometry: crate::media::CaptureGeometry {
                fps: 30,
                ..initial.geometry
            },
            ..initial
        })
        .unwrap();
    drop(sender);
    assert_persistence_keeps_runtime_responsive(writer).await;
    assert_eq!(blent_config::storage::ConfigStore::default().load().fps, 30);
}

fn persistence_settings(saved: &config::FileConfig) -> media::EncoderSettings {
    media::EncoderSettings {
        encoder: saved.encoder.clone(),
        geometry: crate::media::CaptureGeometry {
            fps: saved.fps,
            width: saved.width,
            height: saved.height,
            width_mm: 310,
            height_mm: 194,
            stream_scale: saved.stream_scale,
        },
        bitrate: saved.bitrate,
        quality: saved.quality,
        geometry_ready: false,
        decoders: None,
        decoder_epoch: 0,
        selection: None,
    }
}

#[tokio::test]
async fn t2489_only_unpublished_user_edits_reach_storage() {
    use blent_config::persistence_contract::{Edit, Transactions};
    use std::sync::{atomic::AtomicBool, Arc, Mutex};
    #[derive(Default, Clone)]
    struct Writes(Arc<Mutex<Vec<(u32, u32)>>>);
    impl Transactions for Writes {
        fn transact(&self, _: &AtomicBool, edit: Edit<'_>) -> anyhow::Result<config::FileConfig> {
            let mut cfg = config::FileConfig::default();
            edit(&mut cfg)?;
            if cfg.width == 1 {
                return Ok(cfg);
            } // Serial queue barrier.
            let mut writes = self.0.lock().unwrap();
            writes.push((cfg.bitrate, cfg.fps));
            anyhow::ensure!(writes.len() != 1, "first edit failed before publication");
            Ok(cfg)
        }
    }

    let writes = Writes::default();
    let worker = SettingsWorker::new(writes.clone()).unwrap();
    let saved = config::FileConfig::default();
    let (tx, rx) = watch::channel(persistence_settings(&saved));
    let cli = Cli::try_parse_from(["blent", "--fps", "30"]).unwrap();
    let writer = persist_settings_with(rx, CliOverrides::new(&cli), worker.writer());
    tokio::pin!(writer);
    for (epoch, count) in [0, 0, 1, 2, 2].into_iter().enumerate() {
        tx.send_modify(|s| {
            s.decoder_epoch = epoch as u64;
            s.geometry.fps = 30;
            if epoch == 2 {
                s.bitrate = saved.bitrate + 1;
            }
        });
        assert!(futures_util::poll!(&mut writer).is_pending());
        worker
            .writer()
            .update(|cfg| {
                cfg.width = 1;
                Ok(())
            })
            .await
            .unwrap();
        assert_eq!(writes.0.lock().unwrap().len(), count, "T2489 epoch {epoch}");
    }
    tx.send_modify(|s| {
        s.decoder_epoch += 1;
        s.decoders = None;
    });
    drop(tx);
    writer.await;
    worker.shutdown().await;
    assert_eq!(
        *writes.0.lock().unwrap(),
        vec![(saved.bitrate + 1, saved.fps); 2]
    );
}

#[tokio::test]
async fn t2490_unconfirmed_sync_does_not_replay_a_published_setting() {
    use blent_config::persistence_contract::{DurabilityUnconfirmed, Edit, Transactions};
    use std::sync::atomic::{AtomicBool, Ordering};
    struct FirstSyncFails {
        store: config::storage::ConfigStore,
        first: AtomicBool,
    }
    impl Transactions for FirstSyncFails {
        fn transact(&self, _: &AtomicBool, edit: Edit<'_>) -> anyhow::Result<config::FileConfig> {
            let committed = self.store.update(edit)?;
            if self.first.swap(false, Ordering::SeqCst) {
                anyhow::bail!(DurabilityUnconfirmed("directory sync fixture".into()));
            }
            Ok(committed)
        }
    }

    let root = tempfile::tempdir().unwrap();
    let store = config::storage::ConfigStore::new(root.path().join("config.toml"));
    let worker = SettingsWorker::new(FirstSyncFails {
        store: store.clone(),
        first: AtomicBool::new(true),
    })
    .unwrap();
    let mut settings = persistence_settings(&store.load());
    let (tx, rx) = watch::channel(settings.clone());
    let cli = Cli::try_parse_from(["blent"]).unwrap();
    let writer = persist_settings_with(rx, CliOverrides::new(&cli), worker.writer());
    tokio::pin!(writer);
    settings.bitrate = 12000;
    tx.send(settings.clone()).unwrap();
    assert!(futures_util::poll!(&mut writer).is_pending());
    // Queue behind the first transaction before another owner changes bitrate.
    assert_eq!(
        worker.writer().update(|_| Ok(())).await.unwrap().bitrate,
        12000
    );
    store
        .update(|cfg| {
            cfg.bitrate = 16000;
            Ok(())
        })
        .unwrap();
    settings.geometry.fps = 30;
    tx.send(settings).unwrap();
    drop(tx);
    writer.await;
    worker.shutdown().await;
    let final_config = store.load();
    assert_eq!(final_config.fps, 30);
    assert_eq!(
        final_config.bitrate, 16000,
        "T2490: replayed a published edit"
    );
}

#[tokio::test]
async fn t297_failed_settings_save_is_retried_on_next_update() {
    if isolated_config_test("cli_tests::t297_failed_settings_save_is_retried_on_next_update") {
        return;
    }
    let saved = config::FileConfig::default();
    blent_config::storage::ConfigStore::default()
        .update(|latest| {
            *latest = saved.clone();
            Ok(())
        })
        .unwrap();
    let initial = persistence_settings(&saved);
    let (sender, receiver) = watch::channel(initial.clone());
    let cli = Cli::try_parse_from(["blent"]).unwrap();
    let worker = SettingsWorker::new(config::storage::ConfigStore::default()).unwrap();
    let writer = persist_settings_with(receiver, CliOverrides::new(&cli), worker.writer());
    tokio::pin!(writer);
    std::fs::write(config::config_path().unwrap(), "invalid = [").unwrap();
    let unsaved = media::EncoderSettings {
        bitrate: 12000,
        ..initial
    };
    sender.send(unsaved.clone()).unwrap();
    assert!(futures_util::poll!(&mut writer).is_pending());
    // T385: prove the first transaction actually failed before repairing
    // the file; polling an asynchronous writer alone cannot establish it.
    let barrier = worker
        .writer()
        .update(|_| panic!("malformed TOML admitted an edit"))
        .await;
    assert!(barrier.is_err());
    assert_eq!(
        std::fs::read_to_string(config::config_path().unwrap()).unwrap(),
        "invalid = ["
    );
    // The test models an external repair of deliberately malformed TOML.
    let repaired = config::FileConfig {
        position: "left".into(),
        ..saved.clone()
    };
    std::fs::write(
        config::config_path().unwrap(),
        toml::to_string(&repaired).unwrap(),
    )
    .unwrap();
    sender
        .send(media::EncoderSettings {
            geometry: crate::media::CaptureGeometry {
                fps: 30,
                ..unsaved.geometry
            },
            ..unsaved
        })
        .unwrap();
    drop(sender);
    writer.await;
    worker.shutdown().await;
    assert_eq!(
        blent_config::storage::ConfigStore::default().load(),
        config::FileConfig {
            bitrate: 12000,
            fps: 30,
            position: "left".into(),
            ..saved
        },
        "T297: later saves must include earlier unsaved changes"
    );
}

#[tokio::test]
async fn t296_mode_changes_before_writer_start_are_persisted() {
    if isolated_config_test("cli_tests::t296_mode_changes_before_writer_start_are_persisted") {
        return;
    }
    for (saved, initial, changes, expected) in [
        (false, false, &[true][..], true),
        (true, true, &[false][..], false),
        (false, true, &[][..], false), // unchanged temporary --pen-only
        (false, true, &[false, true][..], true), // deliberate round trip
    ] {
        blent_config::storage::ConfigStore::default()
            .update(|latest| {
                latest.input_devices.pen = true;
                latest.pen_only = saved;
                Ok(())
            })
            .unwrap();
        let (sender, persistence) = mode_channel(initial);
        let input_observer = sender.subscribe();
        // Model messages arriving after the control handlers start, before
        // the persistence task is launched. No daemon or devices are opened.
        for &value in changes {
            sender.send(value).unwrap();
        }
        drop(input_observer);
        drop(sender);
        persistence.run().await;
        assert_eq!(
            blent_config::storage::ConfigStore::default()
                .load()
                .pen_only,
            expected,
            "T296: mode changes {changes:?} from {initial} with saved {saved}"
        );
    }
}

#[tokio::test]
async fn t292_queued_first_settings_update_is_persisted() {
    if isolated_config_test("cli_tests::t292_queued_first_settings_update_is_persisted") {
        return;
    }
    let saved = config::FileConfig {
        encoder: "libx264".into(),
        input_devices: blent_config::InputDevices {
            pen: true,
            ..Default::default()
        },
        ..Default::default()
    };
    blent_config::storage::ConfigStore::default()
        .update(|latest| {
            *latest = saved.clone();
            Ok(())
        })
        .unwrap();
    let initial = media::EncoderSettings {
        encoder: "h264_vaapi".into(),
        geometry: crate::media::CaptureGeometry {
            fps: 60,
            width: 1920,
            height: 1080,
            width_mm: 310,
            height_mm: 194,
            stream_scale: 1,
        },
        bitrate: 20000,
        quality: 20,
        geometry_ready: false,
        decoders: None,
        decoder_epoch: 0,
        selection: None,
    };
    let (tx, rx) = watch::channel(initial.clone());
    let cli = Cli::try_parse_from(["blent", "--encoder", "h264_vaapi"]).unwrap();
    let persist = persist_settings(rx, CliOverrides::new(&cli));
    // A GUI edit to an unrelated field must also survive the delayed writer.
    blent_config::storage::ConfigStore::default()
        .update(|cfg| {
            cfg.pen_only = true;
            Ok(())
        })
        .unwrap();
    tx.send(media::EncoderSettings {
        encoder: "h264_nvenc".into(),
        geometry: crate::media::CaptureGeometry {
            fps: 30,
            width: 2560,
            height: 1600,
            stream_scale: 2,
            ..initial.geometry
        },
        bitrate: 12000,
        quality: 25,
        geometry_ready: true,
        decoders: None,
        decoder_epoch: 0,
        selection: None,
        ..initial
    })
    .unwrap();
    drop(tx);
    persist.await;
    let expected = config::FileConfig {
        fps: 30,
        bitrate: 12000,
        width: 2560,
        height: 1600,
        quality: 25,
        stream_scale: 2,
        pen_only: true,
        ..saved
    };
    assert_eq!(
        blent_config::storage::ConfigStore::default().load(),
        expected,
        "T292: a queued first update must not become the persistence baseline"
    );
}

#[test]
fn t200_runtime_persistence_preserves_cli_and_unchanged_fields() {
    let cli = Cli::try_parse_from(["blent", "--encoder", "h264_vaapi", "--width", "1280"]).unwrap();
    let overrides = CliOverrides::new(&cli);
    let previous = media::EncoderSettings {
        encoder: "h264_vaapi".into(),
        geometry: crate::media::CaptureGeometry {
            fps: 90,
            width: 1280,
            height: 1080,
            width_mm: 310,
            height_mm: 194,
            stream_scale: 1,
        },
        bitrate: 10000,
        quality: 20,
        geometry_ready: true,
        decoders: None,
        decoder_epoch: 0,
        selection: None,
    };
    let changed = media::EncoderSettings {
        encoder: "h264_nvenc".into(),
        bitrate: 12000,
        geometry: crate::media::CaptureGeometry {
            width: 2560,
            height: 1200,
            stream_scale: 2,
            ..previous.geometry
        },
        quality: 25,
        ..previous.clone()
    };
    let saved = config::FileConfig {
        encoder: "libx264".into(),
        width: 1920,
        fps: 60,
        pen_only: true,
        ..Default::default()
    };
    let mut updated = saved.clone();
    overrides
        .preferences(&changed)
        .changes(&overrides.preferences(&previous))
        .apply(&mut updated);
    assert_eq!(
        (updated.encoder.as_str(), updated.width, updated.fps),
        ("libx264", 1920, 60)
    );
    assert_eq!(
        (
            updated.bitrate,
            updated.height,
            updated.quality,
            updated.stream_scale
        ),
        (12000, 1200, 25, 2)
    );
    assert!(updated.pen_only);

    let mut unchanged = saved.clone();
    overrides
        .preferences(&changed)
        .changes(&overrides.preferences(&changed))
        .apply(&mut unchanged);
    assert_eq!(
        unchanged, saved,
        "unchanged stream fields must not overwrite newer disk settings"
    );
}

#[test]
fn t108_t330_extra_slots_do_not_inherit_card_pins() {
    let template = capture::CaptureConfig {
        card: Some(0),
        geometry: crate::media::CaptureGeometry {
            width: 1280,
            ..Default::default()
        },
        ..capture::CaptureConfig::default()
    };
    for instance in 0..4 {
        let config = slot_capture_config(template.clone(), instance);
        assert_eq!(config.instance, instance);
        assert_eq!(
            config.card, None,
            "automatic allocation uses exclusive helper leases"
        );
        assert_eq!(config.geometry.width, template.geometry.width);
    }
    // T108's distinct-card and strict-pin guarantees remain exercised by
    // the C lease tests and the integrated T330 concurrent-helper fixture.
}

#[test]
fn t122_cli_distinguishes_omitted_helper_from_explicit_override() {
    assert!(Cli::try_parse_from(["blent"]).unwrap().helper.is_none());
    assert_eq!(
        Cli::try_parse_from(["blent", "--helper", "/custom/helper"])
            .unwrap()
            .helper,
        Some(PathBuf::from("/custom/helper"))
    );
}

#[test]
fn t122_explicit_missing_helper_cannot_fall_back() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let installed = dir.path().join("installed");
    let explicit = dir.path().join("explicit");
    std::fs::write(&installed, "#!/bin/sh\n").unwrap();
    std::fs::set_permissions(&installed, std::fs::Permissions::from_mode(0o700)).unwrap();
    let candidates = vec![installed.clone()];
    assert!(select_helper(Some(&explicit), &candidates).is_err());
    assert_eq!(select_helper(None, &candidates).unwrap(), installed);
    std::fs::write(&explicit, "#!/bin/sh\n").unwrap();
    std::fs::set_permissions(&explicit, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(
        select_helper(Some(&explicit), &candidates).unwrap(),
        explicit
    );
    assert!(select_helper(Some(dir.path()), &candidates).is_err());
}

#[tokio::test]
async fn t110_extra_token_delivery_is_targeted_and_rate_limited() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let adb = dir.path().join("adb");
    std::fs::write(
        &adb,
        "#!/bin/sh\ncat >/dev/null\nprintf '%s\\n' \"$2\" >> \"$0.log\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&adb, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut policies = std::collections::HashMap::from([
        ("tablet-A".into(), RelaunchBackoff::default()),
        ("tablet-B".into(), RelaunchBackoff::default()),
    ]);
    let now = std::time::Instant::now();
    for _ in 0..10 {
        deliver_extra_token(
            "tablet-A",
            Some("deadbeef"),
            &mut policies,
            now,
            adb.to_str().unwrap(),
        )
        .await;
    }
    assert_eq!(
        std::fs::read_to_string(adb.with_extension("log")).unwrap(),
        "tablet-A\n"
    );
    deliver_extra_token(
        "tablet-A",
        None,
        &mut policies,
        now + std::time::Duration::from_secs(5),
        adb.to_str().unwrap(),
    )
    .await;
    deliver_extra_token(
        "tablet-A",
        None,
        &mut policies,
        now + std::time::Duration::from_secs(6),
        adb.to_str().unwrap(),
    )
    .await;
    assert_eq!(
        std::fs::read_to_string(adb.with_extension("log")).unwrap(),
        "tablet-A\ntablet-A\n"
    );
    deliver_extra_token("tablet-B", None, &mut policies, now, adb.to_str().unwrap()).await;
    assert_eq!(
        std::fs::read_to_string(adb.with_extension("log")).unwrap(),
        "tablet-A\ntablet-A\ntablet-B\n"
    );
}

// Inter-device completion order is intentionally independent (T390).
// Keep exact per-device launch counts across every backoff boundary.
fn sorted_launches(path: &std::path::Path) -> String {
    let log = std::fs::read_to_string(path).unwrap_or_default();
    let mut lines: Vec<_> = log.lines().collect();
    lines.sort_unstable();
    lines.into_iter().map(|line| format!("{line}\n")).collect()
}

#[tokio::test]
async fn t143_t445_process_loss_stays_manual_across_retry_boundaries() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let adb = root.path().join("adb");
    std::fs::write(
        &adb,
        r#"#!/bin/sh
if [ "$1" = devices ]; then printf 'List of devices attached\n'; exit 0; fi
if [ "$1" = version ]; then exit 0; fi
if [ "$4" = pidof ]; then
    if [ "$2" = LIVE ] || [ -e "$0.$2.alive" ]; then echo 123; exit 0; fi
    exit 1
fi
cat >/dev/null
printf '%s\n' "$2" >> "$0.log"
[ "$2" != FAILED ]
"#,
    )
    .unwrap();
    std::fs::set_permissions(&adb, std::fs::Permissions::from_mode(0o700)).unwrap();
    let assigned = ["LIVE", "DEAD", "FAILED"].map(String::from);
    let mut policies = std::collections::HashMap::new();
    let now = std::time::Instant::now();
    tick_assigned_apps(
        &assigned,
        true,
        None,
        &mut policies,
        now,
        adb.to_str().unwrap(),
    )
    .await;
    let log = adb.with_extension("log");
    assert_eq!(sorted_launches(&log), "");
    tick_assigned_apps(
        &assigned,
        true,
        None,
        &mut policies,
        now + std::time::Duration::from_secs(1),
        adb.to_str().unwrap(),
    )
    .await;
    assert_eq!(sorted_launches(&log), "");
    tick_assigned_apps(
        &assigned,
        true,
        None,
        &mut policies,
        now + std::time::Duration::from_secs(5),
        adb.to_str().unwrap(),
    )
    .await;
    assert_eq!(sorted_launches(&log), "");
    std::fs::write(adb.with_extension("DEAD.alive"), "").unwrap();
    tick_assigned_apps(
        &assigned,
        true,
        None,
        &mut policies,
        now + std::time::Duration::from_secs(6),
        adb.to_str().unwrap(),
    )
    .await;
    std::fs::remove_file(adb.with_extension("DEAD.alive")).unwrap();
    tick_assigned_apps(
        &assigned,
        true,
        None,
        &mut policies,
        now + std::time::Duration::from_secs(7),
        adb.to_str().unwrap(),
    )
    .await;
    let expected = "";
    assert_eq!(sorted_launches(&log), expected);
    tick_assigned_apps(
        &assigned,
        false,
        None,
        &mut policies,
        now + std::time::Duration::from_secs(1000),
        adb.to_str().unwrap(),
    )
    .await;
    assert_eq!(sorted_launches(&log), expected);
}

// T1661: exercise the current incremental discovery owner, then its selector.
async fn observed_devices(devices: &[String], adb: &str) -> Vec<String> {
    let mut discovery = crate::discovery::Discovery::new(std::time::Duration::ZERO);
    discovery.refresh(devices.to_vec(), adb);
    while !discovery.initial_probes_finished() {
        discovery.next().await;
    }
    let eligible = discovery.eligible();
    discovery.stop().await;
    eligible
}

#[tokio::test]
async fn t142_every_display_slot_requires_the_app() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let adb = root.path().join("adb");
    std::fs::write(&adb, "#!/bin/sh\ncase \"$2\" in TABLET*|192.0.2.1:5555) echo package:/data/app/com.blent/base.apk;; esac\n").unwrap();
    std::fs::set_permissions(&adb, std::fs::Permissions::from_mode(0o700)).unwrap();
    let adb = adb.to_str().unwrap();
    let network = ["PHONE", "192.0.2.1:5555"].map(String::from);
    let eligible = observed_devices(&network, adb).await;
    assert_eq!(
        select_tablet(&eligible, None).as_deref(),
        Some("192.0.2.1:5555")
    );
    assert_eq!(
        select_tablet(&eligible, Some("PHONE")).as_deref(),
        Some("192.0.2.1:5555")
    );
    let devices = ["PHONE", "TABLET_A", "TABLET_B"].map(String::from);
    let eligible = observed_devices(&devices, adb).await;
    let primary = select_tablet(&eligible, None);
    assert_eq!(primary.as_deref(), Some("TABLET_A"));
    assert_eq!(extra_devices(&eligible, primary.as_deref()), ["TABLET_B"]);
    assert_eq!(
        select_tablet(&eligible, Some("TABLET_B")).as_deref(),
        Some("TABLET_B")
    );
    assert_eq!(
        select_tablet(&observed_devices(&["PHONE".into()], adb).await, None),
        None
    );
}

#[tokio::test]
async fn t691_reconnect_rejects_disconnected_as_success() {
    let root = tempfile::tempdir().unwrap();
    let adb = root.path().join("adb");
    wifi_adb_fixture::install(&adb, false);
    let path = root.path().join("config.toml");
    std::fs::write(&path, "wifi_address = \"192.0.2.1:5555\"\n").unwrap();
    assert_eq!(
        WifiReconnect::new(path, adb.to_str().unwrap().into())
            .connect()
            .await,
        None,
        "T691: disconnected must not authorize a network route"
    );
    assert_eq!(
        std::fs::read_to_string(adb.with_extension("log")).unwrap(),
        "devices\nconnect 192.0.2.1:5555\ndevices\ndisconnect 192.0.2.1:5555\ndevices\n"
    );
}

#[tokio::test]
async fn t105_live_wifi_off_and_address_changes_reach_adb() {
    let dir = tempfile::tempdir().unwrap();
    let adb = dir.path().join("adb");
    wifi_adb_fixture::install(&adb, true);
    let path = dir.path().join("config.toml");
    let write = |address| std::fs::write(&path, format!("wifi_address = \"{address}\"\n")).unwrap();
    write("192.0.2.1:5555");
    let reconnect = WifiReconnect::new(path.clone(), adb.to_str().unwrap().into());
    assert_eq!(reconnect.connect().await.as_deref(), Some("192.0.2.1:5555"));
    write("");
    assert_eq!(reconnect.connect().await, None);
    write("192.0.2.2:5555");
    assert_eq!(reconnect.connect().await.as_deref(), Some("192.0.2.2:5555"));
    assert_eq!(
        std::fs::read_to_string(adb.with_extension("log")).unwrap(),
        "devices\nconnect 192.0.2.1:5555\ndevices\nconnect 192.0.2.2:5555\n"
    );
}

#[tokio::test]
async fn t1383_invalid_physical_identities_remain_distinct() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let adb = root.path().join("adb");
    std::fs::write(&adb, "#!/bin/sh\ncat \"$0.bytes\"\n").unwrap();
    std::fs::set_permissions(&adb, std::fs::Permissions::from_mode(0o700)).unwrap();
    let devices = ["USB".into(), "tablet:5555".into()];
    for bytes in [
        vec![0xff],
        vec![0xfe],
        b"a\0b".to_vec(),
        b"a\x1bb".to_vec(),
        vec![b'a'; 1025],
    ] {
        std::fs::write(adb.with_extension("bytes"), bytes).unwrap();
        let mut identities = Default::default();
        assert_eq!(
            unique_devices(&devices, None, &mut identities, adb.to_str().unwrap()).await,
            devices
        );
        assert!(
            identities.is_empty(),
            "T1383: malformed identity became authoritative"
        );
    }
    for bytes in [
        b"tablet\r\n".to_vec(),
        vec![b'a'; 1024],
        "café".as_bytes().to_vec(),
    ] {
        std::fs::write(adb.with_extension("bytes"), bytes).unwrap();
        assert_eq!(
            unique_devices(
                &devices,
                None,
                &mut Default::default(),
                adb.to_str().unwrap()
            )
            .await,
            ["USB"]
        );
    }
}

#[test]
fn t278_network_serial_forms_do_not_claim_usb_transport() {
    for serial in [
        "192.0.2.1:5555",
        "tablet.local:5555",
        "[2001:db8::1]:5555",
        "adb-43081FDAS000ST-XKzA7F._adb-tls-connect._tcp",
        "tablet._adb._tcp.local.",
    ] {
        assert_eq!(transport_of(serial), Transport::Network, "T278: {serial}");
        assert_eq!(transport_of(serial).label(), "Network ADB");
    }
    assert_eq!(transport_of("8002RH1010011900"), Transport::Usb);
    assert_eq!(transport_of("8002RH1010011900").label(), "USB");
}

#[test]
fn t278_usb_replaces_current_mdns_without_guessing_unknown_identities() {
    for network in [
        "adb-TABLET-nonce._adb-tls-connect._tcp",
        "TABLET._adb._tcp.local.",
    ] {
        let identities = std::collections::HashMap::from([
            (network.into(), "same-tablet".into()),
            ("TABLET".into(), "same-tablet".into()),
        ]);
        for devices in [
            vec![network.into(), "TABLET".into()],
            vec!["TABLET".into(), network.into()],
        ] {
            let chosen = select_device_transports(&devices, Some(network), &identities);
            assert_eq!(
                chosen,
                ["TABLET"],
                "T278: wireless transport kept USB priority"
            );
            assert_eq!(
                current_transport(&chosen, Some(network), &identities).as_deref(),
                Some("TABLET")
            );
            assert_eq!(
                select_device_transports(&devices, Some(network), &Default::default()),
                devices,
                "T278: missing physical identity must not merge devices"
            );
        }
    }
}

#[tokio::test]
async fn t106_usb_migration_preserves_physical_tablet_identity() {
    let mut identities = std::collections::HashMap::from([
        ("PHONE".into(), "phone".into()),
        ("TABLET".into(), "tablet".into()),
        ("192.0.2.1:5555".into(), "tablet".into()),
    ]);
    let devices = ["PHONE", "TABLET", "192.0.2.1:5555"].map(String::from);
    let selected =
        unique_devices(&devices, Some("192.0.2.1:5555"), &mut identities, "/unused").await;
    assert_eq!(
        current_transport(&selected, Some("192.0.2.1:5555"), &identities).as_deref(),
        Some("TABLET")
    );
    let without_cable = ["PHONE", "192.0.2.1:5555"].map(String::from);
    let selected = unique_devices(&without_cable, Some("TABLET"), &mut identities, "/unused").await;
    assert_eq!(
        current_transport(&selected, Some("TABLET"), &identities).as_deref(),
        Some("192.0.2.1:5555")
    );
    assert_eq!(
        current_transport(&selected, Some("192.0.2.1:5555"), &identities).as_deref(),
        Some("192.0.2.1:5555")
    );
}

#[tokio::test]
async fn t107_dual_transports_use_one_physical_slot() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let adb = root.path().join("adb");
    std::fs::write(&adb, "#!/bin/sh\ncase \"$2\" in USB_A|192.0.2.1:5555) echo device-A;; USB_B) echo device-B;; esac\n").unwrap();
    std::fs::set_permissions(&adb, std::fs::Permissions::from_mode(0o700)).unwrap();
    let devices = ["USB_A", "USB_B", "192.0.2.1:5555"].map(String::from);
    let mut identities = std::collections::HashMap::new();
    assert_eq!(
        unique_devices(&devices, None, &mut identities, adb.to_str().unwrap()).await,
        ["USB_A", "USB_B"]
    );
    let selected = unique_devices(
        &devices,
        Some("192.0.2.1:5555"),
        &mut identities,
        adb.to_str().unwrap(),
    )
    .await;
    assert_eq!(selected.len(), 2);
    assert!(selected.contains(&"USB_B".into()));
    assert!(selected.contains(&"USB_A".into()) ^ selected.contains(&"192.0.2.1:5555".into()));
    let unknown = ["UNKNOWN_A", "UNKNOWN_B"].map(String::from);
    assert_eq!(
        unique_devices(&unknown, None, &mut identities, adb.to_str().unwrap()).await,
        unknown
    );
}

#[test]
fn t039_host_sends_tokens_only_to_the_protected_activity() {
    let token = "a".repeat(64);
    let cmd = super::app_launch_command(Some(&token));
    assert!(cmd.contains("io.github.geraldo_netto.blent/com.blent.TokenActivity --es token"));
    assert!(!cmd.contains(".MainActivity --es token"));
    assert!(super::app_launch_command(None).contains(".MainActivity"));
}

#[test]
fn t065_dead_flags_are_rejected_instead_of_silently_ignored() {
    use clap::Parser;
    for args in [
        vec!["blent", "start", "--daemon"],
        vec!["blent", "start", "-d"],
        vec!["blent", "--display", "DVI-I-1"],
        vec!["blent", "--auto-vdisplay"],
    ] {
        assert!(
            super::Cli::try_parse_from(args.clone()).is_err(),
            "accepted {args:?}"
        );
    }
}

use super::*;

#[tokio::test]
async fn t305_shutdown_already_requested_is_not_lost() {
    for requested_before_subscribe in [true, false] {
        let (sender, _) = watch::channel(requested_before_subscribe);
        let receiver = sender.subscribe();
        sender.send_replace(true);
        // Subscribe after the request as run_daemon can do during startup.
        let receiver = if requested_before_subscribe {
            sender.subscribe()
        } else {
            receiver
        };
        tokio::time::timeout(
            std::time::Duration::from_millis(100),
            wait_for_shutdown(receiver),
        )
        .await
        .expect("T305: an existing quit request must not need another notification");
    }
}

#[tokio::test]
async fn t305_shutdown_waits_for_true_or_channel_closure() {
    let (sender, receiver) = watch::channel(false);
    let wait = wait_for_shutdown(receiver);
    tokio::pin!(wait);
    assert!(futures_util::poll!(&mut wait).is_pending());
    sender.send_replace(false);
    assert!(futures_util::poll!(&mut wait).is_pending());
    sender.send_replace(true);
    assert!(futures_util::poll!(&mut wait).is_ready());

    let (sender, receiver) = watch::channel(false);
    drop(sender);
    assert!(futures_util::poll!(Box::pin(wait_for_shutdown(receiver))).is_ready());
}

fn t237_process_fixture(root: &std::path::Path) -> std::path::PathBuf {
    let source = root.join("child.c");
    let executable = root.join("blent");
    std::fs::write(&source, "#include <stdio.h>\n#include <unistd.h>\nint main(void) { puts(\"ready\"); fflush(stdout); for (;;) pause(); }\n").unwrap();
    assert!(std::process::Command::new("cc")
        .arg(&source)
        .arg("-o")
        .arg(&executable)
        .status()
        .unwrap()
        .success());
    executable
}

async fn t237_child(executable: &std::path::Path, args: &[&str]) -> tokio::process::Child {
    use tokio::io::AsyncBufReadExt;
    let mut child = tokio::process::Command::new(executable)
        .args(args)
        .stdout(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut ready = String::new();
    tokio::io::BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut ready)
        .await
        .unwrap();
    assert_eq!(ready, "ready\n");
    child
}

#[tokio::test]
async fn t237_discovery_recognizes_default_and_explicit_daemons() {
    let root = tempfile::tempdir().unwrap();
    let executable = t237_process_fixture(root.path());
    for (args, expected) in [
        (vec![], true),
        (vec!["start"], true),
        (vec!["--fps", "30"], true),
        (vec!["status"], false),
        (vec!["doctor"], false),
        (vec!["--helper", "start", "status"], false),
    ] {
        let mut child = t237_child(&executable, &args).await;
        let detected = other_daemons().contains(&child.id().unwrap());
        child.kill().await.unwrap();
        assert_eq!(detected, expected, "T237: command {args:?}");
    }
}

#[tokio::test]
async fn t237_stop_recovers_missing_and_stale_pid_files_without_touching_other_commands() {
    let root = tempfile::tempdir().unwrap();
    let executable = t237_process_fixture(root.path());
    let pid_path = root.path().join("daemon.pid");
    let mut unrelated = t237_child(&executable, &["doctor"]).await;
    for stale in [false, true] {
        let mut daemon = t237_child(&executable, &[]).await;
        let pid = daemon.id().unwrap();
        assert!(
            config::linux::daemon::read(pid, unsafe { libc::getuid() }.wrapping_add(1)).is_none()
        );
        if stale {
            std::fs::write(&pid_path, unrelated.id().unwrap().to_string()).unwrap();
        }
        // Discovery is read-only; constrain all signals to fixture children.
        let recovered = other_daemons()
            .into_iter()
            .filter(|&found| found == pid)
            .collect();
        stop_daemon_at(&PidFile::at(pid_path.clone()), recovered)
            .await
            .unwrap();
        assert!(daemon.wait().await.unwrap().code().is_none());
        assert!(unrelated.try_wait().unwrap().is_none());
        assert!(!pid_path.exists());
    }
    unrelated.kill().await.unwrap();
}

#[tokio::test]
async fn t1696_stale_generation_cannot_signal_a_reused_pid() {
    let root = tempfile::tempdir().unwrap();
    let executable = t237_process_fixture(root.path());
    let mut child = t237_child(&executable, &["start"]).await;
    let mut original = config::linux::processes::Process::read(child.id().unwrap()).unwrap();
    // Model a PID reused for this live candidate after the selected generation.
    original.start_ticks = original.start_ticks.wrapping_sub(1);
    stop_processes(&[original]).await.unwrap();
    let preserved = child.try_wait().unwrap().is_none();
    if preserved {
        child.kill().await.unwrap();
    }
    child.wait().await.unwrap();
    assert!(
        preserved,
        "T1696 stale snapshot signalled a replacement process"
    );
}

#[tokio::test]
async fn t244_status_recovers_daemon_despite_stale_pid_file() {
    if std::env::var_os("BLENT_T244_CHILD").is_some() {
        show_status().await.unwrap();
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let executable = t237_process_fixture(root.path());
    let mut unrelated = t237_child(&executable, &["doctor"]).await;
    let pid_path = root.path().join(".local/share/blent/blent.pid");
    std::fs::create_dir_all(pid_path.parent().unwrap()).unwrap();
    let mut daemon = t237_child(&executable, &[]).await;
    let pid = daemon.id().unwrap();
    let mut reports = Vec::new();
    for stale in [
        "4294967295".to_string(),
        "0".into(),
        "broken".into(),
        unrelated.id().unwrap().to_string(),
    ] {
        std::fs::write(&pid_path, &stale).unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "cli_tests::t244_status_recovers_daemon_despite_stale_pid_file",
                "--nocapture",
            ])
            .env("BLENT_T244_CHILD", "1")
            .env("HOME", root.path())
            .output()
            .unwrap();
        reports.push((stale, output));
    }
    daemon.kill().await.unwrap();
    unrelated.kill().await.unwrap();
    for (stale, output) in reports {
        assert!(output.status.success());
        let text = String::from_utf8(output.stdout).unwrap();
        let reported = text
            .split("blent is running (PID: ")
            .nth(1)
            .and_then(|tail| tail.split(')').next())
            .unwrap_or("");
        assert!(
            reported
                .split_whitespace()
                .any(|value| value == pid.to_string()),
            "T244: PID file {stale:?} hid daemon {pid}: {text}"
        );
        assert!(
            !reported.split_whitespace().any(|value| value == stale),
            "T244: unrelated process reported: {text}"
        );
    }
}

#[tokio::test]
async fn t030_pid_reuse_does_not_mistake_another_process_for_blent() {
    let mut child = tokio::process::Command::new("sleep")
        .arg("5")
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let reported = config::daemon_is_running(child.id().unwrap());
    child.kill().await.unwrap();
    assert!(!reported);
}

#[tokio::test]
async fn t033_stop_waits_for_daemon_cleanup() {
    use tokio::io::AsyncBufReadExt;
    let mut child = tokio::process::Command::new("sh")
            .args(["-c", "echo blent > /proc/$$/comm; trap 'sleep 0.1; exit 0' TERM; echo ready; while :; do sleep 0.01; done"])
            .stdout(std::process::Stdio::piped()).kill_on_drop(true).spawn().unwrap();
    let mut ready = String::new();
    tokio::io::BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut ready)
        .await
        .unwrap();
    assert_eq!(ready, "ready\n");
    let original = config::linux::processes::Process::read(child.id().unwrap()).unwrap();
    stop_processes(&[original]).await.unwrap();
    let finished = child.try_wait().unwrap().is_some();
    if !finished {
        child.wait().await.unwrap();
    }
    assert!(
        finished,
        "stop returned before the daemon completed cleanup"
    );
}

#[test]
fn t032_extra_tablets_exclude_the_selected_primary_not_the_first_entry() {
    let devices = vec!["new-usb".into(), "current-usb".into()];
    assert_eq!(extra_devices(&devices, Some("current-usb")), ["new-usb"]);
    assert_eq!(extra_devices(&devices, None), devices);
}

#[test]
fn t067_manual_forwarding_uses_custom_host_ports() {
    let hints = forwarding_instructions(9000, 9001);
    assert!(hints.contains("adb reverse tcp:8890 tcp:9000"));
    assert!(hints.contains("adb reverse tcp:8891 tcp:9001"));
}

#[test]
fn t069_each_disappearance_allows_a_new_wifi_announcement() {
    let mut current = Some("tablet".into());
    let mut announced = true;
    disconnected_primary(&mut current, &mut announced);
    assert_eq!(current, None);
    assert!(!announced);
}

#[test]
fn t281_attachment_identity_requires_proven_transport_equivalence() {
    let identities = std::collections::HashMap::from([
        ("USB-serial".into(), "physical-1".into()),
        ("192.0.2.1:5555".into(), "physical-1".into()),
    ]);
    assert_eq!(
        attachment_identity("USB-serial", &identities),
        attachment_identity("192.0.2.1:5555", &identities)
    );
    assert_ne!(
        attachment_identity("unknown", &identities),
        attachment_identity("physical-1", &identities)
    );
    assert_ne!(
        attachment_identity("physical-1", &identities),
        attachment_identity("USB-serial", &identities)
    );
}

#[tokio::test]
async fn t031_server_bind_failure_prevents_successful_startup() {
    for occupied_input in [false, true] {
        let occupied = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = occupied.local_addr().unwrap().port();
        let stream = stream::StreamServer::new(
            stream::StreamConfig {
                video_port: if occupied_input { 0 } else { port },
                token: None,
            },
            Default::default(),
            Default::default(),
        );
        let (settings_tx, _settings_rx) = watch::channel(media::EncoderSettings {
            encoder: "libx264".into(),
            geometry: crate::media::CaptureGeometry {
                fps: 60,
                width: 1920,
                height: 1080,
                width_mm: 310,
                height_mm: 194,
                stream_scale: 1,
            },
            bitrate: 20000,
            quality: 18,
            geometry_ready: true,
            decoders: None,
            decoder_epoch: 0,
            selection: None,
        });
        let (mode_tx, _mode_rx) = watch::channel(false);
        let (_card_tx, card_rx) = watch::channel(None);
        let (_tablet_tx, tablet_rx) = watch::channel(false);
        let input = input::InputServer::new(
            input::InputConfig {
                port: if occupied_input { port } else { 0 },
                devices: blent_config::InputDevices::NONE,
                ..Default::default()
            },
            Some(settings_tx),
            mode_tx,
            Default::default(),
            Default::default(),
            card_rx,
            tablet_rx,
        )
        .unwrap();
        let (video_tx, _) = crate::video_queue::channel(8, Default::default(), Default::default());
        let result = start_servers(stream, input, video_tx).await;
        let failed = result.is_err();
        if let Ok((stream, input)) = result {
            stream.abort();
            input.abort();
        }
        assert!(
            failed,
            "occupied_input={occupied_input}: startup must report bind failure"
        );
    }
}

#[tokio::test]
async fn t068_extra_session_waits_for_capture_cleanup() {
    let admission = blent::session::Workers::reserve().unwrap();
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    };
    let completed = Arc::new(AtomicBool::new(false));
    let done = completed.clone();
    let (stop_tx, mut stop_rx) = watch::channel(false);
    let capture = tokio::spawn(async move {
        stop_rx.changed().await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(1600)).await;
        done.store(true, Ordering::SeqCst);
        Ok(())
    });
    let prepared = session::Spec {
        capture: Default::default(),
        ports: (0, 0),
        token: None,
        devices: blent_config::InputDevices::NONE,
    }
    .prepare(watch::channel(false).0)
    .unwrap();
    let tablet_tx = prepared.tablet;
    ExtraSession::from_workers(
        1,
        tablet_tx,
        Default::default(),
        stop_tx,
        blent::session::Workers::new(admission, capture, vec![]),
        (0, 0),
    )
    .stop()
    .await;
    assert!(
        completed.load(Ordering::SeqCst),
        "capture must finish before stop returns"
    );
}

#[tokio::test]
async fn t072_launched_children_are_reaped_after_exit() {
    let pid = config::spawn_reaped(&mut std::process::Command::new("true"))
        .unwrap()
        .pid;
    let path = format!("/proc/{pid}");
    let reaped = tokio::time::timeout(std::time::Duration::from_millis(300), async {
        while std::path::Path::new(&path).exists() {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    })
    .await
    .is_ok();
    // Reap the old implementation's zombie even when the assertion fails.
    if !reaped {
        unsafe {
            libc::waitpid(pid as i32, std::ptr::null_mut(), 0);
        }
    }
    assert!(reaped, "launcher left a zombie process");
}

#[test]
fn t066_cli_overrides_use_the_same_limits_as_saved_settings() {
    let cli = Cli::try_parse_from([
        "blent",
        "--fps",
        "500",
        "--bitrate",
        "0",
        "--width",
        "8192",
        "--height",
        "1",
        "--quality",
        "99",
        "--stream-scale",
        "0",
    ])
    .unwrap();
    let effective = effective_config(&cli, &config::FileConfig::default());
    assert_eq!(effective.fps, config::MAX_FPS);
    assert_eq!(effective.bitrate, config::MIN_BITRATE_KBPS);
    assert_eq!((effective.width, effective.height), (4095, 480));
    assert_eq!(effective.quality, config::MAX_QUALITY);
    assert_eq!(effective.stream_scale, 1);
}
