use super::*;

fn profile() -> CameraProfile {
    CameraProfile {
        width: 160,
        height: 120,
        shadow_mode: crate::camera::ShadowMode::Auto,
        ..Default::default()
    }
}

fn frame(profile: &CameraProfile, luma: u8) -> Vec<u8> {
    let mut frame = vec![128; profile.frame_bytes().unwrap()];
    frame[..(profile.width * profile.height) as usize].fill(luma);
    frame
}

#[test]
fn t1450_dark_center_bright_background_and_chroma() {
    let profile = profile();
    let mut adjustment = AutoBrightness::new(&profile).unwrap();
    let mut source = frame(&profile, 235);
    for y in 30..90 {
        source[y * 160 + 40..y * 160 + 120].fill(40);
    }
    for _ in 0..60 {
        let mut output = source.clone();
        adjustment.apply(&mut output).unwrap();
        assert!(output[60 * 160 + 80] > 40);
        assert_eq!(output[0], 235);
        assert_eq!(&output[19200..], &source[19200..]);
    }
    assert!((0.45..1.0).contains(&adjustment.gamma));
}

#[test]
fn t1450_bright_and_black_frames_stay_unchanged() {
    for luma in [0, 16, 128, 180, 235, 255] {
        let profile = profile();
        let mut adjustment = AutoBrightness::new(&profile).unwrap();
        let original = frame(&profile, luma);
        let mut output = original.clone();
        adjustment.apply(&mut output).unwrap();
        assert_eq!(output, original);
    }
}

#[test]
fn t1450_curve_is_bounded_monotonic_and_never_darkens() {
    for step in 0..=100 {
        let gamma = 0.45 + 0.55 * step as f32 / 100.0;
        let table = curve(gamma, 100);
        assert_eq!(&table[..17], &(0..=16).collect::<Vec<u8>>());
        assert_eq!(&table[235..], &(235..=255).collect::<Vec<u8>>());
        assert!(table.windows(2).all(|pair| pair[0] <= pair[1]));
        assert!(table
            .iter()
            .enumerate()
            .all(|(input, output)| *output as usize >= input));
    }
}

#[test]
fn t1450_invalid_dimensions_fps_and_frames_are_atomic() {
    for value in [0, 1, 119, 121, 159, 161, 1921, u32::MAX] {
        assert!(AutoBrightness::new(&CameraProfile {
            width: value,
            ..profile()
        })
        .is_err());
    }
    for fps in [0, 4, 61, u32::MAX] {
        assert!(AutoBrightness::new(&CameraProfile { fps, ..profile() }).is_err());
    }
    let mut adjustment = AutoBrightness::new(&profile()).unwrap();
    for size in [0, 1, 28799, 28801, 40000] {
        let mut bytes = vec![31; size];
        assert!(adjustment.apply(&mut bytes).is_err());
        assert!(bytes.iter().all(|value| *value == 31));
        assert_eq!(adjustment.gamma, 1.0);
    }
}

#[test]
fn t1450_temporal_smoothing_and_recovery_are_bounded() {
    for fps in [5, 15, 30] {
        let profile = CameraProfile { fps, ..profile() };
        let mut adjustment = AutoBrightness::new(&profile).unwrap();
        for level in [32, 200, 40, 235] {
            for _ in 0..fps * 2 {
                let previous = adjustment.gamma;
                adjustment.apply(&mut frame(&profile, level)).unwrap();
                assert!((0.45..=1.0).contains(&adjustment.gamma));
                assert!((adjustment.gamma - previous).abs() <= 0.55 * adjustment.blend + 0.00001);
            }
        }
        assert!(adjustment.gamma > 0.99);
    }
}

#[cfg(feature = "platform")]
#[test]
fn t1450_t1466_defaults_saved_and_cli_selectable() {
    use clap::Parser;
    assert_eq!(CameraProfile::default().shadow_mode, ShadowMode::Auto);
    assert_eq!(CameraProfile::default().shadow_strength, 40);
    let profile: CameraProfile =
        toml::from_str("shadow_mode = \"manual\"\nshadow_strength = 65").unwrap();
    assert_eq!(profile.shadow_mode, ShadowMode::Manual);
    let encoded = toml::to_string(&profile).unwrap();
    assert_eq!(toml::from_str::<CameraProfile>(&encoded).unwrap(), profile);
    let parsed = crate::cli::Cli::parse_from([
        "blent",
        "cameras",
        "--shadow-mode",
        "manual",
        "--shadow-strength",
        "65",
    ]);
    let Some(crate::cli::Commands::Cameras(options)) = parsed.command else {
        panic!()
    };
    assert_eq!(options.shadow_mode, ShadowMode::Manual);
    assert_eq!(options.shadow_strength, 65);
}

