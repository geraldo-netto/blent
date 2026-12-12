use super::*;

fn caps() -> AudioCapabilities {
    AudioCapabilities {
        microphone: true,
        speakers: true,
        speech: true,
        raw: true,
        background: true,
    }
}

pub(super) fn grant(direction: Direction) -> AudioGrant {
    AudioGrant::issue_with(
        AudioProfile::new(direction),
        caps(),
        &std::sync::atomic::AtomicU64::new(0),
        crate::credentials::tests::entropy,
    )
    .unwrap()
}

#[test]
fn t1298_current_grants_reject_old_version_and_keep_absent_clock_prefix() {
    for direction in [Direction::Microphone, Direction::Speakers] {
        let grant = grant(direction);
        assert_eq!(&grant.hello()[..8], b"BLAUD002");
        let packet = grant.encode(0, 1, block(direction, 7).samples()).unwrap();
        assert_eq!(packet.len(), 52 + 960 * direction.channels());
        assert_eq!(&packet[28..52], &[0; 24]);
        let mut reader = grant.reader();
        let mut old = packet[..28].to_vec();
        old[24..26].copy_from_slice(&(960u16 * direction.channels() as u16).to_be_bytes());
        old.extend_from_slice(&packet[52..]);
        assert!(reader.decode(&old).is_err());
        let decoded = reader.decode(&packet).unwrap();
        assert_eq!(decoded.clock, None);
        assert_eq!(decoded.samples(), block(direction, 7).samples());
    }
}

fn block(direction: Direction, value: i16) -> PcmBlock {
    PcmBlock {
        clock: None,
        samples: [value; MAX_SAMPLES],
        channels: direction.channels(),
        discontinuity: false,
    }
}

#[test]
fn t719_capture_transfer_bounds_age_overflow_and_partial_rendering() {
    let profile = AudioProfile::new(Direction::Speakers);
    let mut queue = PcmQueue::new(profile).unwrap();
    assert!(queue.pop(0).unwrap().is_none());
    for i in 0..21 {
        queue.push(block(Direction::Speakers, i), i as u64).unwrap();
    }
    let next = queue.pop(21).unwrap().unwrap();
    assert_eq!(next.samples()[0], 17); // T1584: retain the latest target depth after overflow.
    assert!(next.discontinuity);
    assert!(!queue.pop(22).unwrap().unwrap().discontinuity);
    assert!(queue.pop(21).is_err());
    assert!(queue.pop(221).unwrap().is_none());
    queue.push(block(Direction::Speakers, 9), 222).unwrap();
    assert!(queue.pop(222).unwrap().unwrap().discontinuity);
    assert!(queue.push(block(Direction::Microphone, 1), 222).is_err());
    for i in 0..4 {
        queue.push(block(Direction::Speakers, 1), 222 + i).unwrap();
    }
    queue.adjust_drift(48048, 48000).unwrap();
    queue.render(226, &mut [0; 960]).unwrap();
    queue.adjust_drift(48000, 48000).unwrap();
    assert!(queue.pop(226).is_err());
    queue.clear();
    queue.adjust_drift(48001, 48000).unwrap();
    assert!(queue.pop(226).is_err());
}

#[test]
fn t717_profile_bounds_and_serialized_invalid_values() {
    let mut profile = AudioProfile::new(Direction::Microphone);
    assert_eq!(profile.buffer_ms, 40);
    assert_eq!(Processing::default(), Processing::Speech);
    for value in 0..=220 {
        profile.buffer_ms = value;
        assert_eq!(
            profile.validate().is_ok(),
            (20..=200).contains(&value) && value % 10 == 0
        );
    }
    profile.buffer_ms = u16::MAX;
    assert!(profile.validate().is_err());
    for value in [
        "-1",
        "65536",
        "18446744073709551616",
        "null",
        "1.5",
        "\"40\"",
    ] {
        let json = format!(
            r#"{{"direction":"microphone","processing":"speech","buffer_ms":{value},"background":false}}"#
        );
        assert!(serde_json::from_str::<AudioProfile>(&json).is_err());
    }
    let profile = AudioProfile::new(Direction::Speakers);
    assert_eq!(
        serde_json::from_str::<AudioProfile>(&serde_json::to_string(&profile).unwrap()).unwrap(),
        profile
    );
}

