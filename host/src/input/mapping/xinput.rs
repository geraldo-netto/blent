//! Discover owned XInput devices and apply their RandR target.
use super::attempts::attempts;
use super::x11::{x11_mapping_output, x11_query, Target};
use super::{x11_cache, DeviceIdentity};
use crate::native_commands::CommandPort;
use tracing::{info, warn};

/// Xorg can expose a pen as separate pen/eraser devices. Keep tablet suffixes
/// exact: "Blent Pen 2" must never match the first tablet's "Blent Pen".
fn x11_device_kind<'a>(name: &str, ident: &'a DeviceIdentity) -> Option<&'a str> {
    if name == ident.touch {
        return Some(&ident.touch);
    }
    if name == ident.pointer {
        return Some(&ident.pointer);
    }
    if name == ident.pen
        || name
            .strip_prefix(&ident.pen)
            .is_some_and(|suffix| suffix.starts_with(" Pen (") || suffix.starts_with(" Eraser ("))
    {
        return Some(&ident.pen);
    }
    None
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn map_x11_devices(
    commands: &dyn CommandPort,
    pen_only: bool,
    ident: &DeviceIdentity,
    card: Option<u32>,
    expected: usize,
    xinput: &str,
    xrandr: &str,
    fixed_connectors: Option<&[crate::vdisplay::EvdiConnector]>,
) {
    let mut cache = x11_cache::Mappings::default();
    let mut observed = None;
    for attempt in attempts(40) {
        attempt.wait().await;
        let current = crate::vdisplay::evdi_connectors();
        let connectors = fixed_connectors.unwrap_or(&current);
        let output = x11_mapping_output(
            commands,
            pen_only,
            card,
            xrandr,
            connectors,
            attempt.refresh(),
        )
        .await;
        let output = match output {
            Ok(Some(output)) => output,
            Ok(None) => {
                if attempt.last {
                    report_missing_x11_target(pen_only, card, connectors);
                    return;
                }
                cache = Default::default();
                continue;
            }
            Err(()) => return,
        };
        let mut inputs = Inputs {
            cache: &mut cache,
            observed: &mut observed,
        };
        if x11_inputs_settled(commands, xinput, ident, &output, expected, &mut inputs).await {
            return;
        }
    }
    warn!("{}", incomplete_mapping_report(observed.as_ref(), ident));
}

/// T2845: name mapped, unresolved and unrecognised owned devices after the deadline.
pub(super) fn incomplete_mapping_report(
    observed: Option<&Observed>,
    ident: &DeviceIdentity,
) -> String {
    const PREFIX: &str = "X11 target output is active but input mapping is incomplete after 10s";
    let Some(observed) = observed else {
        return format!("{PREFIX}; no XInput inventory was listed. Check xinput.");
    };
    let found: std::collections::BTreeSet<&str> = observed
        .inventory
        .lines()
        .filter_map(|line| x11_list_entry(line, ident).map(|(_, _, kind)| kind))
        .collect();
    let mapped: Vec<&str> = if observed.mapping_failed {
        Vec::new()
    } else {
        found.iter().copied().collect()
    };
    let missing = [&ident.touch, &ident.pen, &ident.pointer]
        .into_iter()
        .filter(|kind| !mapped.contains(&kind.as_str()))
        .map(String::as_str);
    let mut report = format!(
        "{PREFIX}. Mapped: {}. Not mapped: {}.",
        listed(mapped.iter().copied()),
        listed(missing)
    );
    let unrecognised = unrecognised_owned_names(&observed.inventory, ident);
    if !unrecognised.is_empty() {
        let names = unrecognised
            .iter()
            .map(|name| format!("{name:?}"))
            .collect::<Vec<_>>();
        report.push_str(&format!(
            " Unrecognised owned XInput devices: {}.",
            names.join(", ")
        ));
    }
    report.push_str(if observed.mapping_failed {
        " Mapping stopped because an xinput mapping command failed; check xinput."
    } else {
        " Check xinput."
    });
    report
}

fn listed<'a>(names: impl Iterator<Item = &'a str>) -> String {
    let names: Vec<&str> = names.collect();
    if names.is_empty() {
        return "none".into();
    }
    names.join(", ")
}

/// Names extending one of this tablet's device names with a word, such as
/// libinput's "stylus"/"eraser" pen halves. Another tablet's numeric suffix is not ours.
fn unrecognised_owned_names<'a>(
    inventory: &'a str,
    ident: &DeviceIdentity,
) -> std::collections::BTreeSet<&'a str> {
    let kinds = [&ident.touch, &ident.pen, &ident.pointer];
    inventory
        .lines()
        .filter_map(|line| {
            let start = line.find("Blent ")?;
            Some(line[start..].split_once("id=")?.0.trim())
        })
        .filter(|name| x11_device_kind(name, ident).is_none())
        .filter(|name| {
            kinds.iter().any(|kind| {
                name.strip_prefix(kind.as_str())
                    .and_then(|suffix| suffix.strip_prefix(' '))
                    .and_then(|word| word.chars().next())
                    .is_some_and(char::is_alphabetic)
            })
        })
        .collect()
}