#[test]
fn t1466_shadow_lift_protects_upper_midtones() {
    let profile = profile();
    let mut adjustment = AutoBrightness::new(&profile).unwrap();
    let mut original = frame(&profile, 40);
    original[0] = 200;
    for _ in 0..60 {
        let mut output = original.clone();
        adjustment.apply(&mut output).unwrap();
        assert!(
            output[0] <= 203,
            "T1466 bright background lifted excessively: {}",
            output[0]
        );
        assert!(output[60 * 160 + 80] > 40);
    }
}

#[test]
fn t1466_modes_strength_and_invalid_updates_are_bounded() {
    let profile = profile();
    let mut adjustment = AutoBrightness::new(&profile).unwrap();
    for mode in [ShadowMode::Auto, ShadowMode::Manual, ShadowMode::Off] {
        for strength in [0, 40, 100] {
            adjustment.update(mode, strength).unwrap();
            let mut output = frame(&profile, 40);
            adjustment.apply(&mut output).unwrap();
            assert!(output[..19200].iter().all(|v| (40..=235).contains(v)));
            if mode == ShadowMode::Off || strength == 0 {
                assert_eq!(output[0], 40);
            }
        }
    }
    for invalid in [101, 128, 255] {
        assert!(adjustment.update(ShadowMode::Auto, invalid).is_err());
        assert_eq!(adjustment.mode, ShadowMode::Off);
        assert!(AutoBrightness::new(&CameraProfile {
            shadow_strength: invalid,
            ..profile.clone()
        })
        .is_err());
    }
}

#[test]
fn t1954_auto_shadows_lift_substantial_dark_center_and_protect_background() {
    let profile = CameraProfile {
        shadow_strength: 100,
        ..profile()
    };
    let mut original = frame(&profile, 235);
    for y in 30..90 {
        original[y * 160 + 40..y * 160 + 65].fill(48);
    }
    let shadow = 60 * 160 + 50;
    let mut adjustment = AutoBrightness::new(&profile).unwrap();
    for _ in 0..60 {
        let mut output = original.clone();
        adjustment.apply(&mut output).unwrap();
        assert_eq!(output[0], 235);
        assert_eq!(&output[19200..], &original[19200..]);
    }
    let mut output = original.clone();
    adjustment.apply(&mut output).unwrap();
    assert!(
        output[shadow] >= 72,
        "shadow remained at {}",
        output[shadow]
    );
}

#[test]
fn t1954_sparse_dark_samples_do_not_drive_shadow_lift() {
    let profile = profile();
    let mut original = frame(&profile, 200);
    original[60 * 160 + 60] = 48;
    let mut output = original.clone();
    AutoBrightness::new(&profile)
        .unwrap()
        .apply(&mut output)
        .unwrap();
    assert_eq!(output, original);
}

