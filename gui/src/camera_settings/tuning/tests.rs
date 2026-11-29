use super::*;
#[test]
fn t1468_camera_capability_controls_preserve_settings_and_render_all_labels() {
    let context = egui::Context::default();
    let caps = Capabilities {
        minimum: -6,
        maximum: 6,
        numerator: 1,
        denominator: 3,
        center: true,
        face_priority: false,
        detail: false,
        noise_mask: 7,
        flicker_mask: 15,
    };
    for capability in [
        None,
        Some(caps),
        Some(Capabilities {
            numerator: 0,
            center: false,
            face_priority: false,
            ..caps
        }),
    ] {
        let mut sensor = Sensor::default();
        let output = context.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                egui::Grid::new("t1468").show(ui, |ui| show(ui, &mut sensor, capability));
            });
        });
        assert!(!output.shapes.is_empty());
        assert_eq!(sensor, Sensor::default());
    }
    for value in [Flicker::Device, Flicker::Auto, Flicker::Hz50, Flicker::Hz60] {
        assert!(!flicker_label(value).is_empty());
    }
}

fn frame(
    context: &egui::Context,
    sensor: &mut Sensor,
    events: Vec<egui::Event>,
    center: bool,
) -> Vec<(String, egui::Rect)> {
    let caps = Capabilities {
        minimum: -6,
        maximum: 6,
        numerator: 1,
        denominator: 3,
        center,
        face_priority: false,
        detail: false,
        noise_mask: 7,
        flicker_mask: 15,
    };
    let output = context.run(
        egui::RawInput {
            events,
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                egui::Grid::new("controls").show(ui, |ui| show(ui, sensor, Some(caps)));
            });
        },
    );
    let mut text = Vec::new();
    for shape in output.shapes {
        crate::test_shapes::collect_text_rects(&shape.shape, &mut text);
    }
    text
}
fn click(context: &egui::Context, sensor: &mut Sensor, pos: egui::Pos2, center: bool) {
    for pressed in [true, false] {
        frame(
            context,
            sensor,
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                },
            ],
            center,
        );
    }
}
#[test]
fn t1468_supported_camera_menus_apply_and_reset_without_starting() {
    let context = egui::Context::default();
    let mut sensor = Sensor::default();
    let text = frame(&context, &mut sensor, vec![], true);
    let pos = text
        .iter()
        .find(|(label, _)| label == "Device default")
        .unwrap()
        .1
        .center();
    click(&context, &mut sensor, pos, true);
    let text = frame(&context, &mut sensor, vec![], true);
    let pos = text
        .iter()
        .find(|(label, _)| label == "Center weighted")
        .unwrap()
        .1
        .center();
    click(&context, &mut sensor, pos, true);
    assert_eq!(sensor.metering, Metering::Center);
    let text = frame(&context, &mut sensor, vec![], true);
    let pos = text
        .iter()
        .find(|(label, _)| label == "Device default")
        .unwrap()
        .1
        .center();
    click(&context, &mut sensor, pos, true);
    let text = frame(&context, &mut sensor, vec![], true);
    let pos = text
        .iter()
        .find(|(label, _)| label == "50 Hz")
        .unwrap()
        .1
        .center();
    click(&context, &mut sensor, pos, true);
    assert_eq!(sensor.flicker, Flicker::Hz50);
    let text = frame(&context, &mut sensor, vec![], true);
    let pos = text
        .iter()
        .find(|(label, _)| label == "Reset tablet adjustments")
        .unwrap()
        .1
        .center();
    click(&context, &mut sensor, pos, true);
    assert_eq!(sensor, Sensor::default());
}

#[test]
fn t1468_unavailable_exposure_does_not_silently_rewrite_saved_preference() {
    let context = egui::Context::default();
    let mut sensor = Sensor {
        exposure: 100,
        ..Default::default()
    };
    let caps = Capabilities {
        minimum: 0,
        maximum: 0,
        numerator: 0,
        denominator: 1,
        center: false,
        face_priority: false,
        detail: false,
        noise_mask: 1,
        flicker_mask: 1,
    };
    let _ = context.run(Default::default(), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| exposure(ui, &mut sensor, caps));
    });
    assert_eq!(
        sensor.exposure, 100,
        "Rendering unavailable capabilities mutated saved exposure"
    );
}

#[test]
fn t1472_exposure_text_uses_displayed_ev_units() {
    for (input, expected) in [("1.00", 100), ("100", 200), ("-100", -200)] {
        let context = egui::Context::default();
        let mut sensor = Sensor::default();
        let text = frame(&context, &mut sensor, vec![], true);
        let pos = text
            .iter()
            .find(|(label, _)| label == "+0.00 EV")
            .unwrap()
            .1
            .center();
        click(&context, &mut sensor, pos, true);
        frame(&context, &mut sensor, vec![], true);
        frame(
            &context,
            &mut sensor,
            vec![egui::Event::Text(input.into())],
            true,
        );
        assert_eq!(
            sensor.exposure, expected,
            "T1472 incorrect EV units or advertised bounds: {input}"
        );
    }
}

#[test]
fn t1472_exposure_parser_rejects_nonfinite_and_malformed_text() {
    for text in ["NaN", "inf", "-inf", "1e999", "", "EV", "1x", "1.0 EV EV"] {
        assert_eq!(parse_exposure(text), None);
    }
    for (text, expected) in [
        ("1", 100.0),
        ("+1.00 EV", 100.0),
        (" -0.33 EV ", -33.0),
        ("0", 0.0),
    ] {
        assert_eq!(parse_exposure(text), Some(expected));
    }
}

