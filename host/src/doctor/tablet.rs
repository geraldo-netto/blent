use super::report::{output_of, Level, Report};
use crate::config::FileConfig;
use blent_config::adb::{transport_of, Transport};

pub(super) async fn check_tablet(r: &mut Report, cfg: &FileConfig) -> Vec<String> {
    check_tablet_with(
        r,
        cfg,
        "adb",
        crate::runtime::sessions_path()
            .ok()
            .and_then(|path| crate::runtime::load_sessions(&path)),
    )
    .await
}

pub(super) async fn check_tablet_with(
    r: &mut Report,
    cfg: &FileConfig,
    adb: &str,
    sessions: Option<Vec<crate::runtime::TabletSession>>,
) -> Vec<String> {
    let Some(list) = tablet_inventory(r, adb, &sessions).await else {
        return Vec::new();
    };
    let devices = &list.ready;
    let sessions = diagnostic_sessions(r, cfg, adb, devices, sessions).await;
    if sessions.is_empty() {
        report_empty_tablets(r, &list, cfg.adb_offline_reset_seconds);
    }
    let mut selected = Vec::new();
    for session in sessions {
        if let Some(serial) = report_tablet_session(r, cfg, adb, devices, &session).await {
            selected.push(serial);
        }
    }
    selected
}

async fn tablet_inventory(
    r: &mut Report,
    adb: &str,
    sessions: &Option<Vec<crate::runtime::TabletSession>>,
) -> Option<blent::adb_inventory::Inventory> {
    if sessions.as_ref().is_some_and(|sessions| {
        !sessions.is_empty() && sessions.iter().all(|s| s.identity.peer().is_some())
    }) {
        return Some(Default::default());
    }
    let list = blent::adb_inventory::snapshot(adb).await;
    if list.is_none() {
        r.line(
            Level::Warn,
            "adb",
            "could not query a valid device inventory",
        );
        if sessions
            .as_ref()
            .is_some_and(|sessions| sessions.iter().any(|s| s.identity.peer().is_some()))
        {
            return Some(Default::default());
        }
    }
    list
}

pub(super) fn report_empty_tablets(
    r: &mut Report,
    list: &blent::adb_inventory::Inventory,
    reset_seconds: u32,
) {
    if !list.offline.is_empty() {
        let serials = list.offline.join(", ");
        r.line(
            Level::Fail,
            "tablet",
            &format!("ADB connection offline: {serials}"),
        );
        r.hint(&offline_hint(reset_seconds));
    }
    if list.unauthorized {
        r.line(Level::Fail, "tablet", "attached but unauthorized");
        r.hint("accept the 'Allow USB debugging' prompt on the tablet");
    } else if list.offline.is_empty() {
        r.line(Level::Warn, "tablet", "no active tablet session");
    }
}

/// T2499: name the automatic USB reset the service applies, if enabled.
fn offline_hint(reset_seconds: u32) -> String {
    const MANUAL: &str = "replug the cable or toggle USB debugging on the tablet";
    if reset_seconds == 0 {
        return format!("automatic USB reset is off (adb_offline_reset_seconds = 0); {MANUAL}");
    }
    format!("the service resets the USB link after {reset_seconds} s offline and retries; if it stays offline, {MANUAL}")
}

async fn report_tablet_session(
    r: &mut Report,
    cfg: &FileConfig,
    adb: &str,
    devices: &[String],
    session: &crate::runtime::TabletSession,
) -> Option<String> {
    r.line(
        Level::Ok,
        "tablet session",
        &format!(
            "slot {}: {} (video {}, input {})",
            session.instance + 1,
            session.identity.label(),
            session.video_port,
            session.input_port
        ),
    );
    let Some(serial) = session.identity.adb_serial() else {
        r.line(
            Level::Ok,
            "tablet transport",
            "direct USB; daemon-owned display assignment",
        );
        return None;
    };
    if !devices.iter().any(|device| device == serial) {
        r.line(
            Level::Warn,
            "tablet",
            "active transport no longer reachable; waiting for daemon refresh",
        );
        return None;
    }
    report_transport(r, serial);
    check_tablet_session(r, cfg, adb, session).await;
    Some(serial.to_owned())
}

pub(super) async fn diagnostic_sessions(
    r: &mut Report,
    cfg: &FileConfig,
    adb: &str,
    devices: &[String],
    sessions: Option<Vec<crate::runtime::TabletSession>>,
) -> Vec<crate::runtime::TabletSession> {
    match sessions {
        Some(sessions) => sessions,
        None => {
            r.line(
                Level::Warn,
                "tablet selection",
                "no live daemon session report; checking a candidate",
            );
            let mut identities = std::collections::HashMap::new();
            let devices = crate::unique_devices(devices, None, &mut identities, adb).await;
            crate::select_tablet(&devices, None)
                .into_iter()
                .map(|serial| crate::runtime::TabletSession {
                    identity: blent_config::tablets::Identity::Adb(serial),
                    instance: 0,
                    video_port: cfg.video_port,
                    input_port: cfg.input_port,
                })
                .collect()
        }
    }
}

pub(super) async fn check_tablet_session(
    r: &mut Report,
    cfg: &FileConfig,
    adb: &str,
    session: &crate::runtime::TabletSession,
) {
    let Some(serial) = session.identity.adb_serial() else {
        return;
    };
    check_forwarding(r, adb, serial, (session.video_port, session.input_port)).await;
    super::codecs::check_codecs(r, cfg, adb, serial, session.instance).await;
    report_app(r, serial, crate::discovery::installed(serial, adb).await);
}

