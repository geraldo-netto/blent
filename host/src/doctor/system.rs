use super::report::{output_of, Level, Report};
use crate::config::{self, FileConfig};
use blent_config::commands::AsyncCommandExt;
use blent_config::display_capacity::{Assessment, Observation};
use blent_config::linux::display_capacity::observe_evdi;
use blent_config::linux::programs::command_exists;
use std::path::Path;

pub(super) fn check_modules(r: &mut Report, cfg: &FileConfig) {
    check_modules_at(r, cfg, Path::new("/"));
}

pub(super) fn check_modules_at(r: &mut Report, cfg: &FileConfig, root: &Path) {
    report_evdi_module(r, observe_evdi(root), cfg.max_tablets);
    let uinput = root.join("dev/uinput");
    // With every input device switched off the daemon never opens uinput,
    // so a problem here is worth knowing about but blocks nothing.
    let uinput_level = if cfg.input_devices.any_device() {
        Level::Fail
    } else {
        Level::Warn
    };
    if !uinput.exists() {
        r.line(uinput_level, "uinput device", "/dev/uinput missing");
        r.hint("sudo modprobe uinput");
    } else {
        // Existence is not enough — the daemon runs unprivileged and needs to
        // open it for writing, which is what actually fails in practice.
        match std::fs::OpenOptions::new().write(true).open(uinput) {
            Ok(_) => r.line(Level::Ok, "uinput device", "writable"),
            Err(e) => {
                r.line(
                    uinput_level,
                    "uinput device",
                    &format!("not writable: {}", e),
                );
                r.hint(&uinput_hint(root));
            }
        }
    }
}

pub(super) fn uinput_hint(root: &Path) -> String {
    if ["etc/udev/rules.d", "usr/lib/udev/rules.d"]
        .iter()
        .any(|dir| root.join(dir).join("60-blent-uinput.rules").exists())
    {
        "rule installed: sudo udevadm control --reload && sudo udevadm trigger --name-match=uinput; log in locally at an active seat to receive the uaccess grant".into()
    } else {
        "reinstall the Blent package or rerun the release tarball's scripts/install.sh to install the uinput rule".into()
    }
}

pub(super) async fn check_tools(r: &mut Report, cfg: &FileConfig) {
    // An empty path makes the existing execution probe report a missing helper.
    let helper = crate::find_helper(None).unwrap_or_default();
    check_tools_with_helper(r, cfg, &helper).await;
}

pub(super) async fn check_tools_with_helper(r: &mut Report, cfg: &FileConfig, helper: &Path) {
    check_helper_execution(r, helper).await;
    check_required_commands(r);
    check_encoder_availability(r, cfg).await;
}

pub(super) async fn check_helper_execution(r: &mut Report, helper: &Path) {
    // With no arguments the helper prints usage and exits before opening EVDI.
    match tokio::process::Command::new(helper).output_bounded().await {
        Ok(out)
            if out.status.success()
                || (out.status.code() == Some(1)
                    && String::from_utf8_lossy(&out.stderr).contains("Usage:")) =>
        {
            r.line(Level::Ok, "evdi_helper", &helper.display().to_string())
        }
        Ok(out) => {
            r.line(
                Level::Fail,
                "evdi_helper",
                &format!(
                    "could not execute normally: {}",
                    String::from_utf8_lossy(&out.stderr).trim()
                ),
            );
            r.hint("reinstall Blent and the libevdi runtime package for this distribution");
        }
        Err(e) => {
            r.line(
                Level::Fail,
                "evdi_helper",
                &format!("could not execute {}: {e}", helper.display()),
            );
            r.hint("reinstall Blent (including evdi_helper) and its libevdi runtime dependency");
        }
    }
}

pub(super) fn check_required_commands(r: &mut Report) {
    for (tool, fatal) in [("ffmpeg", true), ("adb", true), ("ffprobe", false)] {
        if command_exists(tool) {
            r.line(Level::Ok, tool, "found");
        } else if fatal {
            r.line(Level::Fail, tool, "not installed");
            r.hint(&format!("install {} with your package manager", tool));
        } else {
            r.line(
                Level::Warn,
                tool,
                "not installed (richer automatic profile inspection unavailable)",
            );
        }
    }
}

