use super::{about, os_release_name, App, Status};
use blent_config::commands::SyncCommandExt;
use eframe::egui;
use std::process::Command;

use blent_config::release::PAGE as RELEASES_PAGE;

fn urlencode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

pub(super) fn compatibility_url(
    distro: &str,
    encoder: &str,
    tablet: &str,
    version: &str,
) -> String {
    // YAML issue forms prefill by field ID, as declared in compatibility.yml.
    let query = [
        ("template", "compatibility.yml"),
        ("title", "Compatibility: "),
        ("distro", distro),
        ("gpu", encoder),
        ("tablet", tablet),
        ("version", version),
    ]
    .into_iter()
    .map(|(key, value)| format!("{key}={}", urlencode(value)))
    .collect::<Vec<_>>()
    .join("&");
    format!("https://github.com/geraldo-netto/blent/issues/new?{query}")
}

fn encoder_evidence(saved: &str, status: &Status) -> String {
    let names: std::collections::BTreeSet<_> = status
        .active_encoders
        .iter()
        .map(|encoder| encoder.name)
        .collect();
    if !names.is_empty() {
        let label = if names.len() == 1 {
            "Observed encoder"
        } else {
            "Observed encoders"
        };
        return format!(
            "{label}: {}",
            names.into_iter().collect::<Vec<_>>().join(", ")
        );
    }
    if let Some(encoder) = blent_config::encoding::find(saved) {
        return format!(
            "Configured encoder: {} (active encoder unknown)",
            encoder.name
        );
    }
    if saved == "auto" {
        return "Encoder unknown (automatic selection)".into();
    }
    "Encoder unknown".into()
}

use blent_config::release::newer_from_json as release_from_response;

/// One request when the window opens. Reports; never installs.
pub(super) fn check_for_update() -> Option<String> {
    let out = Command::new("curl")
        .args(blent_config::release::request_arguments(concat!(
            "User-Agent: blent-gui/",
            env!("CARGO_PKG_VERSION")
        )))
        .output_bounded()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    release_from_response(
        &String::from_utf8_lossy(&out.stdout),
        env!("CARGO_PKG_VERSION"),
    )
}

impl App {
    pub(super) fn show_about(&self, ui: &mut egui::Ui, status: &Status) {
        about::identity(ui);
        self.show_project_links(ui, status);
        about::notices(ui);
    }

    pub(super) fn show_project_links(&self, ui: &mut egui::Ui, status: &Status) {
        ui.horizontal_wrapped(|ui| {
            if ui.button("Report compatibility").on_hover_text(
                "Opens a GitHub issue pre-filled with your setup. Nothing is sent until you submit it.").clicked()
            {
                let url = compatibility_url(&os_release_name(), &encoder_evidence(&self.draft.saved.encoder, status),
                    &status.tablets.iter().map(|device| device.name()).collect::<Vec<_>>().join(", "), env!("CARGO_PKG_VERSION"));
                ui.ctx().open_url(egui::OpenUrl::new_tab(url));
            }
            if ui.button("Star on GitHub").clicked() {
                ui.ctx().open_url(egui::OpenUrl::new_tab("https://github.com/geraldo-netto/blent"));
            }
        });
    }

    pub(super) fn show_update_notice(&self, ui: &mut egui::Ui) {
        if let Some(v) = self.update.lock().ok().and_then(|g| g.clone()) {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(format!("Update available: {}", v)).strong());
                if ui.link("open release page").clicked() {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(RELEASES_PAGE));
                }
            });
        }
    }
}
