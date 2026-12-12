use super::*;
const SPS: &[u8] = include_bytes!("../../../../testdata/camera-color-sps.h264");

fn parse(packet: &[u8]) -> SeqParameterSet {
    SeqParameterSet::from_bits(RefNal::new(&packet[3..], &[], true).rbsp_bits()).unwrap()
}

#[test]
fn t1461_unspecified_fields_get_defaults_and_signalled_fields_survive() {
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
            let normalized = normalize(&packet).unwrap().bytes;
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
    let mut packet = SPS.to_vec();
    let suffix = [0, 0, 0, 1, 0x68, 1, 2, 3, 0, 0, 1, 0x65, 4, 5];
    packet.extend_from_slice(&suffix);
    let output = normalize(&packet).unwrap().bytes;
    assert!(output.ends_with(&suffix));
    assert_eq!(normalize(&output).unwrap().bytes, output);
    assert!(matches!(
        normalize(&suffix).unwrap().bytes,
        Cow::Borrowed(_)
    ));
    let defaults = parse(&normalize(SPS).unwrap().bytes)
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
    assert!(normalize(&vec![0; super::super::protocol::MAX_PACKET + 1]).is_err());
    assert!(sps(&vec![0x67; MAX_SPS + 1], &mut [0; MAX_SPS]).is_err());
    for length in 4..SPS.len() - 1 {
        assert!(normalize(&SPS[..length]).is_err());
    }
    for bit in 0..(SPS.len() * 8) {
        let mut packet = SPS.to_vec();
        packet[bit / 8] ^= 1 << (bit % 8);
        if let Ok(output) = normalize(&packet) {
            assert!(output.bytes.len() <= super::super::protocol::MAX_PACKET);
        }
    }
    let mut output = vec![0; super::super::protocol::MAX_PACKET];
    assert!(append(&mut output, &[1]).is_err());
    assert_eq!(output.len(), super::super::protocol::MAX_PACKET);
}

#[test]
fn t2338_sps_budget_and_rewrite_preserve_mixed_prefixes() {
    for prefix in [&[0, 0, 1][..], &[0, 0, 0, 1][..]] {
        let before = [0, 0, 1, 0x68, 0x80];
        let after = [prefix, &[0x65, 0x80, 0, 0, 1, 0x06, 0x80]].concat();
        // The fixture ends with a trailing zero. Remove it here so each
        // independently chosen prefix has an unambiguous length.
        let sps = SPS.strip_suffix(&[0]).unwrap();
        let packet = [&before[..], sps, &after].concat();
        let expected = [&before[..], &normalize(SPS).unwrap().bytes, &after].concat();
        assert_eq!(&*normalize(&packet).unwrap().bytes, expected);
        for size in [4095, 4096, 4097] {
            let mut packet = SPS.to_vec();
            packet.resize(3 + size, 0x7f);
            packet.extend_from_slice(&after);
            let result = normalize(&packet);
            let over = result
                .as_ref()
                .is_err_and(|e| e.to_string().contains("exceeds metadata budget"));
            assert_eq!(over, size > 4096, "prefix={prefix:?} size={size}");
        }
    }
}

#[test]
fn t2339_normalized_packets_borrow_unchanged_bytes_without_sps_staging() {
    let source = [SPS, &[0, 0, 0, 1, 0x65, 0x80]].concat();
    let (changed, rewrite) = crate::allocation_probe::measure(|| normalize(&source).unwrap());
    let (unchanged, reuse) =
        crate::allocation_probe::measure(|| normalize(&changed.bytes).unwrap());
    let picture = [0, 0, 0, 1, 0x65, 0x80];
    let (plain, borrowed) = crate::allocation_probe::measure(|| normalize(&picture).unwrap());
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
    assert!(!normalize(SPS).unwrap().picture);
    assert_eq!(changed.bytes, unchanged.bytes);
    assert_eq!(changed.bytes.as_ptr(), unchanged.bytes.as_ptr());
    assert_eq!(picture.as_ptr(), plain.bytes.as_ptr());
    assert_eq!((borrowed.allocations, borrowed.reallocations), (0, 0));
    assert_eq!((reuse.allocations, reuse.reallocations), (0, 0));
    assert_eq!(rewrite.allocations, reuse.allocations + 1);
    assert_eq!(rewrite.reallocations, reuse.reallocations);
}

#[test]
fn t2339_normalization_rejects_growth_past_packet_capacity() {
    let source = SPS.strip_suffix(&[0]).unwrap();
    let growth = normalize(source).unwrap().bytes.len() - source.len();
    assert!(growth > 0);
    let mut packet = [source, &[0, 0, 0, 1, 0x65]].concat();
    let limit = super::super::protocol::MAX_PACKET;
    packet.resize(limit - growth, 0x80);
    let output = normalize(&packet).unwrap();
    assert_eq!(output.bytes.len(), limit);
    assert!(output.picture);
    packet.push(0x80);
    assert!(normalize(&packet).is_err());
}
