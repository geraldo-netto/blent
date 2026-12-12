use super::report::{Level, Report};
use super::system::check_tablet_capacity;
use crate::config::{self, FileConfig, MAX_BITRATE_KBPS, MAX_FPS, MIN_BITRATE_KBPS, MIN_FPS};
use blent_config::desktop::Desktop;
use std::path::Path;

pub(super) async fn check_version(r: &mut Report, cfg: &FileConfig) {
    if !cfg.check_updates {
        r.line(
            Level::Ok,
            "version",
            &format!(
                "{} (update check disabled)",
                crate::update::current_version()
            ),
        );
        return;
    }
    // One-shot: doctor is its own process and cannot read the daemon's daily
    // result. Curl has a four-second transfer limit within a five-second command deadline.
    let cur = crate::update::current_version();
    match crate::update::latest_release_tag().await {
        Some(tag) => {
            if crate::update::is_newer(&tag, cur) {
                let latest = tag.trim().strip_prefix('v').unwrap_or(tag.trim());
                r.line(
                    Level::Warn,
                    "version",
                    &format!("{} — {} is available", cur, latest),
                );
                r.hint(crate::update::RELEASES_PAGE);
            } else {
                r.line(Level::Ok, "version", &format!("{} (latest)", cur));
            }
        }
        None => r.line(
            Level::Ok,
            "version",
            &format!("{} (could not check for updates)", cur),
        ),
    }
}

pub(super) fn read_config_report(r: &mut Report, path: &Path) -> Option<FileConfig> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            r.line(
                Level::Ok,
                "config file",
                &format!("{} absent — using defaults", path.display()),
            );
            return None;
        }
        Err(error) => {
            r.line(
                Level::Fail,
                "config file",
                &format!("{} unreadable: {error}", path.display()),
            );
            r.hint("restore access to this file; runtime uses defaults until it can be read");
            return None;
        }
    };
    match toml::from_str(&text) {
        Ok(config) => {
            r.line(Level::Ok, "config file", &path.display().to_string());
            Some(config)
        }
        Err(error) => {
            r.line(
                Level::Fail,
                "config file",
                &format!("{} invalid: {error}", path.display()),
            );
            r.hint("repair the TOML; runtime uses defaults and partial updates preserve the invalid file");
            None
        }
    }
}

pub(super) fn check_config(r: &mut Report, cfg: &FileConfig) {
    let path = match config::config_path() {
        Ok(path) => path,
        Err(error) => {
            r.line(Level::Fail, "config location", &error.to_string());
            return;
        }
    };
    // `cfg` has already been clamped, so compare against the raw file too: a
    // stale 200 Mbps on disk is worth reporting even though the daemon would
    // no longer act on it.
    let on_disk = read_config_report(r, &path);
    check_tablet_capacity(r, cfg);
    let desktop = Desktop::current();
    report_configured_display(r, cfg, desktop, desktop.position_adapter_available());
    report_configured_input(r, cfg);
    report_input_dependencies(r, cfg);
    report_configured_bitrate(r, cfg, on_disk.as_ref());
    report_configured_fps(r, cfg, on_disk.as_ref());
}

/// T2129: the saved pointer scope and whether this desktop applies it.
fn cursor_report(scope: blent_config::cursor::Scope, desktop: Desktop) -> String {
    use blent_config::cursor::Scope;
    let drawn = match scope {
        Scope::Continuous => "drawn by Blent on every screen",
        Scope::Surface => "drawn by Blent on the tablet screen only",
        Scope::Native => "drawn by the desktop",
    };
    if desktop.draws_cursor() {
        drawn.into()
    } else {
        format!("{drawn} (unused here: this desktop keeps its own pointer)")
    }
}