#[test]
fn t1654_portable_camera_controls_expose_their_rendered_labels() {
    let context = egui::Context::default();
    let mut sensor = Sensor::default();
    let labels = frame(&context, &mut sensor, Vec::new(), true);
    assert!(labels.iter().any(|(name, _)| name == "Noise reduction"));
    assert!(labels.iter().all(|(_, rect)| rect.is_finite()));
    assert_eq!(sensor, Sensor::default());
}

#[test]
fn t1787_sensor_controls_expose_associated_names_and_values() {
    let context = egui::Context::default();
    context.enable_accesskit();
    let caps = Capabilities {
        minimum: -2,
        maximum: 2,
        numerator: 1,
        denominator: 1,
        center: true,
        face_priority: false,
        detail: false,
        noise_mask: 7,
        flicker_mask: 15,
    };
    let mut sensor = Sensor::default();
    let output = context.run(Default::default(), |context| {
        egui::CentralPanel::default().show(context, |ui| {
            egui::Grid::new("sensor-names").show(ui, |ui| show(ui, &mut sensor, Some(caps)));
        });
    });
    let nodes = output.platform_output.accesskit_update.unwrap().nodes;
    assert_exposure_accessibility(&nodes);
    assert_labelled_camera_values(&nodes);
}

fn assert_exposure_accessibility(nodes: &[(egui::accesskit::NodeId, egui::accesskit::Node)]) {
    let exposure_label = nodes
        .iter()
        .find(|(_, node)| {
            node.role() == egui::accesskit::Role::Label
                && node.value() == Some("Exposure compensation")
        })
        .unwrap()
        .0;
    for role in [
        egui::accesskit::Role::Slider,
        egui::accesskit::Role::SpinButton,
    ] {
        let (_, node) = nodes
            .iter()
            .find(|(_, node)| node.role() == role && node.labelled_by().contains(&exposure_label))
            .unwrap_or_else(|| {
                panic!("T1876 missing {role:?} with label {exposure_label:?}: {nodes:?}")
            });
        assert_eq!(node.numeric_value(), Some(0.0));
        assert!(node.description().is_some());
    }
}

fn assert_labelled_camera_values(nodes: &[(egui::accesskit::NodeId, egui::accesskit::Node)]) {
    for name in [
        "Exposure compensation",
        "Exposure metering",
        "Anti-flicker",
        "Noise reduction",
    ] {
        let label = nodes
            .iter()
            .find(|(_, node)| {
                node.role() == egui::accesskit::Role::Label && node.value() == Some(name)
            })
            .unwrap()
            .0;
        let control = nodes
            .iter()
            .find(|(_, node)| node.labelled_by().contains(&label))
            .unwrap()
            .1
            .clone();
        assert!(control.numeric_value().is_some() || control.value().is_some());
    }
}

fn exposure_frame(
    context: &egui::Context,
    sensor: &mut Sensor,
    caps: Capabilities,
    events: Vec<egui::Event>,
) -> egui::accesskit::TreeUpdate {
    context
        .run(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| exposure(ui, sensor, caps));
            },
        )
        .platform_output
        .accesskit_update
        .unwrap()
}

#[test]
fn t1880_camera_slider_and_numeric_editor_emit_native_steps_within_three_ev() {
    let caps = Capabilities {
        minimum: -10,
        maximum: 10,
        numerator: 7,
        denominator: 10,
        center: true,
        face_priority: false,
        detail: false,
        noise_mask: 1,
        flicker_mask: 1,
    };
    check_exposure_choices(
        caps,
        &[(300.0, 280), (-300.0, -280), (0.0, 0), (143.0, 140)],
    );
    let fractional = Capabilities {
        minimum: -1,
        maximum: 2,
        numerator: 2,
        denominator: 3,
        ..caps
    };
    check_exposure_choices(
        fractional,
        &[(34.0, 67), (33.0, 0), (-34.0, -66), (200.0, 133)],
    );
}

fn check_exposure_choices(caps: Capabilities, choices: &[(f64, i16)]) {
    use egui::accesskit::{Action, ActionData, ActionRequest, Role};
    for role in [Role::Slider, Role::SpinButton] {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut sensor = Sensor::default();
        let tree = exposure_frame(&ctx, &mut sensor, caps, vec![]);
        let target = tree
            .nodes
            .iter()
            .find(|(_, node)| node.role() == role)
            .unwrap()
            .0;
        for &(requested, expected) in choices {
            let action = ActionRequest {
                action: Action::SetValue,
                target,
                data: Some(ActionData::NumericValue(requested)),
            };
            exposure_frame(
                &ctx,
                &mut sensor,
                caps,
                vec![egui::Event::AccessKitActionRequest(action)],
            );
            assert_eq!(
                sensor.exposure, expected,
                "T1880 {role:?} request {requested}"
            );
            caps.accepts(sensor).unwrap();
        }
    }
}

#[test]
fn t1880_invalid_numeric_requests_leave_the_exposure_preference_untouched() {
    let caps = Capabilities {
        minimum: -2,
        maximum: 2,
        numerator: 1,
        denominator: 2,
        center: true,
        face_priority: false,
        detail: false,
        noise_mask: 1,
        flicker_mask: 1,
    };
    let mut value = 50;
    let mut setting = exposure_value(&mut value, caps);
    for request in [
        None,
        Some(f64::NAN),
        Some(f64::INFINITY),
        Some(f64::NEG_INFINITY),
    ] {
        assert_eq!(setting(request), 50.0);
    }
}
