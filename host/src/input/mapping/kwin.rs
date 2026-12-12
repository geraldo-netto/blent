//! Map owned uinput devices through KWin's input device interface.
use super::attempts::{attempts, RETRY_DELAY};
use super::DeviceIdentity;
use crate::display_desktop::DisplayOutput;
use crate::native_commands::CommandPort;
use std::{collections::HashSet, future::Future, ops::ControlFlow};
use tracing::{info, warn};

const KWIN_INPUT_IFACE: &str = "org.kde.KWin.InputDevice";

pub(in crate::input) async fn primary_non_evdi_output(
    commands: &dyn CommandPort,
) -> Option<String> {
    let evdi: Vec<String> = crate::vdisplay::evdi_connectors()
        .into_iter()
        .map(|c| c.name)
        .collect();
    primary_physical_output(&crate::kscreen::outputs_with(commands).await?, &evdi)
}

/// Prefer the enabled primary physical output. Otherwise use the first enabled
/// physical output. Pen-only mode never targets another tablet's EVDI connector.
pub(in crate::input) fn primary_physical_output(
    outputs: &[DisplayOutput],
    evdi: &[String],
) -> Option<String> {
    let mut fallback = None;
    for o in outputs {
        let name = o.name.clone()?;
        if evdi.contains(&name) || !o.enabled {
            continue;
        }
        if o.primary {
            return Some(name);
        }
        fallback.get_or_insert(name);
    }
    fallback
}

async fn kwin_device_property(
    commands: &dyn CommandPort,
    sysname: &str,
    property: &str,
) -> Option<String> {
    crate::kwin::get_property_with(
        commands,
        &format!("/org/kde/KWin/InputDevice/{}", sysname),
        KWIN_INPUT_IFACE,
        property,
    )
    .await
}

/// This is done over KWin's D-Bus interface rather than by writing kcminputrc.
/// Writing the config file looks like the obvious route and does produce the
/// documented `[Libinput][vendor][product][name] OutputName=` entry, but KWin
/// does not apply it to these devices — verified by reading the property back
/// and finding it empty, both when written before and after device creation.
/// Setting the property directly takes effect immediately, and KWin persists it
/// itself.
pub(super) async fn map_kwin_devices(
    commands: &dyn CommandPort,
    pen_only: bool,
    ident: &DeviceIdentity,
    card: Option<u32>,
    expected: usize,
    connectors: Option<&[crate::vdisplay::EvdiConnector]>,
) {
    let Some(output) = target_output(
        commands,
        pen_only,
        card,
        std::time::Duration::from_secs(10),
        connectors,
    )
    .await
    else {
        if pen_only {
            warn!("No physical output found — pen will address the whole desktop");
        } else {
            warn!("No EVDI output found — touch and pen will address the whole desktop");
        }
        return;
    };

    // KWin registers a device slightly after uinput creates it, so retry
    // rather than racing it. The same loop also covers a mapping that KWin
    // accepted but did not keep, which is what the read-back below catches.
    let mut foreign = HashSet::new();
    for attempt in attempts(20) {
        attempt.wait().await;

        let Some(devices) = crate::kwin::list_strings_with(
            commands,
            "/org/kde/KWin/InputDevice",
            "org.kde.KWin.InputDeviceManager",
            "devicesSysNames",
        )
        .await
        else {
            warn!("KWin did not answer — input devices stay unmapped");
            return;
        };

        // Linux may reuse event numbers between listings. Forget negative evidence
        // at least once per second and perform a fresh final pass before giving up.
        if attempt.refresh() || attempt.last {
            foreign.clear();
        }
        if map_kwin_pass(commands, devices, ident, &output, &mut foreign).await >= expected {
            return;
        }
    }

    warn!("Input devices did not appear in KWin within 5s — mapping skipped");
}

pub(super) async fn map_kwin_pass(
    commands: &dyn CommandPort,
    devices: Vec<String>,
    ident: &DeviceIdentity,
    output: &str,
    foreign: &mut HashSet<String>,
) -> usize {
    foreign.retain(|key| devices.contains(key));
    let mut mapped = 0;
    for sysname in devices {
        mapped += usize::from(map_kwin_device(commands, &sysname, ident, output, foreign).await);
    }
    mapped
}

pub(in crate::input) async fn map_kwin_device(
    commands: &dyn CommandPort,
    sysname: &str,
    ident: &DeviceIdentity,
    output: &str,
    foreign: &mut HashSet<String>,
) -> bool {
    if foreign.contains(sysname) {
        return false;
    }
    let Some(name) = kwin_device_property(commands, sysname, "name").await else {
        return false;
    };
    if !ident.owns(&name) {
        if foreign.len() < 256 && sysname.len() <= 255 {
            foreign.insert(sysname.to_owned());
        }
        return false;
    }
    set_and_verify_output(commands, sysname, &name, output).await
}

