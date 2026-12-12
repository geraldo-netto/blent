//! T407: instrument the actual read boundary; counterpart adapters are archived.
use super::*;
use std::sync::{Arc, Barrier};
use std::time::Instant;

fn run(codec: Codec, data: &[u8], chunk: usize, repeats: usize) -> usize {
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(super::profile::count_replayed(codec, data, chunk, repeats))
}

use crate::allocation_probe::cpu_ns;

fn session(
    codec: Codec,
    data: Arc<Vec<u8>>,
    chunk: usize,
    repeats: usize,
    barrier: Arc<Barrier>,
) -> serde_json::Value {
    barrier.wait();
    let start = Instant::now();
    let cpu = cpu_ns();
    let (packets, counts) = crate::allocation_probe::measure(|| run(codec, &data, chunk, repeats));
    let cpu_ns = cpu_ns() - cpu;
    serde_json::json!({"packets": packets, "elapsed_ns": start.elapsed().as_nanos(), "cpu_ns": cpu_ns, "counts": counts})
}

fn profile(codec: Codec, name: &str, frames: usize, payload: usize, chunk: usize, repeats: usize) {
    let data = Arc::new(crate::framed_annex_b::tests::stream(
        codec,
        &super::profile::fixture(codec, frames, payload),
    ));
    assert_eq!(run(codec, &data, chunk, 1), frames);
    for sessions in [1, 2, 4] {
        let barrier = Arc::new(Barrier::new(sessions));
        let handles: Vec<_> = (0..sessions)
            .map(|_| {
                let (data, barrier) = (data.clone(), barrier.clone());
                std::thread::spawn(move || session(codec, data, chunk, repeats, barrier))
            })
            .collect();
        let samples: Vec<_> = handles
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .collect();
        for sample in &samples {
            assert_eq!(
                sample["packets"].as_u64().unwrap() as usize,
                frames * repeats
            );
        }
        println!(
            "T407_READ_PROFILE {}",
            serde_json::json!({
                "codec": codec.muxer(), "workload": name, "sessions": sessions,
                "input_bytes_per_session": data.len() * repeats, "chunk_bytes": chunk, "samples": samples,
            })
        );
    }
}

#[test]
#[ignore = "isolated synthetic read-boundary benchmark; invoke explicitly"]
fn t407_read_boundary_profile() {
    for codec in [Codec::H264, Codec::Hevc] {
        profile(codec, "fragmented", 40, 512, 7, 30);
        profile(codec, "dense", 400, 512, 16384, 40);
        profile(codec, "large_nal", 2, 1024 * 1024, 4096, 20);
    }
}