#[test]
fn t717_capabilities_fail_closed_per_direction_and_processing() {
    for direction in [Direction::Microphone, Direction::Speakers] {
        let mut profile = AudioProfile::new(direction);
        assert!(AudioCapabilities::default().validate(profile).is_err());
        assert!(caps().validate(profile).is_ok());
        let mut limited = caps();
        limited.speech = false;
        assert!(limited.validate(profile).is_err());
        profile.processing = Processing::Raw;
        assert!(limited.validate(profile).is_ok());
        limited.raw = false;
        assert!(limited.validate(profile).is_err());
        profile.background = true;
        limited = caps();
        limited.background = false;
        assert!(limited.validate(profile).is_err());
        assert!(caps().validate(profile).is_ok());
    }
}

#[test]
fn t717_granted_reader_rejects_all_generation_mutations_and_short_headers() {
    // The peer verifies the received grant. The Rust transport validates every
    // PCM header against the generation and direction of that authorized socket.
    for direction in [Direction::Microphone, Direction::Speakers] {
        let grant = grant(direction);
        let packet = grant.encode(0, 0, block(direction, 1).samples()).unwrap();
        let mut reader = grant.reader();
        for index in 0..8 {
            let mut changed = packet.clone();
            changed[index] ^= 0x80;
            assert!(reader.decode(&changed).is_err(), "generation byte {index}");
        }
        for size in 0..packet.len() {
            assert!(reader.decode(&packet[..size]).is_err(), "length {size}");
        }
        assert_eq!(
            reader.decode(&packet).unwrap().samples(),
            block(direction, 1).samples()
        );
    }
}

#[test]
fn t717_pcm_roundtrip_preserves_signed_extremes_and_stereo_order() {
    for direction in [Direction::Microphone, Direction::Speakers] {
        let grant = grant(direction);
        let samples: Vec<i16> = [i16::MIN, -1, 0, 1, i16::MAX]
            .into_iter()
            .cycle()
            .take(BLOCK_FRAMES * direction.channels())
            .collect();
        let packet = grant.encode(0, 123, &samples).unwrap();
        let mut reader = grant.reader();
        assert_eq!(
            reader.payload_bytes(&packet[..FRAME_HEADER_BYTES]).unwrap(),
            samples.len() * 2 + CLOCK_BYTES
        );
        let block = reader.decode(&packet).unwrap();
        assert_eq!(block.samples(), samples);
        assert!(!block.discontinuity);
        assert!(reader.decode(&packet).is_err());
        assert!(grant.encode(u64::MAX, 0, &samples).is_err());
        assert!(grant.encode(0, 0, &[]).is_err());
    }
}

#[test]
fn t717_frame_truncation_and_size_errors_do_not_advance_sequence() {
    let grant = grant(Direction::Speakers);
    let packet = grant.encode(0, 10, &[1; MAX_SAMPLES]).unwrap();
    let mut reader = grant.reader();
    for length in 0..packet.len() {
        assert!(reader.decode(&packet[..length]).is_err());
    }
    let mut oversized = packet.clone();
    oversized.push(0);
    assert!(reader.decode(&oversized).is_err());
    for index in (0..8).chain(24..28) {
        let mut changed = packet.clone();
        changed[index] ^= 255;
        assert!(reader.decode(&changed).is_err());
    }
    for length in 0..FRAME_HEADER_BYTES {
        assert!(reader.payload_bytes(&packet[..length]).is_err());
    }
    assert!(reader
        .payload_bytes(&packet[..FRAME_HEADER_BYTES + 1])
        .is_err());
    assert_eq!(reader.decode(&packet).unwrap().samples(), &[1; MAX_SAMPLES]);
}

#[test]
fn t717_sequence_gaps_reordering_and_wrap() {
    let grant = grant(Direction::Microphone);
    let mut reader = grant.reader();
    assert!(reader
        .decode(&grant.encode(1, 0, &[0; BLOCK_FRAMES]).unwrap())
        .is_err());
    reader
        .decode(&grant.encode(0, 0, &[0; BLOCK_FRAMES]).unwrap())
        .unwrap();
    assert!(reader
        .decode(&grant.encode(1, 0, &[0; BLOCK_FRAMES]).unwrap())
        .is_err());
    assert!(
        reader
            .decode(&grant.encode(2, 1, &[0; BLOCK_FRAMES]).unwrap())
            .unwrap()
            .discontinuity
    );
    assert!(reader
        .decode(&grant.encode(1, 2, &[0; BLOCK_FRAMES]).unwrap())
        .is_err());
    assert!(
        !reader
            .decode(&grant.encode(3, 2, &[0; BLOCK_FRAMES]).unwrap())
            .unwrap()
            .discontinuity
    );
    let mut packet = grant.encode(4, 3, &[0; BLOCK_FRAMES]).unwrap();
    packet[8..16].copy_from_slice(&u64::MAX.to_be_bytes());
    assert!(reader.decode(&packet).is_err());
}

