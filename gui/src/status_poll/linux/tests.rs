use super::*;
use blent_config::{
    display_control::{Command as DisplayCommand, Reply, Snapshot},
    linux::display_control::Server,
    tablets::Identity,
    workspace::{Device, Presence},
};

#[test]
fn t2591_idle_polls_share_inventory_until_forced_refresh() {
    let mut platform = Platform::default();
    platform.refresh_devices();
    let mut admitted = Status::default();
    platform.query_tablets(&mut admitted, vec![], true, || {
        Ok("row offline\nrow device model:Current\n".into())
    });
    assert_eq!(admitted.tablets.len(), 1);
    assert_eq!(admitted.tablets[0].name(), "Current");
    let mut idle = Status::default();
    platform.query_tablets(&mut idle, vec![], true, || panic!("idle ADB read"));
    assert_eq!(idle.tablets, admitted.tablets);
    assert_eq!(idle.tablets.as_ptr(), admitted.tablets.as_ptr());

    platform.refresh_devices();
    platform.query_tablets(&mut idle, vec![], true, || {
        Err(std::io::Error::other("refresh failed"))
    });
    assert!(idle.tablets.is_empty());
    assert_eq!(
        idle.inventory_error.as_deref(),
        Some("Cannot refresh tablets: refresh failed")
    );
    platform.query_tablets(&mut idle, vec![], true, || panic!("idle ADB read"));
    assert!(idle.tablets.is_empty());
    assert_eq!(admitted.tablets[0].name(), "Current");
}

#[test]
fn t2583_pipe_status_resolves_each_path_once_in_each_poll() {
    let sessions = [3, 2, 1].map(|instance| runtime::TabletSession {
        identity: Identity::Adb(format!("tablet-{instance}")),
        instance,
        video_port: 19000,
        input_port: 20000,
    });
    for (suffix, bytes) in [("first", 4096), ("second", 8192)] {
        let mut resolutions = Vec::new();
        let mut observations = Vec::new();
        let path = PathBuf::from(suffix);
        let pipes = session_pipes(
            &sessions,
            |instance| {
                resolutions.push(instance);
                match instance {
                    3 => Some(PathBuf::from("unreadable")),
                    1 => Some(path.clone()),
                    _ => None,
                }
            },
            |observed| {
                observations.push(observed.to_owned());
                (observed == path).then_some(bytes)
            },
        );
        assert_eq!(resolutions, [3, 2, 1]);
        assert_eq!(observations, [PathBuf::from("unreadable"), path.clone()]);
        assert_eq!(pipes.paths, observations);
        assert_eq!(pipes.capacities, [(3, None), (2, None), (1, Some(bytes))]);
    }
}

fn checked_inventory(text: &str) -> Result<Vec<Device>, String> {
    let mut issue = None;
    let devices = inventory(listed_tablets(text), &mut issue);
    match issue {
        Some(error) => Err(error),
        None => Ok(devices),
    }
}

