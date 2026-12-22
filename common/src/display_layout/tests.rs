//! T2816 portable layout planner.
use super::*;

fn output(key: u32, x: i64, y: i64, width: i64, height: i64) -> Output {
    Output {
        key,
        stable: Some(key.to_string()),
        label: format!("Display {key}"),
        bounds: Rect {
            x,
            y,
            width,
            height,
        },
        pixels: (width as u32, height as u32),
        scale: (1, 1),
        rotation: Rotation::Identity,
        primary: key == 1,
        mirror: None,
    }
}

fn scene() -> Snapshot {
    Snapshot {
        revision: 1,
        outputs: vec![
            output(1, 0, 0, 3840, 2160),
            output(2, -1280, 1360, 1280, 800),
        ],
        assignment: Some(Assignment {
            tablet: Identity::Adb("tablet".into()),
            generation: 4,
            output: 2,
        }),
        unavailable: None,
    }
}

#[test]
fn t2816_relative_snap_rotation_and_fractional_scaling() {
    let mut snapshot = scene();
    snapshot.outputs[0].rotation = Rotation::Clockwise90;
    snapshot.outputs[0].scale = (3, 2);
    snapshot.outputs[0].pixels = (3240, 5760);
    for (x, y, edge, offset, unchanged) in [
        (-1280, 1355, Position::Left, 1360, true),
        (3840, 678, Position::Right, 680, false),
        (0, -800, Position::Above, 0, false),
        (304, 2160, Position::Below, 304, false),
    ] {
        let placement = snapshot.snap(x, y, 10).unwrap();
        assert_eq!(
            placement,
            Placement {
                anchor: 1,
                edge,
                offset
            }
        );
        let request = snapshot.request(placement).unwrap();
        let plan = snapshot.plan(&request).unwrap();
        assert_eq!(plan.unchanged, unchanged);
        assert_eq!(plan.bounds.width, 1280);
    }
}

#[test]
fn t2816_stale_ownership_and_mirrored_groups() {
    let mut s = scene();
    let request = s.request(s.snap(3840, 0, 0).unwrap()).unwrap();
    s.revision += 1;
    assert!(s.plan(&request).is_err());
    s.revision -= 1;
    s.assignment.as_mut().unwrap().generation += 1;
    assert!(s.plan(&request).is_err());
    s.assignment.as_mut().unwrap().generation -= 1;
    s.outputs.push(output(3, 0, 0, 3840, 2160));
    assert!(s.validate().is_err());
    s.outputs[0].mirror = Some(1);
    s.outputs[2].mirror = Some(1);
    assert!(s.plan(&request).is_ok());
    s.outputs[1].mirror = Some(2);
    assert!(s.plan(&request).is_err());
    s.unavailable = Some("Read only".into());
    assert!(s.plan(&request).is_err());
}

#[test]
fn t2816_bounded_edge_ranges_and_identity_rejection() {
    let mut s = scene();
    s.outputs.push(output(3, 3840, 0, 1280, 800));
    let mut p = Placement {
        anchor: 1,
        edge: Position::Right,
        offset: 0,
    };
    for offset in [
        i64::MIN,
        -801,
        -800,
        -799,
        0,
        799,
        800,
        2159,
        2160,
        i64::MAX,
    ] {
        p.offset = offset;
        assert_eq!(s.request(p).is_ok(), (800..2160).contains(&offset));
    }
    for value in [i64::MIN, -LIMIT - 1, LIMIT + 1, i64::MAX] {
        assert!(s.snap(value, 0, 0).is_err());
        assert!(s.snap(0, 0, value).is_err());
        s.outputs[0].bounds.width = value;
        assert!(s.validate().is_err());
    }
    s.outputs[0].bounds.width = 3840;
    for anchor in [0, 2, u32::MAX] {
        assert!(s
            .request(Placement {
                anchor,
                offset: 0,
                ..p
            })
            .is_err());
    }
}