#[test]
fn t717_bounded_frame_mutations_never_escape_pcm_limits() {
    let grant = grant(Direction::Speakers);
    let packet = grant.encode(0, 0, &[i16::MIN; MAX_SAMPLES]).unwrap();
    let mut seed = 717u64;
    for _ in 0..2048 {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        let mut bytes = packet.clone();
        bytes[(seed as usize) % packet.len()] ^= (seed >> 32) as u8;
        let mut reader = grant.reader();
        if let Ok(decoded) = reader.decode(&bytes) {
            assert_eq!(decoded.samples().len(), MAX_SAMPLES);
            assert!(!decoded.discontinuity);
        }
    }
}

#[test]
fn t717_queue_prefill_overflow_underflow_and_no_repeated_speech() {
    let mut queue = PcmQueue::new(AudioProfile::new(Direction::Microphone)).unwrap();
    let mut output = [77; BLOCK_FRAMES];
    for index in 0..3 {
        queue.push(block(Direction::Microphone, index), 0).unwrap();
        assert!(queue.render(0, &mut output).unwrap().silence);
        assert_eq!(output, [0; BLOCK_FRAMES]);
    }
    queue.push(block(Direction::Microphone, 3), 0).unwrap();
    for index in 0..4 {
        assert!(!queue.render(0, &mut output).unwrap().silence);
        assert_eq!(output, [index; BLOCK_FRAMES]);
    }
    assert!(queue.render(0, &mut output).unwrap().silence);
    assert_eq!(output, [0; BLOCK_FRAMES]);
    for index in 0..25 {
        queue.push(block(Direction::Microphone, index), 0).unwrap();
    }
    assert_eq!(queue.queued_frames(), 20 * BLOCK_FRAMES);
    assert!(queue.render(0, &mut output).unwrap().discontinuity);
    assert_eq!(output, [21; BLOCK_FRAMES]); // T1584: consumer trims the retained capacity to target.
    queue.clear();
    assert_eq!(queue.queued_frames(), 0);
}

fn t1584_stall(queue: &mut PcmQueue, direction: Direction, sequence: &mut i16) {
    for _ in 0..6 {
        queue
            .push(block(direction, *sequence), *sequence as u64 * 10)
            .unwrap();
        *sequence += 1;
    }
}

#[test]
fn t1584_capture_transfer_returns_to_target_after_each_stall() {
    for direction in [Direction::Microphone, Direction::Speakers] {
        let mut queue = PcmQueue::new(AudioProfile::new(direction)).unwrap();
        let mut sequence = 0;
        for _ in 0..3 {
            t1584_stall(&mut queue, direction, &mut sequence);
            let now = sequence as u64 * 10;
            let output = queue.pop(now).unwrap().unwrap();
            assert_eq!(
                output.samples[0],
                sequence - 4,
                "T1584 stale capture backlog"
            );
            assert!(output.discontinuity);
            assert_eq!(queue.queued_frames(), 3 * BLOCK_FRAMES);
            assert!(!queue.pop(now).unwrap().unwrap().discontinuity);
        }
    }
}

#[test]
fn t1584_playback_returns_to_target_after_each_stall() {
    for direction in [Direction::Microphone, Direction::Speakers] {
        let mut queue = PcmQueue::new(AudioProfile::new(direction)).unwrap();
        let mut sequence = 0;
        let mut samples = vec![0; BLOCK_FRAMES * direction.channels()];
        for _ in 0..3 {
            t1584_stall(&mut queue, direction, &mut sequence);
            let now = sequence as u64 * 10;
            let output = queue.render(now, &mut samples).unwrap();
            assert!(!output.silence);
            assert_eq!(samples[0], sequence - 4, "T1584 stale playback backlog");
            assert!(output.discontinuity);
            assert_eq!(queue.queued_frames(), 3 * BLOCK_FRAMES);
            assert!(!queue.render(now, &mut samples).unwrap().discontinuity);
        }
    }
}

