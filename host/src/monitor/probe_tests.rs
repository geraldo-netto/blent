//! T413: unknown package observations cannot replace an attached controller.
use super::*;
use std::os::unix::fs::PermissionsExt;

#[test]
fn t413_package_probe_requires_known_exit_and_response_shape() {
    use std::os::unix::process::ExitStatusExt;
    for (code, stdout, stderr, expected) in [
        (0, "package:/base.apk\npackage:/split.apk\n", "", Some(true)),
        (0, "", "", None),
        (1, "", "", Some(false)),
        (1, "", "error: offline", None),
        (9, "", "", None),
        (0, "error: unavailable", "", None),
        (0, "package:/base.apk\nerror: partial response", "", None),
        (1, "package:/base.apk", "", None),
    ] {
        let output = std::process::Output {
            status: std::process::ExitStatus::from_raw(code << 8),
            stdout: stdout.as_bytes().to_vec(),
            stderr: stderr.as_bytes().to_vec(),
        };
        assert_eq!(
            crate::package_presence(&output),
            expected,
            "T413: {code} {stdout} {stderr}"
        );
    }
}

fn package_adb(root: &std::path::Path) -> PathBuf {
    let path = root.join("adb");
    std::fs::write(
        &path,
        r#"#!/bin/sh
if [ "$4" = getprop ]; then
    if [ -f "$0.identity" ]; then cat "$0.identity"; else echo "$2-identity"; fi
    exit 0
fi
if [ "$4" = pm ]; then
    if [ -f "$0.fail-all" ] || { [ "$2" = OLD ] && [ -f "$0.fail" ]; }; then
        echo 'error: transport unavailable' >&2
        exit 1
    fi
    if [ "$2" = OLD ] && [ -f "$0.absent" ]; then exit 1; fi
    echo package:/data/app/blent/base.apk
fi
"#,
    )
    .unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    path
}

async fn refresh(state: &mut Monitor) {
    state
        .discovery
        .refresh(vec!["OLD".into(), "NEW".into()], &state.config.adb);
    for _ in 0..2 {
        let (serial, identity) =
            tokio::time::timeout(Duration::from_secs(2), state.discovery.next())
                .await
                .unwrap()
                .unwrap();
        state.probe_ready(serial, identity);
    }
    state.reconcile().await;
}

#[tokio::test]
async fn t413_unknown_package_probe_preserves_assignment_and_geometry() {
    let root = tempfile::tempdir().unwrap();
    let adb = package_adb(root.path());
    let mut state = super::tests::fixture();
    state.config.adb = adb.to_str().unwrap().into();
    state.config.extra.max_tablets = 1;
    state.slots = Slots::new(1).unwrap();
    state.current = Some("OLD".into());
    state.ready.insert("OLD".into());
    state
        .slots
        .reserve(DisplayOwner::Adb("OLD".into()), 0)
        .unwrap();
    let prepared = session::Spec {
        capture: Default::default(),
        ports: (0, 0),
        token: None,
        devices: blent_config::InputDevices::NONE,
    }
    .prepare(watch::channel(false).0)
    .unwrap();
    state.config.tablet = prepared.tablet.clone();
    state.config.tablet.begin(Some("OLD-identity".into()));
    refresh(&mut state).await;
    prepared.settings.send_modify(|s| {
        s.geometry.width = 1280;
        s.geometry.height = 800;
        s.geometry_ready = true;
    });
    let accepted = state.config.tablet.lease();
    std::fs::write(adb.with_extension("fail"), "").unwrap();
    refresh(&mut state).await;
    let current = state.current.clone();
    let remained = accepted.apply(|| {});
    let geometry_ready = prepared.settings.borrow().geometry_ready;
    state.stop().await;
    assert_eq!(
        current.as_deref(),
        Some("OLD"),
        "T413: unknown is not package absence"
    );
    assert!(
        remained,
        "T413: transient query retired accepted controller"
    );
    assert!(
        geometry_ready,
        "T413: transient query invalidated negotiated geometry"
    );
}

#[tokio::test]
async fn t413_unknown_initial_probe_is_not_eligible_and_absence_is_confirmed() {
    let root = tempfile::tempdir().unwrap();
    let adb = package_adb(root.path());
    let mut discovery = discovery::Discovery::new(Duration::ZERO);
    std::fs::write(adb.with_extension("fail"), "").unwrap();
    discovery.refresh(vec!["OLD".into()], adb.to_str().unwrap());
    discovery.next().await.unwrap();
    assert!(discovery.eligible().is_empty());
    std::fs::remove_file(adb.with_extension("fail")).unwrap();
    discovery.refresh(vec!["OLD".into()], adb.to_str().unwrap());
    discovery.next().await.unwrap();
    assert_eq!(discovery.eligible(), ["OLD"]);
    std::fs::write(adb.with_extension("absent"), "").unwrap();
    discovery.refresh(vec!["OLD".into()], adb.to_str().unwrap());
    discovery.next().await.unwrap();
    assert!(discovery.eligible().is_empty());
    discovery.stop().await;
}

#[tokio::test]
async fn t1546_stable_usb_skips_only_redundant_package_probes() {
    let dir = tempfile::tempdir().unwrap();
    let adb = dir.path().join("adb");
    std::fs::write(
        &adb,
        r#"#!/bin/sh
echo "$4" >> "$0.calls"
if [ "$4" = getprop ]; then cat "$0.id"; else echo package:/app/blent.apk; fi
"#,
    )
    .unwrap();
    std::fs::set_permissions(&adb, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut discovery = discovery::Discovery::new(Duration::from_secs(10));
    for (serial, id) in [
        ("USB", "original"),
        ("USB", "original"),
        ("USB", "replacement"),
        ("remote:5555", "original"),
        ("remote:5555", "original"),
        ("USB", "original"),
    ] {
        std::fs::write(adb.with_extension("id"), id).unwrap();
        discovery.refresh(vec![serial.into()], adb.to_str().unwrap());
        assert_eq!(discovery.next().await.unwrap().1.as_deref(), Some(id));
        assert_eq!(discovery.eligible(), [serial]);
    }
    discovery.stop().await;
    let calls = std::fs::read_to_string(adb.with_extension("calls")).unwrap();
    assert_eq!(calls.lines().filter(|line| *line == "getprop").count(), 6);
    assert_eq!(calls.lines().filter(|line| *line == "pm").count(), 5);
}

#[tokio::test]
async fn t2287_package_uncertainty_preserves_only_the_same_verified_tablet() {
    let dir = tempfile::tempdir().unwrap();
    let adb = package_adb(dir.path());
    for endpoint in ["USB", "remote:5555"] {
        let mut discovery = discovery::Discovery::new(Duration::ZERO);
        for (identity, failed, eligible) in [
            ("first", false, true),
            ("first", true, true),
            ("first", true, true),
            ("replacement", true, false),
            ("replacement", false, true),
            ("", true, false),
        ] {
            std::fs::write(adb.with_extension("identity"), identity).unwrap();
            let failure = adb.with_extension("fail-all");
            if failed {
                std::fs::write(failure, "").unwrap();
            } else if failure.exists() {
                std::fs::remove_file(failure).unwrap();
            }
            discovery.refresh(vec![endpoint.into()], adb.to_str().unwrap());
            let actual = discovery.next().await.unwrap().1;
            assert_eq!(actual.as_deref().unwrap_or_default(), identity);
            assert_eq!(
                !discovery.eligible().is_empty(),
                eligible,
                "{endpoint} {identity}"
            );
        }
        discovery.stop().await;
    }
}
