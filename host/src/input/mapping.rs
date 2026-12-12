//! Select an input mapping adapter for the session.
use super::linux::DeviceIdentity;
use crate::display_desktop::DisplayAdapter;
use crate::native_commands::CommandPort;
use tracing::warn;

mod attempts;
pub(super) mod kwin;
mod x11;
mod x11_cache;
mod xinput;

/// Pin the virtual input devices to the virtual display.
///
/// An absolute-positioning device is meaningless without knowing which screen
/// it addresses. Left unmapped, libinput spreads it across the whole desktop:
/// touching the middle of the tablet lands the cursor somewhere on the laptop
/// panel, and drawing with the pen goes to the wrong monitor entirely.
///
/// `expected` is how many devices this instance actually created; the retry
/// loop stops once that many are mapped rather than assuming all three exist.
pub(super) async fn map_devices_to_output(
    desktop: blent_config::desktop::Desktop,
    commands: &dyn CommandPort,
    pen_only: bool,
    ident: &DeviceIdentity,
    card: Option<u32>,
    expected: usize,
) {
    map_devices_using(
        commands, pen_only, ident, card, expected, desktop, "xinput", "xrandr", None,
    )
    .await;
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn map_devices_using(
    commands: &dyn CommandPort,
    pen_only: bool,
    ident: &DeviceIdentity,
    card: Option<u32>,
    expected: usize,
    desktop: blent_config::desktop::Desktop,
    xinput: &str,
    xrandr: &str,
    connectors: Option<&[crate::vdisplay::EvdiConnector]>,
) {
    if expected == 0 {
        return;
    }
    match DisplayAdapter::from(desktop) {
        DisplayAdapter::X11 => {
            xinput::map_x11_devices(
                commands, pen_only, ident, card, expected, xinput, xrandr, connectors,
            )
            .await
        }
        DisplayAdapter::Wayland if crate::kwin::backend_with(commands).await.is_some() => {
            kwin::map_kwin_devices(commands, pen_only, ident, card, expected, connectors).await
        }
        DisplayAdapter::Wayland | DisplayAdapter::Unavailable => {
            static NOTICE: std::sync::Once = std::sync::Once::new();
            NOTICE.call_once(|| warn!("{}", blent_config::desktop::MANUAL_MAPPING));
        }
    }
}

#[cfg(test)]
mod coverage_tests;

#[cfg(test)]
pub(super) mod x11_tests;
