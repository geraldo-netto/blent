use super::*;
use crate::vdisplay::EvdiConnector;
use blent_config::{display_layout::Placement, Position};
use std::cell::{Cell, RefCell};

fn owner() -> Owner {
    Owner {
        tablet: Identity::Adb("test".into()),
        generation: 3,
        card: 2,
    }
}
fn connector() -> EvdiConnector {
    let bytes = blent_config::edid::Mode {
        width: 1280,
        height: 800,
        width_mm: 210,
        height_mm: 140,
        refresh: 60,
        instance: 2,
    }
    .encode("Blent")
    .unwrap();
    EvdiConnector {
        name: "DVI-I-1".into(),
        card: 2,
        connected: true,
        edid: bytes.into(),
    }
}
fn listing() -> String {
    use std::fmt::Write;
    let mut text=String::from("Screen 0: minimum 8 x 8\nHDMI-1 connected primary 3840x2160+0+0 (0x10) normal (normal left)\n\tIdentifier: 0x11\n\tTransform: 1 0 0\n\t 0 1 0\n\t 0 0 1\nDP-1 disconnected (normal left)\nDVI-I-2-1 connected 1280x800+3840+0 (0x21) normal (normal left)\n\tIdentifier: 0x22\n\tTransform: 1 0 0\n\t 0 1 0\n\t 0 0 1\n\tEDID:\n");
    for row in connector().edid.chunks(16) {
        text.push('\t');
        for byte in row {
            write!(&mut text, "{byte:02x}").unwrap();
        }
        text.push('\n');
    }
    text
}
fn original() -> Snapshot {
    inventory::snapshot(
        randr::parse(&listing()).unwrap(),
        Some(owner()),
        &[connector()],
    )
    .unwrap()
}
fn request(before: &Snapshot) -> Request {
    before
        .request(Placement {
            anchor: 17,
            edge: Position::Left,
            offset: 1360,
        })
        .unwrap()
}
#[test]
fn t2817_unique_original_and_current_card_required() {
    let screens = randr::parse(&listing()).unwrap();
    assert_eq!(original().assignment.unwrap().output, 34);
    for card in [0, 1, 3, u32::MAX] {
        let stale = Owner { card, ..owner() };
        assert!(
            inventory::snapshot(screens.clone(), Some(stale), &[connector()])
                .unwrap()
                .tablet()
                .is_err()
        );
    }
    let other = EvdiConnector {
        card: 4,
        ..connector()
    };
    let ambiguous =
        inventory::snapshot(screens.clone(), Some(owner()), &[connector(), other]).unwrap();
    assert!(ambiguous.assignment.is_none());
    let mut cloned = screens.clone();
    cloned[0].0.stable = cloned[1].0.stable.clone();
    let result = inventory::snapshot(cloned, Some(owner()), &[connector()]).unwrap();
    assert!(result.assignment.is_none());
    assert!(result.outputs.iter().all(|o| o.stable.is_none()));
    let mut mirrors = screens;
    mirrors[0].0.bounds = mirrors[1].0.bounds;
    assert!(inventory::snapshot(mirrors, Some(owner()), &[connector()])
        .unwrap()
        .tablet()
        .is_err());
}

#[test]
fn t2817_invalid_and_changed_native_modes() {
    for field in [
        "0x800+3840+0",
        "1x1+65536+0",
        "1x1+-1+0",
        "65536x1+0+0",
        "1x1+0",
        "18446744073709551616x1+0+0",
    ] {
        let value = listing().replace("1280x800+3840+0", field);
        assert!(randr::parse(&value)
            .and_then(|v| inventory::snapshot(v, None, &[]))
            .is_err());
    }
    for field in ["left", "right", "inverted", "other"] {
        let value = listing().replace("normal (normal", &format!("{field} (normal"));
        assert_eq!(randr::parse(&value).is_err(), field == "other");
    }
    assert!(randr::parse(&listing().replace("1 0 0", "2 0 0")).is_err());
    let changed = randr::parse(&listing().replace("(0x21)", "(0xff)")).unwrap();
    let after = inventory::snapshot(changed, Some(owner()), &[connector()]).unwrap();
    assert!(after.plan(&request(&original())).is_err());
}

fn kwin() -> serde_json::Value {
    serde_json::json!({"outputs":[{"id":7,"enabled":true,"name":"DVI-I-1","priority":1,"scale":1.75,"rotation":2,"size":{"width":800,"height":1280},"pos":{"x":-458,"y":0}},{"enabled":false}]})
}
#[test]
fn t2817_kscreen_coordinates_and_duplicate_drm_names() {
    let temp = tempfile::tempdir().unwrap();
    for index in 2..=3 {
        let folder = temp.path().join(format!("card{index}-DVI-I-1"));
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("edid"), connector().edid).unwrap();
        std::fs::write(folder.join("status"), "connected\n").unwrap();
        let data = wayland::parse(kwin().to_string().as_bytes(), temp.path()).unwrap();
        let s = inventory::snapshot(data, Some(owner()), &[connector()]).unwrap();
        assert_eq!(s.outputs[0].pixels, (1280, 800));
        assert_eq!(
            s.outputs[0].bounds,
            Rect {
                x: -458,
                y: 0,
                width: 458,
                height: 732
            }
        );
        assert_eq!(s.assignment.is_some(), index == 2);
    }
}

