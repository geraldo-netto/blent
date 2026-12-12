//! Read-only Linux autostart observations for doctor. Nonzero systemctl exits
//! can carry valid states; absence and unavailable observations remain distinct.
use super::report::{Level, Report};
use blent_config::linux::autostart::{desktop_at, desktop_path};
use blent_config::linux::user_service::Query;

pub(super) async fn state() -> Option<String> {
    let output = Query::Enabled.output_async().await.ok()?;
    state_text(&output.stdout)
}

pub(super) fn state_text(bytes: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(bytes).ok()?.trim();
    if text.is_empty()
        || text.len() > 64
        || !text
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte == b'-')
    {
        return None;
    }
    Some(text.to_owned())
}

pub(super) fn desktop() -> Option<bool> {
    desktop_at(&desktop_path().ok()?).ok()
}
/// Whether plugging the cable in is actually enough on its own.
pub(super) async fn check_autostart(r: &mut Report) {
    let enabled = state().await;
    let load_state = blent_config::linux::user_service::Query::LoadState
        .output_async()
        .await
        .ok()
        .filter(|out| out.status.success())
        .map(|out| String::from_utf8_lossy(&out.stdout).into_owned())
        .unwrap_or_default();
    report_autostart(r, load_state.trim(), enabled, desktop());
}

pub(super) fn report_autostart(
    r: &mut Report,
    load_state: &str,
    enabled: Option<String>,
    desktop: Option<bool>,
) {
    if desktop == Some(true) {
        r.line(
            Level::Ok,
            "start with the desktop",
            "enabled by desktop entry",
        );
        return;
    }
    if desktop.is_none() {
        r.line(
            Level::Warn,
            "desktop autostart",
            "could not inspect the desktop entry",
        );
    }
    report_service_autostart(r, load_state, enabled);
}

fn report_service_autostart(r: &mut Report, load_state: &str, enabled: Option<String>) {
    if load_state == "not-found" {
        r.line(
            Level::Warn,
            "start with the desktop",
            "service not installed",
        );
        r.hint("reinstall the Blent package or run scripts/install.sh from the release tarball to install blent.service");
        return;
    }
    match enabled.as_deref().map(str::trim) {
        Some("enabled") => {
            r.line(Level::Ok, "start with the desktop", "enabled");
        }
        Some("disabled") => {
            r.line(
                Level::Warn,
                "start with the desktop",
                "disabled — the daemon must be started by hand",
            );
            r.hint("systemctl --user enable --now blent.service");
        }
        Some(state) => r.line(
            Level::Warn,
            "start with the desktop",
            &format!("systemd state: {state}"),
        ),
        None => r.line(
            Level::Warn,
            "start with the desktop",
            "could not query systemd autostart",
        ),
    }
}
