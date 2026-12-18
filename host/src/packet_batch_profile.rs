//! T416: publication metadata is bounded independently of pipe read size.
use super::*;
use serde_json::json;
use std::{
    sync::{Arc, Barrier},
    time::Instant,
};
use tokio::io::BufReader;

struct Fixture {
    raw_bytes: usize,
    framed: Vec<u8>,
    frames: usize,
}
impl Fixture {
    fn new(frames: usize, size: usize) -> Self {
        let mut picture = vec![0, 0, 0, 1, 1, 0x80];
        picture.resize(size, 0x55);
        let packets = vec![picture; frames];
        Self {
            raw_bytes: size * frames,
            framed: tests::stream(Codec::H264, &packets),
            frames,
        }
    }
}

async fn replay(fixture: &Fixture, chunk: usize) -> (usize, usize) {
    let mut parser = FramedAnnexB::new(Codec::H264, Default::default());
    let mut input = BufReader::with_capacity(chunk, fixture.framed.as_slice());
    let (sender, _slow_consumer) =
        crate::video_queue::channel(8, Default::default(), Default::default());
    let (mut count, mut peak) = (0, 0);
    loop {
        let (n, packet) = parser.read_from(&mut input).await.unwrap();
        peak = peak.max(usize::from(packet.is_some()));
        if let Some(packet) = packet {
            assert_eq!(packet.seq as usize, count);
            count += 1;
            sender
                .send(packet)
                .unwrap_or_else(|_| panic!("T416: queue lost its consumer"));
        }
        if n == 0 {
            return (count, peak);
        }
    }
}

#[tokio::test]
async fn t416_dense_packets_publish_singly_before_slow_consumer_admission() {
    let fixture = Fixture::new(10_000, 6);
    for chunk in [1, 7, 512 * 1024] {
        let (count, peak) = replay(&fixture, chunk).await;
        assert_eq!(count, fixture.frames);
        assert_eq!(
            peak, 1,
            "T416: metadata accumulated outside queue admission"
        );
    }
}

use crate::allocation_probe::cpu_ns;

fn sample(fixture: Arc<Fixture>, barrier: Arc<Barrier>) -> serde_json::Value {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    barrier.wait();
    let start = Instant::now();
    let cpu = cpu_ns();
    let ((count, peak), allocations) =
        crate::allocation_probe::measure(|| runtime.block_on(replay(&fixture, 512 * 1024)));
    assert_eq!(count, fixture.frames);
    json!({"packets":count,"peak_batch_packets":peak,"packet_option_inline_bytes":std::mem::size_of::<Option<VideoPacket>>(),
        "wall_ns":start.elapsed().as_nanos(),"cpu_ns":cpu_ns()-cpu,"allocation_counts":allocations})
}

fn batch(fixture: Arc<Fixture>, sessions: usize) -> serde_json::Value {
    let barrier = Arc::new(Barrier::new(sessions));
    let tasks = (0..sessions)
        .map(|_| {
            let (fixture, barrier) = (fixture.clone(), barrier.clone());
            std::thread::spawn(move || sample(fixture, barrier))
        })
        .collect::<Vec<_>>();
    let samples = tasks
        .into_iter()
        .map(|task| task.join().unwrap())
        .collect::<Vec<_>>();
    json!({"framed":true,"sessions":sessions,"samples":samples})
}

#[test]
#[ignore = "Opt-in T416 synthetic metadata/allocation measurement"]
fn t416_packet_batch_profile() {
    for (name, frames, size) in [
        ("minimum", 87_381, 6),
        ("dense", 1024, 512),
        ("large", 4, 1024 * 1024),
    ] {
        let fixture = Arc::new(Fixture::new(frames, size));
        for repeat in 0..3 {
            for sessions in [1, 2, 4] {
                println!(
                    "T416_BATCH {}",
                    json!({"workload":name,"repeat":repeat,
                        "raw_bytes":fixture.raw_bytes,"framed_bytes":fixture.framed.len(),
                        "measurement":batch(fixture.clone(),sessions)})
                );
            }
        }
    }
}