async fn check_encoder_availability(r: &mut Report, cfg: &FileConfig) {
    let Some(list) = output_of("ffmpeg", &["-hide_banner", "-encoders"]).await else {
        r.line(
            Level::Fail,
            "encoder inventory",
            "FFmpeg inventory unavailable",
        );
        return;
    };
    report_encoder_availability(r, cfg, &list);
    #[cfg(not(feature = "inproc-encoder"))]
    if config::validate_encoder_for_build(&cfg.encoder).is_ok() {
        let mut selected = crate::capture::CaptureConfig::for_daemon(cfg, Default::default(), None);
        requested_node(r, cfg);
        crate::capture::select_gpu(&mut selected, &cfg.encoding_gpu).await;
        resolve_alternative(&mut selected, &cfg.encoder, &list).await;
        verify_encoders(
            r,
            &cfg.encoder,
            &selected,
            &list,
            crate::capture::probe::one_frame,
        )
        .await;
    }
}

pub(super) fn report_encoder_availability(r: &mut Report, cfg: &FileConfig, list: &str) {
    if let Err(error) = config::validate_encoder_for_build(&cfg.encoder) {
        r.line(Level::Fail, "configured encoder", &error.to_string());
        return;
    }
    let has = |name: &str| listed(list, name);
    if cfg.encoder == "auto" {
        report_auto_encoder(r, has("libx264"));
        return;
    }
    if has(config::ffmpeg_encoder_name(&cfg.encoder)) {
        r.hint(&format!(
            "{} listed in FFmpeg inventory (inventory alone does not verify execution)",
            cfg.encoder
        ));
    } else {
        r.line(
            Level::Fail,
            "configured encoder",
            &format!("{} NOT available in ffmpeg", cfg.encoder),
        );
        let alternatives: Vec<&str> = ["h264_nvenc", "h264_vaapi", "libx264"]
            .into_iter()
            .filter(|e| has(e))
            .collect();
        r.hint(&format!("also listed: {}", alternatives.join(", ")));
    }
}

fn report_auto_encoder(r: &mut Report, fallback: bool) {
    if fallback {
        r.hint("auto policy requires libx264, listed in FFmpeg inventory");
    } else {
        r.line(
            Level::Fail,
            "configured encoder",
            "auto policy requires libx264 fallback, which is not listed in FFmpeg",
        );
    }
}

pub(super) fn check_tablet_capacity(r: &mut Report, cfg: &FileConfig) {
    check_tablet_capacity_at(r, cfg, Path::new("/"));
}

/// T2112: the same assessment as the host settings setup prompt.
pub(super) fn check_tablet_capacity_at(r: &mut Report, cfg: &FileConfig, root: &Path) {
    report_tablet_capacity(r, Assessment::new(cfg.max_tablets, observe_evdi(root)));
}

fn hint_evdi_setup(r: &mut Report, wanted: u32) {
    r.hint(&format!(
        "use Blent system setup; check options evdi initial_device_count={} in \
         /etc/modprobe.d/blent-evdi.conf, preserve existing options, then reboot; \
         device creation is deferred under Xorg or Xwayland; \
         keep the live module loaded",
        blent_config::model::clamp_tablet_count(wanted)
    ));
}

fn report_evdi_module(r: &mut Report, observation: Observation, configured: u32) {
    let message = match observation {
        Observation::Devices(count) if count > 0 => {
            r.line(Level::Ok, "evdi module", &format!("{count} device(s)"));
            return;
        }
        Observation::Devices(_) => "loaded, but no device created",
        Observation::NotLoaded => "not loaded",
        Observation::Pending => "device inspection pending",
        Observation::Unavailable => "device count unreadable",
    };
    r.line(Level::Fail, "evdi module", message);
    if observation == Observation::NotLoaded {
        r.hint("install a stock EVDI module compatible with the running kernel");
    }
    hint_evdi_setup(r, configured);
}

pub(super) fn report_tablet_capacity(r: &mut Report, assessment: Assessment) {
    let message = match assessment {
        Assessment::Ready { requested, devices } => {
            r.line(
                Level::Ok,
                "tablet slots",
                &format!("{} (EVDI devices: {})", requested, devices),
            );
            return;
        }
        Assessment::Short { requested, devices } => format!(
            "{} wanted, but only {} EVDI device(s) exist",
            requested, devices
        ),
        Assessment::Pending { requested } => format!("{requested} wanted, checking EVDI capacity"),
        Assessment::NotLoaded { requested } => {
            format!("{requested} wanted, but the EVDI module is not loaded")
        }
        Assessment::Unavailable { requested } => {
            format!("{} wanted, but EVDI devices cannot be observed", requested)
        }
    };
    r.line(Level::Warn, "tablet slots", &message);
    hint_evdi_setup(r, assessment.requested());
}