#[test]
fn t1575_maximum_prefill_retains_one_block_of_arrival_jitter() {
    for delta in 0..=11 {
        let mut profile = AudioProfile::new(Direction::Speakers);
        profile.buffer_ms = 200;
        let mut queue = PcmQueue::new(profile).unwrap();
        for i in 0..20 {
            queue
                .push(block(Direction::Speakers, i + 1), i as u64 * 10)
                .unwrap();
        }
        let mut output = [0; BLOCK_FRAMES * 2];
        let result = queue.render(200 + delta, &mut output).unwrap();
        assert_eq!(result.silence, delta > 10, "T1575 jitter {delta} ms");
        assert_eq!(output[0], i16::from(delta <= 10));
    }
}

#[test]
fn t1584_all_targets_keep_one_jitter_block_and_bound_surplus() {
    for target in 2..=20usize {
        for count in 1..=25usize {
            let mut profile = AudioProfile::new(Direction::Speakers);
            profile.buffer_ms = (target * 10) as u16;
            let mut queue = PcmQueue::new(profile).unwrap();
            for index in 0..count {
                queue
                    .push(block(Direction::Speakers, index as i16), 0)
                    .unwrap();
            }
            let capacity = count.min(20.max(target + 1));
            let retain = if capacity > target + 1 {
                target
            } else {
                capacity
            };
            let output = queue.pop(0).unwrap().unwrap();
            assert_eq!(output.samples[0] as usize, count - retain);
            assert_eq!(queue.queued_frames(), (retain - 1) * BLOCK_FRAMES);
            assert_eq!(output.discontinuity, retain != count);
        }
    }
}

#[test]
fn t717_queue_rejects_channels_sizes_backwards_clock_and_expires_old_audio() {
    let mut queue = PcmQueue::new(AudioProfile::new(Direction::Speakers)).unwrap();
    assert!(queue.push(block(Direction::Microphone, 1), 0).is_err());
    queue.push(block(Direction::Speakers, 7), 10).unwrap();
    assert!(queue.push(block(Direction::Speakers, 1), 9).is_err());
    let mut small = [7; 2];
    assert!(queue.render(10, &mut small).is_err());
    assert_eq!(small, [0; 2]);
    let mut output = [7; MAX_SAMPLES];
    assert!(queue.render(9, &mut output).is_err());
    assert_eq!(output, [0; MAX_SAMPLES]);
    queue.render(210, &mut output).unwrap();
    assert_eq!(queue.queued_frames(), BLOCK_FRAMES);
    assert!(queue.render(211, &mut output).unwrap().discontinuity);
    assert_eq!(queue.queued_frames(), 0);
    let mut gap = block(Direction::Speakers, 4);
    gap.discontinuity = true;
    queue.push(block(Direction::Speakers, 3), 211).unwrap();
    queue.push(gap, 211).unwrap();
    assert_eq!(queue.queued_frames(), BLOCK_FRAMES);
}

#[test]
fn t717_drift_bounds_overflow_and_discontinuity() {
    let mut queue = PcmQueue::new(AudioProfile::new(Direction::Microphone)).unwrap();
    for frames in [
        998_999,
        999_000,
        999_999,
        1_000_000,
        1_001_000,
        1_001_001,
        u64::MAX,
    ] {
        queue.push(block(Direction::Microphone, 1), 0).unwrap();
        assert_eq!(
            queue.adjust_drift(frames, 1_000_000).is_ok(),
            (999_000..=1_001_000).contains(&frames)
        );
    }
    assert_eq!(queue.queued_frames(), 0);
    assert!(queue.adjust_drift(0, 1).is_err());
    assert!(queue.adjust_drift(1, 0).is_err());
    assert_eq!(queue.adjust_drift(u64::MAX, u64::MAX).unwrap(), 0);
}

