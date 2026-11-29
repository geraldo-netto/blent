//! Read-only Linux autostart observations for doctor. Nonzero systemctl exits
//! can carry valid states; absence and unavailable observations remain distinct.
use blent_config::commands::AsyncCommandExt;
use blent_config::linux::autostart::{desktop_at, desktop_path};

pub(super) async fn state() -> Option<String> {
    let output = tokio::process::Command::new("systemctl")
        .args(["--user", "is-enabled", "blent.service"])
        .output_bounded()
        .await
        .ok()?;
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
