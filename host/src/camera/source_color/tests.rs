use super::*;
const SPS: &[u8] = include_bytes!("../../../../testdata/camera-color-sps.h264");

fn flatten(bytes: &AccessBytes<'_>) -> Vec<u8> {
    bytes.segments().concat()
}

fn rewritten(normalizer: &mut Normalizer, packet: &[u8]) -> Vec<u8> {
    flatten(&normalizer.normalize(packet).unwrap().bytes)
}

fn parse(packet: &[u8]) -> SeqParameterSet {
    SeqParameterSet::from_bits(RefNal::new(&packet[3..], &[], true).rbsp_bits()).unwrap()
}

#[test]
fn t1461_unspecified_fields_get_defaults_and_signalled_fields_survive() {
    let mut normalizer = Normalizer::default();
    let input = parse(SPS);
    for primaries in [1, 2, 5, 6, 9] {
        for transfer in [1, 2, 6, 13] {
            let mut parsed = input.clone();
            let signal = parsed
                .vui_parameters
                .get_or_insert_with(Default::default)
                .video_signal_type
                .get_or_insert_with(Default::default);
            signal.video_full_range_flag = true;
            signal.colour_description = Some(h264_reader::nal::sps::ColourDescription {
                colour_primaries: primaries,
                transfer_characteristics: transfer,
                matrix_coefficients: 1,
            });
            let mut packet = vec![0, 0, 1];
            parsed
                .write_with_header(
                    RefNal::new(&SPS[3..], &[], true).header().unwrap(),
                    &mut packet,
                )
                .unwrap();
            let normalized = rewritten(&mut normalizer, &packet);
            let output = parse(&normalized);
            let signal = output.vui_parameters.unwrap().video_signal_type.unwrap();
            let color = signal.colour_description.unwrap();
            assert_eq!(
                color.colour_primaries,
                if primaries == 2 { 6 } else { primaries }
            );
            assert_eq!(
                color.transfer_characteristics,
                if transfer == 2 { 1 } else { transfer }
            );
            assert_eq!(color.matrix_coefficients, 1);
            assert!(signal.video_full_range_flag);
        }
    }
}

#[test]
fn t1461_packet_rewrite_preserves_other_nals_and_is_idempotent() {
    let mut normalizer = Normalizer::default();
    let mut packet = SPS.to_vec();
    let suffix = [0, 0, 0, 1, 0x68, 1, 2, 3, 0, 0, 1, 0x65, 4, 5];
    packet.extend_from_slice(&suffix);
    let output = rewritten(&mut normalizer, &packet);
    assert!(output.ends_with(&suffix));
    assert_eq!(rewritten(&mut normalizer, &output), output);
    assert!(matches!(
        normalizer.normalize(&suffix).unwrap().bytes,
        AccessBytes::Whole(Cow::Borrowed(_))
    ));
    let defaults = parse(&rewritten(&mut normalizer, SPS))
        .vui_parameters
        .unwrap()
        .video_signal_type
        .unwrap()
        .colour_description
        .unwrap();
    assert_eq!(
        (
            defaults.colour_primaries,
            defaults.transfer_characteristics,
            defaults.matrix_coefficients
        ),
        (6, 1, 6)
    );
}

#[test]
fn t1461_malformed_and_oversized_metadata_stays_bounded() {
    let mut normalizer = Normalizer::default();
    assert!(normalizer
        .normalize(&vec![0; super::super::protocol::MAX_PACKET + 1])
        .is_err());
    assert!(sps(&vec![0x67; MAX_SPS + 1], &mut [0; MAX_SPS]).is_err());
    for length in 4..SPS.len() - 1 {
        assert!(normalizer.normalize(&SPS[..length]).is_err());
    }
    for bit in 0..(SPS.len() * 8) {
        let mut packet = SPS.to_vec();
        packet[bit / 8] ^= 1 << (bit % 8);
        if let Ok(output) = normalizer.normalize(&packet) {
            assert!(flatten(&output.bytes).len() <= super::super::protocol::MAX_PACKET);
        }
    }
    let mut output = vec![0; super::super::protocol::MAX_PACKET];
    assert!(append(&mut output, &[1]).is_err());
    assert_eq!(output.len(), super::super::protocol::MAX_PACKET);
}

