//! Frame-local semantic adapters. egui owns nodes; no widget references escape.
use eframe::egui;

/// Each editable setting has one value owner. Both focus targets borrow the same
/// label and description while egui builds the current frame.
pub(super) fn number_field(
    ui: &mut egui::Ui,
    name: &str,
    description: &str,
    enabled: bool,
    controls: impl FnOnce(&mut egui::Ui) -> (egui::Response, egui::Response),
) -> egui::Response {
    let label = ui.label(name).id;
    ui.horizontal(|ui| {
        if !enabled {
            ui.disable();
        }
        let (slider, editor) = controls(ui);
        field(slider, label, description) | field(editor, label, description)
    })
    .inner
}

pub(super) fn field(
    response: egui::Response,
    label: egui::Id,
    description: &str,
) -> egui::Response {
    response.ctx.accesskit_node_builder(response.id, |node| {
        node.set_description(description);
    });
    response.labelled_by(label)
}

/// A drag editor and slider borrow the same frame-local setting. Stepped values
/// are snapped after edits, including typed values and keyboard changes.
pub(super) fn integer_field<T: egui::emath::Numeric>(
    ui: &mut egui::Ui,
    name: &str,
    description: &str,
    enabled: bool,
    value: &mut T,
    range: std::ops::RangeInclusive<T>,
    unit: (&str, Option<f64>),
) -> egui::Response {
    number_field(ui, name, description, enabled, |ui| {
        let (suffix, step) = unit;
        let mut slider = egui::Slider::new(value, range.clone()).show_value(false);
        if let Some(step) = step {
            slider = slider.step_by(step);
        }
        let slider = ui.add(slider);
        let min = range.start().to_f64();
        let max = range.end().to_f64();
        let speed = step
            .unwrap_or_else(|| ((max - min) / f64::from(slider.rect.width().max(1.0))).max(1.0));
        let editor = ui.add(numeric_editor(value, range, speed).suffix(suffix));
        if let Some(step) = step.filter(|_| editor.changed()) {
            *value =
                T::from_f64((min + ((value.to_f64() - min) / step).round() * step).clamp(min, max));
        }
        (slider, editor)
    })
}

pub(super) fn numeric_editor<T: egui::emath::Numeric>(
    value: &mut T,
    range: std::ops::RangeInclusive<T>,
    speed: f64,
) -> egui::DragValue<'_> {
    egui::DragValue::new(value).range(range).speed(speed)
}

pub(super) fn choice(
    ui: &mut egui::Ui,
    label: egui::Id,
    id: &str,
    value: &str,
    options: impl FnOnce(&mut egui::Ui),
) -> egui::Response {
    let response = egui::ComboBox::from_id_salt(id)
        .selected_text(value)
        .show_ui(ui, options)
        .response;
    response.ctx.accesskit_node_builder(response.id, |node| {
        // egui supplies an explicit empty name which hides the associated label.
        node.clear_label();
        node.set_value(value);
        // The Linux AT-SPI combo box exposes its string selection through Description.
        node.set_description(value);
    });
    response.labelled_by(label)
}

pub(super) fn selected(response: egui::Response, selected: bool) {
    response
        .ctx
        .accesskit_node_builder(response.id, |node| node.set_selected(selected));
}
