//! T497: metadata and launch preparation require no DRM device.
use super::*;
use std::os::unix::fs::PermissionsExt;

#[test]
fn t497_helper_command_prepares_private_edid_and_respects_card_priority() {
    let Ok(root) = std::env::var("BLENT_T497_HELPER_ROOT") else {
        let directory = tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "capture::helper::coverage_tests::t497_helper_command_prepares_private_edid_and_respects_card_priority", "--nocapture"])
            .env("BLENT_T497_HELPER_ROOT", directory.path())
            .env("HOME", directory.path()).env("XDG_RUNTIME_DIR", directory.path()).output().unwrap();
        assert!(
            output.status.success(),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    };
    let mut helper = HelperProcess::new();
    helper.card = Some(17);
    let mut config = CaptureConfig {
        helper_path: "/never/execute/helper".into(),
        geometry: crate::media::CaptureGeometry {
            width: 640,
            height: 480,
            fps: 90,
            stream_scale: 2,
            ..Default::default()
        },
        conversion_threads: 128,
        ..Default::default()
    };
    let fifo = Path::new(&root).join("unused.fifo");
    let arguments = |config: &CaptureConfig| {
        helper
            .command(config, &fifo)
            .unwrap()
            .as_std()
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
    };
    let args = arguments(&config);
    assert_eq!(
        &args[2..8],
        ["--fps", "90", "--conversion-threads", "128", "--scale", "2"]
    );
    assert_eq!(&args[args.len() - 2..], ["--preferred-card", "17"]);
    let edid = std::fs::read(&args[1]).unwrap();
    assert_eq!(edid.len(), 128);
    assert_eq!(
        edid.iter().fold(0u8, |sum, value| sum.wrapping_add(*value)),
        0
    );
    assert_eq!(
        Path::new(&args[1]),
        crate::edid::ensure_edid_sized(640, 480, 90, 310, 194, 0).unwrap()
    );
    // T1703: generated modes reject invalid product rates instead of clamping.
    for fps in [0, 9, 91, 120, u32::MAX] {
        let invalid = CaptureConfig {
            geometry: crate::media::CaptureGeometry {
                fps,
                ..config.geometry
            },
            ..config.clone()
        };
        assert!(
            helper.command(&invalid, &fifo).is_err(),
            "T1703 accepted FPS {fps}"
        );
    }
    config.card = Some(23);
    let args = arguments(&config);
    assert_eq!(&args[args.len() - 2..], ["--card", "23"]);
    assert!(!fifo.exists(), "T497 command construction started capture");
}

#[test]
fn t497_malformed_helper_reports_never_replace_the_last_valid_geometry() {
    let mut helper = HelperProcess::new();
    let publisher = helper.stdout_publisher();
    HelperProcess::publish_helper_line("STREAM_SIZE 640 480", &publisher);
    HelperProcess::publish_helper_line("MODE_CHANGED 1280 960 60", &publisher);
    for token in [
        "",
        "0",
        "-1",
        "4294967296",
        "NaN",
        "999999999999999999999",
        "x",
    ] {
        for line in [
            format!("STREAM_SIZE {token} 480"),
            format!("STREAM_SIZE 640 {token}"),
            format!("MODE_CHANGED {token} 960 60"),
            format!("MODE_CHANGED 1280 {token} 60"),
        ] {
            HelperProcess::publish_helper_line(&line, &publisher);
        }
    }
    assert_eq!(*helper.stream_rx.borrow(), Some((640, 480)));
    assert_eq!(
        *helper.mode_rx.borrow(),
        Some(DetectedMode {
            width: 1280,
            height: 960,
            refresh: 60
        })
    );
}

#[tokio::test]
async fn t497_helper_handshake_reports_eof_bad_numbers_and_invalid_utf8() {
    for (script, expected) in [
        ("printf 'noise\\nEVDI_CONNECTED card17\\n'", Some(17)),
        ("printf 'EVDI_CONNECTED card-1\\n'", None),
        ("printf 'noise\\n'", None),
        ("printf '\\377\\n'", None),
    ] {
        let mut child = Command::new("/bin/sh")
            .args(["-c", script])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut lines = HelperLines::new(child.stdout.take().unwrap());
        let result = HelperProcess::await_helper_card(&mut lines).await;
        assert_eq!(result.ok(), expected, "T497 script: {script}");
        assert!(child.wait().await.unwrap().success());
    }
}

#[test]
fn t1496_equal_geometry_displays_get_distinct_stable_edids() {
    if std::env::var_os("BLENT_T1496_PRIVATE").is_none() {
        let root = tempfile::tempdir().unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "capture::helper::coverage_tests::t1496_equal_geometry_displays_get_distinct_stable_edids", "--nocapture"])
            .env("BLENT_T1496_PRIVATE", "1").env("HOME", root.path()).output().unwrap();
        assert!(
            output.status.success(),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    let helper = HelperProcess::new();
    let mut paths = Vec::new();
    let mut identities = Vec::new();
    for instance in [0, 1, 0] {
        let config = CaptureConfig {
            instance,
            geometry: crate::media::CaptureGeometry {
                width: 1280,
                height: 800,
                fps: 60,
                ..Default::default()
            },
            ..Default::default()
        };
        let command = helper
            .command(&config, Path::new("/never/open/fifo"))
            .unwrap();
        let path = std::path::PathBuf::from(command.as_std().get_args().nth(1).unwrap());
        let edid = std::fs::read(&path).unwrap();
        assert_eq!(
            edid.iter().fold(0u8, |sum, byte| sum.wrapping_add(*byte)),
            0
        );
        paths.push(path);
        identities.push(edid);
    }
    assert_ne!(
        paths[0], paths[1],
        "T1496 cache filename aliases display identities"
    );
    assert_ne!(
        identities[0], identities[1],
        "T1496 same-model displays have identical EDIDs"
    );
    assert_eq!(paths[0], paths[2]);
    assert_eq!(identities[0], identities[2]);
}