fn t1299_isolated_dynamic() {
    use std::os::unix::fs::PermissionsExt;
    let directory = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    std::fs::create_dir(directory.path().join("bin")).unwrap();
    let executable = directory.path().join("bin/blent");
    std::fs::copy(std::env::current_exe().unwrap(), &executable).unwrap();
    let output = Command::new(executable)
        .args([
            "--exact",
            "status_poll::linux::tests::t1299_dynamic_preserves_union_errors_and_recovers",
            "--nocapture",
        ])
        .env("BLENT_T1299", "1")
        .env("XDG_CONFIG_HOME", directory.path())
        .env("XDG_RUNTIME_DIR", directory.path())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn t1299_dynamic_preserves_union_errors_and_recovers() {
    if std::env::var_os("BLENT_T1299").is_none() {
        t1299_isolated_dynamic();
        return;
    }
    let identity = Identity::UsbPeer(
        blent_config::connection::pairing::PeerId::parse("ab".repeat(32)).unwrap(),
    );
    let mut ledger =
        runtime::SessionLedger::new(runtime::runtime_dir().unwrap().join("sessions.json")).unwrap();
    let session = runtime::TabletSession {
        identity: identity.clone(),
        instance: 0,
        video_port: 19000,
        input_port: 20000,
    };
    ledger.update_views([session.view()]).unwrap();
    let capabilities = Capabilities {
        adb: false,
        daemon_binary: false,
        ffmpeg: false,
        position_adapter_available: false,
        autostart: Some(false),
        diagnostics: None,
    };
    let mut source = Platform::default();
    for count in [1022, 1023, 1024] {
        source.inventory = checked_inventory(
            &(0..count)
                .map(|n| format!("tablet-{n} device\n"))
                .collect::<String>(),
        )
        .unwrap()
        .into();
        let status = source.dynamic(&capabilities);
        assert_eq!(status.tablets.len(), (count + 1).min(1024));
        assert_eq!(status.inventory_error.is_some(), count == 1024);
    }
    source.inventory_error = Some("discovery failed".into());
    let status = source.dynamic(&capabilities);
    assert_eq!(
        status.inventory_error.as_deref(),
        Some("discovery failed; workspace capacity exhausted")
    );
    *Arc::make_mut(&mut source.inventory).last_mut().unwrap() =
        Device::new(identity.clone(), identity.label(), Presence::Unknown, false).unwrap();
    source.inventory_error = None;
    let recovered = source.dynamic(&capabilities);
    assert_eq!(recovered.tablets.len(), 1024);
    assert!(recovered.inventory_error.is_none());
    assert!(recovered.tablets[0].display_assigned());
}

#[test]
fn t1273_inventory_keeps_exact_identity_and_rejects_invalid_or_exhausted_inputs() {
    let text = "List of devices attached\nfirst device model:Same_Name\nsecond device model:Same_Name\noffline offline\nunauthorized unauthorized\n\n";
    let devices = checked_inventory(text).unwrap();
    assert_eq!(devices.len(), 3);
    assert_eq!(devices[2].presence(), Presence::Offline);
    assert_ne!(devices[0].identity(), devices[1].identity());
    assert_eq!(devices[0].name(), devices[1].name());
    assert_eq!(devices[0].presence(), Presence::Unknown);
    assert_eq!(
        checked_inventory("first device\nfirst device\n")
            .unwrap()
            .len(),
        1
    );
    assert!(checked_inventory(&format!("{} device", "a".repeat(1025))).is_err());
    assert!(checked_inventory("bad\0serial device").is_err());
    let oversized = (0..1025)
        .map(|index| format!("tablet-{index} device\n"))
        .collect::<String>();
    assert!(checked_inventory(&oversized).is_err());
    let mut issue = None;
    let merged = merge_inventory(devices.clone(), &devices.into(), &mut issue);
    assert_eq!(merged.len(), 3);
    let capacity: Arc<[_]> = (0..1024)
        .map(|index| {
            Device::new(
                Identity::Adb(format!("tablet-{index}")),
                "Tablet".into(),
                Presence::Unknown,
                false,
            )
            .unwrap()
        })
        .collect();
    let full = merge_inventory(merged.to_vec(), &capacity, &mut issue);
    assert_eq!(full.len(), 1024);
    assert!(issue.is_some());
}

#[test]
fn t2908_only_publish_pipe_samples_bracketed_by_the_same_assignment() {
    use blent_config::display_control::{Assignment, Lease, Phase};
    let (ready, received) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let mut server = Server::bind(8).unwrap();
            ready.send(()).unwrap();
            for (owner, target, generation) in [
                ("a", "first", 1),
                ("a", "first", 1),
                ("a", "second", 2),
                ("a", "second", 3),
                ("b", "second", 3),
                ("b", "", 0),
            ] {
                let call = server.next().await.unwrap();
                let assignments = (!target.is_empty())
                    .then(|| Assignment {
                        target: Identity::Adb(target.into()),
                        lease: Lease {
                            slot: 0,
                            generation,
                        },
                        phase: Phase::Assigned,
                        tablet_resolution: None,
                    })
                    .into_iter()
                    .collect();
                server.respond(
                    call,
                    Reply {
                        layout: None,
                        snapshot: Snapshot {
                            owner: owner.repeat(64),
                            assignments,
                        },
                        error: None,
                    },
                );
            }
            server.close().await;
        });
    });
    received.recv().unwrap();
    let mut source = Platform::default();
    let mut samples = Vec::new();
    for name in ["first", "first", "first", "second", "second", "second"] {
        let session = runtime::TabletSession {
            identity: Identity::Adb(name.into()),
            instance: 0,
            video_port: 19000,
            input_port: 20000,
        };
        let mut status = Status {
            daemon_pid: std::process::id(),
            pipe_capacities: vec![(0, Some(65536))],
            ..Default::default()
        };
        source.query_display(&mut status, &[session]);
        assert!(status.display_error.is_none());
        samples.push(status.pipe_capacities[0].1);
    }
    worker.join().unwrap();
    assert_eq!(samples, [None, Some(65536), None, None, None, None]);
}