thread_local! {
    pub(super) static CURVES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[test]
fn t2312_zero_strength_skips_curve_and_preserves_temporal_state() {
    let profile = profile();
    for mode in [ShadowMode::Auto, ShadowMode::Manual] {
        let mut active = AutoBrightness::new(&profile).unwrap();
        active.update(mode, 100).unwrap();
        let mut bypass = AutoBrightness::new(&profile).unwrap();
        bypass.update(mode, 0).unwrap();
        for luma in [40, 35, 120, 160, 30, 75] {
            let source = frame(&profile, luma);
            active.apply(&mut source.clone()).unwrap();
            let mut actual = source.clone();
            let before = CURVES.get();
            bypass.apply(&mut actual).unwrap();
            assert_eq!(CURVES.get(), before);
            assert_eq!(actual, source);
        }
        bypass.update(mode, 100).unwrap();
        let mut expected = frame(&profile, 40);
        let mut actual = expected.clone();
        active.apply(&mut expected).unwrap();
        bypass.apply(&mut actual).unwrap();
        assert_eq!(actual, expected);
    }
}

#[test]
fn t2529_identity_preserves_all_bytes_and_smoothing() {
    let profile = profile();
    let mut adjustment = AutoBrightness::new(&profile).unwrap();
    let mut bright = frame(&profile, 200);
    for (i, sample) in bright[..256].iter_mut().enumerate() {
        *sample = i as u8;
    }
    let before = CURVES.get();
    let mut actual = bright.clone();
    adjustment.apply(&mut actual).unwrap();
    assert_eq!(actual, bright);
    assert_eq!(
        CURVES.get(),
        before,
        "identity should bypass curve creation"
    );

    for strength in [1, 100, 0, 40] {
        adjustment.update(ShadowMode::Auto, strength).unwrap();
        for level in [40, 200, 200, 35] {
            let mut input = frame(&profile, level);
            input[..256].copy_from_slice(&bright[..256]);
            adjustment.apply(&mut input).unwrap();
            assert_eq!(input[..256], curve(adjustment.gamma, strength));
            assert_eq!(input[19200..], bright[19200..]);
        }
    }
}

#[test]
fn t2628_settled_manual_gamma_uses_one_exact_curve() {
    let profile = CameraProfile {
        shadow_mode: ShadowMode::Manual,
        shadow_strength: 79,
        ..profile()
    };
    let source = frame(&profile, 40);
    let mut adjustment = AutoBrightness::new(&profile).unwrap();
    let mut previous = None;
    for _ in 0..180 {
        previous = adjustment.meter(&source).unwrap();
    }
    let gamma = adjustment.gamma;
    let before = CURVES.get();
    for _ in 0..16 {
        assert_eq!(adjustment.meter(&source).unwrap(), previous);
        assert_eq!(adjustment.gamma, gamma);
    }
    assert!(previous.is_some());
    assert_eq!(CURVES.get() - before, 0);
}

#[test]
fn t2628_mode_and_strength_changes_keep_uncached_output_and_metering() {
    let profile = profile();
    let mut adjustment = AutoBrightness::new(&profile).unwrap();
    let mut reference = AutoBrightness::new(&profile).unwrap();
    for (mode, strength) in [
        (ShadowMode::Manual, 80),
        (ShadowMode::Manual, 1),
        (ShadowMode::Manual, 0),
        (ShadowMode::Auto, 80),
        (ShadowMode::Off, 80),
        (ShadowMode::Auto, 80),
    ] {
        adjustment.update(mode, strength).unwrap();
        reference.update(mode, strength).unwrap();
        for level in [40, 40, 120, 35, 160, 235] {
            let mut input = frame(&profile, level);
            for (index, byte) in input[..256].iter_mut().enumerate() {
                *byte = index as u8;
            }
            let mut expected = input.clone();
            reference.cached = None;
            reference.apply(&mut expected).unwrap();
            adjustment.apply(&mut input).unwrap();
            assert_eq!(
                input, expected,
                "mode={mode:?} strength={strength} level={level}"
            );
            assert_eq!(adjustment.gamma, reference.gamma);
        }
    }
}

#[test]
fn t2628_rounded_identity_is_an_exact_reusable_result() {
    let profile = profile();
    let mut adjustment = AutoBrightness::new(&profile).unwrap();
    adjustment.update(ShadowMode::Manual, 1).unwrap();
    adjustment.gamma = 0.999;
    let before = CURVES.get();
    assert_eq!(adjustment.correction(), None);
    assert_eq!(adjustment.correction(), None);
    assert_eq!(CURVES.get() - before, 1);
    adjustment.update(ShadowMode::Manual, 100).unwrap();
    adjustment.gamma = 0.45;
    assert!(adjustment.correction().is_some());
    assert_eq!(CURVES.get() - before, 2);
}

#[test]
fn t2669_center_samples_and_smoothing_match_fixed_coordinate_oracle() {
    for (width, height) in [
        (160, 120),
        (162, 122),
        (640, 480),
        (1918, 1078),
        (1920, 1080),
    ] {
        let profile = CameraProfile {
            width,
            height,
            ..profile()
        };
        let mut meter = AutoBrightness::new(&profile).unwrap();
        let mut expected = 1.0_f32;
        for seed in [2, 13, 27] {
            let mut input = frame(&profile, 235);
            let luma = &mut input[..(width * height) as usize];
            for (index, value) in luma.iter_mut().enumerate() {
                let x = index % width as usize;
                let y = index / width as usize;
                let shadow = (x + 2 * y) % 29 < seed;
                *value = ((if shadow { 2 } else { 205 }) + index * 129 % 51) as u8;
            }
            let level = t2669_reference_level(luma, width as usize, height as usize);
            assert_eq!(meter.center_luma(luma).to_bits(), level.to_bits());
            let goal = (0.5_f32.ln() / level.clamp(1.0 / 219.0, 0.5).ln()).clamp(0.45, 1.0);
            let alpha = 1.0 - (-1.0 / (profile.fps as f32 * 0.3)).exp();
            expected += (goal - expected) * alpha;
            meter.meter(&input).unwrap();
            assert_eq!(meter.gamma.to_bits(), expected.to_bits());
        }
    }
}

fn t2669_reference_level(luma: &[u8], width: usize, height: usize) -> f32 {
    let rows = t2669_reference_axis(height);
    let columns = t2669_reference_axis(width);
    let mut total = 0u32;
    let mut dark = 0u32;
    let mut dark_count = 0;
    for y in &rows {
        for x in &columns {
            let code = u32::from(luma[*y * width + *x]).saturating_sub(16).min(219);
            total += code;
            if code <= 61 {
                dark += code;
                dark_count += 1;
            }
        }
    }
    let count = rows.len() * columns.len();
    let (sum, samples) = if dark_count >= count.div_ceil(4) {
        (dark, dark_count)
    } else {
        (total, count)
    };
    sum as f32 / (samples * 219) as f32
}

fn t2669_reference_axis(length: usize) -> Vec<usize> {
    let start = length / 4;
    let end = length * 3 / 4;
    let spacing = length.div_ceil(128);
    (0..length)
        .filter(|position| {
            *position >= start && *position < end && (*position - start).is_multiple_of(spacing)
        })
        .collect()
}
