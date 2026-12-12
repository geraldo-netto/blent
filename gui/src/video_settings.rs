//! Encoder, frame rate, resolution and capture settings for the Video tab.
use crate::{
    accessibility, capabilities, conversion_settings, gpu_settings, pipe_settings, settings_grid,
    stream_settings, App, Status,
};
use blent_config::model::{
    MAX_BITRATE_KBPS, MAX_DIMENSION, MAX_QUALITY, MIN_BITRATE_KBPS, MIN_DISPLAY_HEIGHT,
    MIN_DISPLAY_WIDTH, MIN_QUALITY,
};
use eframe::egui;

impl App {
    pub(super) fn setting_encoder(&mut self, ui: &mut egui::Ui) {
        let label = ui.label("Encoder").id;
        let selected = if self.draft.edited.encoder == "auto" {
            "Automatic (measure compatible encoders)"
        } else {
            blent_config::encoding::find(&self.draft.edited.encoder)
                .map(|encoder| encoder.label)
                .unwrap_or(&self.draft.edited.encoder)
        };
        let value = selected.to_owned();
        crate::accessibility::choice(ui, label, "encoder", &value, |ui| {
            ui.selectable_value(
                &mut self.draft.edited.encoder,
                "auto".to_string(),
                "Automatic (measure compatible encoders)",
            );
            for encoder in blent_config::encoding::ENCODERS {
                ui.selectable_value(
                    &mut self.draft.edited.encoder,
                    encoder.name.to_string(),
                    encoder.label,
                );
            }
        });
        ui.end_row();
    }

    fn setting_quality(&mut self, ui: &mut egui::Ui) {
        let label = ui.label("Quality").id;
        ui.vertical(|ui| {
            // Shown the intuitive way round — dragging right means
            // sharper — while the stored value is the encoder's
            // quantiser, where lower is better.
            let mut sharpness =
                (MAX_QUALITY - self.draft.edited.quality.clamp(MIN_QUALITY, MAX_QUALITY)) as f32;
            let span = (MAX_QUALITY - MIN_QUALITY) as f32;
            let slider = ui.add(egui::Slider::new(&mut sharpness, 0.0..=span).show_value(false));
            if accessibility::field(slider, label, "Higher values give sharper text.").changed() {
                self.draft.edited.quality = MAX_QUALITY - sharpness.round() as u32;
            }
            ui.label(
                egui::RichText::new("This, not the bitrate, sets how sharp text looks")
                    .weak()
                    .size(11.0),
            );
        });
        ui.end_row();
    }

    pub(super) fn setting_bitrate(&mut self, ui: &mut egui::Ui) {
        let uncapped = blent_config::encoding::find(&self.draft.edited.encoder)
            .is_some_and(|encoder| encoder.backend == blent_config::encoding::Backend::Vaapi);
        let explanation = if uncapped {
            "Unused with VAAPI: constant quality (CQP) has no bitrate cap. Adjust Quality above."
        } else if self.draft.edited.encoder == "auto" {
            "Auto may select VAAPI, which ignores this limit. Other encoders use their own rate control."
        } else {
            "Encoder rate-control setting; actual output depends on quality and content."
        };
        let label = ui
            .label(if uncapped {
                "Bitrate (unused)"
            } else {
                "Bitrate"
            })
            .id;
        ui.vertical(|ui| {
            ui.add_enabled_ui(!uncapped, |ui| {
                accessibility::field(
                    bitrate_slider(ui, &mut self.draft.edited.bitrate),
                    label,
                    explanation,
                )
            });
            ui.label(egui::RichText::new(explanation).weak().size(11.0));
        });
        ui.end_row();
    }

    pub(super) fn setting_frame_rate(&mut self, ui: &mut egui::Ui) {
        let label = ui.label("Frame rate").id;
        let value = format!("{} fps", self.draft.edited.fps);
        // Blent supports at most 90 FPS. Validation also checks the
        // selected resolution/FPS against the generated EDID clock limit.
        crate::accessibility::choice(ui, label, "fps", &value, |ui| {
            for f in [30u32, 60, 90] {
                ui.selectable_value(&mut self.draft.edited.fps, f, format!("{} fps", f));
            }
        });
        ui.end_row();
    }

    pub(super) fn setting_colour_depth(&mut self, ui: &mut egui::Ui) {
        ui.label("Colour depth");
        ui.vertical(|ui| {
            let hevc = blent_config::video::Codec::from_encoder(&self.draft.edited.encoder)
                == blent_config::video::Codec::Hevc;
            ui.add_enabled(
                hevc,
                egui::Checkbox::new(&mut self.draft.edited.ten_bit, "10-bit (HEVC Main10)"),
            );
            ui.label(
                egui::RichText::new(if hevc {
                    "Smooths banding on gradients. The desktop itself is 8-bit, \
                     so this adds precision, not colour."
                } else {
                    "Needs the HEVC encoder — H.264 here is 8-bit only."
                })
                .small()
                .weak(),
            );
        });
        ui.end_row();
    }