#[test]
fn t1273_display_adapter_and_actions_use_exact_live_owner_and_target() {
    let (ready, received) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let mut server = Server::bind(8).unwrap();
            ready.send(()).unwrap();
            for index in 0..5 {
                let call = server.next().await.unwrap();
                if index == 0 { assert!(matches!(call.command, DisplayCommand::Inspect {})); }
                else { assert!(matches!(&call.command, DisplayCommand::Set { target: blent_config::tablets::Identity::Adb(serial), .. } if serial == "first")); }
                server.respond(call, Reply { layout: None, snapshot: Snapshot { owner: "a".repeat(64), assignments: vec![] }, error: (index == 2).then(|| "fixture admission rejected".into()) });
            }
            assert!(tokio::time::timeout(std::time::Duration::from_millis(100), server.next()).await.is_err());
            server.close().await;
        });
    });
    received.recv().unwrap();
    let mut source = Platform::default();
    let mut status = Status {
        daemon_pid: std::process::id(),
        ..Default::default()
    };
    source.query_display(&mut status, &[]);
    assert!(status.display.is_some());
    assert!(status.display_error.is_none());
    let command = DisplayCommand::Set {
        owner: "a".repeat(64),
        target: blent_config::tablets::Identity::Adb("first".into()),
        enabled: true,
        expected: None,
    };
    assert_eq!(
        crate::platform::display_command(std::process::id(), &command),
        "Display request accepted; waiting for tablet state."
    );
    assert_eq!(
        crate::platform::display_command(std::process::id(), &command),
        "fixture admission rejected"
    );
    status.daemon_pid = u32::MAX;
    source.query_display(&mut status, &[]);
    assert!(status.display.is_none());
    assert!(status.display_error.is_some());
    assert!(crate::platform::display_command(u32::MAX, &command).contains("unconfirmed"));
    exercise_display_actions();
    worker.join().unwrap();
}

fn exercise_display_actions() {
    use blent_config::display_control::{Assignment, Lease, Phase};
    let (_root, mut app) = crate::tests::settings_test_app(crate::Tab::Overview);
    let mut status = Status {
        daemon_pid: std::process::id(),
        display: Some(Arc::new(Snapshot {
            owner: "a".repeat(64),
            assignments: vec![Assignment {
                target: blent_config::tablets::Identity::Adb("first".into()),
                lease: Lease {
                    slot: 0,
                    generation: 1,
                },
                phase: Phase::Assigned,
                tablet_resolution: None,
            }],
        })),
        ..Default::default()
    };
    let target = Identity::Adb("first".into());
    for enabled in [false, true] {
        app.display_action(&status, &target, enabled);
        while app.busy() {
            app.poll_action();
            std::thread::yield_now();
        }
        assert_eq!(
            app.message,
            format!(
                "{} display for first: Display request accepted; waiting for tablet state.",
                if enabled { "Start" } else { "Disconnect" }
            )
        );
        Arc::make_mut(status.display.as_mut().unwrap())
            .assignments
            .clear();
    }
    status.display = None;
    app.display_action(&status, &target, true);
    assert!(!app.busy());
}

#[test]
fn t1574_native_capability_refresh_keeps_independent_evidence() {
    if std::env::var_os("BLENT_T1574_CHILD").is_none() {
        t1574_isolated_capabilities();
        return;
    }
    let mut platform = Platform::default();
    for _ in 0..2 {
        let capabilities = platform.capabilities();
        assert!(capabilities.adb && capabilities.ffmpeg);
        assert_eq!(capabilities.autostart, Some(false));
        assert!(capabilities.diagnostics.is_none());
        assert!(platform
            .gpus
            .iter()
            .all(|device| device.node.starts_with("/dev/dri")));
    }
    let root = std::path::PathBuf::from(std::env::var_os("HOME").unwrap());
    assert_eq!(
        std::fs::read_to_string(root.join("calls")).unwrap(),
        "query\nquery\n"
    );
}

