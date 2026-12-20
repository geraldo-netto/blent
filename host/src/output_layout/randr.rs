use super::*;

fn geometry(text: &str) -> Option<Rect> {
    let (width, rest) = text.split_once('x')?;
    let (height, rest) = rest.split_once('+')?;
    let (x, y) = rest.split_once('+')?;
    Some(Rect {
        x: x.parse::<u16>().ok()?.into(),
        y: y.parse::<u16>().ok()?.into(),
        width: width.parse::<u16>().ok()?.into(),
        height: height.parse::<u16>().ok()?.into(),
    })
}

fn rotation(text: &str) -> Result<Rotation> {
    Ok(match text {
        "normal" => Rotation::Identity,
        "left" => Rotation::Clockwise270,
        "right" => Rotation::Clockwise90,
        "inverted" => Rotation::Clockwise180,
        _ => bail!("Unsupported RandR rotation"),
    })
}

fn identity(properties: &[&str]) -> Result<u32> {
    let id = properties
        .iter()
        .find_map(|s| s.trim().strip_prefix("Identifier:"))
        .and_then(|s| s.trim().strip_prefix("0x"))
        .context("Missing RandR identifier")?;
    let transform = properties
        .iter()
        .position(|s| s.trim().starts_with("Transform:"))
        .context("Missing RandR transform")?;
    let rows = properties
        .get(transform..transform + 3)
        .context("Incomplete transform")?;
    let matrix = rows
        .iter()
        .flat_map(|s| s.split_whitespace())
        .skip(1)
        .map(str::parse::<f64>)
        .collect::<Result<Vec<_>, _>>()?;
    ensure!(
        matrix == [1., 0., 0., 0., 1., 0., 0., 0., 1.],
        "Scaled or transformed RandR outputs require desktop settings"
    );
    Ok(u32::from_str_radix(id, 16)?)
}

fn output(header: &str, properties: &[&str]) -> Result<Option<(Output, String)>> {
    let mut fields = header.split_whitespace();
    let label = fields.next().context("Missing connector")?.to_owned();
    if fields.next() != Some("connected") {
        return Ok(None);
    }
    let mut geometry_field = fields.next().context("Missing RandR geometry")?;
    let primary = geometry_field == "primary";
    if primary {
        geometry_field = fields.next().context("Missing primary geometry")?;
    }
    if geometry_field.starts_with('(') {
        return Ok(None);
    }
    let bounds = geometry(geometry_field).context("Malformed RandR geometry")?;
    let mode = fields.next().context("Missing mode")?.to_owned();
    let rotation = rotation(fields.next().context("Missing rotation")?)?;
    ensure!(
        fields.next().is_some_and(|s| s.starts_with('(')),
        "Reflected displays require desktop settings"
    );
    let stable = inventory::stable(&property::property_edid(properties.iter().copied()));
    let pixels = inventory::pixels(bounds.width, bounds.height, rotation)?;
    Ok(Some((
        Output {
            label,
            bounds,
            key: identity(properties)?,
            stable,
            pixels,
            scale: (1, 1),
            rotation,
            primary,
            mirror: None,
        },
        mode,
    )))
}

pub(super) fn parse(text: &str) -> Result<Vec<(Output, String)>> {
    let mut lines = text.lines().peekable();
    let mut outputs = Vec::new();
    while let Some(header) = lines.next() {
        let mut properties = Vec::new();
        while let Some(line) = lines.next_if(|l| l.starts_with(char::is_whitespace)) {
            properties.push(line);
        }
        if let Some(output) = output(header, &properties)? {
            outputs.push(output);
            ensure!(outputs.len() <= 128, "Too many RandR outputs");
        }
    }
    Ok(outputs)
}