#[test]
fn t2338_sps_budget_and_rewrite_preserve_mixed_prefixes() {
    let mut normalizer = Normalizer::default();
    for prefix in [&[0, 0, 1][..], &[0, 0, 0, 1][..]] {
        let before = [0, 0, 1, 0x68, 0x80];
        let after = [prefix, &[0x65, 0x80, 0, 0, 1, 0x06, 0x80]].concat();
        // The fixture ends with a trailing zero. Remove it here so each
        // independently chosen prefix has an unambiguous length.
        let sps = SPS.strip_suffix(&[0]).unwrap();
        let packet = [&before[..], sps, &after].concat();
        let expected = [&before[..], &rewritten(&mut normalizer, SPS), &after].concat();
        assert_eq!(rewritten(&mut normalizer, &packet), expected);
        for size in [4095, 4096, 4097] {
            let mut packet = SPS.to_vec();
            packet.resize(3 + size, 0x7f);
            packet.extend_from_slice(&after);
            let result = normalizer.normalize(&packet);
            let over = result
                .as_ref()
                .is_err_and(|e| e.to_string().contains("exceeds metadata budget"));
            assert_eq!(over, size > 4096, "prefix={prefix:?} size={size}");
        }
    }
}

#[test]
fn t2339_normalized_packets_borrow_unchanged_bytes_without_sps_staging() {
    let mut normalizer = Normalizer::default();
    let source = [SPS, &[0, 0, 0, 1, 0x65, 0x80]].concat();
    let normalized = normalizer.normalize(&source).unwrap();
    let (changed, rewrite) =
        crate::allocation_probe::measure(|| normalizer.normalize(&source).unwrap());
    let changed_bytes = flatten(&changed.bytes);
    assert_eq!(changed_bytes, flatten(&normalized.bytes));
    normalizer.normalize(&changed_bytes).unwrap();
    let (unchanged, reuse) =
        crate::allocation_probe::measure(|| normalizer.normalize(&changed_bytes).unwrap());
    let picture = [0, 0, 0, 1, 0x65, 0x80];
    let (plain, borrowed) =
        crate::allocation_probe::measure(|| normalizer.normalize(&picture).unwrap());
    eprintln!(
        "T2339 allocations/reallocations rewrite={}/{} reuse={}/{} picture={}/{}",
        rewrite.allocations,
        rewrite.reallocations,
        reuse.allocations,
        reuse.reallocations,
        borrowed.allocations,
        borrowed.reallocations
    );
    assert!(changed.picture && unchanged.picture && plain.picture);
    assert!(!normalizer.normalize(SPS).unwrap().picture);
    assert_eq!(changed_bytes, flatten(&unchanged.bytes));
    assert_eq!(
        changed_bytes.as_ptr(),
        unchanged.bytes.segments()[0].as_ptr()
    );
    assert_eq!(picture.as_ptr(), plain.bytes.segments()[0].as_ptr());
    assert_eq!((borrowed.allocations, borrowed.reallocations), (0, 0));
    assert_eq!((reuse.allocations, reuse.reallocations), (0, 0));
    assert_eq!(rewrite.allocations, reuse.allocations + 1);
    assert_eq!(rewrite.reallocations, reuse.reallocations);
}

#[test]
fn t2339_normalization_rejects_growth_past_packet_capacity() {
    let mut normalizer = Normalizer::default();
    let source = SPS.strip_suffix(&[0]).unwrap();
    let growth = rewritten(&mut normalizer, source).len() - source.len();
    assert!(growth > 0);
    let mut packet = [source, &[0, 0, 0, 1, 0x65]].concat();
    let limit = super::super::protocol::MAX_PACKET;
    packet.resize(limit - growth, 0x80);
    let output = normalizer.normalize(&packet).unwrap();
    assert_eq!(flatten(&output.bytes).len(), limit);
    assert!(output.picture);
    packet.push(0x80);
    assert!(normalizer.normalize(&packet).is_err());
}