fn t1574_isolated_capabilities() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    for name in ["adb", "ffmpeg", "systemctl"] {
        let path = root.path().join(name);
        std::fs::write(
            &path,
            "#!/bin/sh\nprintf 'query\\n' >> \"$HOME/calls\"\nexit 1\n",
        )
        .unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "status_poll::linux::tests::t1574_native_capability_refresh_keeps_independent_evidence",
            "--nocapture",
        ])
        .env("BLENT_T1574_CHILD", "1")
        .env("HOME", root.path())
        .env("PATH", root.path())
        .env("XDG_CONFIG_HOME", root.path())
        .env("XDG_RUNTIME_DIR", root.path())
        .env_remove("APPIMAGE")
        .env_remove("APPDIR")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn t1922_failed_live_inventory_retains_assignment_without_claiming_reachability() {
    let session = runtime::TabletSession {
        identity: Identity::Adb("TABLET".into()),
        instance: 0,
        video_port: 8890,
        input_port: 8891,
    };
    let mut status = Status::default();
    Platform::default().query_tablets(&mut status, vec![session.clone()], true, || {
        Err(std::io::Error::other("temporary inventory failure"))
    });
    assert_eq!(status.tablets.len(), 1);
    let tablet = &status.tablets[0];
    assert_eq!(tablet.identity(), &session.identity);
    assert!(tablet.display_assigned());
    assert_eq!(tablet.presence(), Presence::Unknown);
    assert!(status
        .inventory_error
        .as_deref()
        .unwrap()
        .contains("temporary inventory failure"));
    let mut status = Status::default();
    Platform::default().query_tablets(&mut status, vec![session], true, || {
        Ok("TABLET device model:Known_Model".into())
    });
    assert_eq!(status.tablets[0].presence(), Presence::Connected);
    assert_eq!(status.tablets[0].name(), "Known Model");
    assert!(status.inventory_error.is_none());
}

#[test]
fn t2135_only_fields_after_state_supply_the_model() {
    let identity = Identity::Adb("model:serial_name".into());
    let session = runtime::TabletSession {
        identity: identity.clone(),
        instance: 0,
        video_port: 8890,
        input_port: 8891,
    };
    let listing =
        "model:serial_name offline model:Offline\nmodel:serial_name device model:Live_Name\n";
    let discovered = checked_inventory(listing).unwrap();
    let mut status = Status::default();
    Platform::default().query_tablets(&mut status, vec![session], true, || Ok(listing.into()));
    assert_eq!(discovered[0].identity(), &identity);
    assert_eq!(status.tablets[0].identity(), &identity);
    assert_eq!(discovered[0].name(), "Live Name");
    assert_eq!(status.tablets[0].name(), "Live Name");
}

#[test]
fn t2388_missing_adb_preserves_assignment_until_confirmed_absent() {
    let session = runtime::TabletSession {
        identity: Identity::Adb("TABLET".into()),
        instance: 0,
        video_port: 8890,
        input_port: 8891,
    };
    let mut missing = Status::default();
    Platform::default().query_tablets(&mut missing, vec![session.clone()], false, || {
        panic!("missing ADB must not be launched")
    });
    assert_eq!(missing.tablets.len(), 1);
    let tablet = &missing.tablets[0];
    assert_eq!(tablet.identity(), &session.identity);
    assert!(tablet.display_assigned());
    assert_eq!(tablet.presence(), Presence::Unknown);
    assert!(missing.inventory_error.as_deref().unwrap().contains("ADB"));

    let mut empty = Status::default();
    Platform::default().query_tablets(&mut empty, vec![session], true, || {
        Ok("List of devices attached\n\n".into())
    });
    assert!(empty.tablets.is_empty());
    assert!(empty.inventory_error.is_none());

    let mut idle = Status::default();
    Platform::default().query_tablets(&mut idle, vec![], false, || panic!("idle ADB query"));
    assert!(idle.inventory_error.is_none());
}

