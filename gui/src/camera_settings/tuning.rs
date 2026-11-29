use blent_config::camera::tuning::{Capabilities, Flicker, Metering, Sensor};
use eframe::egui;
mod noise;

pub(super) fn mode(ui: &mut egui::Ui, mode: &mut blent_config::camera::ImageMode) {
    use blent_config::camera::ImageMode;
    ui.label("Tablet image tuning");
    ui.horizontal(|ui| {
        ui.selectable_value(mode, ImageMode::Auto, "Auto tune")
            .on_hover_text(
                "Adjust tablet exposure and supported sensor controls as the lighting changes.",
            );
        ui.selectable_value(mode, ImageMode::Manual, "Manual tuning")
            .on_hover_text("Restore your tablet sensor settings and adjust them live.");
    });
    ui.end_row();
}

pub(super) fn show(ui: &mut egui::Ui, sensor: &mut Sensor, caps: Option<Capabilities>) {
    ui.label("Tablet image controls");
    ui.label("Changes apply live; camera processing may take several frames.");
    ui.end_row();
    let Some(caps) = caps else {
        ui.label("Camera capabilities");
        ui.label("Start the camera to discover supported controls.");
        ui.end_row();
        return;
    };
    ui.label("Sensor defaults");
    if ui.button("Reset tablet adjustments").clicked() {
        *sensor = Sensor::default();
    }
    ui.end_row();
    exposure(ui, sensor, caps);
    metering(ui, sensor, caps);
    flicker(ui, sensor, caps);
    noise::show(ui, &mut sensor.noise, caps.noise_mask);
}
fn exposure(ui: &mut egui::Ui, sensor: &mut Sensor, caps: Capabilities) {
    let bounds = caps.manual_exposure(-300)..=caps.manual_exposure(300);
    let step = (caps.exposure_bounds().2 * 100.0).max(1.0);
    let response = crate::accessibility::number_field(
        ui,
        "Exposure compensation",
        "Disabled when the tablet reports no adjustable exposure range.",
        bounds.start() < bounds.end(),
        |ui| {
            let range = f64::from(*bounds.start())..=f64::from(*bounds.end());
            // Align the slider's step origin to zero even when a native endpoint
            // falls between two centi-EV wire values.
            let axis = (range.start() / step).round() * step..=(range.end() / step).round() * step;
            let slider = ui.add(
                egui::Slider::from_get_set(axis, exposure_value(&mut sensor.exposure, caps))
                    .clamping(egui::SliderClamping::Edits)
                    .step_by(step)
                    .show_value(false),
            );
            let speed = exposure_speed(ui, &range, step, slider.rect.width());
            let editor = ui.add(
                egui::DragValue::from_get_set(exposure_value(&mut sensor.exposure, caps))
                    .range(range)
                    .clamp_existing_to_range(false)
                    .speed(speed)
                    .custom_formatter(|value, _| format!("{:+.2} EV", value / 100.0))
                    .custom_parser(parse_exposure),
            );
            (slider, editor)
        },
    );
    response.on_hover_text("Positive values ask the camera for a brighter exposure; highlights can clip and motion can blur.");
    ui.end_row();
}

fn exposure_value(exposure: &mut i16, caps: Capabilities) -> impl FnMut(Option<f64>) -> f64 + '_ {
    move |requested| {
        if let Some(cents) = requested.filter(|number| number.is_finite()) {
            *exposure = caps.manual_exposure(cents.round() as i16);
        }
        f64::from(*exposure)
    }
}

fn exposure_speed(
    ui: &egui::Ui,
    range: &std::ops::RangeInclusive<f64>,
    step: f64,
    width: f32,
) -> f64 {
    if ui.input(|input| {
        input.key_pressed(egui::Key::ArrowUp) || input.key_pressed(egui::Key::ArrowDown)
    }) {
        step
    } else {
        ((range.end() - range.start()) / f64::from(width.max(1.0))).max(1.0)
    }
}

fn parse_exposure(text: &str) -> Option<f64> {
    let text = text.trim().strip_suffix("EV").unwrap_or(text).trim();
    let value = text.parse::<f64>().ok()? * 100.0;
    value.is_finite().then_some(value)
}
fn metering(ui: &mut egui::Ui, sensor: &mut Sensor, caps: Capabilities) {
    let label = ui.label("Exposure metering").id;
    let value = match sensor.metering {
        Metering::Device => "Device default",
        Metering::Center => "Center weighted",
    };
    let response = egui::ComboBox::from_id_salt("camera-metering")
        .selected_text(value)
        .show_ui(ui, |ui| {
            ui.selectable_value(&mut sensor.metering, Metering::Device, "Device default");
            ui.add_enabled_ui(caps.center, |ui| {
                ui.selectable_value(&mut sensor.metering, Metering::Center, "Center weighted");
            });
        });
    crate::accessibility::combo(response.response, label, value);
    ui.end_row();
}
fn flicker(ui: &mut egui::Ui, sensor: &mut Sensor, caps: Capabilities) {
    let label = ui.label("Anti-flicker").id;
    let value = flicker_label(sensor.flicker).to_owned();
    let response = egui::ComboBox::from_id_salt("camera-flicker")
        .selected_text(flicker_label(sensor.flicker))
        .show_ui(ui, |ui| {
            for value in [Flicker::Device, Flicker::Auto, Flicker::Hz50, Flicker::Hz60] {
                ui.add_enabled_ui(caps.flicker_mask & (1 << value as u8) != 0, |ui| {
                    ui.selectable_value(&mut sensor.flicker, value, flicker_label(value));
                });
            }
        });
    crate::accessibility::combo(response.response, label, &value);
    ui.end_row();
}
fn flicker_label(value: Flicker) -> &'static str {
    match value {
        Flicker::Device => "Device default",
        Flicker::Auto => "Automatic",
        Flicker::Hz50 => "50 Hz",
        Flicker::Hz60 => "60 Hz",
    }
}
#[cfg(test)]
mod tests;
