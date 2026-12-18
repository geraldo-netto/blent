use super::report::{Level, Report};
use crate::config::FileConfig;
use crate::vdisplay;
use blent::display_desktop::{DisplayAdapter, DisplayOutput, Inventory};
use blent_config::desktop::Desktop;

pub(super) async fn check_virtual_display(r: &mut Report, cfg: &FileConfig) -> Vec<DisplayOutput> {
    let connectors = vdisplay::evdi_connectors();
    let adapter = DisplayAdapter::from(Desktop::current());
    check_named_virtual_display(
        r,
        cfg,
        &connectors,
        adapter,
        std::ffi::OsStr::new(blent_config::desktop::KSCREEN_DOCTOR),
    )
    .await
}

pub(super) async fn check_named_virtual_display(
    r: &mut Report,
    cfg: &FileConfig,
    connectors: &[vdisplay::EvdiConnector],
    adapter: DisplayAdapter,
    program: &std::ffi::OsStr,
) -> Vec<DisplayOutput> {
    if connectors.is_empty() {
        r.line(Level::Fail, "EVDI connector", "none found in sysfs");
        r.hint("check the evdi module diagnostic above; use Blent system setup and reboot instead of changing live DRM devices");
        return Vec::new();
    }
    report_connectors(r, connectors);

    let (label, observation) = match adapter.inventory(program).await {
        Inventory::Available(outputs) => {
            let outputs = named_outputs(
                outputs,
                connectors.iter().map(|connector| connector.name.as_str()),
            );
            if !outputs.is_empty() {
                report_display_outputs(r, cfg, &outputs);
                return outputs;
            }
            (
                "desktop output",
                "none of the listed outputs matches an observed EVDI connector",
            )
        }
        Inventory::Malformed => ("display inventory", "unparseable JSON output"),
        Inventory::Unavailable => ("display inventory", "unavailable"),
    };
    r.line(Level::Warn, label, observation);
    r.hint(if adapter == DisplayAdapter::X11 {
        "check the EVDI connector in Display Settings or run `xrandr --current --query`"
    } else {
        "check the EVDI connector in your session's Display Settings"
    });
    Vec::new()
}

pub(super) fn named_outputs<'a>(
    mut outputs: Vec<DisplayOutput>,
    names: impl Iterator<Item = &'a str> + Clone,
) -> Vec<DisplayOutput> {
    outputs.retain(|output| names.clone().any(|name| name == output.label()));
    outputs
}

pub(super) fn report_display_outputs(r: &mut Report, cfg: &FileConfig, outputs: &[DisplayOutput]) {
    for out in outputs {
        let name = out.label();
        if !out.enabled {
            r.line(
                Level::Warn,
                "desktop output",
                &format!("{} is disabled", name),
            );
            r.hint("the daemon enables it while an attached tablet uses it as a screen; nothing is rendered while it is off");
            continue;
        }
        let (w, h) = out.pixel_size;
        report_output_mode(r, cfg, name, w, h);
    }
}

pub(super) fn report_connectors(r: &mut Report, connectors: &[vdisplay::EvdiConnector]) {
    for c in connectors {
        r.line(
            if c.connected { Level::Ok } else { Level::Warn },
            "EVDI connector",
            &format!(
                "{} ({})",
                c.name,
                if c.connected {
                    "connected"
                } else {
                    "disconnected — helper not running"
                }
            ),
        );
    }
}

pub(super) fn report_output_mode(r: &mut Report, cfg: &FileConfig, name: &str, w: i64, h: i64) {
    let dimensions = u32::try_from(w).ok().zip(u32::try_from(h).ok());
    let Some((w, h)) = dimensions.filter(|&(width, height)| width > 0 && height > 0) else {
        r.line(
            Level::Warn,
            "desktop output mode",
            &format!("{name} mode dimensions unavailable or out of range"),
        );
        r.hint("check the active mode for this output in Display Settings");
        return;
    };
    // Auto resolution follows the tablet. Capture always negotiates the actual mode.
    if cfg.auto_resolution || (w == cfg.width && h == cfg.height) {
        r.line(
            Level::Ok,
            "desktop output mode",
            &format!("{} at {}x{}", name, w, h),
        );
    } else {
        r.line(
            Level::Warn,
            "desktop output mode",
            &format!(
                "{} is {}x{}, config says {}x{}",
                name, w, h, cfg.width, cfg.height
            ),
        );
        r.hint("capture uses this actual mode; choose the configured mode in Display Settings if desired");
    }
}

pub(super) fn report_desktop_colour_profiles(r: &mut Report, outputs: &[DisplayOutput]) {
    for out in outputs {
        let icc = &out.icc_profile;
        if icc.is_empty() {
            r.line(
                Level::Warn,
                "colour profile",
                "none assigned to the virtual display",
            );
            r.hint(
                "System Settings → Display → pick the Blent display → Color Profile. \
                 A generic sRGB profile is the right baseline; a measured one needs a \
                 colorimeter pointed at the tablet.",
            );
        } else {
            r.line(Level::Ok, "colour profile", icc);
        }
    }
}
