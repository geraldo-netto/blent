use super::*;

#[tokio::test]
async fn t2422_start_reports_missing_identity_until_the_stopped_tablet_returns() {
    let mut state = crate::monitor::tests::fixture();
    let owner = "e".repeat(64);
    let serial = "192.0.2.8:5555";
    let target = DisplayOwner::Adb(serial.into());
    state.probe_ready(serial.into(), Some("original".into()));
    let ticket = state.slots.reserve(target.clone(), 0).unwrap();
    let stop = Command::Set {
        owner: owner.clone(),
        target: target.clone(),
        enabled: false,
        expected: Some(ticket.lease()),
    };
    apply(&mut state, &owner, &stop).unwrap();
    state.slots.retired(ticket).unwrap();
    state.probe_ready(serial.into(), None);
    let start = Command::Set {
        owner: owner.clone(),
        target,
        enabled: true,
        expected: None,
    };
    let error = apply(&mut state, &owner, &start).unwrap_err();
    assert!(error.to_string().contains("identity"));
    assert!(!state.slots.adb_enabled(serial, None));
    state.probe_ready(serial.into(), Some("replacement".into()));
    apply(&mut state, &owner, &start).unwrap();
    assert!(state.slots.adb_enabled(serial, Some("replacement")));
    assert!(!state.slots.adb_enabled(serial, Some("original")));
    state.probe_ready(serial.into(), Some("original".into()));
    apply(&mut state, &owner, &start).unwrap();
    assert!(state.slots.adb_enabled(serial, Some("original")));
    state.stop().await;
}

#[tokio::test]
async fn t1275_manual_usb_control_preserves_full_primary_assignment() {
    let mut state = crate::monitor::tests::fixture();
    state.slots = Slots::new(1).unwrap();
    state.current = Some("sibling".into());
    state.ready.insert("sibling".into());
    let ticket = state
        .slots
        .reserve(DisplayOwner::Adb("sibling".into()), 0)
        .unwrap();
    let peer = blent_config::connection::pairing::PeerId::parse("e".repeat(64)).unwrap();
    let target = DisplayOwner::UsbPeer(peer.clone());
    state.slots.set_enabled(target, false).unwrap();
    state.slots.select(Some(peer));
    let owner = "f".repeat(64);
    apply(
        &mut state,
        &owner,
        &Command::Set {
            owner: owner.clone(),
            target: blent_config::tablets::Identity::UsbPeer(
                blent_config::connection::pairing::PeerId::parse("e".repeat(64)).unwrap(),
            ),
            enabled: true,
            expected: None,
        },
    )
    .unwrap();
    state.preempt_for_usb();
    assert_eq!(state.current.as_deref(), Some("sibling"));
    assert_eq!(state.slots.closing(ticket), Some(false));
    assert!(state.slots.adb_allowed(0));
    assert!(state.retiring.is_empty());
    state.stop().await;
}

