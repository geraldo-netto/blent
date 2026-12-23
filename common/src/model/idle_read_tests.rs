use super::*;

#[test]
fn t2917_idle_read_interval_defaults_to_one_second_and_is_persisted() {
    let defaults = FileConfig::default();
    assert_eq!(defaults.idle_read_max_ms, 1000);
    let absent: FileConfig = toml::from_str("fps = 30").unwrap();
    assert_eq!(absent.idle_read_max_ms, 1000);
    let edited: FileConfig = toml::from_str("idle_read_max_ms = 250").unwrap();
    assert_eq!(
        toml::Value::try_from(&edited).unwrap()["idle_read_max_ms"].as_integer(),
        Some(250)
    );
    assert!(edited.requires_restart_from(&defaults));
    let merged = defaults.merge_edits(&defaults, edited).unwrap();
    assert_eq!(merged.idle_read_max_ms, 250);
}

#[test]
fn t2917_idle_read_interval_rejects_values_outside_its_range() {
    for value in [0, 1, 99, 100, 101, 250, 999, 1000, 1001, u32::MAX] {
        let mut config: FileConfig =
            toml::from_str(&format!("idle_read_max_ms = {value}")).unwrap();
        // Loading corrects other settings; this one stays as written and is refused.
        config.sanitize();
        assert_eq!(config.idle_read_max_ms, value);
        let outcome = config.validate();
        assert_eq!(outcome.is_ok(), (100..=1000).contains(&value), "{value}");
        if let Err(error) = outcome {
            assert_eq!(
                error.to_string(),
                format!("idle_read_max_ms must be between 100 and 1000, not {value}")
            );
        }
    }
    for value in [
        "-1",
        "-100",
        "",
        "''",
        "'250'",
        "250.0",
        "ten",
        "4294967296",
        "true",
    ] {
        assert!(
            toml::from_str::<FileConfig>(&format!("idle_read_max_ms = {value}")).is_err(),
            "{value}"
        );
    }
}
