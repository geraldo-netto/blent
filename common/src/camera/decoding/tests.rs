use super::*;

fn hardware(device: &str) -> Decoder {
    Decoder::Hardware(HardwareDecoder {
        api: HardwareApi::Vaapi,
        device: device.into(),
        label: format!("GPU {device}"),
    })
}

fn measured(distinct: u32, fps: f64, p95: u64, cpu: Option<u64>) -> Measurement {
    Measurement {
        expected: 120,
        distinct,
        fps,
        p95: Duration::from_micros(p95),
        cpu: cpu.map(Duration::from_millis),
    }
}

fn trial(decoder: Decoder, measurement: Measurement, output: &[u64]) -> Trial {
    Trial {
        decoder,
        result: Ok((measurement, output.to_vec())),
    }
}

const OUTPUT: &[u64] = &[1, 2, 3];
// T2761 720p rows: software and RX 6600 XT at 30 and 60 FPS.
fn t2761(fps: u32) -> [Measurement; 2] {
    if fps == 30 {
        [
            measured(120, 30.28, 36_000, Some(254)),
            measured(120, 30.99, 37_600, Some(240)),
        ]
    } else {
        [
            measured(120, 61.01, 21_400, Some(320)),
            measured(120, 61.99, 21_800, Some(225)),
        ]
    }
}

#[test]
fn t2809_software_default_needs_no_trial_and_persists_explicit_choices() {
    assert_eq!(DecoderPreference::default(), DecoderPreference::Software);
    assert!(!needs_trial(DecoderPreference::Software));
    let selection = choose(DecoderPreference::Software, 30, &[]);
    assert_eq!(selection.decoder, Decoder::Software);
    assert!(selection.unavailable.is_empty());
    assert_eq!(selection.summary(), "Software · Software");
    for (text, preference) in [
        ("software", DecoderPreference::Software),
        ("hardware", DecoderPreference::Hardware),
        ("auto", DecoderPreference::Auto),
    ] {
        let saved: crate::camera::CameraSettings =
            toml::from_str(&format!("decoder = \"{text}\"\n")).unwrap();
        assert_eq!(saved.options.decoder, preference);
        let written = toml::to_string(&saved).unwrap();
        assert!(written.contains(&format!("decoder = \"{text}\"")));
        let restored: crate::camera::CameraSettings = toml::from_str(&written).unwrap();
        assert_eq!(restored, saved);
    }
    let absent: crate::camera::CameraSettings = toml::from_str("").unwrap();
    assert_eq!(absent.options.decoder, DecoderPreference::Software);
    for invalid in ["\"gpu\"", "\"\"", "1", "\"Auto\""] {
        assert!(
            toml::from_str::<crate::camera::CameraSettings>(&format!("decoder = {invalid}\n"))
                .is_err()
        );
    }
}

#[test]
fn t2809_each_decoder_wins_on_measured_t2761_cases() {
    let [software, gpu] = t2761(30);
    let at30 = [
        trial(Decoder::Software, software, OUTPUT),
        trial(hardware("a"), gpu, OUTPUT),
    ];
    let selected = choose(DecoderPreference::Auto, 30, &at30);
    assert_eq!(
        selected.decoder,
        Decoder::Software,
        "30 FPS tie keeps software"
    );
    let [software, gpu] = t2761(60);
    let at60 = [
        trial(Decoder::Software, software, OUTPUT),
        trial(hardware("a"), gpu.clone(), OUTPUT),
    ];
    let selected = choose(DecoderPreference::Auto, 60, &at60);
    assert_eq!(
        selected.decoder,
        hardware("a"),
        "60 FPS CPU win selects hardware"
    );
    assert_eq!(selected.measurement, Some(gpu));
    assert!(selected
        .summary()
        .starts_with("Auto · GPU a · 62.0 FPS · 0 dropped"));
}

#[test]
fn t2809_drops_rate_latency_and_cpu_order_with_noise_margins() {
    let base = measured(120, 30.0, 30_000, Some(300));
    assert!(!better(&base, &base, 30), "ties keep the incumbent");
    // CPU must be more than 10% lower.
    assert!(!better(&measured(120, 30.0, 30_000, Some(273)), &base, 30));
    assert!(better(&measured(120, 30.0, 30_000, Some(272)), &base, 30));
    assert!(!better(&measured(120, 30.0, 30_000, None), &base, 30));
    assert!(!better(&base, &measured(120, 30.0, 30_000, None), 30));
    // Lower drops win even with much higher CPU and latency.
    let fewer = measured(120, 30.0, 90_000, Some(900));
    assert!(better(&fewer, &measured(119, 30.0, 10_000, Some(10)), 30));
    assert!(!better(&measured(119, 30.0, 10_000, Some(10)), &fewer, 30));
    // Sustained rate is 95% of the target.
    for (fps, sustained) in [
        (28.5, true),
        (28.49, false),
        (f64::NAN, false),
        (f64::INFINITY, false),
    ] {
        let candidate = measured(120, fps, 30_000, Some(300));
        assert_eq!(
            better(&candidate, &measured(120, 20.0, 30_000, Some(300)), 30),
            sustained
        );
    }
    // Latency margin is the larger of 2 ms and 10%.
    assert!(!better(&measured(120, 30.0, 27_000, Some(900)), &base, 30));
    assert!(better(&measured(120, 30.0, 26_999, Some(900)), &base, 30));
    assert!(!better(&measured(120, 30.0, 33_001, Some(1)), &base, 30));
    let fast = measured(120, 30.0, 10_000, Some(300));
    assert!(!better(&measured(120, 30.0, 8_000, Some(300)), &fast, 30));
    assert!(better(&measured(120, 30.0, 7_999, Some(300)), &fast, 30));
    assert_eq!(measured(0, 0.0, 0, None).drops(), 120);
    assert_eq!(
        Measurement {
            distinct: 121,
            ..base
        }
        .drops(),
        0
    );
}