#[tokio::test]
async fn t1274_configured_ipc_capacity_rejects_invalid_native_input() {
    if let Some(value) = std::env::var_os("BLENT_T1274_CAPACITY") {
        let result = Control::bind();
        assert_eq!(result.is_ok(), value == "valid");
        if let Ok(control) = result {
            control.close().await;
        }
        return;
    }
    use std::os::unix::ffi::OsStringExt;
    for (value, expected) in [
        (std::ffi::OsString::from("2"), "valid"),
        (std::ffi::OsString::from("0"), "invalid"),
        (std::ffi::OsString::from_vec(vec![255]), "invalid"),
    ] {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "monitor::control::tests::t1274_configured_ipc_capacity_rejects_invalid_native_input"])
            .env("BLENT_T1274_CAPACITY", expected).env("BLENT_DISPLAY_CONTROL_CLIENTS", value).output().unwrap();
        assert!(
            output.status.success(),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn t1274_display_ipc_capacity_is_user_bounded() {
    for value in ["", "0", "65", "-1", "invalid", "999999999999999999999999"] {
        assert!(parse_capacity(value).is_err());
    }
    for value in 1..=64 {
        assert_eq!(parse_capacity(&value.to_string()).unwrap(), value);
    }
}

#[tokio::test]
async fn t1274_native_daemon_control_round_trip_and_caller_loss() {
    assert!(
        tokio::time::timeout(Duration::from_millis(1), event(&mut None))
            .await
            .is_err()
    );
    let mut state = crate::monitor::tests::fixture();
    state.control = Some(Control::bind().unwrap());
    assert!(Control::bind().is_err());
    let client = tokio::task::spawn_blocking(|| {
        let client = blent_config::linux::display_control::Client::new().unwrap();
        let reply = client
            .request(std::process::id(), &Command::Inspect {})
            .unwrap();
        assert!(reply.error.is_none());
        let command = Command::Set {
            owner: reply.snapshot.owner,
            target: blent_config::tablets::Identity::Adb("offline-tablet".into()),
            enabled: true,
            expected: None,
        };
        client.request(std::process::id(), &command).unwrap()
    });
    for _ in 0..2 {
        let call = event(&mut state.control).await;
        apply_event(&mut state, Event::Control(call)).await;
    }
    // The next event polls the response writer; cancelling this read leaves
    // the writer in its original bounded task owner.
    assert!(
        tokio::time::timeout(Duration::from_millis(100), event(&mut state.control))
            .await
            .is_err()
    );
    assert!(client.await.unwrap().error.is_none());
    apply_event(
        &mut state,
        Event::Control(Err(anyhow::anyhow!("transport exhausted"))),
    )
    .await;
    apply_event(&mut state, Event::ExtraToken("absent".into())).await;
    apply_event(&mut state, Event::Probe(None)).await;
    state.publish(&mut None);
    assert!(throttle(Err(anyhow::anyhow!("accept exhausted")))
        .await
        .is_err());
    let root = tempfile::tempdir().unwrap();
    let mut ledger = Some(runtime::SessionLedger::new(root.path().join("sessions.json")).unwrap());
    root.close().unwrap();
    state.current = Some("ledger-fault".into());
    state.ready.insert("ledger-fault".into());
    state.publish(&mut ledger);
    state.current = None;
    state.ready.clear();
    caller_lost(&mut state).await;
    state.stop().await;
}

async fn caller_lost(state: &mut Monitor) {
    use std::{io::Write, os::linux::net::SocketAddrExt};
    let ticket = state
        .slots
        .reserve(DisplayOwner::Adb("caller-lost".into()), 0)
        .unwrap();
    state.current = Some("caller-lost".into());
    state.ready.insert("caller-lost".into());
    let owner = state.control.as_ref().unwrap().owner.clone();
    let command = Command::Set {
        owner,
        target: blent_config::tablets::Identity::Adb("caller-lost".into()),
        enabled: false,
        expected: Some(ticket.lease()),
    };
    let pid = std::process::id();
    let start = blent_config::linux::processes::start_ticks(pid).unwrap();
    let name = format!("blent-display-{}-{pid}-{start}", unsafe { libc::getuid() });
    let address = std::os::unix::net::SocketAddr::from_abstract_name(name).unwrap();
    let mut client = std::os::unix::net::UnixStream::connect_addr(&address).unwrap();
    client
        .write_all(&serde_json::to_vec(&command).unwrap())
        .unwrap();
    client.shutdown(std::net::Shutdown::Write).unwrap();
    drop(client);
    let call = event(&mut state.control).await;
    apply_event(state, Event::Control(call)).await;
    assert_eq!(state.slots.closing(ticket), Some(true));
    assert!(!state
        .slots
        .enabled(&DisplayOwner::Adb("caller-lost".into())));
    let retired = state.retiring.join_next().await.unwrap().unwrap();
    state.retired(retired);
    assert!(state
        .slots
        .ticket(&DisplayOwner::Adb("caller-lost".into()))
        .is_none());
}

#[tokio::test]
async fn t1274_control_rejects_foreign_owner_and_stale_replacement() {
    let mut state = crate::monitor::tests::fixture();
    let owner = "a".repeat(64);
    let target = blent_config::tablets::Identity::Adb("first".into());
    let ticket = state
        .slots
        .reserve(DisplayOwner::Adb("first".into()), 0)
        .unwrap();
    let other = state
        .slots
        .reserve(DisplayOwner::Adb("other".into()), 1)
        .unwrap();
    let mut stop = Command::Set {
        owner: "b".repeat(64),
        target: target.clone(),
        enabled: false,
        expected: Some(ticket.lease()),
    };
    assert!(apply(&mut state, &owner, &stop).is_err());
    if let Command::Set {
        owner: expected, ..
    } = &mut stop
    {
        *expected = owner.clone();
    }
    apply(&mut state, &owner, &stop).unwrap();
    assert_eq!(state.slots.closing(ticket), Some(true));
    assert_eq!(state.slots.closing(other), Some(false));
    assert_eq!(
        snapshot(&state, &owner).assignments[0].phase,
        Phase::Stopping
    );
    let start = Command::Set {
        owner: owner.clone(),
        target: target.clone(),
        enabled: true,
        expected: None,
    };
    assert!(apply(&mut state, &owner, &start).is_err());
    state.slots.retired(ticket).unwrap();
    apply(&mut state, &owner, &start).unwrap();
    let replacement = state
        .slots
        .reserve(DisplayOwner::Adb("first".into()), 0)
        .unwrap();
    assert!(apply(&mut state, &owner, &stop).is_err());
    assert_eq!(state.slots.closing(replacement), Some(false));
    assert_eq!(state.slots.closing(other), Some(false));
    apply(&mut state, &owner, &Command::Inspect {}).unwrap();
    let invalid = Command::Set {
        owner: owner.clone(),
        target,
        enabled: false,
        expected: None,
    };
    assert!(apply(&mut state, &owner, &invalid).is_err());
    state.slots.close(replacement).unwrap();
    state.slots.retired(replacement).unwrap();
    assert!(apply(&mut state, &owner, &stop).is_err());
    state.slots.close(other).unwrap();
    state.slots.retired(other).unwrap();
    state.stop().await;
}

#[tokio::test]
async fn t1274_primary_stop_keeps_other_tablet_and_lease() {
    let mut state = crate::monitor::tests::fixture();
    let owner = "c".repeat(64);
    state.change_primary(&Some("first".into()));
    let ticket = state
        .slots
        .reserve(DisplayOwner::Adb("first".into()), 0)
        .unwrap();
    state.ready.insert("first".into());
    let other = state
        .slots
        .reserve(DisplayOwner::Adb("other".into()), 1)
        .unwrap();
    let before = snapshot(&state, &owner);
    assert_eq!(before.assignments[0].phase, Phase::Assigned);
    apply(
        &mut state,
        &owner,
        &Command::Set {
            owner: owner.clone(),
            target: before.assignments[0].target.clone(),
            enabled: false,
            expected: Some(ticket.lease()),
        },
    )
    .unwrap();
    assert!(state.current.is_none());
    assert_eq!(state.slots.closing(other), Some(false));
    let retired = state.retiring.join_next().await.unwrap().unwrap();
    state.retired(retired);
    assert!(state
        .slots
        .ticket(&DisplayOwner::Adb("first".into()))
        .is_none());
    assert!(!state.slots.enabled(&DisplayOwner::Adb("first".into())));
    state.slots.close(other).unwrap();
    state.slots.retired(other).unwrap();
    state.stop().await;
}

#[tokio::test]
async fn t2343_stop_follows_proven_aliases_and_start_restores_only_that_tablet() {
    if crate::monitor::tests::isolated("monitor::control::tests::t2343_stop_follows_proven_aliases_and_start_restores_only_that_tablet") {
        return;
    }
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let adb = root.path().join("adb");
    std::fs::write(&adb, "#!/bin/sh\nif [ \"$4\" = getprop ]; then echo same; elif [ \"$4\" = pm ]; then echo package:/base.apk; else exit 1; fi\n").unwrap();
    std::fs::set_permissions(&adb, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut state = crate::monitor::tests::fixture();
    state.config.adb = adb.to_str().unwrap().into();
    let network = "192.0.2.8:5555";
    state
        .discovery
        .refresh(vec!["USB".into(), network.into()], &state.config.adb);
    for _ in 0..2 {
        let (serial, identity) = state.discovery.next().await.unwrap();
        state.probe_ready(serial, identity);
    }
    state.change_primary(&Some("USB".into()));
    let ticket = state
        .slots
        .reserve(DisplayOwner::Adb("USB".into()), 0)
        .unwrap();
    state.ready.insert("USB".into());
    let owner = "e".repeat(64);
    apply(
        &mut state,
        &owner,
        &Command::Set {
            owner: owner.clone(),
            target: DisplayOwner::Adb("USB".into()),
            enabled: false,
            expected: Some(ticket.lease()),
        },
    )
    .unwrap();
    let retired = state.retiring.join_next().await.unwrap().unwrap();
    state.retired(retired);
    state.reconcile().await;
    assert!(state.current.is_none());
    state.discovery.refresh(vec![], &state.config.adb);
    state.identities.clear();
    state
        .discovery
        .refresh(vec![network.into()], &state.config.adb);
    let (serial, identity) = state.discovery.next().await.unwrap();
    state.probe_ready(serial, identity);
    state.reconcile().await;
    assert!(state.current.is_none());
    state.probe_ready(network.into(), Some("replacement".into()));
    state
        .forwarding
        .entry(network.into())
        .or_default()
        .allow(Instant::now());
    state.reconcile().await;
    assert_eq!(state.current.as_deref(), Some(network));
    state.probe_ready(network.into(), Some("same".into()));
    state.reconcile().await;
    assert!(state.current.is_none());
    apply(
        &mut state,
        &owner,
        &Command::Set {
            owner: owner.clone(),
            target: DisplayOwner::Adb(network.into()),
            enabled: true,
            expected: None,
        },
    )
    .unwrap();
    state.reconcile().await;
    assert_eq!(state.current.as_deref(), Some(network));
    state.stop().await;
}

#[tokio::test]
async fn t2818_mismatched_leases_and_retired_layouts_reject() {
    let mut state = crate::monitor::tests::fixture();
    restore(&mut state);
    let target = DisplayOwner::Adb("test-layout".into());
    let lease = state.slots.reserve(target.clone(), 1).unwrap().lease();
    let owner = "a".repeat(64);
    let command = Command::Layout {
        owner: owner.clone(),
        expected: lease,
        target: target.clone(),
        request: None,
    };
    let stale = layout::prepare(&command, snapshot(&state, &"e".repeat(64)))();
    assert!(stale.error.unwrap().contains("service changed"));
    let scene = snapshot(&state, &owner);
    assert!(layout::prepare(&command, scene.clone())().error.is_some());
    state.last_forwarding = Instant::now() - Duration::from_secs(11);
    state.tick();
    state.stop().await;
    let mut jobs = layout::Restores::default();
    jobs.poll(scene);
    jobs.close().await;
}

#[tokio::test]
async fn t2818_live_layout_request_uses_current_assignment() {
    if std::env::var_os("BLENT_T2818_CONTROL").is_none() {
        let root = tempfile::tempdir().unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "monitor::control::tests::t2818_live_layout_request_uses_current_assignment",
                "--nocapture",
            ])
            .env("BLENT_T2818_CONTROL", "1")
            .env("XDG_CONFIG_HOME", root.path())
            .env("XDG_SESSION_TYPE", "unsupported")
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    let mut state = crate::monitor::tests::fixture();
    state.control = Some(Control::bind().unwrap());
    let target = DisplayOwner::Adb("test-layout".into());
    let expected = state.slots.reserve(target.clone(), 0).unwrap().lease();
    state.current = Some("test-layout".into());
    state.ready.insert("test-layout".into());
    let (_card, card) = tokio::sync::watch::channel(Some(7));
    let (_display, display) = tokio::sync::watch::channel(true);
    let (_stop, stop) = tokio::sync::watch::channel(false);
    let _session =
        crate::layout_session::Session::publish(0, &state.config.tablet, card, &display, &stop)
            .unwrap();
    restore(&mut state);
    restore(&mut state);
    let owner = state.control.as_ref().unwrap().owner.clone();
    let client = tokio::task::spawn_blocking(move || {
        let command = Command::Layout {
            owner,
            target,
            expected,
            request: None,
        };
        blent_config::linux::display_control::Client::new()
            .unwrap()
            .request(std::process::id(), &command)
            .unwrap()
    });
    let call = event(&mut state.control).await;
    handle(&mut state, call);
    state.control.take().unwrap().close().await;
    let reply = client.await.unwrap();
    assert!(reply.layout.is_none());
    assert!(reply.error.unwrap().contains("Monitor layout unavailable"));
}

struct ResolutionFixture;
impl blent::input::backend::InputSink for ResolutionFixture {
    fn release_all(&self) {}
    fn touch(&self, _: (f64, f64, f64), _: u8, _: u8) {}
    fn pen(&self, _: blent::input::backend::PenSample, _: bool) {}
}
impl blent::input::backend::InputBackend for ResolutionFixture {
    fn sink(&self) -> Arc<dyn blent::input::backend::InputSink> {
        Arc::new(Self)
    }

    fn follow(
        &self,
        _: watch::Receiver<bool>,
        _: watch::Receiver<bool>,
        _: blent::input::InputConfig,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> {
        Box::pin(std::future::pending())
    }
}

async fn tablet_resolution_socket(
    state: &Monitor,
) -> (
    tokio::task::JoinHandle<Result<()>>,
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
) {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message;
    let token = "b".repeat(64);
    let server = blent::input::InputServer::with_backend(
        blent::input::InputConfig {
            port: 0,
            token: Some(token.clone()),
            ..Default::default()
        },
        None,
        watch::channel(false).0,
        Default::default(),
        Arc::new(tokio::sync::Notify::new()),
        state.config.tablet.subscribe(),
        Arc::new(ResolutionFixture),
    )
    .with_attachment(state.config.tablet.clone());
    let listener = server.bind().await.unwrap();
    let address = listener.local_addr().unwrap();
    let task = tokio::spawn(async move { server.run_with_listener(listener).await });
    let (mut client, _) = tokio_tungstenite::connect_async(format!("ws://{address}"))
        .await
        .unwrap();
    client
        .send(Message::Text(
            serde_json::json!({"type":"auth","token":token})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
    client.next().await.unwrap().unwrap();
    client.send(Message::Text(r#"{"type":"tablet_resolution_state","revision":1,"available":true,"current":{"width":1280,"height":800},"choices":[{"width":960,"height":600},{"width":1280,"height":800}],"selected":null}"#.into())).await.unwrap();
    (task, client)
}

fn tablet_resolution_daemon_fixture() -> bool {
    if std::env::var_os("BLENT_T2847_DAEMON_CHILD").is_some() {
        return true;
    }
    let result = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "monitor::control::tests::t2847_monitor_relays_ipc_only_to_the_live_display_ticket",
        ])
        .env("BLENT_T2847_DAEMON_CHILD", "1")
        .output()
        .unwrap();
    assert!(
        result.status.success() && String::from_utf8_lossy(&result.stdout).contains("1 passed"),
        "{}{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    false
}

#[tokio::test]
async fn t2847_monitor_relays_ipc_only_to_the_live_display_ticket() {
    if !tablet_resolution_daemon_fixture() {
        return;
    }
    use blent_config::tablet_resolution::Pixels;
    use futures_util::StreamExt;
    let mut state = crate::monitor::tests::fixture();
    state.control = Some(Control::bind().unwrap());
    state.config.tablet = session::Spec {
        capture: state.config.extra.cap_template.clone(),
        ports: (0, 0),
        token: Some("b".repeat(64)),
        devices: blent_config::InputDevices::NONE,
    }
    .prepare(state.config.extra.mode_tx.clone())
    .unwrap()
    .tablet;
    let owner = state.control.as_ref().unwrap().owner.clone();
    let target = DisplayOwner::Adb("tablet".into());
    let ticket = state.slots.reserve(target.clone(), 0).unwrap();
    state.current = Some("tablet".into());
    state.ready.insert("tablet".into());
    let (task, mut tablet) =
        tokio::time::timeout(Duration::from_secs(3), tablet_resolution_socket(&state))
            .await
            .unwrap();
    let (scene, controller) = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let scene = snapshot(&state, &owner);
            if let Some(view) = &scene.assignments[0].tablet_resolution {
                let controller = view.controller;
                break (scene, controller);
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    let command = Command::TabletResolution {
        owner,
        target,
        expected: ticket.lease(),
        controller,
        revision: 1,
        resolution: Some(Pixels {
            width: 960,
            height: 600,
        }),
    };
    assert!(request_tablet_resolution(
        &state,
        &Snapshot {
            owner: "c".repeat(64),
            ..scene.clone()
        },
        &command
    )
    .is_err());
    let sender = tokio::task::spawn_blocking(move || {
        blent_config::linux::display_control::Client::new()
            .unwrap()
            .request(std::process::id(), &command)
            .unwrap()
    });
    let call = tokio::time::timeout(Duration::from_secs(2), event(&mut state.control))
        .await
        .unwrap();
    handle(&mut state, call);
    assert!(
        tokio::time::timeout(Duration::from_millis(100), event(&mut state.control))
            .await
            .is_err()
    );
    let reply = sender.await.unwrap();
    assert!(reply.error.is_none());
    assert!(reply.snapshot.assignments[0]
        .tablet_resolution
        .as_ref()
        .unwrap()
        .pending
        .is_some());
    let message = tokio::time::timeout(Duration::from_secs(2), tablet.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let request: serde_json::Value = serde_json::from_str(message.to_text().unwrap()).unwrap();
    assert_eq!(request["resolution"]["width"], 960);
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    state.stop().await;
}

#[tokio::test]
async fn t2847_extra_controller_lookup_excludes_retiring_and_wrong_tickets() {
    let mut state = crate::monitor::tests::fixture();
    let peer = blent_config::connection::pairing::PeerId::parse("a".repeat(64)).unwrap();
    state.slots.select(Some(peer.clone()));
    let usb = DisplayOwner::UsbPeer(peer);
    let adb = DisplayOwner::Adb("extra".into());
    let usb_ticket = state.slots.reserve(usb, 0).unwrap();
    let adb_ticket = state.slots.reserve(adb.clone(), 1).unwrap();
    let runtime = session::Spec {
        capture: capture::CaptureConfig {
            instance: 1,
            ..state.config.extra.cap_template.clone()
        },
        ports: (0, 0),
        token: None,
        devices: blent_config::InputDevices::NONE,
    }
    .prepare(state.config.extra.mode_tx.clone())
    .unwrap()
    .start(state.config.extra.shutdown_rx.clone())
    .await
    .unwrap();
    state.extras.insert("extra".into(), runtime);
    let scene = snapshot(&state, &"a".repeat(64));
    let entry = scene
        .assignments
        .iter()
        .find(|row| row.target == adb)
        .unwrap();
    assert!(tablet_attachment(&state, entry).is_some());
    let mut stale = entry.clone();
    stale.lease.generation += 1;
    assert!(tablet_attachment(&state, &stale).is_none());
    stale.phase = Phase::Stopping;
    stale.lease = adb_ticket.lease();
    assert!(tablet_attachment(&state, &stale).is_none());
    let mut missing_usb = scene
        .assignments
        .iter()
        .find(|row| row.lease == usb_ticket.lease())
        .unwrap()
        .clone();
    missing_usb.phase = Phase::Assigned;
    assert!(tablet_attachment(&state, &missing_usb).is_none());
    state.slots.close(usb_ticket).unwrap();
    state.slots.retired(usb_ticket).unwrap();
    state.stop().await;
}

#[tokio::test]
async fn t2890_pause_requires_current_lease_and_reports_original_output_retention() {
    let mut state = crate::monitor::tests::fixture();
    let prepared = crate::session::prepare_extra_session(&state.config.extra, 0).unwrap();
    state.config.tablet = attachment::Attachment::new(prepared.settings);
    state.change_primary(&Some("paused-tablet".into()));
    state.ready.insert("paused-tablet".into());
    let target = DisplayOwner::Adb("paused-tablet".into());
    let ticket = state.slots.reserve(target.clone(), 0).unwrap();
    let (control, workers) = blent::display_quiescence::channel(1).unwrap();
    state.config.tablet.bind_display_work(control);
    let (card, card_rx) = tokio::sync::watch::channel(Some(7));
    let (_display, display_rx) = tokio::sync::watch::channel(true);
    let (_stop, stop_rx) = tokio::sync::watch::channel(false);
    let _original = crate::layout_session::Session::publish(
        0,
        &state.config.tablet,
        card_rx,
        &display_rx,
        &stop_rx,
    )
    .unwrap();
    verify_pause_commands(&mut state, ticket, target, &workers[0], &card);
}

fn verify_pause_commands(
    state: &mut Monitor,
    ticket: DisplayTicket,
    target: DisplayOwner,
    participant: &blent::display_quiescence::Participant,
    card: &tokio::sync::watch::Sender<Option<u32>>,
) {
    let owner = "a".repeat(64);
    let command = |paused| Command::Pause {
        owner: owner.clone(),
        target: target.clone(),
        expected: ticket.lease(),
        paused,
    };
    let phase = |state: &Monitor| snapshot(state, &owner).assignments[0].phase;
    assert_eq!(phase(state), Phase::PauseReady);
    assert!(apply(state, &"b".repeat(64), &command(true)).is_err());
    apply(state, &owner, &command(true)).unwrap();
    assert_eq!(phase(state), Phase::Pausing);
    assert!(apply(state, &owner, &command(false)).is_err());
    assert!(participant.acknowledge(&participant.pending().unwrap()));
    assert_eq!(phase(state), Phase::Paused);
    apply(state, &owner, &command(false)).unwrap();
    assert_eq!(phase(state), Phase::PauseReady);
    apply(state, &owner, &command(true)).unwrap();
    assert!(participant.acknowledge(&participant.pending().unwrap()));
    card.send_replace(None);
    card.send_replace(Some(7));
    assert_eq!(phase(state), Phase::PauseFailed);
    assert_eq!(state.slots.ticket(&target), Some(ticket));
    apply(
        state,
        &owner,
        &Command::Set {
            owner: owner.clone(),
            target,
            enabled: false,
            expected: Some(ticket.lease()),
        },
    )
    .unwrap();
    assert_eq!(phase(state), Phase::Stopping);
}