pub(super) fn report_app(r: &mut Report, serial: &str, present: Option<bool>) {
    match present {
        Some(true) => r.line(Level::Ok, "tablet app", "installed"),
        None => r.line(
            Level::Warn,
            "tablet app",
            "could not determine package presence",
        ),
        Some(false) => {
            r.line(
                Level::Fail,
                "tablet app",
                "io.github.geraldo_netto.blent not installed",
            );
            r.hint(&format!(
                "download blent.apk from {} then: adb -s {} install -r -g blent.apk",
                crate::update::RELEASES_PAGE,
                serial
            ));
        }
    }
}

async fn check_forwarding(r: &mut Report, adb: &str, serial: &str, ports: (u16, u16)) {
    match output_of(adb, &["-s", serial, "reverse", "--list"]).await {
        Some(reverse) => report_forwarding(r, ports, serial, &reverse),
        None => r.line(Level::Warn, "adb reverse", "could not query"),
    }
}

pub(super) fn report_forwarding(r: &mut Report, ports: (u16, u16), serial: &str, reverse: &str) {
    use blent_config::adb_reverse::{classify, Forwarding};
    let expected = [
        (crate::APP_VIDEO_PORT, ports.0),
        (crate::APP_INPUT_PORT, ports.1),
    ];
    let Ok(states) = classify(reverse, &expected) else {
        r.line(
            Level::Warn,
            "adb reverse",
            "invalid or ambiguous forwarding list",
        );
        return;
    };
    for ((app, host), state) in expected.into_iter().zip(states) {
        let label = format!("adb reverse {app}");
        match state {
            Forwarding::Present => r.line(Level::Ok, &label, &format!("forwarded to {host}")),
            Forwarding::Missing => {
                r.line(Level::Warn, &label, &format!("not forwarded to {host}"));
                r.hint(&format!("adb -s {serial} reverse tcp:{app} tcp:{host}"));
            }
            Forwarding::Conflict => {
                r.line(
                    Level::Warn,
                    &label,
                    &format!("already forwarded to another destination, expected {host}"),
                );
                r.hint(&format!(
                    "inspect adb -s {serial} reverse --list before changing tcp:{app}"
                ));
            }
        }
    }
}

pub(super) async fn tablet_setting(
    program: &str,
    serial: Option<&str>,
    namespace: &str,
    key: &str,
) -> Option<String> {
    let serial = serial?;
    output_of(
        program,
        &["-s", serial, "shell", "settings", "get", namespace, key],
    )
    .await
}

/// Colour accuracy, for using the tablet to judge images rather than just to
/// hold windows. Everything here is a setting rather than a bug, but each one
/// silently ruins colour and none of them is visible from the host side.
pub(super) async fn check_colour(r: &mut Report, serial: Option<&str>) {
    check_blue_light_filter(r, serial).await;
    check_tablet_colour_mode(r, serial).await;
    check_tablet_refresh_rate(r, serial).await;
}

async fn check_blue_light_filter(r: &mut Report, serial: Option<&str>) {
    // Eye comfort / blue light filter warms the whole panel. Nothing on the
    // host can compensate, and it is easy to leave on by accident.
    match tablet_setting("adb", serial, "system", "blue_light_filter").await {
        Some(v) if v.trim() == "1" => {
            r.line(Level::Fail, "blue light filter", "ON — colours are warmed");
            r.hint("tablet: Settings → Display → Eye comfort shield → off");
        }
        Some(v) if v.trim() == "0" => r.line(Level::Ok, "blue light filter", "off"),
        _ => {}
    }
}

async fn check_tablet_colour_mode(r: &mut Report, serial: Option<&str>) {
    // Samsung's "Vivid" screen mode stretches saturation past sRGB. "Natural"
    // is the colour-accurate one.
    if let Some(v) = tablet_setting("adb", serial, "system", "screen_mode_setting").await {
        let v = v.trim().to_string();
        if v == "2" {
            r.line(Level::Ok, "tablet screen mode", "Natural (sRGB)");
        } else if !v.is_empty() && v != "null" {
            r.line(
                Level::Warn,
                "tablet screen mode",
                &format!("{} — not the sRGB-accurate mode", v),
            );
            r.hint("tablet: Settings → Display → Screen mode → Natural");
        }
    }
}

async fn check_tablet_refresh_rate(r: &mut Report, serial: Option<&str>) {
    if let Some(v) = tablet_setting("adb", serial, "secure", "refresh_rate_mode").await {
        report_tablet_refresh_rate(r, v.trim());
    }
}

pub(super) fn report_tablet_refresh_rate(r: &mut Report, value: &str) {
    if value.is_empty() || value == "null" {
        return;
    }
    let detail = if value == "0" {
        "system setting Standard (60 Hz on Samsung)".into()
    } else {
        format!("system refresh_rate_mode={value}; effective panel rate not measured")
    };
    r.line(Level::Ok, "tablet refresh setting", &detail);
    r.hint("Blent has its own app-only refresh preference (default 60 Hz); Android may choose a different effective display mode.");
}

/// Use the same serial-form policy as connection preference and Wi-Fi setup.
/// Network ADB does not by itself prove the tablet is using a Wi-Fi radio.
pub(super) fn report_transport(r: &mut Report, serial: &str) {
    if transport_of(serial) == Transport::Network {
        r.line(Level::Warn, "transport", Transport::Network.label());
        r.hint("plug in USB; the daemon prefers it when both transports identify the same tablet");
    } else {
        r.line(Level::Ok, "transport", "USB");
    }
}