fn t2389_sample(serial: &str, listing: &str, force: bool) -> Status {
    let mut platform = Platform::default();
    if force {
        platform.refresh_devices();
    }
    let mut status = Status::default();
    let session = runtime::TabletSession {
        identity: Identity::Adb(serial.into()),
        instance: 0,
        video_port: 8890,
        input_port: 8891,
    };
    platform.query_tablets(&mut status, vec![session], true, || Ok(listing.into()));
    status
}

#[test]
fn t2502_assigned_offline_tablet_stays_visible_on_ordinary_and_forced_samples() {
    let listing = "A offline model:Offline_Tablet\nB device model:Online_Tablet\nC unauthorized";
    for force in [false, true] {
        let status = t2389_sample("A", listing, force);
        assert!(status.inventory_error.is_none());
        assert_eq!(status.tablets.len(), if force { 2 } else { 1 });
        let tablet = &status.tablets[0];
        assert_eq!(tablet.identity().adb_serial(), Some("A"));
        assert_eq!(tablet.name(), "Offline Tablet");
        assert!(tablet.display_assigned());
        assert_eq!(tablet.presence(), Presence::Offline);
    }
}

#[test]
fn t2502_live_assignment_overrides_stale_unconfirmed_discovery_after_recovery() {
    let identity = Identity::Adb("A".into());
    let session = runtime::TabletSession {
        identity: identity.clone(),
        instance: 0,
        video_port: 8890,
        input_port: 8891,
    };
    let mut platform = Platform::default();
    platform.refresh_devices();
    platform.query_tablets(&mut Status::default(), vec![], true, || {
        Ok("A device model:Tablet".into())
    });
    assert_eq!(platform.inventory[0].presence(), Presence::Unknown);
    let mut status = Status::default();
    for (state, expected) in [
        ("offline", Presence::Offline),
        ("device", Presence::Connected),
    ] {
        platform.query_tablets(&mut status, vec![session.clone()], true, || {
            Ok(format!("A {state} model:Tablet"))
        });
        assert_eq!(status.tablets.len(), 1);
        assert_eq!(status.tablets[0].identity(), &identity);
        assert_eq!(status.tablets[0].presence(), expected);
        assert!(status.tablets[0].display_assigned());
    }
}

fn cached_offline_assignment() -> (Platform, runtime::TabletSession) {
    let identity = Identity::Adb("A".into());
    let session = runtime::TabletSession {
        identity,
        instance: 0,
        video_port: 8890,
        input_port: 8891,
    };
    let mut platform = Platform::default();
    platform.refresh_devices();
    platform.query_tablets(&mut Status::default(), vec![session.clone()], true, || {
        Ok("A offline model:Assigned\nB offline model:Unassigned".into())
    });
    assert_eq!(platform.inventory.len(), 2);
    assert!(platform
        .inventory
        .iter()
        .all(|device| device.presence() == Presence::Offline));
    (platform, session)
}

fn assert_idle_offline_inventory_preserved(status: &Status) {
    assert!(status.tablets.iter().any(|device| {
        device.identity().adb_serial() == Some("B")
            && device.presence() == Presence::Offline
            && !device.display_assigned()
    }));
}

#[test]
fn t2502_cached_offline_assignment_does_not_override_current_absence() {
    let (mut platform, session) = cached_offline_assignment();
    let mut status = Status::default();
    platform.query_tablets(&mut status, vec![session], true, || Ok(String::new()));
    assert!(status.inventory_error.is_none());
    assert_eq!(status.tablets.len(), 1);
    assert_idle_offline_inventory_preserved(&status);
}

#[test]
fn t2502_cached_offline_assignment_does_not_override_a_failed_current_probe() {
    let (mut platform, session) = cached_offline_assignment();
    let mut status = Status::default();
    platform.query_tablets(&mut status, vec![session.clone()], true, || {
        Err(std::io::Error::other("temporary transport probe failure"))
    });
    assert!(status
        .inventory_error
        .as_deref()
        .unwrap()
        .contains("transport probe failure"));
    assert_eq!(status.tablets.len(), 2);
    assert_eq!(status.tablets[0].identity(), &session.identity);
    assert_eq!(status.tablets[0].presence(), Presence::Unknown);
    assert!(status.tablets[0].display_assigned());
    assert_idle_offline_inventory_preserved(&status);

    platform.query_tablets(&mut status, vec![], true, || {
        panic!("idle poll must not query ADB")
    });
    assert_eq!(status.tablets.len(), 1);
    assert_idle_offline_inventory_preserved(&status);
}