#[test]
fn t2817_kscreen_validation() {
    let dir = tempfile::tempdir().unwrap();
    for value in 0..=255 {
        let mut input = kwin();
        input["outputs"][0]["rotation"] = value.into();
        let screens = wayland::parse(input.to_string().as_bytes(), dir.path());
        assert_eq!(screens.is_ok(), matches!(value, 1 | 2 | 4 | 8));
    }
    for scale in [0., -1., 1e19, 1e-18] {
        let mut input = kwin();
        input["outputs"][0]["scale"] = scale.into();
        assert!(wayland::parse(input.to_string().as_bytes(), dir.path()).is_err());
    }
}

#[test]
fn t2817_apply_preserves_monitor_offsets_and_skips_equivalent() {
    let state = RefCell::new(original());
    let req = request(&state.borrow());
    let after = transact(
        &req,
        || Ok(state.borrow().clone()),
        |before, next| {
            assert_eq!(
                Adapter::Randr.arguments(before, next)?,
                ["--output", "0x11", "--pos", "1280x0", "--output", "0x22", "--pos", "0x1360"]
            );
            assert_eq!(
                Adapter::Kscreen.arguments(before, next)?,
                ["output.17.position.1280,0", "output.34.position.0,1360"]
            );
            state.replace(next.clone());
            Ok(true)
        },
    )
    .unwrap();
    assert_eq!(after.outputs[0].pixels, (3840, 2160));
    assert!(after.outputs[0].primary);
    assert_eq!(
        transact(&request(&after), || Ok(after.clone()), |_, _| panic!()).unwrap(),
        after
    );
    assert!(transact(&req, || Ok(after.clone()), |_, _| panic!()).is_err());
}
#[test]
fn t2817_rollback_requires_exact_ownership() {
    for preserve in [true, false] {
        let state = RefCell::new(original());
        let count = Cell::new(0);
        let req = request(&state.borrow());
        let error = transact(
            &req,
            || Ok(state.borrow().clone()),
            |_, next| {
                count.set(count.get() + 1);
                let mut observed = next.clone();
                if !preserve {
                    observed.assignment = None;
                }
                state.replace(observed);
                Ok(false)
            },
        )
        .unwrap_err();
        assert_eq!(count.get(), if preserve { 2 } else { 1 });
        assert_eq!(error.to_string().contains("restored"), preserve);
    }
}

#[test]
fn t2817_private_randr_inventory() {
    let case = "output_layout::tests::t2817_private_randr_inventory";
    if std::env::var_os("BLENT_T2817_XVFB").is_none() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
        let result = Command::new("xvfb-run")
            .arg("-a")
            .arg(std::env::current_exe().unwrap())
            .args(["--exact", case, "--nocapture"])
            .env("XDG_SESSION_TYPE", "x11")
            .env("XDG_RUNTIME_DIR", dir.path())
            .env("BLENT_T2817_XVFB", "1")
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{} {}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        return;
    }
    let guard = lease().unwrap();
    assert!(lease().is_err());
    drop(guard);
    let current = snapshot(|| None).unwrap();
    assert_eq!(current.outputs.len(), 1);
    assert_eq!(current.outputs[0].label, "screen");
    assert_eq!(current.outputs[0].pixels, (1280, 1024));
    let error = apply(|| None, &request(&original())).unwrap_err();
    assert!(error.to_string().contains("changed"), "{error:#}");
    let mut initial = current.clone();
    initial.outputs[0].bounds.x = 20;
    assert!(Adapter::Randr.write(&initial, &current).unwrap());
    assert_eq!(snapshot(|| None).unwrap(), current);
}

#[test]
fn t2817_capabilities_follow_the_current_session() {
    let test = "output_layout::tests::t2817_capabilities_follow_the_current_session";
    if let Some(kind) = std::env::var_os("BLENT_T2817_SESSION") {
        let result = snapshot(|| None);
        if kind == "wayland" {
            let inventory = result.unwrap();
            assert_eq!(inventory.outputs[0].label, "DVI-I-1");
            assert!(inventory.unavailable.is_some());
        } else {
            assert!(result.is_err());
        }
        return;
    }
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let command = dir.path().join("kscreen-doctor");
    std::fs::write(
        &command,
        format!("#!/bin/sh\n[ \"$1\" = -j ] || exit 1\necho '{}'\n", kwin()),
    )
    .unwrap();
    std::fs::set_permissions(&command, std::fs::Permissions::from_mode(0o700)).unwrap();
    for kind in ["wayland", "unknown"] {
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", test, "--nocapture"])
            .env("BLENT_T2817_SESSION", kind)
            .env("XDG_SESSION_TYPE", kind)
            .env("PATH", dir.path())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
