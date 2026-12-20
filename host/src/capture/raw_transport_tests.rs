use super::*;

#[test]
fn t418_encoder_change_reconfigures_automatic_raw_transport() {
    let manager = CaptureManager::new(CaptureConfig {
        encoder: "libx264".into(),
        ..Default::default()
    });
    let mut settings = manager_settings(&manager);
    assert!(!manager.helper_settings_changed(&manager.projected_stream(&settings)));
    settings.quality += 1;
    assert!(!manager.helper_settings_changed(&manager.projected_stream(&settings)));
    settings.encoder = "h264_nvenc".into();
    assert_eq!(
        manager.helper_settings_changed(&manager.projected_stream(&settings)),
        cfg!(feature = "inproc-encoder"),
        "T418: Auto must change input adapters when leaving the measured software backend"
    );
}
#[test]
fn t2413_each_helper_geometry_field_restarts_before_the_new_settings_are_applied() {
    type GeometryChange = (&'static str, fn(&mut EncoderSettings));
    let changes: [GeometryChange; 6] = [
        ("width", |settings| settings.geometry.width += 2),
        ("height", |settings| settings.geometry.height += 2),
        ("physical width", |settings| settings.geometry.width_mm += 1),
        ("physical height", |settings| {
            settings.geometry.height_mm += 1
        }),
        ("frame rate", |settings| settings.geometry.fps += 1),
        ("stream scale", |settings| {
            settings.geometry.stream_scale += 1
        }),
    ];
    for (field, change) in changes {
        let mut manager = CaptureManager::new(CaptureConfig {
            encoder: "libx264".into(),
            helper_path: "/missing-t2413-helper".into(),
            ..Default::default()
        });
        let mut requested = manager_settings(&manager);
        let original = manager.config.geometry;
        change(&mut requested);
        let projected = manager.projected_stream(&requested);
        assert_eq!(manager.config.geometry, original);
        assert!(manager.helper_settings_changed(&projected), "{field}");
        manager.config.apply_stream_key(&projected);
        assert_eq!(manager.config.geometry, projected.geometry, "{field}");
        assert!(!manager.helper_settings_changed(&projected), "{field}");
    }
}

fn manager_settings(manager: &CaptureManager) -> EncoderSettings {
    let c = &manager.config;
    EncoderSettings {
        encoder: c.encoder.clone(),
        geometry: c.geometry,
        bitrate: c.bitrate,
        quality: c.quality,
        geometry_ready: true,
        decoders: None,
        decoder_epoch: 0,
        selection: None,
    }
}