async fn set_and_verify_output(
    commands: &dyn CommandPort,
    sysname: &str,
    name: &str,
    output: &str,
) -> bool {
    let ok = crate::kwin::set_property_with(
        commands,
        &format!("/org/kde/KWin/InputDevice/{}", sysname),
        KWIN_INPUT_IFACE,
        "outputName",
        "s",
        output,
    )
    .await;
    match ok {
        true => {
            // A successful Set is not proof: KWin answers ok and then
            // keeps the old value when the output is not usable yet.
            // Only what reads back counts, so a lost mapping is
            // retried on the next pass instead of logged as done.
            match kwin_device_property(commands, sysname, "outputName").await {
                Some(now) if now == output => {
                    info!("Mapped '{}' ({}) to output {}", name, sysname, output);
                    return true;
                }
                now => warn!(
                    "Mapping '{}' to {} did not take (KWin reports {:?}) — retrying",
                    name,
                    output,
                    now.unwrap_or_default()
                ),
            }
        }
        false => warn!(
            "Could not map '{}': KWin output mapping was not confirmed",
            name
        ),
    }
    false
}

/// The output the devices should address in this mode, returned only once
/// KWin lists it as enabled.
///
/// Mapping is not something that can be done ahead of time: set `outputName`
/// while the virtual display is still being brought back and KWin keeps the
/// previous mapping, so after leaving graphics-tablet mode the pen and touch
/// would go on driving the laptop screen (issue #6). Leaving display mode has
/// the opposite problem — the physical screen is always there, but the EVDI
/// output is going away at that moment. So this polls the output list up to
/// `timeout` and only then falls back to the best name it knows, so a mapping
/// is at least attempted on a desktop where kscreen-doctor cannot answer.
pub(super) async fn target_output(
    commands: &dyn CommandPort,
    pen_only: bool,
    card: Option<u32>,
    timeout: std::time::Duration,
    known_connectors: Option<&[crate::vdisplay::EvdiConnector]>,
) -> Option<String> {
    if pen_only {
        return poll_target(timeout, move || physical_target(commands)).await;
    }
    poll_target(timeout, move || {
        evdi_target(commands, card, known_connectors)
    })
    .await
}

async fn physical_target(
    commands: &dyn CommandPort,
) -> ControlFlow<Option<String>, Option<String>> {
    if let Some(name) = primary_non_evdi_output(commands).await {
        return ControlFlow::Break(Some(name));
    }
    // An unavailable inventory cannot provide a physical output.
    match crate::kscreen::outputs_with(commands).await {
        Some(_) => ControlFlow::Continue(None),
        None => ControlFlow::Break(None),
    }
}

async fn evdi_target(
    commands: &dyn CommandPort,
    card: Option<u32>,
    known_connectors: Option<&[crate::vdisplay::EvdiConnector]>,
) -> ControlFlow<Option<String>, Option<String>> {
    let discovered = known_connectors
        .is_none()
        .then(crate::vdisplay::evdi_connectors);
    let connectors = known_connectors
        .or(discovered.as_deref())
        .unwrap_or_default();
    // Keep this tablet's assigned card, including during discovery gaps.
    let fallback = fallback_output(connectors, card);
    let Some(outputs) = crate::kscreen::outputs_with(commands).await else {
        return ControlFlow::Break(fallback);
    };
    match enabled_named_output(&outputs, fallback.as_deref()) {
        Some(output) => ControlFlow::Break(output.name.clone()),
        None => ControlFlow::Continue(fallback),
    }
}

async fn poll_target<F, Fut>(timeout: std::time::Duration, mut observe: F) -> Option<String>
where
    F: FnMut() -> Fut + Send,
    Fut: Future<Output = ControlFlow<Option<String>, Option<String>>> + Send,
{
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        match observe().await {
            ControlFlow::Break(output) => return output,
            ControlFlow::Continue(fallback) if tokio::time::Instant::now() >= deadline => {
                if fallback.is_some() {
                    warn!(
                        "EVDI output not enabled within {:?} — mapping onto {:?} anyway",
                        timeout, fallback
                    );
                }
                return fallback;
            }
            ControlFlow::Continue(_) => tokio::time::sleep(RETRY_DELAY).await,
        }
    }
}

pub(in crate::input) fn enabled_named_output<'a>(
    outputs: &'a [DisplayOutput],
    name: Option<&str>,
) -> Option<&'a DisplayOutput> {
    outputs
        .iter()
        .find(|output| output.name.as_deref() == name && output.enabled)
}

pub(in crate::input) fn fallback_output(
    connectors: &[crate::vdisplay::EvdiConnector],
    card: Option<u32>,
) -> Option<String> {
    // A known card must remain ours even while its connector is absent. With
    // no card yet, wait unless there is exactly one possible connector.
    match card {
        Some(card) => connectors.iter().find(|connector| connector.card == card),
        None if connectors.len() == 1 => connectors.first(),
        None => None,
    }
    .map(|connector| connector.name.clone())
}
