use super::*;

fn obu(kind: u8, payload: &[u8]) -> Vec<u8> {
    assert!(payload.len() < 128);
    [vec![(kind << 3) | 2, payload.len() as u8], payload.to_vec()].concat()
}
fn sequence() -> Vec<u8> {
    obu(1, &[0])
}
fn unit(prefix: u8) -> Vec<u8> {
    [obu(2, &[]), sequence(), obu(6, &[prefix, 0])].concat()
}

#[test]
fn t433_av1_keyframes_repeat_current_sequence_after_delimiter() {
    let mut parser = Av1State::default();
    assert_eq!(parser.prepare(&mut unit(0x10)).unwrap(), Some(true));
    for prefix in [0, 0x30, 0x50, 0x70, 0x80, 0x90] {
        assert_eq!(parser.prepare(&mut unit(prefix)).unwrap(), Some(false));
    }
    let mut join = [obu(2, &[]), obu(6, &[0x10, 0])].concat();
    assert_eq!(parser.prepare(&mut join).unwrap(), Some(true));
    assert_eq!(join, unit(0x10));
    // A recreated parser must decode a later prepared keyframe independently.
    assert_eq!(Av1State::default().prepare(&mut join).unwrap(), Some(true));
    let changed = obu(1, &[0, 88]);
    assert_eq!(parser.prepare(&mut changed.clone()).unwrap(), None);
    let mut key = obu(6, &[0x10]);
    parser.prepare(&mut key).unwrap();
    assert!(key.starts_with(&changed));
}

#[test]
fn t433_av1_split_frame_headers_and_still_picture() {
    let mut split = [sequence(), obu(3, &[0x10]), obu(4, &[1, 2])].concat();
    assert_eq!(Av1State::default().prepare(&mut split).unwrap(), Some(true));
    let mut still = [obu(1, &[0x18]), obu(6, &[0])].concat();
    assert_eq!(Av1State::default().prepare(&mut still).unwrap(), Some(true));
}

#[test]
fn t2605_exact_repeated_sequences_reuse_the_validated_owned_bytes() {
    let mut maximum = vec![0x0a, 0xfc, 0xff, 3];
    maximum.resize(65536, 0);
    let observed = [(obu(1, &[0x18]), true), (maximum, false)].map(|(mut data, reduced)| {
        let mut parser = Av1State::default();
        assert_eq!(parser.prepare(&mut data).unwrap(), None);
        assert_eq!(parser.reduced, reduced);
        let previous = parser.sequence.as_ptr();
        let (result, counts) = crate::allocation_probe::measure(|| parser.prepare(&mut data));
        assert_eq!(result.unwrap(), None);
        assert_eq!(parser.reduced, reduced);
        assert_eq!(parser.sequence, data);
        (
            counts.allocations,
            counts.reallocations,
            counts.requested_bytes,
            parser.sequence.as_ptr() == previous,
        )
    });
    assert_eq!(observed, [(0, 0, 0, true); 2]);
}

#[test]
fn t2605_rejected_sequence_does_not_replace_the_current_still_header() {
    let mut parser = Av1State::default();
    let mut still = obu(1, &[0x18]);
    parser.prepare(&mut still).unwrap();
    let mut oversized = vec![0x0a, 0xfd, 0xff, 3];
    oversized.resize(65537, 0);
    for mut rejected in [obu(1, &[8]), obu(1, &[0x20]), oversized] {
        assert!(parser.prepare(&mut rejected).is_err());
        assert!(parser.reduced);
        assert_eq!(parser.sequence, still);
    }
    let delimiter = obu(2, &[]);
    let payload = obu(6, &[0]);
    let mut later = [delimiter.clone(), payload.clone()].concat();
    assert_eq!(parser.prepare(&mut later).unwrap(), Some(true));
    assert_eq!(later, [delimiter, still, payload].concat());
}

#[test]
fn t433_av1_rejects_invalid_bounds_profiles_and_ambiguous_units() {
    let bad = [
        vec![0x80],
        vec![0x08, 0],
        vec![0x0b, 0],
        vec![0x0a, 0x80],
        vec![0x0a, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff],
        vec![0x0a, 2, 0],
        vec![0x0e, 8, 1, 0],
        obu(1, &[]),
        obu(1, &[0x20]),
        obu(1, &[8]),
        obu(6, &[0x10]),
        [sequence(), obu(6, &[])].concat(),
        [unit(0x10), obu(6, &[0x10])].concat(),
        [unit(0x10), sequence()].concat(),
        [unit(0x10), obu(2, &[])].concat(),
        [obu(2, &[0]), unit(0x10)].concat(),
    ];
    for mut data in bad {
        assert!(
            Av1State::default().prepare(&mut data).is_err(),
            "T433: {data:?}"
        );
    }
    let mut many = obu(15, &[]).repeat(4097);
    assert!(Av1State::default().prepare(&mut many).is_err());
    let mut too_large = vec![0x0a, 0x80, 0x80, 4]; // 65536 payload + OBU header
    too_large.resize(65540, 0);
    assert!(Av1State::default().prepare(&mut too_large).is_err());
}

fn large_frame(size: usize, key: bool) -> Vec<u8> {
    let mut data = vec![0x32];
    let mut remaining = size;
    while remaining >= 128 {
        data.push((remaining as u8 & 127) | 128);
        remaining >>= 7;
    }
    data.push(remaining as u8);
    data.push(if key { 0x10 } else { 0 });
    data.resize(data.len() + size - 1, 0x55);
    data
}

#[test]
#[ignore = "finite AV1 repeated-sequence allocation measurement"]
fn t1495_av1_repeat_header_cost() {
    for key in [false, true] {
        for headroom in [0, 3] {
            let mut parser = Av1State::default();
            parser.prepare(&mut unit(0x10)).unwrap();
            let source = large_frame(1024 * 1024, key);
            let mut cpu = 0;
            let mut allocations = 0;
            let mut reallocations = 0;
            for _ in 0..80 {
                let mut data = Vec::with_capacity(source.len() + headroom);
                data.extend_from_slice(&source);
                let start = crate::allocation_probe::cpu_ns();
                let (_, counts) = crate::allocation_probe::measure(|| {
                    assert_eq!(parser.prepare(&mut data).unwrap(), Some(key));
                    std::hint::black_box(crate::media_storage::MediaBytes::from(data));
                });
                cpu += crate::allocation_probe::cpu_ns() - start;
                allocations += counts.allocations;
                reallocations += counts.reallocations;
            }
            println!("T1495 AV1 key={key} reserved_header={headroom} packets=80 cpu_ns={cpu} allocations={allocations} reallocations={reallocations}");
        }
    }
}
