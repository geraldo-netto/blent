use blent_config::video::Codec;

// The CLI path assembles pictures. Native worker output already has packet
// boundaries, so its parent scans keyframes for configuration. Camera color
// normalization also uses the shared scanner.
//
// HEVC types are from H.265 Table 7-1. IRAP covers every type a decoder may
// start from, not only IDR: a stream may open on a CRA.
pub const HEVC_NAL_VCL_MAX: u8 = 31;
pub const HEVC_NAL_IRAP_MIN: u8 = 16;
pub const HEVC_NAL_IRAP_MAX: u8 = 23;
pub const HEVC_NAL_VPS: u8 = 32;
pub const HEVC_NAL_SPS: u8 = 33;
pub const HEVC_NAL_PPS: u8 = 34;
pub const HEVC_NAL_AUD: u8 = 35;
pub const HEVC_NAL_PREFIX_SEI: u8 = 39;

pub const NAL_TYPE_NON_IDR: u8 = 1;
pub const NAL_TYPE_IDR: u8 = 5;
pub const NAL_TYPE_SEI: u8 = 6;
pub const NAL_TYPE_AUD: u8 = 9;
pub const NAL_TYPE_SPS: u8 = 7;
pub const NAL_TYPE_PPS: u8 = 8;

/// Decode only the NAL type. Callers apply their own forbidden-bit policy.
pub fn nal_type(codec: Codec, header: u8) -> Option<u8> {
    match codec {
        Codec::H264 => Some(header & 0x1f),
        Codec::Hevc => Some((header >> 1) & 0x3f),
        Codec::Vp9 | Codec::Av1 => None,
    }
}

/// Decoder-configuration order used by both Annex B encoder paths.
pub fn parameter_set_types(codec: Codec) -> &'static [u8] {
    match codec {
        Codec::H264 => &[NAL_TYPE_SPS, NAL_TYPE_PPS],
        Codec::Hevc => &[HEVC_NAL_VPS, HEVC_NAL_SPS, HEVC_NAL_PPS],
        Codec::Vp9 | Codec::Av1 => &[],
    }
}

pub fn valid_h264_picture_header(header: u8) -> bool {
    header & 0x80 == 0
        && matches!(
            nal_type(Codec::H264, header),
            Some(NAL_TYPE_NON_IDR..=NAL_TYPE_IDR)
        )
}

/// Length of the Annex B prefix at the beginning of a slice.
pub fn annex_b_prefix_len(data: &[u8]) -> Option<usize> {
    if data.starts_with(&[0, 0, 0, 1]) {
        Some(4)
    } else if data.starts_with(&[0, 0, 1]) {
        Some(3)
    } else {
        None
    }
}

/// Start-code and NAL-header offsets, including an incomplete trailing prefix.
pub fn annex_b_starts(data: &[u8]) -> Vec<(usize, usize)> {
    annex_b_offsets(data).collect()
}

/// Allocation-free scanner; offsets include a prefix whose header is incomplete.
pub fn annex_b_offsets(data: &[u8]) -> impl Iterator<Item = (usize, usize)> + '_ {
    let mut offset = 0;
    std::iter::from_fn(move || {
        let start = offset;
        while data.len() - offset >= 3 {
            if let Some(length) = annex_b_prefix_len(&data[offset..]) {
                let prefix = offset;
                offset += length;
                return Some((prefix, offset));
            }
            offset += 1;
            // Keep short slices and densely packed headers on the scalar path.
            if offset - start == 2 && data.len() - offset >= 32 {
                return distant_prefix(data, &mut offset);
            }
        }
        None
    })
}

#[inline(never)]
fn distant_prefix(data: &[u8], offset: &mut usize) -> Option<(usize, usize)> {
    static FINDER: std::sync::LazyLock<memchr::memmem::Finder<'static>> =
        std::sync::LazyLock::new(|| memchr::memmem::Finder::new(&[0, 0, 1]));
    let rest = &data[*offset..];
    let Some(i) = FINDER.find(rest) else {
        *offset = data.len();
        return None;
    };
    let start = *offset + i - usize::from(i != 0 && rest[i - 1] == 0);
    *offset += i + 3;
    Some((start, *offset))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn reference(data: &[u8]) -> Vec<(usize, usize)> {
        let mut result = Vec::new();
        let mut at = 0;
        while at < data.len() {
            if let Some(n) = annex_b_prefix_len(&data[at..]) {
                result.push((at, at + n));
                at += n;
            } else {
                at += 1;
            }
        }
        result
    }

    #[test]
    fn t2515_hybrid_search_preserves_scalar_offsets_and_truncated_prefixes() {
        for size in 0..=9 {
            for mut code in 0..3usize.pow(size) {
                let mut data = vec![5; 35];
                for _ in 0..size {
                    data.push((code % 3) as u8);
                    code /= 3;
                }
                for bytes in [&data[..], &data[35..]] {
                    assert!(annex_b_offsets(bytes).eq(reference(bytes)));
                }
            }
        }
        for pad in 0..=128 {
            let mut data = vec![0; pad];
            data.extend([1, 0x65, 0, 0, 1, 0, 0, 0, 1]);
            assert_eq!(annex_b_starts(&data), reference(&data));
        }
    }

    #[test]
    fn t2174_header_types_preserve_each_codec_and_camera_admission() {
        for header in u8::MIN..=u8::MAX {
            assert_eq!(nal_type(Codec::H264, header), Some(header % 32));
            assert_eq!(nal_type(Codec::Hevc, header), Some(header / 2 % 64));
            assert_eq!(
                valid_h264_picture_header(header),
                matches!(header & 0x9f, 1..=5)
            );
        }
        for codec in [Codec::Vp9, Codec::Av1] {
            assert_eq!(nal_type(codec, 0), None);
            assert!(parameter_set_types(codec).is_empty());
        }
    }
}
