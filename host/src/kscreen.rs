//! Shared access to the compositor's output inventory.
use blent_config::commands::AsyncCommandExt;
use serde_json::Value;
use tokio::process::Command;
use tracing::{info, warn};

use crate::display_desktop::DisplayOutput;

use blent_config::desktop::KSCREEN_DOCTOR;

pub(crate) fn output_from_json(value: &Value) -> DisplayOutput {
    DisplayOutput {
        id: value
            .get("id")
            .and_then(Value::as_u64)
            .and_then(|id| u32::try_from(id).ok()),
        name: value.get("name").and_then(Value::as_str).map(str::to_owned),
        enabled: value
            .get("enabled")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        // Current KScreen inventories designate priority 1 as primary.
        primary: value.get("priority").and_then(Value::as_u64) == Some(1),
        position: value
            .pointer("/pos/x")
            .and_then(Value::as_i64)
            .zip(value.pointer("/pos/y").and_then(Value::as_i64)),
        pixel_size: (
            integer(value, "/size/width"),
            integer(value, "/size/height"),
        ),
        scale: value
            .get("scale")
            .map_or(1.0, |v| v.as_f64().unwrap_or(0.0)),
        icc_profile: value
            .get("iccProfilePath")
            .and_then(Value::as_str)
            .unwrap_or("")
            .into(),
    }
}

fn integer(value: &Value, path: &str) -> i64 {
    value.pointer(path).and_then(Value::as_i64).unwrap_or(0)
}

#[derive(Debug, PartialEq)]
pub enum ParseError {
    InvalidJson,
    MissingOutputs,
}

pub fn parse(bytes: &[u8]) -> Result<Vec<DisplayOutput>, ParseError> {
    let value: Value = serde_json::from_slice(bytes).map_err(|_| ParseError::InvalidJson)?;
    let outputs = value
        .get("outputs")
        .and_then(Value::as_array)
        .ok_or(ParseError::MissingOutputs)?;
    Ok(outputs.iter().map(output_from_json).collect())
}

async fn fetch_with(mut command: tokio::process::Command) -> std::io::Result<std::process::Output> {
    command.arg("-j").output_bounded().await
}

/// Parseable output remains usable even when the command exits nonzero.
async fn outputs_using(program: &std::ffi::OsStr) -> Option<Vec<DisplayOutput>> {
    parse_result(fetch_with(tokio::process::Command::new(program)).await)
}

pub(crate) async fn outputs_with(
    commands: &dyn crate::native_commands::CommandPort,
) -> Option<Vec<DisplayOutput>> {
    parse_result(commands.output(KSCREEN_DOCTOR, &["-j"]).await)
}

fn parse_result(result: std::io::Result<std::process::Output>) -> Option<Vec<DisplayOutput>> {
    parse(&result.ok()?.stdout).ok()
}

