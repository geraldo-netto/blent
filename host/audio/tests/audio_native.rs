//! T718/T2831: exercise the standalone adapter against an isolated PipeWire daemon.
#![cfg(target_os = "linux")]

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::OnceLock,
};

const ADAPTER: &str = env!("CARGO_BIN_EXE_blent-audio");

fn cli_artifact(line: &[u8]) -> Option<PathBuf> {
    let record: serde_json::Value = serde_json::from_slice(line).ok()?;
    if record["reason"] != "compiler-artifact" || record["target"]["name"] != "blent" {
        return None;
    }
    record["executable"].as_str().map(PathBuf::from)
}

// Cargo only provides CARGO_BIN_EXE for targets in this test's own package.
fn build_cli() -> PathBuf {
    let output_dir = Path::new(ADAPTER).parent().unwrap();
    let profile = match output_dir.file_name().unwrap().to_str().unwrap() {
        "debug" => "dev",
        name => name,
    };
    let output = Command::new(env!("CARGO"))
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args([
            "build",
            "--profile",
            profile,
            "--locked",
            "--offline",
            "--message-format=json-render-diagnostics",
            "-p",
            "blent",
            "--bin",
            "blent",
        ])
        .output()
        .expect("build the host CLI");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output
        .stdout
        .split(|byte| *byte == b'\n')
        .find_map(cli_artifact)
        .expect("Cargo emitted no host CLI executable")
}

fn run(script: &str, binaries: &[&Path]) {
    let output = Command::new("python3")
        .arg(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../tests")
                .join(script),
        )
        .args(binaries)
        .output()
        .expect("python3 and PipeWire test tools are required");
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn run_with_cli(script: &str, pass_adapter: bool) {
    static CLI: OnceLock<PathBuf> = OnceLock::new();
    let cli = CLI.get_or_init(build_cli);
    // The host discovers its helper beside its own executable. Stage both
    // explicitly, including for duplex, which takes only the CLI argument.
    let dir = tempfile::tempdir().unwrap();
    let staged_cli = dir.path().join("blent");
    let staged_adapter = dir.path().join("blent-audio");
    fs::copy(cli, &staged_cli).unwrap();
    fs::copy(ADAPTER, &staged_adapter).unwrap();
    if pass_adapter {
        run(script, &[&staged_adapter, &staged_cli]);
    } else {
        run(script, &[&staged_cli]);
    }
}

#[test]
fn t718_native_source_pcm_underflow_and_retirement() {
    run_with_cli("audio_native.py", true);
}

#[test]
fn t719_native_sink_preserves_stereo_and_retires() {
    run_with_cli("audio_speakers.py", true);
}

#[test]
fn t1264_audio_fixture_preserves_distinct_mapping_endpoints() {
    run("test_audio_fixture.py", &[]);
}

#[test]
fn t1940_native_errors_reach_the_helper_exit_before_and_after_ready() {
    run("audio_exit.py", &[Path::new(ADAPTER)]);
}

#[test]
fn t1941_idle_main_loop_wakes_on_worker_completion() {
    run("audio_idle.py", &[Path::new(ADAPTER)]);
}

#[test]
fn t2751_duplex_owners_are_independent_and_require_fresh_consent() {
    run_with_cli("audio_duplex.py", false);
}