#[test]
fn t2809_incorrect_failed_or_unverifiable_hardware_is_reported_not_used() {
    let [software, gpu] = t2761(60);
    let trials = [
        trial(Decoder::Software, software.clone(), OUTPUT),
        trial(hardware("wrong"), gpu.clone(), &[1, 2, 4]),
        trial(hardware("short"), gpu.clone(), &[1, 2]),
        Trial {
            decoder: hardware("broken"),
            result: Err("exit status 234".into()),
        },
    ];
    for preference in [DecoderPreference::Auto, DecoderPreference::Hardware] {
        let selected = choose(preference, 60, &trials);
        assert_eq!(selected.decoder, Decoder::Software);
        assert_eq!(selected.measurement, Some(software.clone()));
        assert_eq!(
            selected.unavailable,
            [
                "GPU wrong: output differs from software",
                "GPU short: output differs from software",
                "GPU broken: exit status 234"
            ]
        );
    }
    let reference_failed = [
        Trial {
            decoder: Decoder::Software,
            result: Err("no frames".into()),
        },
        trial(hardware("a"), gpu.clone(), OUTPUT),
    ];
    let selected = choose(DecoderPreference::Auto, 60, &reference_failed);
    assert_eq!(selected.decoder, Decoder::Software);
    assert_eq!(
        selected.unavailable,
        ["software reference failed: no frames"]
    );
    let selected = choose(
        DecoderPreference::Hardware,
        60,
        &[trial(hardware("a"), gpu, OUTPUT)],
    );
    assert_eq!(selected.decoder, Decoder::Software);
    assert_eq!(selected.unavailable, ["software reference missing"]);
    let none = choose(
        DecoderPreference::Hardware,
        60,
        &[trial(Decoder::Software, software, OUTPUT)],
    );
    assert_eq!(none.unavailable, ["no hardware decoder found"]);
    assert!(none
        .summary()
        .ends_with("unavailable: no hardware decoder found"));
}

#[test]
fn t2809_hardware_preference_selects_best_correct_hardware_even_if_software_is_better() {
    let software = measured(120, 30.0, 20_000, Some(100));
    let slow = measured(120, 30.0, 40_000, Some(300));
    let faster = measured(120, 30.0, 30_000, Some(300));
    let trials = [
        trial(Decoder::Software, software.clone(), OUTPUT),
        trial(hardware("slow"), slow.clone(), OUTPUT),
        trial(hardware("faster"), faster.clone(), OUTPUT),
    ];
    let selected = choose(DecoderPreference::Hardware, 30, &trials);
    assert_eq!(selected.decoder, hardware("faster"));
    assert_eq!(selected.measurement, Some(faster));
    assert_eq!(
        choose(DecoderPreference::Auto, 30, &trials).decoder,
        Decoder::Software
    );
    let better_hardware = [
        trial(Decoder::Software, slow, OUTPUT),
        trial(hardware("fast"), software, OUTPUT),
    ];
    assert_eq!(
        choose(DecoderPreference::Auto, 30, &better_hardware).decoder,
        hardware("fast")
    );
}

#[test]
fn t2809_hardware_failure_recovers_to_software_once() {
    let [software, gpu] = t2761(60);
    let choice = Choice::new(choose(
        DecoderPreference::Auto,
        60,
        &[
            trial(Decoder::Software, software, OUTPUT),
            trial(hardware("a"), gpu, OUTPUT),
        ],
    ));
    assert_eq!(choice.current(), hardware("a"));
    assert!(!choice.failed(&Decoder::Software, "ignored"));
    assert!(!choice.failed(&hardware("other"), "stale"));
    assert_eq!(choice.current(), hardware("a"));
    assert!(choice.failed(&hardware("a"), "decoder exited"));
    assert_eq!(choice.current(), Decoder::Software);
    assert!(!choice.failed(&hardware("a"), "again"));
    let status = choice.status();
    assert_eq!(status.measurement, None);
    assert_eq!(
        status.summary(),
        "Auto · Software · hardware failed, using software: GPU a: decoder exited"
    );
    for preference in [
        DecoderPreference::Software,
        DecoderPreference::Hardware,
        DecoderPreference::Auto,
    ] {
        assert!(!preference.label().is_empty());
    }
}
