use blent_config::camera::{CameraBackend, CameraStatistics};
use eframe::egui;

pub(super) fn show(ui: &mut egui::Ui, backend: Option<&dyn CameraBackend>) {
    egui::CollapsingHeader::new("Camera statistics")
        .id_salt("camera-statistics")
        .show(ui, |ui| {
            let Some(stats) = backend.and_then(CameraBackend::statistics) else {
                ui.label("No connected camera");
                return;
            };
            for line in lines(&stats) {
                ui.label(line);
            }
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(500));
        });
}

fn rate(value: Option<f32>) -> String {
    value.map_or_else(
        || "stale or unavailable".into(),
        |fps| format!("{fps:.1} FPS"),
    )
}

fn lines(stats: &CameraStatistics) -> [String; 7] {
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
            blent_config::camera::rates::offer(stats.requested),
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
        "Skipped IDs include earlier pool drops. Meet delivery is unknown.".into(),
    ]
}

#[cfg(test)]
pub(super) fn sample() -> CameraStatistics {
    CameraStatistics {
        requested: 60,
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
