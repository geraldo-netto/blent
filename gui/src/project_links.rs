use super::{about, os_release_name, App, Status};
use blent_config::commands::SyncCommandExt;
use eframe::egui;
use std::process::Command;

use blent_config::release::{newer_from_response, PAGE as RELEASES_PAGE};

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

/// The setup details a compatibility report carries in its GitHub form link.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct CompatibilityReport {
    distro: String,
    encoder: String,
    tablets: String,
    version: &'static str,
}

impl CompatibilityReport {
    fn collect(saved_encoder: &str, status: &Status) -> Self {
        let tablets = status.tablets.iter().map(|device| device.name());
        Self {
            distro: os_release_name(),
            encoder: encoder_evidence(saved_encoder, status),
            tablets: tablets.collect::<Vec<_>>().join(", "),
            version: env!("CARGO_PKG_VERSION"),
        }
    }

    fn url(&self) -> String {
        compatibility_url(&self.distro, &self.encoder, &self.tablets, self.version)
    }

    fn disclosure(&self) -> String {
        let tablets = if self.tablets.is_empty() {
            "none connected"
        } else {
            &self.tablets
        };
        format!(
            "Opening the GitHub form puts these details in its web address. \
             GitHub receives these details as soon as the form opens.\n\
             Distribution: {}\nEncoder: {}\nTablets: {tablets}\nBlent version: {}\n\
             The issue is published only if you submit it on GitHub.",
            self.distro, self.encoder, self.version
        )
    }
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
    newer_from_response(&out.stdout, env!("CARGO_PKG_VERSION"))
}

impl App {
    pub(super) fn show_about(&mut self, ui: &mut egui::Ui, status: &Status) {
        about::identity(ui);
        self.show_project_links(ui, status);
        about::notices(ui);
    }

    pub(super) fn show_project_links(&mut self, ui: &mut egui::Ui, status: &Status) {
        ui.horizontal_wrapped(|ui| {
            if ui.button("Report compatibility").on_hover_text(
                "Shows the setup details that opening the GitHub form sends, before anything is opened.").clicked()
            {
                self.compatibility = Some(CompatibilityReport::collect(&self.draft.saved.encoder, status));
            }
            if ui.button("Star on GitHub").clicked() {
                ui.ctx().open_url(egui::OpenUrl::new_tab("https://github.com/geraldo-netto/blent"));
            }
        });
        self.show_compatibility_disclosure(ui);
    }

    /// T2383: the form link carries the details, so disclose them before opening it.
    fn show_compatibility_disclosure(&mut self, ui: &mut egui::Ui) {
        let Some(report) = self.compatibility.clone() else {
            return;
        };
        ui.group(|ui| {
            ui.label(report.disclosure());
            ui.horizontal(|ui| {
                if ui.button("Open GitHub form").clicked() {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(report.url()));
                    self.compatibility = None;
                } else if ui.button("Cancel").clicked() {
                    self.compatibility = None;
                }
            });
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
