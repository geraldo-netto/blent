//! Video identity and transport contracts, independent of encoders and native resources.
pub mod liveness;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Codec {
    H264,
    Hevc,
    Vp9,
    Av1,
}

impl Codec {
    pub const ALL: [Self; 4] = [Self::H264, Self::Hevc, Self::Vp9, Self::Av1];
    pub fn label(self) -> &'static str {
        match self {
            Self::H264 => "H.264",
            Self::Hevc => "HEVC",
            Self::Vp9 => "VP9",
            Self::Av1 => "AV1",
        }
    }

    /// Before automatic selection, or for an unlisted encoder, the default is H.264.
    pub fn from_encoder(name: &str) -> Self {
        crate::encoding::find(name).map_or(Self::H264, |encoder| encoder.codec)
    }

    pub fn from_wire_name(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|codec| codec.wire_name() == value)
    }

    pub fn wire_name(self) -> &'static str {
        match self {
            Self::H264 => "h264",
            Self::Hevc => "hevc",
            Self::Vp9 => "vp9",
            Self::Av1 => "av1",
        }
    }
    pub fn muxer(self) -> &'static str {
        match self {
            Self::Vp9 | Self::Av1 => "ivf",
            other => other.wire_name(),
        }
    }
    pub fn framed(self) -> bool {
        matches!(self, Self::Vp9 | Self::Av1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn t2230_only_catalogued_encoders_select_a_non_default_codec() {
        for name in ["auto", "unknown-hevc", "unlisted-265", "libx265"] {
            assert_eq!(Codec::from_encoder(name), Codec::H264, "{name}");
        }
        assert_eq!(Codec::from_encoder("hevc_vaapi"), Codec::Hevc);
        assert_eq!(Codec::from_encoder("h264_vaapi_baseline"), Codec::H264);
    }

    #[test]
    fn t670_codec_labels_preserve_the_public_names() {
        let labels: Vec<_> = Codec::ALL.into_iter().map(Codec::label).collect();
        assert_eq!(labels, ["H.264", "HEVC", "VP9", "AV1"]);
        let wire: Vec<_> = Codec::ALL.into_iter().map(Codec::wire_name).collect();
        assert_eq!(wire, ["h264", "hevc", "vp9", "av1"]);
        let muxers: Vec<_> = Codec::ALL.into_iter().map(Codec::muxer).collect();
        assert_eq!(muxers, ["h264", "hevc", "ivf", "ivf"]);
        let framed: Vec<_> = Codec::ALL.into_iter().map(Codec::framed).collect();
        assert_eq!(framed, [false, false, true, true]);
    }

    #[test]
    fn t670_vp9_encoder_aliases_keep_their_bitstream_identity() {
        for name in ["libvpx-vp9", "vp9_vaapi"] {
            assert_eq!(Codec::from_encoder(name), Codec::Vp9, "T670: {name}");
        }
        for name in ["", "libvpx", "vp9", "VP9_VAAPI", "vp9_vaapi\0"] {
            assert_eq!(
                Codec::from_encoder(name),
                Codec::H264,
                "T670: unknown {name:?}"
            );
        }
    }
}