pub(super) fn report_configured_display(
    r: &mut Report,
    cfg: &FileConfig,
    desktop: Desktop,
    automatic_placement: bool,
) {
    let position = match cfg.position.as_str() {
        "left" => "left of the other screens",
        "above" => "above the other screens",
        "below" => "below the other screens",
        _ => "right of the other screens",
    };
    // T2118: Position depends on the session placement adapter.
    let scope = if automatic_placement {
        ""
    } else {
        " (automatic placement unavailable; arrange the tablet in its display settings)"
    };
    r.line(Level::Ok, "screen position", &format!("{position}{scope}"));
    r.line(
        Level::Ok,
        "pointer",
        &cursor_report(cfg.cursor_scope, desktop),
    );
    r.line(
        Level::Ok,
        "mode",
        if cfg.pen_only {
            "graphics tablet — no display is streamed (switchable from the tablet)"
        } else {
            "second screen (switchable from the tablet)"
        },
    );
    r.line(
        Level::Ok,
        "resolution",
        &format!(
            "{}x{}{}",
            cfg.width,
            cfg.height,
            if cfg.auto_resolution {
                " (auto, follows the tablet)"
            } else {
                " (fixed)"
            }
        ),
    );
}

pub(super) fn report_configured_input(r: &mut Report, cfg: &FileConfig) {
    let mut on: Vec<&str> = Vec::new();
    if cfg.input_devices.touch {
        on.push("touch");
    }
    if cfg.input_devices.pen {
        on.push("pen");
    }
    if cfg.input_devices.pointer_enabled() {
        on.push("pointer");
    }
    if on.is_empty() {
        // A deliberate choice, not a fault: opting out is what the switches
        // are for.
        r.line(
            Level::Ok,
            "input devices",
            "none — the tablet is display-only (touch and pen are ignored)",
        );
    } else {
        r.line(
            Level::Ok,
            "input devices",
            &format!("{} (created while a tablet is attached)", on.join(", ")),
        );
    }
}

pub(super) fn report_input_dependencies(r: &mut Report, cfg: &FileConfig) {
    if cfg.input_devices.missing_required_pen(cfg.pen_only) {
        r.line(
            Level::Warn,
            "input devices",
            "graphics-tablet mode needs the pen device — the daemon will start as a second screen instead",
        );
        r.hint("enable the pen in the settings panel, or set input_pen = true in config.toml");
    }
    if cfg.input_devices.pointer && !cfg.input_devices.pointer_enabled() {
        r.hint("input_pointer only takes effect together with input_pen");
    }
}

pub(super) fn report_configured_bitrate(
    r: &mut Report,
    cfg: &FileConfig,
    on_disk: Option<&FileConfig>,
) {
    let raw_bitrate = on_disk.map(|c| c.bitrate).unwrap_or(cfg.bitrate);
    if !(MIN_BITRATE_KBPS..=MAX_BITRATE_KBPS).contains(&raw_bitrate) {
        r.line(
            Level::Warn,
            "bitrate on disk",
            &format!(
                "{} Mbps — clamped to {} Mbps at runtime",
                raw_bitrate as f64 / 1000.0,
                cfg.bitrate as f64 / 1000.0
            ),
        );
        r.hint("rewrite it via blent-gui (or the tablet settings) to make the file agree");
    } else {
        r.line(
            Level::Ok,
            "bitrate",
            &format!("{} Mbps", cfg.bitrate as f64 / 1000.0),
        );
    }
}

pub(super) fn report_configured_fps(
    r: &mut Report,
    cfg: &FileConfig,
    on_disk: Option<&FileConfig>,
) {
    let raw_fps = on_disk.map(|c| c.fps).unwrap_or(cfg.fps);
    if !(MIN_FPS..=MAX_FPS).contains(&raw_fps) {
        r.line(
            Level::Warn,
            "fps on disk",
            &format!("{} — clamped to {} at runtime", raw_fps, cfg.fps),
        );
        if raw_fps > MAX_FPS {
            r.hint("the generated EDID is capped at 90 Hz, so anything above is duplicate frames");
        } else {
            r.hint(&format!(
                "set fps to at least {MIN_FPS} in the settings panel or config.toml"
            ));
        }
    } else {
        r.line(Level::Ok, "fps", &format!("{}", cfg.fps));
    }
}