pub(crate) async fn listing() -> Option<String> {
    let output = Command::new(KSCREEN_DOCTOR)
        .arg("-o")
        .output_bounded()
        .await
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

pub(crate) async fn diagnostic_inventory(
    program: &std::ffi::OsStr,
) -> Result<Option<Vec<DisplayOutput>>, ParseError> {
    let Ok(response) = fetch_with(Command::new(program)).await else {
        return Ok(None);
    };
    // Preserve doctor's lossy diagnostic decoding; mapping consumes strict bytes.
    parse(String::from_utf8_lossy(&response.stdout).as_bytes()).map(Some)
}

pub(crate) async fn place(
    evdi_names: &[String],
    position: crate::config::Position,
    program: &std::ffi::OsStr,
) {
    if evdi_names.is_empty() {
        warn!("No EVDI connector found in sysfs — cannot enable the virtual display");
        return;
    }

    // Retry: KWin may not have registered the new EVDI device yet.
    // Use -j (JSON) rather than the plain "-o" text listing: newer
    // kscreen-doctor versions emit ANSI color codes in "-o" output
    // unconditionally, even when piped to a non-tty, which broke the
    // old line-based "Output:"/"Geometry:" parser (it silently matched
    // nothing, since every line actually starts with an escape code).
    for attempt in 0..15 {
        if attempt > 0 {
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        }
        let Ok(lease) = crate::output_layout::lease() else {
            continue;
        };
        let Some(outputs) = outputs_using(program).await else {
            continue;
        };
        let Some(plan) = placement(&outputs, evdi_names, position) else {
            continue;
        };
        if plan.already_applied {
            return;
        }
        apply_display_placement(&plan, position, program, lease).await;
        return;
    }

    warn!("EVDI output did not appear in kscreen-doctor within 3s");
}

pub async fn apply_display_placement(
    plan: &Placement,
    position: crate::config::Position,
    program: &std::ffi::OsStr,
    lease: crate::output_layout::Lease,
) {
    info!(
        "Enabling EVDI output.{} at ({}, {}) — {:?} of the other screens",
        plan.id, plan.x, plan.y, position
    );
    if plan.shifts_desktop() {
        info!(
            "  Shifting the other screens by ({}, {}) to keep the layout at the origin",
            plan.shift_x, plan.shift_y
        );
    }
    // Apply the whole layout in one compositor transaction.
    let mut command = std::process::Command::new(program);
    command.args(plan.arguments());
    let result = tokio::task::spawn_blocking(move || {
        let _lease = lease;
        crate::output_layout::run(&mut command)
    })
    .await
    .unwrap_or_else(|err| Err(std::io::Error::other(err)));
    match result {
        Ok(output) if output.status.success() => info!("kscreen-doctor enable+position: ok"),
        Ok(output) => warn!(
            "kscreen-doctor failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ),
        Err(error) => warn!("kscreen-doctor error: {}", error),
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Geometry {
    id: u32,
    enabled: bool,
    x: i64,
    y: i64,
    width: i64,
    height: i64,
}

impl Geometry {
    fn from_output(out: &DisplayOutput, id: u32) -> Option<Self> {
        let (x, y) = if out.enabled { out.position? } else { (0, 0) };
        Some(Self {
            id,
            enabled: out.enabled,
            x,
            y,
            width: Self::logical_size(out.pixel_size.0, out.scale)?,
            height: Self::logical_size(out.pixel_size.1, out.scale)?,
        })
    }

    pub(crate) fn logical_size(raw: i64, scale: f64) -> Option<i64> {
        if !scale.is_finite() || scale <= 0.0 {
            return None;
        }
        // Pixel dimensions convert exactly. Reject saturation before casting
        // the fractional-scale ceiling (i64::MAX rounds up to 2^63 as f64).
        let size = (f64::from(u32::try_from(raw).ok()?) / scale).ceil();
        (1.0..i64::MAX as f64)
            .contains(&size)
            .then_some(size as i64)
    }

    fn translated(self, x: i64, y: i64, dx: i64, dy: i64) -> Option<(u32, i64, i64)> {
        let x = x.checked_add(dx)?;
        let y = y.checked_add(dy)?;
        x.checked_add(self.width)?;
        y.checked_add(self.height)?;
        Some((self.id, x, y))
    }

    fn already_placed(self, x: i64, y: i64, shift_x: i64, shift_y: i64) -> bool {
        self.enabled && self.x == x && self.y == y && shift_x == 0 && shift_y == 0
    }
}

#[derive(Clone, Copy, Default)]
struct Bounds {
    min_x: i64,
    min_y: i64,
    max_x: i64,
    max_y: i64,
}

impl Bounds {
    fn from_output(out: Geometry) -> Option<Self> {
        Some(Self {
            min_x: out.x,
            min_y: out.y,
            max_x: out.x.checked_add(out.width)?,
            max_y: out.y.checked_add(out.height)?,
        })
    }

    fn include(&mut self, other: Self) {
        self.min_x = self.min_x.min(other.min_x);
        self.min_y = self.min_y.min(other.min_y);
        self.max_x = self.max_x.max(other.max_x);
        self.max_y = self.max_y.max(other.max_y);
    }

    fn adjacent(self, position: crate::config::Position, tablet: Geometry) -> Option<(i64, i64)> {
        use crate::config::Position::*;
        Some(match position {
            Right => (self.max_x, self.min_y),
            Left => (self.min_x.checked_sub(tablet.width)?, self.min_y),
            Above => (self.min_x, self.min_y.checked_sub(tablet.height)?),
            Below => (self.min_x, self.max_y),
        })
    }
}

#[derive(Default)]
struct Scene {
    tablet: Option<Geometry>,
    others: Vec<Geometry>,
    bounds: Option<Bounds>,
}

impl Scene {
    fn from_outputs(outputs: &[DisplayOutput], evdi_names: &[String]) -> Option<Self> {
        let mut scene = Self::default();
        let mut ids = std::collections::HashSet::with_capacity(outputs.len());
        for output in outputs {
            let name = output.label();
            let id = output.id?;
            // Disabled outputs also occupy the compositor's command namespace.
            if !ids.insert(id) {
                return None;
            }
            if !name.is_empty() && evdi_names.iter().any(|candidate| candidate == name) {
                let geometry = Geometry::from_output(output, id)?;
                if scene.tablet.replace(geometry).is_some() {
                    return None;
                }
            } else if output.enabled {
                scene.add_other(Geometry::from_output(output, id)?)?;
            }
        }
        Some(scene)
    }

    fn add_other(&mut self, output: Geometry) -> Option<()> {
        let extent = Bounds::from_output(output)?;
        if let Some(bounds) = &mut self.bounds {
            bounds.include(extent);
        } else {
            self.bounds = Some(extent);
        }
        self.others.push(output);
        Some(())
    }

    fn placement(self, position: crate::config::Position) -> Option<Placement> {
        let tablet = self.tablet?;
        let (want_x, want_y) = match self.bounds {
            Some(bounds) => bounds.adjacent(position, tablet)?,
            None => (0, 0),
        };
        let bounds = self.bounds.unwrap_or_default();
        // KWin requires nonnegative coordinates. Normalize the entire layout
        // to the origin so changing placement remains idempotent.
        let shift_x = want_x.min(bounds.min_x).checked_neg()?;
        let shift_y = want_y.min(bounds.min_y).checked_neg()?;
        let (_, x, y) = tablet.translated(want_x, want_y, shift_x, shift_y)?;
        Some(Placement {
            id: tablet.id,
            x,
            y,
            shift_x,
            shift_y,
            already_applied: tablet.already_placed(x, y, shift_x, shift_y),
            moves: self
                .others
                .iter()
                .map(|out| out.translated(out.x, out.y, shift_x, shift_y))
                .collect::<Option<_>>()?,
        })
    }
}

pub struct Placement {
    pub id: u32,
    pub x: i64,
    pub y: i64,
    pub shift_x: i64,
    pub shift_y: i64,
    pub already_applied: bool,
    moves: Vec<(u32, i64, i64)>,
}

impl Placement {
    pub fn shifts_desktop(&self) -> bool {
        self.shift_x != 0 || self.shift_y != 0
    }

    pub fn arguments(&self) -> Vec<String> {
        let mut args = vec![
            format!("output.{}.enable", self.id),
            format!("output.{}.position.{},{}", self.id, self.x, self.y),
        ];
        if self.shifts_desktop() {
            for (id, x, y) in &self.moves {
                args.push(format!("output.{id}.position.{x},{y}"));
            }
        }
        args
    }
}

pub fn placement(
    outputs: &[DisplayOutput],
    evdi_names: &[String],
    position: crate::config::Position,
) -> Option<Placement> {
    Scene::from_outputs(outputs, evdi_names)?.placement(position)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Position;
    use serde_json::json;

    #[test]
    fn t1330_primary_selection_uses_only_current_priority() {
        for source in [
            json!({"primary": true}),
            json!({"priority": 2, "primary": true}),
            json!({"priority": 0, "primary": true}),
        ] {
            let outputs = inventory(&[source]);
            assert!(!outputs[0].primary, "T1330: obsolete flag granted priority");
        }
        let outputs = inventory(&[json!({"priority": 1, "primary": false})]);
        assert!(outputs[0].primary, "T1330: current priority was overridden");
    }

    #[test]
    fn t1330_invalid_priority_never_selects_a_primary() {
        for priority in [
            Value::Null,
            json!(true),
            json!("1"),
            json!(1.0),
            json!(-1),
            json!(u64::MAX),
            json!([]),
            json!({}),
        ] {
            let outputs = inventory(&[json!({"priority": priority, "primary": true})]);
            assert!(!outputs[0].primary, "T1330: invalid priority was accepted");
        }
    }

    #[test]
    fn t372_shared_inventory_preserves_placement_and_connector_identity() {
        let outputs = parse(include_bytes!("../../testdata/kscreen-inventory.json")).unwrap();
        let names = ["DVI-I-1".into()];
        let plan = placement(&outputs, &names, Position::Right).unwrap();
        assert!(plan.already_applied);
        assert_eq!((plan.x, plan.y), (3968, 0));
        assert_eq!((outputs[2].id, outputs[2].label()), (Some(3), "DVI-I-1"));
        assert!(outputs[2].enabled);
        assert_eq!(outputs[2].icc_profile, "/fixture/sRGB.icc");
        assert_eq!(outputs[3].label(), "HDMI-1");
        assert!(!outputs[3].enabled);
    }

    #[test]
    fn t372_parser_preserves_missing_and_wrong_type_defaults() {
        for source in [b"{}".as_slice(), b"{\"outputs\":false}"] {
            assert_eq!(parse(source).err(), Some(ParseError::MissingOutputs));
        }
        assert_eq!(parse(b"not json").err(), Some(ParseError::InvalidJson));
        let outputs = parse(br#"{"outputs":[{},null,{"name":7,"enabled":"true","id":-1,"scale":0,"size":{"width":120,"height":80}}]}"#).unwrap();
        for output in &outputs {
            assert_eq!(output.name, None);
            assert!(!output.enabled);
            assert_eq!(output.id, None);
        }
        assert_eq!(outputs[2].pixel_size, (120, 80));
        assert!(Geometry::from_output(&outputs[2], 1).is_none());
        assert_eq!(outputs[0].scale, 1.0);
    }

    #[tokio::test]
    async fn t372_inventory_command_is_injectable_and_preserves_json_on_failed_exit() {
        let mut command = tokio::process::Command::new("sh");
        command.args([
            "-c",
            "test \"$1\" = -j || exit 31; printf '%s' '{\"outputs\":[]}'; exit 7",
            "inventory-fixture",
        ]);
        let response = fetch_with(command).await.unwrap();
        assert_eq!(response.status.code(), Some(7));
        assert!(parse(&response.stdout).unwrap().is_empty());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn t1444_named_inventory_adapter_preserves_parse_and_spawn_results() {
        use std::os::unix::fs::PermissionsExt;
        let directory = tempfile::tempdir().unwrap();
        let program = directory.path().join("kscreen-doctor");
        for (body, valid) in [
            ("printf '%s' '{\"outputs\":[]}'; exit 7", true),
            ("printf '%s' 'invalid json'", false),
        ] {
            std::fs::write(
                &program,
                format!("#!/bin/sh\ntest \"$1\" = -j || exit 31\n{body}\n"),
            )
            .unwrap();
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
            let result = outputs_using(program.as_os_str()).await;
            assert_eq!(result.is_some(), valid);
            if let Some(outputs) = result {
                assert!(outputs.is_empty());
            }
        }
        std::fs::remove_file(&program).unwrap();
        assert!(outputs_using(program.as_os_str()).await.is_none());
    }

    fn inventory(outputs: &[Value]) -> Vec<DisplayOutput> {
        parse(&serde_json::to_vec(&json!({"outputs": outputs})).unwrap()).unwrap()
    }

    fn screen(id: u32, name: &str, enabled: bool, x: i64, y: i64) -> Value {
        json!({"id": id, "name": name, "enabled": enabled, "pos": {"x": x, "y": y},
            "size": {"width": 1000, "height": 500}, "scale": 1.0})
    }

    #[test]
    fn t2377_placement_requires_exact_output_ids() {
        let names = ["DVI-I-1".into()];
        let desktop = screen(1, "eDP-1", true, 0, 0);
        let tablet = screen(u32::MAX, "DVI-I-1", false, 0, 0);
        let outputs = inventory(&[desktop.clone(), tablet.clone()]);
        let plan = placement(&outputs, &names, Position::Left).unwrap();
        assert_eq!(
            plan.arguments(),
            [
                "output.4294967295.enable",
                "output.4294967295.position.0,0",
                "output.1.position.1000,0"
            ]
        );
        for id in [
            Value::Null,
            json!(false),
            json!(-1),
            json!("2"),
            json!(2.5),
            json!(4294967296_u64),
            json!(4294967297_u64),
            json!(u64::MAX),
        ] {
            for index in 0..2 {
                let mut screens = [desktop.clone(), tablet.clone()];
                screens[index]["id"] = id.clone();
                assert!(placement(&inventory(&screens), &names, Position::Left).is_none());
            }
        }
        let mut missing = tablet;
        missing.as_object_mut().unwrap().remove("id");
        assert!(placement(&inventory(&[desktop, missing]), &names, Position::Right).is_none());
    }

    #[test]
    fn t2377_ambiguous_snapshot_has_no_placement() {
        let names = ["DVI-I-1".into(), "DVI-I-2".into()];
        for other in [
            screen(2, "eDP-1", true, 0, 0),
            screen(2, "HDMI-1", false, 0, 0),
            screen(3, "DVI-I-1", false, 0, 0),
            screen(3, "DVI-I-2", true, 0, 0),
        ] {
            let mut screens = [screen(2, "DVI-I-1", false, 0, 0), other];
            for _ in 0..2 {
                assert!(placement(&inventory(&screens), &names, Position::Right).is_none());
                screens.reverse();
            }
        }
    }

    #[test]
    fn t2378_invalid_geometry_cannot_move_a_display() {
        let names = ["DVI-I-1".into()];
        for (field, invalid) in [
            ("size", Value::Null),
            ("size", json!({"width":0,"height":3})),
            ("size", json!({"width":10,"height":-1})),
            ("size", json!({"width":i64::MAX,"height":1})),
            ("scale", json!(0)),
            ("scale", json!(-1)),
            ("scale", json!("1.5")),
            ("scale", json!(1e-300)),
            ("pos", json!({"x":u64::MAX,"y":0})),
        ] {
            for index in 0..2 {
                let mut screens = [
                    screen(1, "eDP-1", true, 0, 0),
                    screen(2, "DVI-I-1", true, 0, 0),
                ];
                screens[index][field] = invalid.clone();
                assert!(placement(&inventory(&screens), &names, Position::Below).is_none());
            }
        }
    }

    #[test]
    fn t2378_extents_and_translations_stay_representable() {
        let names = ["DVI-I-1".into()];
        for (x, y, direction) in [
            (i64::MAX, 0, Position::Right),
            (0, i64::MAX, Position::Below),
            (i64::MIN, 0, Position::Left),
            (0, i64::MIN, Position::Above),
            (i64::MIN, 0, Position::Right),
            (0, i64::MIN, Position::Below),
            (i64::MAX - 1000, 0, Position::Right),
            (0, i64::MAX - 500, Position::Below),
            // The tablet fits, but shifting an existing screen would overflow.
            (i64::MAX - 1000, 0, Position::Left),
            (0, i64::MAX - 500, Position::Above),
        ] {
            let screens = [
                screen(1, "eDP-1", true, x, y),
                screen(2, "DVI-I-1", false, 0, 0),
                screen(3, "HDMI-1", true, -1500, -800),
            ];
            assert!(placement(&inventory(&screens), &names, direction).is_none());
        }
    }

    #[test]
    fn t298_fractional_scale_neighbors_do_not_overlap() {
        // KScreen's logicalSizeForOutputInt uses ceil for the occupied bounds.
        // 1920x1080 / 1.75 occupies 1098x618; 1280x800 occupies 732x458.
        let mut desktop = screen(1, "eDP-1", true, 0, 0);
        desktop["size"] = json!({"width": 1920, "height": 1080});
        desktop["scale"] = json!(1.75);
        let mut tablet = screen(2, "DVI-I-1", false, 0, 0);
        tablet["size"] = json!({"width": 1280, "height": 800});
        tablet["scale"] = json!(1.75);
        for (direction, x, y, shift_x, shift_y) in [
            (Position::Right, 1098, 0, 0, 0),
            (Position::Below, 0, 618, 0, 0),
            (Position::Left, 0, 0, 732, 0),
            (Position::Above, 0, 0, 0, 458),
        ] {
            let mut outputs = [desktop.clone(), tablet.clone()];
            let names = ["DVI-I-1".into()];
            let plan = placement(&inventory(&outputs), &names, direction).unwrap();
            assert_eq!(
                (plan.x, plan.y, plan.shift_x, plan.shift_y),
                (x, y, shift_x, shift_y),
                "T298: fractional-scale placement overlaps in {direction:?}"
            );
            outputs[0]["pos"] = json!({"x": shift_x, "y": shift_y});
            outputs[1]["pos"] = json!({"x": x, "y": y});
            outputs[1]["enabled"] = json!(true);
            assert!(
                placement(&inventory(&outputs), &names, direction)
                    .unwrap()
                    .already_applied
            );
        }
    }

    #[test]
    fn t171_scaled_layout_preserves_all_four_positions() {
        let mut desktop = screen(1, "eDP-1", true, 0, 0);
        desktop["size"] = json!({"width": 2560, "height": 1440});
        desktop["scale"] = json!(2.0);
        let outputs = [desktop, screen(2, "DVI-I-1", false, 0, 0)];
        for (position, x, y, shift_x, shift_y) in [
            (Position::Right, 1280, 0, 0, 0),
            (Position::Left, 0, 0, 1000, 0),
            (Position::Above, 0, 0, 0, 500),
            (Position::Below, 0, 720, 0, 0),
        ] {
            let plan = placement(&inventory(&outputs), &["DVI-I-1".into()], position).unwrap();
            assert_eq!(
                (plan.x, plan.y, plan.shift_x, plan.shift_y),
                (x, y, shift_x, shift_y)
            );
            assert!(!plan.already_applied);
            assert_eq!(
                plan.arguments()[..2],
                [
                    "output.2.enable".to_string(),
                    format!("output.2.position.{x},{y}")
                ]
            );
        }
    }

    #[test]
    fn t171_normalization_is_idempotent_and_preserves_other_outputs() {
        let outputs = [
            screen(1, "DVI-I-99", true, 0, 500),
            screen(2, "DVI-I-1", true, 0, 0),
        ];
        let above = placement(&inventory(&outputs), &["DVI-I-1".into()], Position::Above).unwrap();
        assert!(above.already_applied);
        let right = placement(&inventory(&outputs), &["DVI-I-1".into()], Position::Right).unwrap();
        assert_eq!(
            right.arguments(),
            [
                "output.2.enable",
                "output.2.position.1000,0",
                "output.1.position.0,0"
            ]
        );
        assert!(placement(&inventory(&outputs), &["absent".into()], Position::Right).is_none());
        let alone = placement(
            &inventory(&outputs[1..]),
            &["DVI-I-1".into()],
            Position::Right,
        )
        .unwrap();
        assert!(alone.already_applied);
    }
}