thread_local! {
    pub(super) static SPS_REWRITES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[test]
fn t2551_repeated_exact_sps_uses_one_validated_rewrite() {
    let mut normalizer = Normalizer::default();
    SPS_REWRITES.set(0);
    assert_eq!(normalizer.sps.bytes.capacity(), 0);
    let first = rewritten(&mut normalizer, SPS);
    let capacity = normalizer.sps.bytes.capacity();
    assert_eq!(capacity, SPS.len() + first.len() - 6);
    let repeated = rewritten(&mut normalizer, SPS);
    assert_eq!(first, repeated);
    assert_eq!(normalizer.sps.bytes.capacity(), capacity);
    assert_eq!(SPS_REWRITES.get(), 1);
    eprintln!("T2551 retained {capacity} SPS bytes");
}

#[test]
fn t2551_cache_validates_exact_headers_and_trailing_bytes_per_connection() {
    SPS_REWRITES.set(0);
    let mut normalizer = Normalizer::default();
    let original = rewritten(&mut normalizer, SPS);
    let mut changed = SPS.to_vec();
    changed[3] = 0x27;
    let changed_output = rewritten(&mut normalizer, &changed);
    assert_eq!(changed_output[3], 0x27);
    assert_eq!(rewritten(&mut normalizer, &changed), changed_output);
    let without_trailing = changed.strip_suffix(&[0]).unwrap();
    assert_eq!(rewritten(&mut normalizer, without_trailing), changed_output);
    assert_eq!(SPS_REWRITES.get(), 3);
    assert!(normalizer.normalize(&[0, 0, 1, 0xa7]).is_err());
    assert_eq!(SPS_REWRITES.get(), 4);
    assert_eq!(rewritten(&mut normalizer, without_trailing), changed_output);
    assert_eq!(SPS_REWRITES.get(), 4);
    let mut next = Normalizer::default();
    assert_eq!(rewritten(&mut next, SPS), original);
    assert_eq!(SPS_REWRITES.get(), 5);
}

#[test]
fn t2618_a_changed_sps_does_not_allocate_the_picture_suffix() {
    let source = SPS.strip_suffix(&[0]).unwrap();
    let mut packet = [source, &[0, 0, 0, 1, 0x65]].concat();
    packet.resize(65_536, 0x80);
    let mut normalizer = Normalizer::default();
    assert!(normalizer.normalize(&packet).unwrap().picture);
    let (normalized, allocation) =
        crate::allocation_probe::measure(|| normalizer.normalize(&packet).unwrap());
    eprintln!("T2618 requested {} SPS bytes", allocation.requested_bytes);
    assert!(normalized.picture);
    assert!(
        allocation.requested_bytes <= MAX_SPS as u64,
        "T2618 SPS rewrite requested {} bytes for one borrowed picture",
        allocation.requested_bytes
    );
}

#[test]
fn t2618_multiple_changed_headers_keep_prefixes_and_picture_bytes() {
    let source = SPS.strip_suffix(&[0]).unwrap();
    let mut second = source.to_vec();
    second[3] = 0x27;
    let tail = [0, 0, 0, 1, 0x65, 0x80];
    let input = [source, &second, source, &tail].concat();
    let mut normalizer = Normalizer::default();
    let expected = [
        rewritten(&mut normalizer, source),
        rewritten(&mut normalizer, &second),
        rewritten(&mut normalizer, source),
        tail.to_vec(),
    ]
    .concat();
    let normalized = normalizer.normalize(&input).unwrap();
    assert!(matches!(
        normalized.bytes,
        AccessBytes::Whole(Cow::Owned(_))
    ));
    assert_eq!(flatten(&normalized.bytes), expected);
    assert!(normalized.picture);
}
