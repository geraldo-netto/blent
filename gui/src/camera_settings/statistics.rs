use blent_config::camera::{CameraBackend, CameraStatistics};
use eframe::egui;

pub(super) fn show(ui: &mut egui::Ui, backend: Option<&dyn CameraBackend>) {
    egui::CollapsingHeader::new("Camera statistics")
        .id_salt("camera-statistics")
        .show(ui, |ui| content(ui, backend, "No connected camera"));
}

pub(super) fn content(ui: &mut egui::Ui, backend: Option<&dyn CameraBackend>, missing: &str) {
    let Some(stats) = backend.and_then(CameraBackend::statistics) else {
        ui.label(missing);
        return;
    };
    for line in lines(&stats) {
        ui.label(line);
    }
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_millis(500));
}

fn rate(value: Option<f32>) -> String {
    value.map_or_else(
        || "stale or unavailable".into(),
        |fps| format!("{fps:.1} FPS"),
    )
}

fn camera_age(stats: &CameraStatistics) -> String {
    let Some(age) = &stats.camera_age else {
        return "Android timing unavailable".into();
    };
    let origin = if age.sensor_clock {
        "Sensor"
    } else {
        "Camera2 callback"
    };
    let [a, b] = age.lower.map(|t| t.as_secs_f64() * 1000.);
    let [c, d] = age.upper.map(|t| t.as_secs_f64() * 1000.);
    format!("{origin} to write · p50 {a:.1}–{c:.1} ms · p95 {b:.1}–{d:.1} ms")
}

fn lines(stats: &CameraStatistics) -> [String; 9] {
    let age = stats.output_age.map_or_else(
        || "stale or unavailable".into(),
        |[p50, p95]| {
            format!(
                "{:.1} / {:.1} ms",
                p50.as_secs_f64() * 1000.,
                p95.as_secs_f64() * 1000.
            )
        },
    );
    [
        format!(
            "Requested {} FPS · Agreed {} FPS · Camera2 capture {}",
            stats.requested,
            stats.agreed,
            rate(stats.capture_fps)
        ),
        format!(
            "Last 2 s · Decoded {} · Virtual camera {}",
            rate(stats.decoded_fps),
            rate(stats.output_fps)
        ),
        format!("Frame publication to successful write · p50 / p95 {age}"),
        format!(
            "This connection · Pool drops {} · Skipped IDs {} · Repeat writes {}",
            stats.pool_drops, stats.skipped, stats.repeats
        ),
        format!(
            "Preview published {} · Texture updates {}",
            rate(stats.published_fps),
            rate(stats.uploaded_fps)
        ),
        stats.upload_age.map_or_else(
            || "Texture delay unavailable".into(),
            |[p50, p95]| {
                format!(
                    "Publication to texture update · p50 / p95 {:.1} / {:.1} ms",
                    p50.as_secs_f64() * 1000.,
                    p95.as_secs_f64() * 1000.
                )
            },
        ),
        camera_age(stats),
        stats.decoder.as_ref().map_or_else(
            || "Decoder · not selected".into(),
            |selection| format!("Decoder · {}", selection.summary()),
        ),
        "Skipped IDs include earlier pool drops. Meet delivery is unknown.".into(),
    ]
}

#[cfg(test)]
pub(super) fn sample() -> CameraStatistics {
    CameraStatistics {
        requested: 60,
        agreed: 30,
        camera_age: None,
        capture_fps: Some(29.5),
        decoded_fps: Some(29.5),
        output_fps: Some(27.),
        pool_drops: 1,
        skipped: 5,
        repeats: 2,
        published_fps: None,
        uploaded_fps: None,
        upload_age: None,
        output_age: Some([2, 10].map(std::time::Duration::from_millis)),
        decoder: None,
    }
}

#[test]
fn t2762_independent_stream_rates_and_expired_latency() {
    let mut stats = sample();
    let live = lines(&stats);
    assert_eq!(
        live[0],
        "Requested 60 FPS · Agreed 30 FPS · Camera2 capture 29.5 FPS"
    );
    stats.capture_fps = None;
    assert!(lines(&stats)[0].ends_with("stale or unavailable"));
    assert!(live[1].contains("29.5 FPS · Virtual camera 27.0 FPS"));
    assert!(live[2].ends_with("2.0 / 10.0 ms"));
    assert!(live[3].contains("Skipped IDs 5 · Repeat writes 2"));
    stats.output_fps = None;
    stats.output_age = None;
    assert!(lines(&stats)[1].contains("29.5 FPS · Virtual camera stale"));
    assert!(lines(&stats)[2].ends_with("stale or unavailable"));
}

#[test]
fn t2757_clock_uncertainty_and_callback_basis_stay_visible() {
    let mut stats = sample();
    for sensor_clock in [false, true] {
        stats.camera_age = Some(blent_config::camera::CameraAge {
            sensor_clock,
            lower: [3, 6].map(std::time::Duration::from_millis),
            upper: [5, 10].map(std::time::Duration::from_millis),
        });
        let text = camera_age(&stats);
        assert_eq!(text.starts_with("Sensor"), sensor_clock);
        assert!(text.contains("p50 3.0–5.0 ms · p95 6.0–10.0 ms"));
    }
}

#[test]
fn t2809_selected_decoder_and_unavailable_hardware_stay_visible() {
    use blent_config::camera::decoding::{DecoderPreference, Selection};
    let mut stats = sample();
    assert_eq!(lines(&stats)[7], "Decoder · not selected");
    let mut selection = Selection::software(DecoderPreference::Hardware);
    selection
        .unavailable
        .push("no accessible VAAPI render node".into());
    stats.decoder = Some(selection);
    assert_eq!(
        lines(&stats)[7],
        "Decoder · Hardware · Software · unavailable: no accessible VAAPI render node"
    );
}
