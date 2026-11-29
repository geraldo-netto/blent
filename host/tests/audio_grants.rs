//! T1576: handshake work owns a credential and frame cursor, independently of PCM capacity.
#![cfg(target_os = "linux")]
#[path = "support/count_alloc.rs"]
mod counts;
use blent_config::audio::{AudioCapabilities, AudioGrant, AudioProfile, Direction};
use std::sync::atomic::Ordering;

#[test]
fn t1576_stream_handshake_allocation_is_independent_of_pcm_queue_capacity() {
    let caps = AudioCapabilities {
        microphone: true,
        speakers: true,
        speech: true,
        ..Default::default()
    };
    let mut largest = 0;
    let mut baseline = None;
    let mut previous = 0;
    for direction in [Direction::Microphone, Direction::Speakers] {
        for buffer_ms in [20, 40, 200] {
            let mut profile = AudioProfile::new(direction);
            profile.buffer_ms = buffer_ms;
            counts::ALLOCS.store(0, Ordering::Relaxed);
            counts::BYTES.store(0, Ordering::Relaxed);
            counts::ACTIVE.store(true, Ordering::Relaxed);
            let grant = AudioGrant::issue(profile, caps).unwrap();
            std::hint::black_box(grant.reader());
            std::hint::black_box(grant.hello());
            counts::ACTIVE.store(false, Ordering::Relaxed);
            assert!(
                grant.generation() > previous,
                "T1576 reused grant generation"
            );
            previous = grant.generation();
            let bytes = counts::BYTES.load(Ordering::Relaxed);
            let allocations = counts::ALLOCS.load(Ordering::Relaxed);
            assert_eq!(
                *baseline.get_or_insert((allocations, bytes)),
                (allocations, bytes)
            );
            largest = largest.max(bytes);
            println!("{direction:?} {buffer_ms}ms {allocations} allocations {bytes} bytes");
        }
    }
    assert!(
        largest <= 1024,
        "T1576 grant allocated PCM storage: {largest} bytes"
    );
}
