use super::report::{Level, Report};
use crate::config::FileConfig;
use blent::display_desktop::DisplayAdapter;
use blent_config::desktop::Desktop;
use blent_config::linux::programs::command_exists;

/// The on-screen keyboard pops up whenever a touchscreen is used, and the
/// tablet's touch device is exactly that as far as the desktop is concerned.
/// Reported because it is a global desktop setting, not something the daemon
/// should quietly decide on the user's behalf.
pub(super) async fn check_osk(r: &mut Report, cfg: &FileConfig) {
    if !cfg.input_devices.any_device() {
        r.line(
            Level::Ok,
            "input mapping",
            "disabled — no virtual input devices requested",
        );
        return;
    }
    match DisplayAdapter::from(Desktop::current()) {
        DisplayAdapter::X11 => report_x11_mapping_tools(r),
        DisplayAdapter::Wayland => check_kwin_input(r).await,
        DisplayAdapter::Unavailable => {
            r.line(
                Level::Warn,
                "input mapping",
                "manual compositor-specific mapping may be required",
            );
            r.hint(blent_config::desktop::MANUAL_MAPPING);
        }
    }
}

pub(super) fn report_x11_mapping_tools(r: &mut Report) {
    for tool in ["xinput", "xrandr"] {
        if command_exists(tool) {
            r.line(Level::Ok, tool, "available for X11 input mapping");
        } else {
            r.line(
                Level::Warn,
                tool,
                "not installed — automatic X11 input mapping unavailable",
            );
            r.hint(&format!("install {tool} for automatic X11 input mapping"));
        }
    }
}

pub(super) async fn check_kwin_input(r: &mut Report) {
    // Whether we can reach KWin at all decides whether touch and pen land on
    // the tablet's screen, so it is reported first and in its own right.
    match crate::kwin::backend().await {
        Some(b) => r.line(
            Level::Ok,
            "KWin D-Bus",
            &format!("reachable via {}", b.name()),
        ),
        None => {
            r.line(
                Level::Warn,
                "KWin D-Bus",
                "unreachable — automatic input mapping and keyboard suppression are unavailable",
            );
            r.hint(blent_config::desktop::MANUAL_MAPPING);
            return;
        }
    }

    // The live value, not the one in kwinrc: KWin does not re-read that file,
    // so the two disagree routinely and only this one reflects what happens.
    let mode =
        crate::kwin::get_property("/VirtualKeyboard", "org.kde.kwin.VirtualKeyboard", "mode").await;
    let unavailable = match mode.as_deref().map(str::trim) {
        Some("1" | "2") => {
            r.line(Level::Warn, "on-screen keyboard", "pops up on touch input");
            r.hint("the daemon suppresses this while its touch devices exist, then restores the saved setting");
            return;
        }
        Some("0") => {
            r.line(Level::Ok, "on-screen keyboard", "only when asked for");
            return;
        }
        Some(_) => "unrecognized mode from KWin",
        None => "mode unavailable from KWin",
    };
    r.line(Level::Warn, "on-screen keyboard", unavailable);
    r.hint("check System Settings → Virtual Keyboard");
}
