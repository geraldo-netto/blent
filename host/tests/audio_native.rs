//! T718: execute the real adapter against an isolated PipeWire daemon.
#[cfg(all(target_os = "linux", feature = "native-audio"))]
#[test]
fn t718_native_source_pcm_underflow_and_retirement() {
    let output = std::process::Command::new("python3")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/audio_native.py"
        ))
        .arg(env!("CARGO_BIN_EXE_blent-audio"))
        .arg(env!("CARGO_BIN_EXE_blent"))
        .output()
        .expect("python3 and PipeWire test tools are required");
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[cfg(all(target_os = "linux", feature = "native-audio"))]
#[test]
fn t719_native_sink_preserves_stereo_and_retires() {
    let output = std::process::Command::new("python3")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/audio_speakers.py"
        ))
        .arg(env!("CARGO_BIN_EXE_blent-audio"))
        .arg(env!("CARGO_BIN_EXE_blent"))
        .output()
        .expect("python3 and PipeWire test tools are required");
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[cfg(all(target_os = "linux", feature = "native-audio"))]
#[test]
fn t1264_audio_fixture_preserves_distinct_mapping_endpoints() {
    let output = std::process::Command::new("python3")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/test_audio_fixture.py"
        ))
        .output()
        .expect("python3 is required");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[cfg(all(target_os = "linux", feature = "native-audio"))]
#[test]
fn t1940_native_errors_reach_the_helper_exit_before_and_after_ready() {
    let output = std::process::Command::new("python3")
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/audio_exit.py"))
        .arg(env!("CARGO_BIN_EXE_blent-audio"))
        .output()
        .expect("python3 and PipeWire test tools are required");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[cfg(all(target_os = "linux", feature = "native-audio"))]
#[test]
fn t1941_idle_main_loop_wakes_on_worker_completion() {
    let output = std::process::Command::new("python3")
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/audio_idle.py"))
        .arg(env!("CARGO_BIN_EXE_blent-audio"))
        .output()
        .expect("python3 and PipeWire test tools are required");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[cfg(all(target_os = "linux", feature = "native-audio"))]
#[test]
fn t2751_duplex_owners_are_independent_and_require_fresh_consent() {
    let output = std::process::Command::new("python3")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/audio_duplex.py"
        ))
        .arg(env!("CARGO_BIN_EXE_blent"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