#[test]
fn t2502_a_confirmed_current_row_takes_precedence_over_duplicate_offline_rows() {
    for listing in [
        "A device model:Current\nA offline model:Stale",
        "A offline model:Stale\nA device model:Current",
    ] {
        let discovery = checked_inventory(listing).unwrap();
        assert_eq!(discovery.len(), 1);
        assert_eq!(discovery[0].name(), "Current");
        assert_eq!(discovery[0].presence(), Presence::Unknown);
        let status = t2389_sample("A", listing, true);
        assert_eq!(status.tablets.len(), 1);
        assert_eq!(status.tablets[0].name(), "Current");
        assert_eq!(status.tablets[0].presence(), Presence::Connected);
    }
}

#[test]
fn t2389_malformed_models_preserve_live_identity_and_other_rows_in_any_position() {
    for model in [
        "".into(),
        "bad\0name".into(),
        "unsafe\u{202e}".into(),
        "a".repeat(1025),
        "é".repeat(513),
    ] {
        for position in 0..3 {
            let mut rows = vec![
                "B device model:Two".to_owned(),
                "C device model:Three".to_owned(),
            ];
            rows.insert(position, format!("A_1 device model:{model}"));
            for force in [true, false] {
                let status = t2389_sample("A_1", &rows.join("\n"), force);
                let names: Vec<_> = status.tablets.iter().map(Device::name).collect();
                assert_eq!(
                    names,
                    if force {
                        vec!["A_1", "Two", "Three"]
                    } else {
                        vec!["A_1"]
                    }
                );
                assert_eq!(status.tablets[0].identity().adb_serial(), Some("A_1"));
                assert_eq!(status.tablets[0].presence(), Presence::Connected);
                assert!(status.tablets[0].display_assigned());
                assert!(status.inventory_error.unwrap().contains("incomplete"));
            }
        }
    }
}

#[test]
fn t2389_valid_model_boundaries_and_partial_discovery() {
    for model in ["a".repeat(1023), "a".repeat(1024), "é".repeat(512)] {
        let status = t2389_sample("A", &format!("A device model:{model}"), true);
        assert!(status.inventory_error.is_none());
        assert_eq!(status.tablets[0].name(), model);
    }
    let status = t2389_sample(
        "A",
        "A device\nbad\0serial device\nB device model:bad\0name\nC device",
        true,
    );
    assert_eq!(
        status.tablets.iter().map(Device::name).collect::<Vec<_>>(),
        ["A", "B", "C"]
    );
    assert!(status.inventory_error.unwrap().contains("incomplete"));
}

#[test]
fn t2670_index_keeps_first_match_in_instance_order_and_scans_beyond_inventory_capacity() {
    let sessions: Vec<_> = (0..MAX_SESSIONS as u32)
        .rev()
        .map(|instance| runtime::TabletSession {
            identity: Identity::Adb(format!("A{instance}")),
            instance,
            video_port: 8890 + 2 * instance as u16,
            input_port: 8891 + 2 * instance as u16,
        })
        .collect();
    let mut listing =
        "A2 device model:Two\nA2 device model:Later\nA0 offline\nA0 device model:Zero\n"
            .to_string();
    for serial in 0..1025 {
        listing.push_str(&format!("extra{serial} device\n"));
    }
    listing.push_str("A3 device model:bad\0name\nA1 device model:One\n");
    for force in [true, false] {
        let mut source = Platform::default();
        if force {
            source.refresh_devices();
        }
        let mut status = Status::default();
        source.query_tablets(&mut status, sessions.clone(), true, || Ok(listing.clone()));
        let assigned = status
            .tablets
            .iter()
            .filter(|d| d.display_assigned())
            .map(Device::name)
            .collect::<Vec<_>>();
        assert_eq!(assigned, ["Zero", "One", "Two", "A3"]);
        assert!(status.inventory_error.is_some());
        assert_eq!(status.tablets.len(), if force { 1024 } else { 4 });
    }
}
