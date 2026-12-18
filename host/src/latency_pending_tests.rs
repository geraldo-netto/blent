//! T568: delayed ACKs identify one output ordinal, not the latest encoded total.
use super::*;

#[test]
fn t568_older_ack_preserves_newer_pending_frames_across_sequence_wrap() {
    let tracker = LatencyTracker::new();
    let encoder = tracker.encoder_started("libx264", (640, 480, 60, 20000, 18));
    for sequence in [u32::MAX - 1, u32::MAX, 0, 1] {
        tracker.on_encoded_for(sequence, &encoder);
    }
    tracker.on_rendered(u32::MAX - 1, 100);
    assert_eq!(
        encoder.unrendered_output(),
        3,
        "T568: older ACK hid newer output"
    );
    assert_eq!(encoder.samples_after(0, &mut Vec::new())[0].output, 1);
    tracker.on_rendered(1, 100);
    assert_eq!(encoder.unrendered_output(), 0);
    assert_eq!(encoder.samples_after(1, &mut Vec::new())[0].output, 4);
    tracker.on_encoded_for(2, &encoder);
    tracker.on_rendered(u32::MAX, 100);
    assert_eq!(
        encoder.unrendered_output(),
        1,
        "T568: stale ACK changed progress"
    );
}

#[test]
fn t568_unpublished_outputs_keep_their_place_in_encoder_progress() {
    let tracker = LatencyTracker::new();
    let encoder = tracker.encoder_started("libx264", (640, 480, 60, 20000, 18));
    tracker.on_encoded_packet_for(8, &encoder, Some(8), false, false);
    tracker.on_encoded_packet_for(9, &encoder, Some(9), false, false);
    tracker.on_encoded_for(10, &encoder);
    tracker.on_encoded_packet_for(11, &encoder, Some(11), false, false);
    tracker.on_encoded_for(12, &encoder);
    {
        let state = tracker.inner.lock().unwrap();
        assert_eq!(state.sent.len(), 5);
        assert!(!state.sent[0].3 && !state.sent[1].3 && !state.sent[3].3);
        assert_eq!(
            state.sent[0].2.as_ref().unwrap().media_pts_us,
            Some(8),
            "T2179: no-viewer output metadata must remain recorded"
        );
        assert_eq!(state.lost, 0, "T2179: no-viewer output is not lost");
    }
    tracker.on_rendered(8, 100);
    assert!(encoder.samples_after(0, &mut Vec::new()).is_empty());
    tracker.on_rendered(10, 100);
    assert_eq!(
        encoder.unrendered_output(),
        2,
        "T568: pending output was erased"
    );
    assert_eq!(encoder.samples_after(0, &mut Vec::new())[0].output, 3);
    tracker.on_rendered(12, 100);
    assert_eq!(encoder.unrendered_output(), 0);
    assert_eq!(encoder.samples_after(1, &mut Vec::new())[0].output, 5);
}

#[test]
fn t568_bounded_ack_order_and_invalid_sequence_corpus_preserves_pending_count() {
    for count in 1..=64u32 {
        let tracker = LatencyTracker::new();
        let encoder = tracker.encoder_started("libx264", (640, 480, 60, 20000, 18));
        let base = u32::MAX - count / 2;
        for offset in 0..count {
            tracker.on_encoded_for(base.wrapping_add(offset), &encoder);
        }
        let offset = (count.rotate_left(13) ^ 0x9e37_79b9) % count;
        tracker.on_rendered(base.wrapping_add(offset), 100);
        let pending = u64::from(count - offset - 1);
        assert_eq!(encoder.unrendered_output(), pending, "T568: count={count}");
        tracker.on_rendered(base.wrapping_sub(1), 100);
        tracker.on_rendered(base.wrapping_add(offset), 100);
        assert_eq!(encoder.unrendered_output(), pending);
        tracker.on_rendered(base.wrapping_add(count - 1), 100);
        assert_eq!(encoder.unrendered_output(), 0);
    }
}
