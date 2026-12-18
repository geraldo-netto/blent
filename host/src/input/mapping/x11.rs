//! Match DRM ownership to RandR EDID, never Xorg's provider-dependent names.
use crate::native_commands::CommandPort;
use crate::vdisplay::EvdiConnector;
use blent_config::edid::{valid_edid, MAX_EDID_BYTES};
use tracing::warn;

pub(super) struct Output<'a> {
    pub name: &'a str,
    primary: bool,
    edid: Vec<u8>,
}

fn property_edid<'a>(lines: impl Iterator<Item = &'a str> + Clone) -> Vec<u8> {
    let mut found = lines.skip_while(|line| line.trim() != "EDID:");
    found.next();
    let rows = found.map(str::trim);
    let extent = rows
        .clone()
        .take_while(|line| line.len() == 32 && line.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .take(MAX_EDID_BYTES / 16 + 1)
        .count()
        * 16;
    if extent > MAX_EDID_BYTES {
        return Vec::new();
    }

    let mut bytes = Vec::with_capacity(extent);
    for row in rows.take(extent / 16) {
        for &[high, low] in row.as_bytes().as_chunks::<2>().0 {
            bytes.push(hex_digit(high) * 16 + hex_digit(low));
        }
    }
    if valid_edid(&bytes) {
        bytes
    } else {
        Vec::new()
    }
}

// Input comes from a validated fixed-width ASCII hex row.
fn hex_digit(byte: u8) -> u8 {
    if byte.is_ascii_digit() {
        byte - b'0'
    } else {
        byte.to_ascii_lowercase() - b'a' + 10
    }
}

fn connected_fields(line: &str) -> Option<(&str, bool)> {
    let mut fields = line.split_whitespace();
    let name = fields.next()?;
    if fields.next()? != "connected" {
        return None;
    }
    let mut geometry = x11_has_geometry(name);
    let mut primary = name == "primary";
    for field in fields {
        geometry = geometry || x11_has_geometry(field);
        primary |= field == "primary";
    }
    geometry.then_some((name, primary))
}

pub(super) fn x11_active_outputs(text: &str) -> Vec<Output<'_>> {
    let mut lines = text.lines();
    let mut outputs = Vec::new();
    while let Some(line) = lines.next() {
        let Some((name, primary)) = connected_fields(line) else {
            continue;
        };
        let properties = lines
            .clone()
            .take_while(|line| line.starts_with(char::is_whitespace));
        outputs.push(Output {
            name,
            primary,
            edid: property_edid(properties),
        });
    }
    outputs
}

fn matching_connectors<'a>(
    edid: &'a [u8],
    connectors: &'a [EvdiConnector],
) -> Option<impl Iterator<Item = &'a EvdiConnector>> {
    valid_edid(edid).then(|| {
        connectors
            .iter()
            .filter(move |connector| connector.connected && connector.edid == edid)
    })
}

fn owned_by_card(output: &Output<'_>, connectors: &[EvdiConnector], card: Option<u32>) -> bool {
    let Some(mut owners) = matching_connectors(&output.edid, connectors) else {
        return false;
    };
    let Some(owner) = owners.next() else {
        return false;
    };
    owners.next().is_none() && card.is_none_or(|card| owner.card == card)
}

pub(super) fn x11_target_output<'a>(
    pen_only: bool,
    active: &[Output<'a>],
    connectors: &[EvdiConnector],
    card: Option<u32>,
) -> Option<&'a str> {
    if pen_only {
        return physical_output(active, connectors);
    }
    let mut candidates = active
        .iter()
        .filter(|output| owned_by_card(output, connectors, card));
    let first = candidates.next()?;
    candidates.next().is_none().then_some(first.name)
}

fn physical_output<'a>(active: &[Output<'a>], connectors: &[EvdiConnector]) -> Option<&'a str> {
    // Missing identity cannot prove a connected virtual output is physical.
    if connectors
        .iter()
        .any(|connector| connector.connected && !valid_edid(&connector.edid))
    {
        return None;
    }
    active
        .iter()
        .filter(|output| {
            matching_connectors(&output.edid, connectors)
                .is_some_and(|mut owners| owners.next().is_none())
        })
        .max_by_key(|output| output.primary)
        .map(|output| output.name)
}

pub(super) struct Target {
    pub name: String,
    pub topology: String,
}

/// Cached resources suffice while only input devices are arriving. Missing or
/// stale EDID ownership triggers an explicit refresh at most once per second.
pub(super) async fn x11_mapping_output(
    commands: &dyn CommandPort,
    pen_only: bool,
    card: Option<u32>,
    xrandr: &str,
    connectors: &[crate::vdisplay::EvdiConnector],
    refresh: bool,
) -> Result<Option<Target>, ()> {
    let cached = x11_read_target(commands, pen_only, card, xrandr, connectors, true).await?;
    if cached.is_some() || !refresh {
        return Ok(cached);
    }
    x11_read_target(commands, pen_only, card, xrandr, connectors, false).await
}

async fn x11_read_target(
    commands: &dyn CommandPort,
    pen_only: bool,
    card: Option<u32>,
    xrandr: &str,
    connectors: &[crate::vdisplay::EvdiConnector],
    current: bool,
) -> Result<Option<Target>, ()> {
    let args: &[&str] = if current {
        &["--current", "--prop"]
    } else {
        &["--prop"]
    };
    let report = x11_query(
        commands,
        xrandr,
        args,
        "xrandr",
        "xrandr could not query this X11 session",
    )
    .await
    .ok_or(())?;
    let text = String::from_utf8_lossy(&report.stdout);
    Ok(
        x11_target_output(pen_only, &x11_active_outputs(&text), connectors, card).map(|name| {
            Target {
                name: name.into(),
                topology: text.to_string(),
            }
        }),
    )
}

pub(super) async fn x11_query(
    commands: &dyn CommandPort,
    program: &str,
    args: &[&str],
    tool: &str,
    failure: &str,
) -> Option<std::process::Output> {
    let Ok(output) = commands.output(program, args).await else {
        warn!("X11 input mapping needs {}", tool);
        return None;
    };
    if !output.status.success() {
        warn!("{}", failure);
        return None;
    }
    Some(output)
}

fn x11_has_geometry(field: &str) -> bool {
    field.split_once('x').is_some_and(|(w, h)| {
        w.parse::<u32>().is_ok()
            && h.split(['+', '-'])
                .next()
                .is_some_and(|h| h.parse::<u32>().is_ok())
            && (h.contains('+') || h.contains('-'))
    })
}
