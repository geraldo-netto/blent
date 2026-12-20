use super::*;
use serde_json::Value;
use std::path::Path;

fn drm_id(root: &Path, name: &str) -> Option<String> {
    // Resolve only exact connected sysfs entries. Duplicate names on separate
    // cards are ambiguous and cannot establish KScreen output ownership.
    let mut found = None;
    for entry in std::fs::read_dir(root).ok()? {
        let path = entry.ok()?.path();
        let Some((_, connector)) = path.file_name()?.to_str()?.split_once('-') else {
            continue;
        };
        if name != connector
            || std::fs::read_to_string(path.join("status")).ok()?.trim() != "connected"
        {
            continue;
        }
        if found.is_some() {
            return None;
        }
        found = Some(path);
    }
    inventory::stable(&std::fs::read(found?.join("edid")).ok()?)
}

fn output(value: &Value, root: &Path) -> Result<Output> {
    let native = crate::kscreen::output_from_json(value);
    let rotation = match value["rotation"].as_u64() {
        Some(1) => Rotation::Identity,
        Some(2) => Rotation::Clockwise270,
        Some(4) => Rotation::Clockwise180,
        Some(8) => Rotation::Clockwise90,
        _ => bail!("Unsupported KScreen rotation"),
    };
    let label = native.name.context("Missing KScreen connector")?;
    let (x, y) = native.position.context("Missing position")?;
    let (w, h) = native.pixel_size;
    let size = crate::kscreen::Geometry::logical_size;
    let bounds = Rect {
        x,
        y,
        width: size(w, native.scale).context("Invalid width")?,
        height: size(h, native.scale).context("Invalid height")?,
    };
    ensure!(
        (0.01..=100.0).contains(&native.scale),
        "Unsupported KScreen scale"
    );
    Ok(Output {
        key: native.id.context("Missing KScreen ID")?,
        stable: drm_id(root, &label),
        label,
        bounds,
        pixels: inventory::pixels(w, h, rotation)?,
        scale: ((native.scale * 1_000_000.).round() as u32, 1_000_000),
        rotation,
        primary: native.primary,
        mirror: None,
    })
}

pub(super) fn parse(bytes: &[u8], root: &Path) -> Result<Vec<(Output, String)>> {
    let data: Value = serde_json::from_slice(bytes)?;
    let screens = data["outputs"]
        .as_array()
        .context("Missing KScreen outputs")?;
    ensure!(screens.len() <= 128, "Too many KScreen outputs");
    let mut outputs = Vec::new();
    for screen in screens {
        if screen["enabled"]
            .as_bool()
            .context("Missing output state")?
        {
            outputs.push((output(screen, root)?, screen["currentModeId"].to_string()));
        }
    }
    Ok(outputs)
}