#[test]
fn t2816_inventory_limits_and_duplicate_identity() {
    let mut s = scene();
    s.outputs[0].stable = Some("2".into());
    assert!(s.validate().is_err());
    s.outputs[0].stable = None;
    s.outputs[0].key = 2;
    assert!(s.validate().is_err());
    s.outputs[0].key = 1;
    s.assignment = None;
    assert!(s.tablet().is_err());
    s.outputs.truncate(1);
    s.assignment = scene().assignment;
    assert!(s.validate().is_err());
    s.assignment.as_mut().unwrap().output = 1;
    assert!(s.snap(0, 0, 0).is_err());
    s.outputs.clear();
    assert!(s.validate().is_err());
    s.outputs = (0..128).map(|i| output(i, i64::from(i), 0, 1, 1)).collect();
    assert!(s.validate().is_ok());
    s.outputs.push(output(129, 129, 0, 1, 1));
    assert!(s.validate().is_err());
}

#[test]
fn t2816_wire_roundtrip_and_rejection() {
    let mut s = scene();
    let mut wire = serde_json::to_value(&s).unwrap();
    assert_eq!(serde_json::from_value::<Snapshot>(wire.clone()).unwrap(), s);
    wire["outputs"][0]["native"] = serde_json::json!(42);
    assert!(serde_json::from_value::<Snapshot>(wire).is_err());
    let p = s.snap(0, 0, 0).unwrap();
    let request = s.request(p).unwrap();
    let mut wire = serde_json::to_value(&request).unwrap();
    assert_eq!(
        serde_json::from_value::<Request>(wire.clone()).unwrap(),
        request
    );
    wire["placement"]["edge"] = serde_json::json!("diagonal");
    assert!(serde_json::from_value::<Request>(wire).is_err());
    s.unavailable = Some("\n".into());
    assert!(s.validate().is_err());
}

#[cfg(feature = "storage")]
#[test]
fn t2818_layout_rebinds_by_stable_anchor_and_exact_tablet() {
    use preferences::*;
    assert!(path().unwrap().ends_with("blent/display-layouts.json"));
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("test/layouts.json");
    let mut scene = scene();
    let tablet = Identity::Adb("tablet".into());
    let other = Identity::Adb("other".into());
    assert!(load(&file, &tablet).unwrap().is_none());
    let request = scene.request(scene.snap(-1280, 1360, 0).unwrap()).unwrap();
    let saved = Saved::from_request(&scene, &request).unwrap().unwrap();
    assert!(saved.restore(&scene).unwrap().is_none());
    save(&file, &tablet, Some(saved)).unwrap();
    assert!(load(&file, &other).unwrap().is_none());
    scene.revision += 1;
    scene.outputs[0].key = 42;
    scene.outputs[1].bounds.y = 0;
    scene.assignment.as_mut().unwrap().generation += 1;
    let saved = load(&file, &tablet).unwrap().unwrap();
    let refreshed = saved.restore(&scene).unwrap().unwrap();
    assert_eq!(refreshed.placement.anchor, 42);
    assert_eq!(refreshed.placement.offset, 1360);
    assert_eq!(refreshed.revision, 2);
    assert!(Saved::from_request(&scene, &request).is_err());
    scene.outputs[0].stable = None;
    assert!(saved.restore(&scene).is_err());
    assert!(Saved::from_request(&scene, &refreshed).unwrap().is_none());
    save(&file, &other, Some(saved)).unwrap();
    save(&file, &tablet, None).unwrap();
    assert!(load(&file, &tablet).unwrap().is_none());
    assert!(load(&file, &other).unwrap().is_some());
}

#[cfg(feature = "storage")]
#[test]
fn t2818_bounded_layout_records_preserve_invalid_input() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("test.json");
    let tablet = Identity::Adb("tablet".into());
    for bytes in [
        vec![0; 65537],
        vec![],
        br#"{}"#.to_vec(),
        br#"[[{"serial":"tablet"},{"anchor":"","edge":"left","offset":0}]]"#.to_vec(),
    ] {
        std::fs::write(&file, &bytes).unwrap();
        assert!(preferences::save(&file, &tablet, None).is_err());
        assert_eq!(std::fs::read(&file).unwrap(), bytes);
    }
}

/// T2880: the offset bounds are layout logic and stay in the portable build.
#[test]
fn t2818_layout_offsets_outside_the_desktop_are_rejected() {
    for offset in [i64::MIN, -801, -800, 2160, 2161, i64::MAX] {
        let scene = scene();
        let placement = Placement {
            anchor: 1,
            edge: Position::Left,
            offset,
        };
        assert!(scene.request(placement).is_err());
    }
}
