//! T818: compare allocation-based staging with reusable production adapters.
#![cfg(target_os = "linux")]
#![allow(dead_code)]
#[path = "support/count_alloc.rs"]
mod counts;
// T2007: the production module's nested fixtures resolve from its own directory.
#[path = "../src"]
mod source {
    pub(crate) mod listener_retry;
}
use source::listener_retry;
#[path = "../src/audio/protocol.rs"]
mod protocol;
#[path = "../src/test_logging.rs"]
mod test_logging;
use blent_config::audio::*;
use std::time::Instant;
use tokio::io::AsyncReadExt;

fn grant(direction: Direction) -> AudioGrant {
    AudioGrant::issue(
        AudioProfile::new(direction),
        AudioCapabilities {
            microphone: true,
            speakers: true,
            speech: true,
            raw: true,
            background: true,
        },
    )
    .unwrap()
}

// Original adapter's two allocations and PCM materialization, retained as oracle.
async fn legacy(input: &mut &[u8], frames: &mut FrameReader) -> anyhow::Result<Vec<u8>> {
    let mut header = [0; FRAME_HEADER_BYTES];
    input.read_exact(&mut header).await?;
    let size = frames.payload_bytes(&header)?;
    let mut packet = vec![0; header.len() + size];
    packet[..header.len()].copy_from_slice(&header);
    input.read_exact(&mut packet[header.len()..]).await?;
    let block = frames.decode(&packet)?;
    let mut native = Vec::with_capacity(1 + size);
    native.push(u8::from(block.discontinuity));
    native.extend_from_slice(&packet[header.len()..]);
    Ok(native)
}
fn assert_steady(allocations: u64) {
    assert_eq!(allocations, 0, "T818: steady staging allocates");
}

fn finish(
    mut times: Vec<u128>,
    total: u128,
    reused: bool,
    direction: Direction,
    stage: &str,
    measurement: counts::Measurement,
) {
    let counts::Totals { allocations, bytes } = measurement.finish();
    if reused {
        assert_steady(allocations);
    }
    let count = times.len();
    times.sort_unstable();
    println!(
        "T818_STAGING {}",
        serde_json::json!({"stage":stage,"channels":direction.channels(),"reused":reused,"frames":count,"allocations":allocations,"allocated_bytes":bytes,"total_ns":total,"p50_ns":times[count/2],"p95_ns":times[count*95/100]})
    );
}
async fn receive(direction: Direction, count: usize, reused: bool) {
    let grant = grant(direction);
    let samples = vec![i16::MIN; BLOCK_FRAMES * direction.channels()];
    let packets: Vec<_> = (0..count)
        .map(|i| grant.encode(i as u64, i as u64 + 1, &samples).unwrap())
        .collect();
    let mut reader = grant.reader();
    let mut staging = protocol::Staging::new();
    let mut times = Vec::with_capacity(count);
    let measurement = counts::Measurement::begin();
    let began = Instant::now();
    for packet in &packets {
        let time = Instant::now();
        if reused {
            let native = staging
                .packet(&mut packet.as_slice(), &mut reader)
                .await
                .unwrap();
            assert_eq!(&native[1..], &packet[28..]);
        } else {
            let native = legacy(&mut packet.as_slice(), &mut reader).await.unwrap();
            assert_eq!(&native[1..], &packet[28..]);
        }
        times.push(time.elapsed().as_nanos());
    }
    finish(
        times,
        began.elapsed().as_nanos(),
        reused,
        direction,
        "receive",
        measurement,
    );
}
fn send(direction: Direction, count: usize, reused: bool) {
    let grant = grant(direction);
    let mut writer = FrameWriter::new(grant);
    let block = PcmBlock::from_le_bytes(
        direction,
        &vec![91; BLOCK_FRAMES * direction.channels() * 2],
    )
    .unwrap();
    let mut bytes = Vec::with_capacity(FRAME_HEADER_BYTES + CLOCK_BYTES + MAX_SAMPLES * 2);
    let mut times = Vec::with_capacity(count);
    let measurement = counts::Measurement::begin();
    let began = Instant::now();
    for i in 0..count {
        let time = Instant::now();
        if reused {
            writer
                .encode_into(&block, i as u64 + 1, &mut bytes)
                .unwrap();
        } else {
            bytes = writer.encode(&block, i as u64 + 1).unwrap();
        }
        assert_eq!(
            bytes.len(),
            FRAME_HEADER_BYTES + CLOCK_BYTES + BLOCK_FRAMES * direction.channels() * 2
        );
        assert_eq!(&bytes[28..52], &[0; 24]);
        assert_eq!(bytes[52], 91);
        std::hint::black_box(&bytes);
        times.push(time.elapsed().as_nanos());
    }
    finish(
        times,
        began.elapsed().as_nanos(),
        reused,
        direction,
        "send",
        measurement,
    );
}
#[test]
fn t2507_unrelated_worker_allocation_does_not_enter_staging_measurement() {
    use std::{sync::Barrier, thread};

    let release = Barrier::new(2);
    let finished = Barrier::new(2);
    thread::scope(|scope| {
        scope.spawn(|| {
            release.wait();
            drop(std::hint::black_box(Box::new([91u8; 32])));
            finished.wait();
        });

        let measurement = counts::Measurement::begin();
        release.wait();
        finished.wait();
        assert_steady(measurement.finish().allocations);
    });
}

#[test]
#[should_panic(expected = "T818: steady staging allocates")]
fn t2507_zero_allocation_oracle_rejects_an_allocating_stage() {
    let measurement = counts::Measurement::begin();
    drop(std::hint::black_box(Box::new([91u8; 32])));
    assert_steady(measurement.finish().allocations);
}

#[tokio::test(flavor = "current_thread")]
async fn t818_bounded_staging_has_zero_steady_allocations() {
    let measured = std::env::var_os("BLENT_T818_MEASURE").is_some();
    let count = if measured { 10000 } else { 64 };
    let pairs = if measured { 5 } else { 1 };
    for direction in [Direction::Microphone, Direction::Speakers] {
        for pair in 0..pairs {
            for reused in if pair % 2 == 0 {
                [false, true]
            } else {
                [true, false]
            } {
                receive(direction, count, reused).await;
                send(direction, count, reused);
            }
        }
    }
}