#[test]
fn t717_resampling_preserves_channels_and_bounded_consumption() {
    for delta in [-1000, -1, 0, 1, 1000] {
        let mut profile = AudioProfile::new(Direction::Speakers);
        profile.buffer_ms = 200; // Exercise the full resampling window without T1584 catch-up.
        let mut queue = PcmQueue::new(profile).unwrap();
        for _ in 0..20 {
            let mut frame = block(Direction::Speakers, i16::MIN);
            for pair in frame.samples.as_chunks_mut::<2>().0.iter_mut() {
                pair[1] = i16::MAX;
            }
            queue.push(frame, 0).unwrap();
        }
        queue
            .adjust_drift((1_000_000 + delta) as u64, 1_000_000)
            .unwrap();
        let mut output = [0; MAX_SAMPLES];
        for _ in 0..10 {
            assert!(!queue.render(0, &mut output).unwrap().silence);
            assert!(output
                .as_chunks::<2>()
                .0
                .iter()
                .all(|pair| *pair == [i16::MIN, i16::MAX]));
        }
        assert!((4795..=4805).contains(&queue.queued_frames()));
    }
}

#[test]
fn t717_grant_checks_current_capabilities_before_consuming_entropy_or_generation() {
    let last = std::sync::atomic::AtomicU64::new(3);
    for direction in [Direction::Microphone, Direction::Speakers] {
        assert!(AudioGrant::issue_with(
            AudioProfile::new(direction),
            AudioCapabilities::default(),
            &last,
            |_| panic!("unauthorized entropy request")
        )
        .is_err());
        assert_eq!(last.load(std::sync::atomic::Ordering::Relaxed), 3);
    }
}

#[test]
fn t717_receive_render_disconnect_and_fresh_start() {
    for direction in [Direction::Microphone, Direction::Speakers] {
        let profile = AudioProfile::new(direction);
        let grant = grant(direction);
        let mut first = grant.reader();
        let mut queue = PcmQueue::new(profile).unwrap();
        let samples = vec![123; BLOCK_FRAMES * direction.channels()];
        for index in 0..4 {
            let wire = grant.encode(index, index, &samples).unwrap();
            queue
                .push(first.decode(&wire).unwrap(), index * 10)
                .unwrap();
        }
        let mut output = samples.clone();
        assert!(!queue.render(30, &mut output).unwrap().silence);
        assert_eq!(output, samples);
        assert_eq!(queue.adjust_drift(48000, 48000).unwrap(), 0);
        // Original helper retirement discards its own queue. A replacement
        // native helper starts empty and cannot render old buffered speech.
        drop(queue);
        let mut fresh = PcmQueue::new(profile).unwrap();
        assert!(fresh.render(100, &mut output).unwrap().silence);
        assert!(output.iter().all(|sample| *sample == 0));
    }
}

#[test]
fn t717_stale_frames_cannot_mutate_replacement_after_native_retirement() {
    let last = std::sync::atomic::AtomicU64::new(0);
    for direction in [Direction::Microphone, Direction::Speakers] {
        let issue = || {
            AudioGrant::issue_with(
                AudioProfile::new(direction),
                caps(),
                &last,
                crate::credentials::tests::entropy,
            )
            .unwrap()
        };
        let old = issue();
        let current = issue();
        assert_ne!(old.hello(), current.hello());
        assert!(old.generation() < current.generation());
        let pcm = vec![1; BLOCK_FRAMES * direction.channels()];
        let mut reader = current.reader();
        assert!(reader.decode(&old.encode(0, 0, &pcm).unwrap()).is_err());
        assert_eq!(
            reader
                .decode(&current.encode(0, 0, &pcm).unwrap())
                .unwrap()
                .samples(),
            pcm
        );
    }
}

#[test]
fn t717_native_queue_rejects_clock_regression_and_expires_stale_pcm() {
    let direction = Direction::Microphone;
    let mut queue = PcmQueue::new(AudioProfile::new(direction)).unwrap();
    let mut output = [99; BLOCK_FRAMES];
    for _ in 0..4 {
        queue.push(block(direction, 17), 100).unwrap();
    }
    assert!(queue.render(99, &mut output).is_err());
    assert!(output.iter().all(|sample| *sample == 0));
    assert!(queue.push(block(direction, 10), 99).is_err());
    assert!(queue.render(350, &mut output).unwrap().silence);
    assert!(output.iter().all(|sample| *sample == 0));
}

