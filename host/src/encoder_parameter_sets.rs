//! Annex B parameter-set extraction for complete in-process access units.
use crate::annex_scan::{annex_b_offsets, nal_type, parameter_set_types};
use crate::media::Codec;
use crate::media_storage::MediaBytes as Bytes;

fn parameter_set_slot(header: u8, codec: Codec) -> Option<usize> {
    let kind = nal_type(codec, header)?;
    parameter_set_types(codec)
        .iter()
        .position(|&candidate| candidate == kind)
}

/// Collect the complete decoder configuration from an Annex B access unit.
/// Ignore AUD/SEI and slice NALs; never publish an incomplete parameter set.
pub(crate) fn extract_parameter_sets(au: &[u8], codec: Codec) -> Option<Bytes> {
    let mut starts = annex_b_offsets(au).peekable();
    let mut sets: [Option<&[u8]>; 3] = [None; 3];
    while let Some((start, header)) = starts.next() {
        let end = starts.peek().map_or(au.len(), |&(next, _)| next);
        if header + usize::from(codec == Codec::Hevc) >= end {
            continue;
        }
        let Some(slot) = parameter_set_slot(au[header], codec) else {
            continue;
        };
        sets[slot] = Some(&au[start..end]);
    }
    let count = parameter_set_types(codec).len();
    if count == 0 {
        return None;
    }
    let length: usize = sets[..count]
        .iter()
        .map(|set| set.map(<[u8]>::len))
        .sum::<Option<_>>()?;
    let mut config = Vec::with_capacity(length);
    for set in &sets[..count] {
        config.extend_from_slice((*set)?);
    }
    Some(Bytes::from(config))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn t028_extracts_hevc_vps_sps_pps() {
        let config = [
            0, 0, 0, 1, 64, 1, 42, 0, 0, 1, 66, 1, 43, 0, 0, 1, 68, 1, 44,
        ];
        let mut frame = config.to_vec();
        frame.extend_from_slice(&[0, 0, 1, 38, 1, 128]);
        assert_eq!(
            extract_parameter_sets(&frame, Codec::Hevc).as_deref(),
            Some(config.as_slice())
        );
    }

    #[test]
    fn t028_preserves_h264_parameter_sets() {
        let config = [0, 0, 1, 103, 42, 0, 0, 0, 1, 104, 43];
        let mut frame = config.to_vec();
        frame.extend_from_slice(&[0, 0, 1, 101, 128]);
        assert_eq!(
            extract_parameter_sets(&frame, Codec::H264).as_deref(),
            Some(config.as_slice())
        );
    }

    #[test]
    fn t2340_header_extraction_allocations_do_not_scale_with_slices() {
        for (codec, headers, slice) in [
            (Codec::H264, &[103u8, 104][..], 101),
            (Codec::Hevc, &[64u8, 66, 68][..], 38),
        ] {
            let config: Vec<_> = headers.iter().flat_map(|&h| [0, 0, 1, h, 1, 42]).collect();
            for complete in [true, false] {
                let mut frame = config[if complete { 0 } else { 6 }..].to_vec();
                for _ in 0..1024 {
                    frame.extend_from_slice(&[0, 0, 1, slice, 1, 128]);
                }
                let (output, counts) =
                    crate::allocation_probe::measure(|| extract_parameter_sets(&frame, codec));
                assert_eq!(output.as_deref(), complete.then_some(config.as_slice()));
                assert_eq!(counts.reallocations, 0);
                assert!(counts.allocations <= if complete { 2 } else { 0 });
                assert!(counts.requested_bytes <= 128);
            }
        }
    }
}