    fn setting_resolution(&mut self, ui: &mut egui::Ui) {
        let label = ui.label("Resolution").id;
        ui.vertical(|ui| {
            ui.checkbox(
                &mut self.draft.edited.auto_resolution,
                "Auto (match the tablet)",
            );
            ui.horizontal(|ui| {
                let editor = ui.add_enabled(
                    !self.draft.edited.auto_resolution,
                    accessibility::numeric_editor(
                        &mut self.draft.edited.width,
                        MIN_DISPLAY_WIDTH..=MAX_DIMENSION,
                        8.0,
                    ),
                );
                accessibility::field(editor, label, "Width in pixels.");
                ui.label("×");
                let editor = ui.add_enabled(
                    !self.draft.edited.auto_resolution,
                    accessibility::numeric_editor(
                        &mut self.draft.edited.height,
                        MIN_DISPLAY_HEIGHT..=MAX_DIMENSION,
                        8.0,
                    ),
                );
                accessibility::field(editor, label, "Height in pixels.");
            });
            if self.draft.edited.auto_resolution {
                ui.label(
                    egui::RichText::new(format!(
                        "currently {} × {}",
                        self.draft.edited.width, self.draft.edited.height
                    ))
                    .weak()
                    .size(11.0),
                );
            }
        });
        ui.end_row();
    }

    pub(super) fn setting_stream_detail(&mut self, ui: &mut egui::Ui) {
        let label = ui.label("Stream detail").id;
        ui.vertical(|ui| {
            crate::accessibility::choice(
                ui,
                label,
                "stream_scale",
                match self.draft.edited.stream_scale {
                    1 => "Full — sharpest",
                    2 => "Half — fewer pixels",
                    n => scale_label(n),
                },
                |ui| {
                    ui.selectable_value(&mut self.draft.edited.stream_scale, 1, "Full — sharpest");
                    ui.selectable_value(
                        &mut self.draft.edited.stream_scale,
                        2,
                        "Half — fewer pixels",
                    );
                },
            );
            ui.label(
                egui::RichText::new(
                    "The desktop keeps its full resolution. Half sends a quarter \
                     of the pixels with softer text.",
                )
                .weak()
                .size(11.0),
            );
            stream_settings::low_resolutions(ui, &mut self.draft.edited);
        });
        ui.end_row();
    }

    pub(super) fn setting_calibration(&mut self, ui: &mut egui::Ui) {
        ui.label("Automatic profiles");
        let available = self.draft.edited.calibration_generation < u32::MAX;
        if ui.add_enabled(available, egui::Button::new("Recalibrate display"))
            .on_hover_text("Tune automatic profiles again on next Save & restart all displays. Saved profiles otherwise survive reconnects and reboots. Manual encoder choices take precedence.")
            .clicked() {
            self.draft.edited.request_recalibration();
        }
        if !available {
            ui.label("Recalibration limit reached.");
        }
        ui.end_row();
    }

    pub(super) fn setting_adaptive_idle(&mut self, ui: &mut egui::Ui) {
        ui.label("Idle capture");
        ui.checkbox(&mut self.draft.edited.adaptive_idle, "Reduce idle updates when measured safe")
            .on_hover_text("Experimental Linux CLI capture option. Automatic profiles only. Tests 2 idle updates/s for the current measured encoder and named Android decoder, with automatic fallback to 5. Motion keeps your selected FPS. Save & restart all displays to change.");
        ui.end_row();
    }

    pub(super) fn show_video_settings(&mut self, ui: &mut egui::Ui, status: &Status) {
        settings_grid(ui, "video-basics", |ui| {
            self.setting_encoder(ui);
            gpu_settings::show(ui, &mut self.draft.edited, status);
            self.setting_frame_rate(ui);
            self.setting_resolution(ui);
        });
        ui.add_space(10.0);
        egui::CollapsingHeader::new("Advanced video settings")
            .id_salt("video-advanced")
            .show(ui, |ui| {
                settings_grid(ui, "video-advanced-grid", |ui| {
                    self.show_advanced_video_settings(ui, status)
                });
            });
    }

    fn show_advanced_video_settings(&mut self, ui: &mut egui::Ui, status: &Status) {
        if capabilities().display {
            self.setting_calibration(ui);
            self.setting_adaptive_idle(ui);
        }
        self.setting_quality(ui);
        self.setting_bitrate(ui);
        self.setting_colour_depth(ui);
        self.setting_stream_detail(ui);
        if capabilities().conversion_pool {
            conversion_settings::show(ui, &mut self.draft.edited.conversion_threads);
            conversion_settings::encoder_workers(ui, &mut self.draft.edited.encoder_workers);
        }
        if capabilities().pipe_capacity {
            pipe_settings::show(ui, &mut self.draft.edited.pipe_capacity_mib, status);
        }
    }
}

pub(super) fn bitrate_slider(ui: &mut egui::Ui, bitrate: &mut u32) -> egui::Response {
    let mut mbps = *bitrate as f32 / 1000.0;
    let response = ui.add(
        egui::Slider::new(
            &mut mbps,
            MIN_BITRATE_KBPS as f32 / 1000.0..=MAX_BITRATE_KBPS as f32 / 1000.0,
        )
        .suffix(" Mbps"),
    );
    if response.changed() {
        *bitrate = (mbps * 1000.0) as u32;
    }
    response
}

pub(super) fn scale_label(n: u32) -> &'static str {
    match n {
        3 => "Third — very soft",
        _ => "Quarter — very soft",
    }
}