#[test]
fn t717_queue_stress_stays_bounded_with_extreme_samples_and_drift() {
    let mut queue = PcmQueue::new(AudioProfile::new(Direction::Speakers)).unwrap();
    let mut output = [0; MAX_SAMPLES];
    let mut seed = 717u64;
    for now in 0..4096 {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        match seed % 5 {
            0 => queue.clear(),
            1 => {
                queue.render(now, &mut output).unwrap();
            }
            2 => {
                queue
                    .adjust_drift(999_000 + seed % 2001, 1_000_000)
                    .unwrap();
            }
            _ => queue
                .push(block(Direction::Speakers, (seed >> 32) as i16), now)
                .unwrap(),
        }
        assert!(queue.queued_frames() <= 20 * BLOCK_FRAMES);
    }
}

#[test]
fn t717_resampling_interpolates_across_block_boundary() {
    let mut queue = PcmQueue::new(AudioProfile::new(Direction::Microphone)).unwrap();
    for value in [0, 1000, 2000, 3000] {
        queue.push(block(Direction::Microphone, value), 0).unwrap();
    }
    queue.adjust_drift(1_001_000, 1_000_000).unwrap();
    let mut output = [0; BLOCK_FRAMES];
    queue.render(0, &mut output).unwrap();
    assert_eq!(output[0], 0);
    assert_eq!(output[478], 0);
    assert_eq!(output[479], 479);
    queue.render(0, &mut output).unwrap();
    assert_eq!(output[0], 1000);
    assert_eq!(output[479], 1959);
}

#[test]
fn t717_buffer_preferences_control_prefill_and_wire_golden_fields() {
    for ms in [20, 40, 200] {
        let mut profile = AudioProfile::new(Direction::Speakers);
        profile.buffer_ms = ms;
        profile.processing = Processing::Raw;
        profile.background = true;
        let grant = AudioGrant::issue_with(
            profile,
            caps(),
            &std::sync::atomic::AtomicU64::new(0x0102030405060707),
            crate::credentials::tests::entropy,
        )
        .unwrap();
        let hello = grant.hello();
        assert_eq!(&hello[..8], b"BLAUD002");
        assert_eq!(
            &hello[72..90],
            &[1, 2, 3, 4, 5, 6, 7, 8, 2, 2, 0, 0, 187, 128, 1, 224, 2, 1]
        );
        assert_eq!(&hello[90..], &ms.to_be_bytes());
        let mut queue = PcmQueue::new(profile).unwrap();
        for _ in 1..ms / 10 {
            queue.push(block(Direction::Speakers, 9), 0).unwrap();
        }
        assert!(queue.render(0, &mut [0; MAX_SAMPLES]).unwrap().silence);
        queue.push(block(Direction::Speakers, 9), 0).unwrap();
        let mut output = [0; MAX_SAMPLES];
        assert!(!queue.render(0, &mut output).unwrap().silence);
        assert_eq!(output, [9; MAX_SAMPLES]);
        let frame = grant
            .encode(0, 0x1112131415161718, &[i16::MIN; MAX_SAMPLES])
            .unwrap();
        assert_eq!(
            &frame[16..28],
            &[17, 18, 19, 20, 21, 22, 23, 24, 7, 152, 2, 0]
        );
        assert_eq!(&frame[28..52], &[0; 24]);
        assert_eq!(&frame[52..54], &[0, 128]);
    }
}

#[test]
fn t717_fractional_excess_drift_is_rejected_before_rounding() {
    let mut queue = PcmQueue::new(AudioProfile::new(Direction::Microphone)).unwrap();
    for frames in [998_999_999, 1_001_000_001] {
        queue.push(block(Direction::Microphone, 3), 0).unwrap();
        assert!(queue.adjust_drift(frames, 1_000_000_000).is_err());
        assert_eq!(queue.queued_frames(), 0);
    }
}

#[test]
fn t718_native_pcm_bounds_and_saved_preferences_are_passive() {
    use crate::FileConfig;
    for direction in [Direction::Microphone, Direction::Speakers] {
        let size = direction.channels() * BLOCK_FRAMES * 2;
        for length in [0, 1, size - 1, size, size + 1, 4096] {
            assert_eq!(
                PcmBlock::from_le_bytes(direction, &vec![0; length]).is_ok(),
                length == size
            );
        }
        let native = PcmBlock::from_le_bytes(direction, &vec![255; size]).unwrap();
        assert!(native.samples().iter().all(|sample| *sample == -1));
    }
    let baseline = FileConfig::default();
    let mut changed = baseline.clone();
    changed.audio.microphone.profile.processing = Processing::Raw;
    changed.audio.microphone.profile.buffer_ms = 200;
    changed.audio.microphone.profile.background = true;
    changed.audio.speakers.profile.processing = Processing::Raw;
    changed.audio.speakers.profile.buffer_ms = 20;
    changed.audio.speakers.profile.background = true;
    assert!(!changed.requires_restart_from(&baseline));
    let restored: FileConfig = toml::from_str(&toml::to_string(&changed).unwrap()).unwrap();
    assert_eq!(restored.audio, changed.audio);
    assert_eq!(AudioStatus::default().state, AudioState::Stopped);
}