/// The last XInput inventory seen by discovery and whether its mapping failed.
pub(super) struct Observed {
    pub inventory: String,
    pub mapping_failed: bool,
}

pub(super) fn report_missing_x11_target(
    pen_only: bool,
    card: Option<u32>,
    connectors: &[crate::vdisplay::EvdiConnector],
) {
    let connected = connectors
        .iter()
        .any(|c| c.connected && card.is_none_or(|id| id == c.card));
    if !pen_only && !connected {
        info!("X11 input mapping is waiting for the EVDI connector");
    } else {
        warn!("X11 target output is unavailable after 10s; check xrandr providers");
    }
}

/// Discovery state carried between attempts.
struct Inputs<'a> {
    cache: &'a mut x11_cache::Mappings,
    observed: &'a mut Option<Observed>,
}

async fn x11_inputs_settled(
    commands: &dyn CommandPort,
    xinput: &str,
    ident: &DeviceIdentity,
    output: &Target,
    expected: usize,
    inputs: &mut Inputs<'_>,
) -> bool {
    let Some(devices) = x11_query(
        commands,
        xinput,
        &["list", "--short"],
        "xinput",
        "xinput could not list input devices",
    )
    .await
    else {
        return true;
    };
    let inventory = String::from_utf8_lossy(&devices.stdout);
    let mapped = map_x11_list(commands, &inventory, ident, xinput, output, inputs.cache).await;
    *inputs.observed = Some(Observed {
        inventory: inventory.to_string(),
        mapping_failed: mapped.is_none(),
    });
    let Some(mapped_kinds) = mapped else {
        return false;
    };
    if mapped_kinds >= expected {
        return true;
    }
    if x11_unsupported_inventory(&inventory, ident, expected) {
        warn!("X11 exposes an owned input device without pointer capability; mapping skipped for that device");
        return true;
    }
    false
}

pub(super) fn x11_list_entry<'a, 'b>(
    line: &'a str,
    ident: &'b DeviceIdentity,
) -> Option<(&'a str, &'a str, &'b str)> {
    if !x11_pointer_class(line) {
        return None;
    }
    x11_owned_entry(line, ident)
}

fn x11_pointer_class(line: &str) -> bool {
    let Some((_, class)) = line.rsplit_once('[') else {
        return false;
    };
    let Some(class) = class.trim_end().strip_suffix(']') else {
        return false;
    };
    let mut words = class.split_whitespace();
    words.next() == Some("slave") && words.next() == Some("pointer")
}

fn x11_owned_entry<'a, 'b>(
    line: &'a str,
    ident: &'b DeviceIdentity,
) -> Option<(&'a str, &'a str, &'b str)> {
    let start = line.find("Blent ")?;
    let (name, rest) = line[start..].split_once("id=")?;
    let kind = x11_device_kind(name.trim(), ident)?;
    let id = rest
        .split_whitespace()
        .next()
        .filter(|s| s.parse::<u32>().is_ok())?;
    Some((id, name.trim(), kind))
}

pub(super) fn x11_unsupported_inventory(
    text: &str,
    ident: &DeviceIdentity,
    expected: usize,
) -> bool {
    let mut owned = std::collections::HashSet::new();
    let mut unsupported = false;
    for line in text.lines() {
        if let Some((_, _, kind)) = x11_owned_entry(line, ident) {
            owned.insert(kind);
            unsupported |= !x11_pointer_class(line);
        }
    }
    unsupported && owned.len() >= expected
}

/// Count distinct mapped kinds only when every supported device mapped successfully.
pub(super) async fn map_x11_list(
    commands: &dyn CommandPort,
    text: &str,
    ident: &DeviceIdentity,
    xinput: &str,
    output: &Target,
    cache: &mut x11_cache::Mappings,
) -> Option<usize> {
    let entries = || text.lines().filter_map(|line| x11_list_entry(line, ident));
    cache.prepare(&output.topology, entries().map(|(id, name, _)| (id, name)));
    let mut mapped = std::collections::HashSet::new();
    let mut failed = false;
    for (id, name, kind) in entries() {
        let ok = cache.map(commands, xinput, id, name, &output.name).await;
        if ok {
            mapped.insert(kind);
        } else {
            failed = true;
        }
    }
    (!failed).then_some(mapped.len())
}
