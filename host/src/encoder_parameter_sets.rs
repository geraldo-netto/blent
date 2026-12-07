//! Annex B parameter-set extraction for complete in-process access units.
use crate::annex_scan::annex_b_starts;
use crate::media::Codec;
use crate::media_storage::MediaBytes as Bytes;

fn parameter_set_slot(header: u8, codec: Codec) -> Option<usize> {
    let (kind, types): (u8, &[u8]) = match codec {
        Codec::H264 => (header & 0x1f, &[7, 8]),
        Codec::Vp9 | Codec::Av1 => return None,
        Codec::Hevc => ((header >> 1) & 0x3f, &[32, 33, 34]),
    };
    types.iter().position(|&candidate| candidate == kind)
}

/// Collect the complete decoder configuration from an Annex B access unit.
/// Ignore AUD/SEI and slice NALs; never publish an incomplete parameter set.
pub(crate) fn extract_parameter_sets(au: &[u8], codec: Codec) -> Option<Bytes> {
    let starts = annex_b_starts(au);
    let mut sets: [Option<&[u8]>; 3] = [None; 3];
    for (n, &(start, header)) in starts.iter().enumerate() {
        let end = starts.get(n + 1).map_or(au.len(), |&(next, _)| next);
        if header + usize::from(codec == Codec::Hevc) >= end {
            continue;
        }
        let Some(slot) = parameter_set_slot(au[header], codec) else {
            continue;
        };
        sets[slot] = Some(&au[start..end]);
    }
    let count = if codec == Codec::Hevc { 3 } else { 2 };
    let mut config = Vec::new();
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
}