#[test]
fn t719_t1867_explicit_audio_requires_both_directions_and_new_settings_are_passive() {
    let defaults = AudioSettings::default();
    assert_eq!(
        defaults.microphone,
        AudioOptions::new(Direction::Microphone)
    );
    assert_eq!(defaults.speakers, AudioOptions::new(Direction::Speakers));
    let mut config = toml::Table::new();
    for direction in ["microphone", "speakers"] {
        let mut audio = toml::Value::try_from(&defaults).unwrap();
        audio.as_table_mut().unwrap().remove(direction);
        config.insert("audio".into(), audio);
        assert!(toml::from_str::<crate::FileConfig>(&toml::to_string(&config).unwrap()).is_err());
    }
    assert!(toml::from_str::<crate::FileConfig>("[audio]").is_err());
    assert_eq!(
        toml::from_str::<crate::FileConfig>("").unwrap().audio,
        defaults
    );
}

#[test]
fn t736_failed_entropy_never_admits_or_advances_a_grant() {
    use std::sync::atomic::{AtomicU64, Ordering};
    let last = AtomicU64::new(0);
    let profile = AudioProfile::new(Direction::Microphone);
    for _ in 0..32 {
        assert!(
            AudioGrant::issue_with(profile, caps(), &last, |_| anyhow::bail!("entropy offline"))
                .is_err()
        );
        assert_eq!(last.load(Ordering::Relaxed), 0);
    }
    let granted =
        AudioGrant::issue_with(profile, caps(), &last, crate::credentials::tests::entropy).unwrap();
    assert_eq!(granted.generation(), 1);
    #[cfg(not(feature = "native-entropy"))]
    assert!(AudioGrant::issue(profile, caps()).is_err());
}

#[test]
fn t717_exhausted_grant_counter_never_reuses_a_wire_identity() {
    use std::sync::atomic::{AtomicU64, Ordering};
    let last = AtomicU64::new(u64::MAX - 1);
    let issue = || {
        AudioGrant::issue_with(
            AudioProfile::new(Direction::Microphone),
            caps(),
            &last,
            crate::credentials::tests::entropy,
        )
    };
    assert_eq!(issue().unwrap().generation(), u64::MAX);
    assert!(issue().is_err());
    assert_eq!(last.load(Ordering::Relaxed), u64::MAX);
}

#[test]
fn t1576_concurrent_last_grants_have_unique_identities_and_exhaustion_sticks() {
    use std::sync::atomic::{AtomicU64, Ordering};
    let last = AtomicU64::new(u64::MAX - 2);
    let start = std::sync::Barrier::new(4);
    let mut granted = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..4)
            .map(|_| {
                scope.spawn(|| {
                    start.wait();
                    AudioGrant::issue_with(
                        AudioProfile::new(Direction::Microphone),
                        caps(),
                        &last,
                        crate::credentials::tests::entropy,
                    )
                    .ok()
                    .map(|grant| grant.generation())
                })
            })
            .collect();
        workers
            .into_iter()
            .filter_map(|worker| worker.join().unwrap())
            .collect::<Vec<_>>()
    });
    granted.sort_unstable();
    assert_eq!(granted, [u64::MAX - 1, u64::MAX]);
    assert_eq!(last.load(Ordering::Relaxed), u64::MAX);
}

#[cfg(feature = "native-entropy")]
#[test]
fn t1576_public_issuance_keeps_fresh_credentials_and_process_wide_identity() {
    let profile = AudioProfile::new(Direction::Microphone);
    let first = AudioGrant::issue(profile, caps()).unwrap();
    let second = AudioGrant::issue(profile, caps()).unwrap();
    assert!(second.generation() > first.generation());
    assert_ne!(&first.hello()[8..72], &second.hello()[8..72]);
}

