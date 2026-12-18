#![cfg(all(target_os = "linux", feature = "inproc-encoder"))]

#[test]
fn t2260_shared_encode_replays_owned_fifo_and_shared_frames() {
    let output = tempfile::tempdir().unwrap();
    let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../scripts/benchmarks/shared-encode.py");
    let report = output.path().join("report.json");
    let result = std::process::Command::new("python3")
        .arg(script)
        .arg("--directory")
        .arg(output.path().join("build"))
        .arg("--output")
        .arg(&report)
        .args([
            "--frames",
            "1",
            "--conversion-workers",
            "1",
            "--encoder-workers",
            "2",
            "--repeats",
            "1",
        ])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    let report: serde_json::Value =
        serde_json::from_slice(&std::fs::read(report).unwrap()).unwrap();
    let rows = report["trials"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    for (row, mode) in rows.iter().zip(["fifo", "shared"]) {
        assert_eq!(row["mode"], mode);
        assert_eq!(row["conversion_workers_requested"], 1);
        assert_eq!(row["encoder_workers_requested"], 2);
        assert_eq!(row["encoder_workers_effective"], 2);
        let frames = row["frames"].as_array().unwrap();
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0]["sequence"], 60);
        assert!(
            frames[0]["bytes"].as_u64().unwrap() > 0,
            "T2672 requires a real encoded packet"
        );
        let timings = [
            "capture_ns",
            "converted_ns",
            "input_ready_ns",
            "packet_ready_ns",
        ]
        .map(|field| frames[0][field].as_u64().unwrap());
        assert!(timings.is_sorted());
    }
}
