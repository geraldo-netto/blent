use super::*;
fn grant() -> AudioGrant {
    super::tests::grant(Direction::Speakers)
}

#[test]
fn t818_views_validate_before_commit_and_preserve_endian_and_clock() {
    for with_clock in [false, true] {
        let grant = grant();
        let samples = [i16::MIN; MAX_SAMPLES];
        let clock = with_clock.then_some(ClockSample {
            epoch: 1,
            frames: 480,
            nanos: 1,
        });
        let packet = grant.encode_with_clock(0, 1, &samples, clock).unwrap();
        let mut reader = grant.reader();
        for length in 0..packet.len() - FRAME_HEADER_BYTES {
            assert!(reader
                .validate_parts(&packet[..28], &packet[28..28 + length])
                .is_err());
        }
        for length in 0..28 {
            assert!(reader
                .validate_parts(&packet[..length], &packet[28..])
                .is_err());
        }
        let view = reader.validate_parts(&packet[..28], &packet[28..]).unwrap();
        assert_eq!(view.pcm.as_ptr(), packet[28 + CLOCK_BYTES..].as_ptr());
        assert_eq!(&view.pcm[..2], &i16::MIN.to_le_bytes());
        assert_eq!(view.clock, clock);
        assert!(!view.discontinuity);
        assert!(reader.validate_parts(&packet[..28], &packet[28..]).is_err());
        let gap = grant.encode_with_clock(2, 2, &samples, clock).unwrap();
        assert!(
            reader
                .validate_parts(&gap[..28], &gap[28..])
                .unwrap()
                .discontinuity
        );
    }
}
#[test]
fn t818_reusable_writer_is_atomic_on_invalid_input() {
    let grant = grant();
    let mut writer = FrameWriter::new(self::grant());
    let mut bytes = vec![255; 28 + CLOCK_BYTES + MAX_SAMPLES * 2];
    let pointer = bytes.as_ptr();
    let mut block = PcmBlock::from_le_bytes(Direction::Speakers, &[1; MAX_SAMPLES * 2]).unwrap();
    writer.encode_into(&block, 1, &mut bytes).unwrap();
    assert_eq!(bytes, grant.encode(0, 1, block.samples()).unwrap());
    let previous = bytes.clone();
    assert!(writer.encode_into(&block, 1, &mut bytes).is_err());
    block.clock = Some(ClockSample {
        epoch: 0,
        frames: 1,
        nanos: 1,
    });
    assert!(writer.encode_into(&block, 2, &mut bytes).is_err());
    assert_eq!(bytes, previous);
    block.clock = None;
    block.discontinuity = true;
    writer.encode_into(&block, 2, &mut bytes).unwrap();
    assert_eq!(bytes, grant.encode(2, 2, block.samples()).unwrap());
    assert_eq!(bytes.as_ptr(), pointer);
}

#[test]
fn t2477_pipe_uses_wire_payload_in_place_across_clock_and_sequence_gaps() {
    let mut writer = FrameWriter::new(grant());
    let mut reference = FrameWriter::new(grant());
    let mut packet = vec![0; FRAME_HEADER_BYTES - 1 + Direction::Speakers.pipe_record_bytes()];
    let pointer = packet.as_ptr();
    for time in 1..=16 {
        let mut record = vec![0; Direction::Speakers.pipe_record_bytes()];
        record[0] = u8::from(time % 2 != 0);
        if time % 3 != 0 {
            record[1..25].copy_from_slice(
                &ClockSample::encode(Some(ClockSample {
                    epoch: 2,
                    frames: 480 * time,
                    nanos: time,
                }))
                .unwrap(),
            );
        }
        for (i, b) in record[25..].iter_mut().enumerate() {
            *b = (i as u64 + time) as u8;
        }
        packet[27..].copy_from_slice(&record);
        let block = PcmBlock::decode_pipe(Direction::Speakers, &record).unwrap();
        writer.frame_pipe(&mut packet, time).unwrap();
        assert_eq!(packet, reference.encode(&block, time).unwrap());
        assert_eq!(packet.as_ptr(), pointer);
        assert!(writer.frame_pipe(&mut packet, time).is_err());
        assert_eq!(packet[28..], record[1..]);
    }
}