#[test]
fn t717_only_live_control_states_retain_stop() {
    for state in [
        AudioState::Starting,
        AudioState::Paused,
        AudioState::Streaming,
        AudioState::Stopping,
    ] {
        assert!(state.is_active());
    }
    assert!(!AudioState::Stopped.is_active());
    assert!(!AudioState::Failed.is_active());
}

#[test]
fn t2153_helper_pipe_records_keep_exact_direction_clock_and_pcm_bytes() {
    for (direction, pcm_bytes) in [(Direction::Microphone, 960), (Direction::Speakers, 1920)] {
        let clock = ClockSample {
            epoch: 5,
            frames: 1234,
            nanos: 9876,
        };
        let pcm = [0x81, 0x7f, 0x44, 0xc3].repeat(pcm_bytes / 4);
        let mut original = vec![1];
        for counter in [clock.epoch, clock.frames, clock.nanos] {
            original.extend_from_slice(&counter.to_be_bytes());
        }
        original.extend_from_slice(&pcm);
        assert_eq!(direction.pipe_record_bytes(), original.len());
        let block = PcmBlock::decode_pipe(direction, &original).unwrap();
        assert_eq!(block.clock, Some(clock));
        assert!(block.discontinuity);
        assert_eq!(block.samples()[..2], [0x7f81, -15548]);
        let mut encoded = vec![0; original.len()];
        block.encode_pipe(&mut encoded).unwrap();
        assert_eq!(encoded, original);
        for size in [0, 1, original.len() - 1, original.len() + 1] {
            let mut invalid = vec![0xab; size];
            assert!(block.encode_pipe(&mut invalid).is_err());
            assert!(invalid.iter().all(|byte| *byte == 0xab));
            assert!(PcmBlock::decode_pipe(direction, &invalid).is_err());
        }
    }
}

#[test]
fn t2154_consent_wire_validates_each_octet_after_authentication() {
    let mut frame = [b'a'; Request::BYTES];
    frame[..8].copy_from_slice(b"BLAUREQ2");
    for (offset, allowed) in [(72, 0..=7), (73, 0..=1), (74, 1..=1), (75, 1..=2)] {
        for value in 0..=u8::MAX {
            frame[72..].copy_from_slice(&[7, 1, 1, 1]);
            frame[offset] = value;
            let result = Request::decode(&frame, Direction::Microphone, |credential| {
                assert_eq!(credential.as_bytes(), &[b'a'; 64]);
                Ok(())
            });
            assert_eq!(result.is_ok(), allowed.contains(&value), "{offset}={value}");
        }
    }
}

#[test]
fn t2317_interpolation_deadline_precedes_consumption_and_never_wraps() {
    for ppm in [-1000, 0, 1000] {
        let mut queue = PcmQueue::new(AudioProfile::new(Direction::Microphone)).unwrap();
        let mut samples = [0; BLOCK_FRAMES];
        assert_eq!(
            queue.render(0, &mut samples).unwrap().valid_through_ms,
            None
        );
        for at in 1..=4 {
            queue.push(block(Direction::Microphone, 1), at).unwrap();
        }
        queue
            .adjust_drift((1_000_000 + ppm) as u64, 1_000_000)
            .unwrap();
        let first = queue.render(30, &mut samples).unwrap();
        assert_eq!(first.valid_through_ms, Some(201));
        let next = queue.render(31, &mut samples).unwrap();
        assert_eq!(next.valid_through_ms, Some(if ppm < 0 { 201 } else { 202 }));
        queue.clear();
        for _ in 0..4 {
            queue
                .push(block(Direction::Microphone, 1), u64::MAX)
                .unwrap();
        }
        assert_eq!(
            queue
                .render(u64::MAX, &mut samples)
                .unwrap()
                .valid_through_ms,
            Some(u64::MAX)
        );
    }
}

#[test]
fn t2318_worker_formats_queue_rejections_outside_native_callbacks() {
    let queue = &mut PcmQueue::new(AudioProfile::new(Direction::Microphone)).unwrap();
    let error = queue
        .push_captured(block(Direction::Microphone, 1), 0, 201)
        .unwrap_err();
    assert_eq!(error.to_string(), "expired or future audio capture");
    let drift = queue.adjust_drift(49000, 48000).unwrap_err();
    assert_eq!(drift.to_string(), "audio clock drift exceeds 1000 ppm");
}