fn listed(list: &str, name: &str) -> bool {
    list.lines()
        .any(|line| line.split_whitespace().nth(1) == Some(name))
}

#[cfg(not(feature = "inproc-encoder"))]
fn encoder_candidates<'a>(
    required: &'a str,
    selected: &crate::capture::CaptureConfig,
    list: &str,
) -> Vec<&'a str> {
    let mut candidates = vec![required];
    for name in ["h264_vaapi", "h264_nvenc", "libx264"] {
        if name != required && selected.gpu_policy.allows(name) && listed(list, name) {
            candidates.push(name);
        }
    }
    candidates
}

#[cfg(not(feature = "inproc-encoder"))]
pub(super) async fn verify_encoders<F: std::future::Future<Output = bool>>(
    r: &mut Report,
    requested: &str,
    selected: &crate::capture::CaptureConfig,
    list: &str,
    probe: impl Fn(crate::capture::CaptureConfig) -> F,
) {
    let required = if requested == "auto" {
        "libx264"
    } else {
        requested
    };
    let candidates = encoder_candidates(required, selected, list);
    if !candidates.iter().any(|name| name.contains("vaapi")) {
        resolved_node(r, &selected.vaapi_device, false);
    }
    for name in candidates {
        let works = try_encoder(selected, name, list, &probe).await;
        let (level, detail) = match (works, name == required) {
            (true, _) => (Level::Ok, "encoded one frame"),
            (false, true) => (
                Level::Fail,
                "required encoder unavailable or failed execution",
            ),
            (false, false) => (Level::Warn, "alternative unavailable or failed execution"),
        };
        r.line(level, name, detail);
        if name.contains("vaapi") {
            resolved_node(r, &selected.vaapi_device, works);
        }
    }
}

#[cfg(not(feature = "inproc-encoder"))]
async fn try_encoder<F: std::future::Future<Output = bool>>(
    selected: &crate::capture::CaptureConfig,
    name: &str,
    list: &str,
    probe: &impl Fn(crate::capture::CaptureConfig) -> F,
) -> bool {
    if !selected.gpu_policy.allows(name) || !listed(list, config::ffmpeg_encoder_name(name)) {
        return false;
    }
    let mut trial = selected.clone();
    trial.encoder = name.into();
    if name.contains("vaapi") && trial.vaapi_device.is_empty() {
        return false;
    }
    probe(trial).await
}

#[cfg(not(feature = "inproc-encoder"))]
fn requested_node(r: &Report, cfg: &FileConfig) {
    let request = if !cfg.encoding_gpu.is_empty() {
        format!("GPU policy {}", cfg.encoding_gpu)
    } else if cfg.vaapi_device.is_empty() {
        "automatic".into()
    } else {
        cfg.vaapi_device.clone()
    };
    r.hint(&format!("Requested VAAPI render node: {request}"));
}

#[cfg(not(feature = "inproc-encoder"))]
fn resolved_node(r: &Report, node: &str, works: bool) {
    let status = match (node.is_empty(), works) {
        (true, _) => "unavailable".into(),
        (false, true) => format!("verified {node}"),
        (false, false) => format!("unverified {node}"),
    };
    r.hint(&format!("VAAPI render node: {status}"));
}

#[cfg(not(feature = "inproc-encoder"))]
async fn resolve_alternative(
    selected: &mut crate::capture::CaptureConfig,
    encoder: &str,
    list: &str,
) {
    if selected.vaapi_device.is_empty()
        && encoder != "auto"
        && !encoder.contains("vaapi")
        && selected.gpu_policy.allows("h264_vaapi")
        && listed(list, "h264_vaapi")
    {
        let mut alternative = selected.clone();
        alternative.encoder = "h264_vaapi".into();
        crate::capture::select_gpu(&mut alternative, "").await;
        selected.vaapi_device = alternative.vaapi_device;
    }
}
