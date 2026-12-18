//! Assemble complete encoder packets using shared Annex B NAL scanning.
use crate::annex_scan::{
    self, HEVC_NAL_AUD, HEVC_NAL_IRAP_MAX, HEVC_NAL_IRAP_MIN, HEVC_NAL_PPS, HEVC_NAL_PREFIX_SEI,
    HEVC_NAL_SPS, HEVC_NAL_VCL_MAX, HEVC_NAL_VPS, NAL_TYPE_AUD, NAL_TYPE_IDR, NAL_TYPE_NON_IDR,
    NAL_TYPE_PPS, NAL_TYPE_SEI, NAL_TYPE_SPS,
};
use crate::media::{Codec, EncoderGeneration, VideoPacket};
use crate::media_storage::MediaBytes as Bytes;
use crate::video_queue::{MAX_CONFIG_BYTES, MAX_FRAME_BYTES};
use anyhow::{ensure, Result};
// Instrument explicit copies without changing the production hot path.
macro_rules! copied {
    ($bytes:expr) => {
        #[cfg(test)]
        crate::allocation_probe::copied($bytes);
    };
}

#[path = "annex_b_key.rs"]
mod key;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum NalKind {
    Sps,
    Pps,
    Prefix,
    Vcl,
    Other,
}

pub(crate) struct AnnexBPacketizer {
    pending_access_unit: Vec<u8>,
    pending_has_vcl: bool,
    pending_has_idr: bool,
    config: std::sync::OnceLock<Bytes>,
    parameter_sets: [Vec<u8>; 3],
    sequences: crate::latency::LatencyTracker,
    generation: EncoderGeneration,
    codec: Codec,
}

impl AnnexBPacketizer {
    pub(crate) fn new(codec: Codec, sequences: crate::latency::LatencyTracker) -> Self {
        assert!(!codec.framed(), "Framed codecs do not use Annex B");
        Self {
            pending_access_unit: Vec::new(),
            pending_has_vcl: false,
            pending_has_idr: false,
            config: Default::default(),
            parameter_sets: Default::default(),
            sequences,
            generation: EncoderGeneration::new(),
            codec,
        }
    }

    /// T448: libavcodec supplied a complete encoded packet, whose size and
    /// checksum the stock tee muxer preserved. Do not wait for the next picture.
    pub(crate) fn complete_packet(&mut self, input: &mut Vec<u8>) -> Result<Option<VideoPacket>> {
        ensure!(
            input.len() <= MAX_FRAME_BYTES,
            "Encoded packet exceeds limit"
        );
        ensure!(
            crate::annex_scan::annex_b_prefix_len(input).is_some(),
            "Expected Annex B packet"
        );
        #[cfg(test)]
        crate::allocation_probe::scanned(input.len());
        let mut out = None;
        if !self.try_key_packet(input)? && self.assemble(input, &mut out)? {
            self.pending_access_unit = std::mem::take(input);
            self.pending_has_vcl = true;
        }
        // Configuration/prefix-only AVPackets may precede the picture. Keep
        // their bounded metadata until its VCL arrives.
        if self.pending_has_vcl {
            self.emit_pending_access_unit(&mut out)?;
        }
        Ok(out)
    }

    /// Defer copying an ordinary picture until a NAL actually requires
    /// assembly. Return true only if the entire backing can move unchanged.
    fn assemble(&mut self, input: &Vec<u8>, out: &mut Option<VideoPacket>) -> Result<bool> {
        let mut direct = input.capacity() == input.len() && self.pending_access_unit.is_empty();
        let mut starts = annex_scan::annex_b_offsets(input).peekable();
        while let Some((start, header)) = starts.next() {
            let end = starts.peek().map_or(input.len(), |&(next, _)| next);
            ensure!(header < end, "Empty encoded NAL");
            let nal = &input[start..end];
            let offset = header - start;
            if direct && self.ordinary_slice(nal, offset, start == 0) {
                continue;
            }
            if direct || start == 0 {
                self.materialize_prefix(input, start)?;
                direct = false;
            }
            self.process_nal(nal, offset, out)?;
        }
        Ok(direct)
    }

    fn ordinary_slice(&self, nal: &[u8], offset: usize, first: bool) -> bool {
        let kind = annex_scan::nal_type(self.codec, nal[offset]).expect("Annex B codec");
        self.classify_nal(kind) == (NalKind::Vcl, false)
            && (first || self.picture_start(nal, offset) == Some(false))
    }

    fn materialize_prefix(&mut self, input: &[u8], start: usize) -> Result<()> {
        self.reserve_packet(input.len());
        if start != 0 {
            self.extend_pending(&input[..start])?;
            self.pending_has_vcl = true;
        }
        Ok(())
    }

    fn reserve_packet(&mut self, input: usize) {
        // Reserve the framed input once; ordinary keyframes already carry their
        // parameter sets. Missing headers still grow through bounded append.
        let extra = input.min(MAX_FRAME_BYTES - self.pending_access_unit.len());
        self.pending_access_unit.reserve_exact(extra);
    }

    fn emit_pending_access_unit(&mut self, out: &mut Option<VideoPacket>) -> Result<()> {
        ensure!(out.is_none(), "Multiple pictures in one encoded packet");
        *out = self.take_pending_access_unit();
        Ok(())
    }

    pub(crate) fn codec_config(&self) -> Option<Bytes> {
        let count = annex_scan::parameter_set_types(self.codec).len();
        let sets = &self.parameter_sets[..count];
        if sets.iter().any(Vec::is_empty) {
            return None;
        }
        let config = self.config.get_or_init(|| {
            let config = sets.concat();
            copied!(config.len());
            config.into()
        });
        Some(config.clone())
    }

    fn classify_nal(&self, kind: u8) -> (NalKind, bool) {
        match self.codec {
            Codec::H264 => Self::classify_h264(kind),
            Codec::Vp9 | Codec::Av1 => unreachable!("Framed codecs use IVF"),
            Codec::Hevc => Self::classify_hevc(kind),
        }
    }

    fn classify_h264(kind: u8) -> (NalKind, bool) {
        let class = match kind {
            NAL_TYPE_SPS => NalKind::Sps,
            NAL_TYPE_PPS => NalKind::Pps,
            NAL_TYPE_AUD | NAL_TYPE_SEI => NalKind::Prefix,
            NAL_TYPE_NON_IDR..=NAL_TYPE_IDR => NalKind::Vcl,
            _ => NalKind::Other,
        };
        (class, kind == NAL_TYPE_IDR)
    }

    fn classify_hevc(kind: u8) -> (NalKind, bool) {
        let class = match kind {
            HEVC_NAL_VPS | HEVC_NAL_SPS => NalKind::Sps,
            HEVC_NAL_PPS => NalKind::Pps,
            HEVC_NAL_AUD | HEVC_NAL_PREFIX_SEI => NalKind::Prefix,
            0..=HEVC_NAL_VCL_MAX => NalKind::Vcl,
            _ => NalKind::Other,
        };
        // Every IRAP picture, including CRA, is a valid decoder join point.
        (
            class,
            (HEVC_NAL_IRAP_MIN..=HEVC_NAL_IRAP_MAX).contains(&kind),
        )
    }

    fn process_nal(
        &mut self,
        nal: &[u8],
        header_offset: usize,
        out: &mut Option<VideoPacket>,
    ) -> Result<()> {
        let kind = annex_scan::nal_type(self.codec, nal[header_offset]).expect("Annex B codec");
        match self.classify_nal(kind) {
            (NalKind::Sps | NalKind::Pps, _) => {
                self.remember_parameter_set(&nal[header_offset..], kind, out)
            }
            (NalKind::Prefix, _) => {
                if self.pending_has_vcl {
                    self.emit_pending_access_unit(out)?;
                }
                self.extend_pending(nal)
            }
            (NalKind::Vcl, is_key) => self.append_picture_slice(nal, header_offset, is_key, out),
            (NalKind::Other, _) => self.extend_pending(nal),
        }
    }

    fn remember_parameter_set(
        &mut self,
        payload: &[u8],
        nal_type: u8,
        out: &mut Option<VideoPacket>,
    ) -> Result<()> {
        // Flush with the original configuration before replacing it.
        if self.pending_has_vcl {
            self.emit_pending_access_unit(out)?;
        }
        self.update_parameter_set(payload, nal_type)
    }

    fn update_parameter_set(&mut self, payload: &[u8], nal_type: u8) -> Result<()> {
        let slot = annex_scan::parameter_set_types(self.codec)
            .iter()
            .position(|&kind| kind == nal_type)
            .expect("classified parameter set");
        let previous = &self.parameter_sets[slot];
        if previous.get(4..) == Some(payload) {
            return Ok(());
        }
        let total = self.parameter_sets.iter().map(Vec::len).sum::<usize>() - previous.len()
            + 4
            + payload.len();
        ensure!(
            total <= MAX_CONFIG_BYTES,
            "Annex B codec configuration exceeds the wire limit"
        );
        let mut set = Vec::with_capacity(4 + payload.len());
        set.extend_from_slice(&[0, 0, 0, 1]);
        set.extend_from_slice(payload);
        copied!(set.len());
        self.parameter_sets[slot] = set;
        self.config.take();
        Ok(())
    }

    fn extend_pending(&mut self, data: &[u8]) -> Result<()> {
        ensure!(
            data.len() <= MAX_FRAME_BYTES - self.pending_access_unit.len(),
            "Annex B access unit exceeds the wire limit"
        );
        reserve_bounded(&mut self.pending_access_unit, data.len(), MAX_FRAME_BYTES);
        copied!(data.len());
        self.pending_access_unit.extend_from_slice(data);
        Ok(())
    }

    fn prepend_configuration(&mut self) -> Result<()> {
        let Some(config) = self.codec_config() else {
            return Ok(());
        };
        let length = config.len() + self.pending_access_unit.len();
        ensure!(
            length <= MAX_FRAME_BYTES,
            "Annex B keyframe configuration exceeds the wire limit"
        );
        let previous = self.pending_access_unit.len();
        self.pending_access_unit.resize(length, 0);
        self.pending_access_unit
            .copy_within(..previous, config.len());
        self.pending_access_unit[..config.len()].copy_from_slice(&config);
        copied!(length);
        Ok(())
    }

    fn append_picture_slice(
        &mut self,
        nal: &[u8],
        header_offset: usize,
        is_key: bool,
        out: &mut Option<VideoPacket>,
    ) -> Result<()> {
        if self.pending_has_vcl && self.picture_start(nal, header_offset) == Some(true) {
            self.emit_pending_access_unit(out)?;
        }
        // Insert headers before the first key slice, avoiding a second copy
        // of the large picture on emission. Existing prefix metadata stays after
        // the headers, exactly as with the previous final coalescing copy.
        if is_key && !self.pending_has_idr {
            self.prepend_configuration()?;
        }
        self.pending_has_idr |= is_key;
        self.extend_pending(nal)?;
        self.pending_has_vcl = true;
        Ok(())
    }

    /// Is this slice the first of a new picture?
    ///
    /// H.264 answers with `first_mb_in_slice == 0`, which needs the
    /// exp-Golomb reader. HEVC puts `first_slice_segment_in_pic_flag` in the
    /// very first bit after its two-byte header, so it is just a bit test.
    fn picture_start(&self, nal: &[u8], header_offset: usize) -> Option<bool> {
        match self.codec {
            Codec::H264 => Self::first_mb_in_slice(nal, header_offset).map(|mb| mb == 0),
            Codec::Vp9 | Codec::Av1 => unreachable!("Framed codecs use IVF"),
            Codec::Hevc => nal.get(header_offset + 2).map(|b| b & 0x80 != 0),
        }
    }

    fn take_pending_access_unit(&mut self) -> Option<VideoPacket> {
        if !self.pending_has_vcl || self.pending_access_unit.is_empty() {
            self.pending_access_unit.clear();
            self.pending_has_vcl = false;
            self.pending_has_idr = false;
            return None;
        }

        let was_idr = self.pending_has_idr;
        self.pending_has_vcl = false;
        self.pending_has_idr = false;

        let au_data = std::mem::take(&mut self.pending_access_unit);

        let data = Bytes::from(au_data);
        let seq = self.sequences.next_sequence();
        Some(VideoPacket {
            data,
            is_idr: was_idr,
            seq,
            codec_config: self.codec_config(),
            generation: self.generation.active.clone(),
        })
    }

    fn first_mb_in_slice(nal: &[u8], header_offset: usize) -> Option<u32> {
        let payload = nal.get(header_offset + 1..)?;
        ExpGolombReader::new(payload).read_ue()
    }
}

/// Explicit growth cap avoids Vec's doubling past the assembly limits.
fn reserve_bounded(data: &mut Vec<u8>, extra: usize, limit: usize) {
    let needed = data.len() + extra;
    assert!(needed <= limit);
    if data.capacity() < needed {
        // Modest aligned headroom avoids doubling a large first slice just
        // for a short continuation NAL. Still grow geometrically when needed.
        let alignment = if needed >= 65536 { 4096 } else { 64 };
        let capacity = needed
            .max(data.capacity().saturating_mul(2))
            .next_multiple_of(alignment)
            .min(limit);
        data.reserve_exact(capacity - data.len());
    }
}

struct ExpGolombReader<'a> {
    data: &'a [u8],
    byte: usize,
    bit: u8,
}

impl<'a> ExpGolombReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            byte: 0,
            bit: 0,
        }
    }

    fn read_ue(mut self) -> Option<u32> {
        let mut leading_zero_bits = 0u32;
        while self.read_bit()? == 0 {
            leading_zero_bits += 1;
            if leading_zero_bits > 31 {
                return None;
            }
        }

        let mut value = 1u32.checked_shl(leading_zero_bits)?;
        for shift in (0..leading_zero_bits).rev() {
            value |= (self.read_bit()? as u32) << shift;
        }
        Some(value - 1)
    }

    fn read_bit(&mut self) -> Option<u8> {
        let byte = *self.data.get(self.byte)?;
        let value = (byte >> (7 - self.bit)) & 1;
        self.bit += 1;
        if self.bit == 8 {
            self.bit = 0;
            self.byte += 1;
        }
        Some(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::framed_annex_b::tests::{collect, stream};
    #[test]
    fn t713_portable_packetizer_survives_every_encoder_feature() {
        assert!(Bytes::new().is_empty());
        assert!(Bytes::default().is_empty());
        let frame = nal(NAL_TYPE_IDR, &[0x80, 0x11]);
        let mut packetizer = AnnexBPacketizer::new(Codec::H264, Default::default());
        assert!(packetizer.complete_packet(&mut Vec::new()).is_err());
        let (packets, counts) = crate::allocation_probe::measure(|| {
            packetizer.complete_packet(&mut frame.clone()).unwrap()
        });
        assert_eq!(packets.unwrap().data.as_ref(), frame);
        assert_eq!(counts.scanner_input_bytes, frame.len() as u64);
    }

    #[test]
    fn t080_complete_picture_releases_its_slices_without_a_successor() {
        for (codec, first, continuation, next) in [
            (
                Codec::H264,
                nal(NAL_TYPE_IDR, &[0x80, 0x11]),
                nal(NAL_TYPE_IDR, &[0x40, 0x22]),
                nal(NAL_TYPE_NON_IDR, &[0x80, 0x33]),
            ),
            (
                Codec::Hevc,
                hevc_slice(19, true),
                hevc_slice(19, false),
                hevc_slice(1, true),
            ),
        ] {
            let mut p = AnnexBPacketizer::new(codec, Default::default());
            let picture = [first, continuation].concat();
            let out = p.complete_packet(&mut picture.clone()).unwrap();
            let out = out.expect("additional slices belong to the same picture");
            assert_eq!(out.data.as_ref(), picture);
            assert_eq!(out.seq, 0);
            let last = p.complete_packet(&mut next.clone()).unwrap().unwrap();
            assert_eq!(last.data.as_ref(), next);
            assert_eq!(last.seq, 1);
        }
    }
    #[test]
    fn t2341_changed_headers_build_one_ordered_configuration_at_publication() {
        for (codec, mut sets) in [
            (Codec::H264, vec![nal(7, &[1]), nal(8, &[2])]),
            (
                Codec::Hevc,
                vec![hevc_nal(32, &[1]), hevc_nal(33, &[2]), hevc_nal(34, &[3])],
            ),
        ] {
            let mut parser = AnnexBPacketizer::new(codec, Default::default());
            for revision in 0..4 {
                for set in &mut sets {
                    *set.last_mut().unwrap() = revision + 1;
                }
                let expected = sets.concat();
                let ((), before) = crate::allocation_probe::measure(|| {
                    for set in sets.iter_mut().rev() {
                        assert!(parser.complete_packet(set).unwrap().is_none());
                    }
                });
                assert_eq!(before.explicit_copy_bytes, expected.len() as u64);
                assert!(before.allocations <= sets.len() as u64 + 1);
                let (published, first) =
                    crate::allocation_probe::measure(|| parser.codec_config().unwrap());
                assert_eq!(&published[..], &expected);
                assert_eq!(first.explicit_copy_bytes, expected.len() as u64);
                let (repeat, next) =
                    crate::allocation_probe::measure(|| parser.codec_config().unwrap());
                assert_eq!(published, repeat);
                assert_eq!(next.allocations + next.explicit_copy_bytes, 0);
            }
        }
    }

    #[test]
    fn t079_parameter_sets_replace_without_growing_or_resending() {
        for (codec, mut sets) in [
            (
                Codec::H264,
                vec![
                    nal(NAL_TYPE_SPS, &[0x64, 0, 0x80]),
                    nal(NAL_TYPE_PPS, &[0x80]),
                ],
            ),
            (
                Codec::Hevc,
                vec![
                    hevc_nal(HEVC_NAL_VPS, &[0x80]),
                    hevc_nal(HEVC_NAL_SPS, &[0x80]),
                    hevc_nal(HEVC_NAL_PPS, &[0x80]),
                ],
            ),
        ] {
            let mut packetizer = AnnexBPacketizer::new(codec, Default::default());
            for set in &mut sets {
                assert!(packetizer.complete_packet(set).unwrap().is_none());
            }
            let initial = packetizer.codec_config().unwrap();
            for _ in 0..1000 {
                for set in &mut sets {
                    assert!(packetizer.complete_packet(set).unwrap().is_none());
                }
                assert_eq!(
                    packetizer.codec_config().as_ref(),
                    Some(&initial),
                    "unchanged sets must not resend config"
                );
            }
            *sets[0].last_mut().unwrap() = 0x81;
            assert!(packetizer.complete_packet(&mut sets[0]).unwrap().is_none());
            assert_eq!(packetizer.codec_config().unwrap().as_ref(), sets.concat());
            assert_eq!(packetizer.codec_config().unwrap().len(), initial.len());
        }
    }
    fn nal(nal_type: u8, payload: &[u8]) -> Vec<u8> {
        let mut data = vec![0, 0, 0, 1, nal_type];
        data.extend_from_slice(payload);
        data
    }
    /// HEVC NAL: two-byte header, type in bits 1..6 of the first byte.
    fn hevc_nal(nal_type: u8, payload: &[u8]) -> Vec<u8> {
        let mut data = vec![0, 0, 0, 1, nal_type << 1, 1];
        data.extend_from_slice(payload);
        data
    }
    /// A slice NAL whose first payload bit is `first_slice_segment_in_pic_flag`.
    fn hevc_slice(nal_type: u8, first_in_pic: bool) -> Vec<u8> {
        hevc_nal(nal_type, &[if first_in_pic { 0x80 } else { 0x00 }, 0x00])
    }
    #[test]
    fn hevc_parameter_sets_and_keyframes_are_recognised() {
        let mut incomplete = AnnexBPacketizer::new(Codec::Hevc, Default::default());
        for kind in [HEVC_NAL_VPS, HEVC_NAL_SPS] {
            assert!(incomplete
                .complete_packet(&mut hevc_nal(kind, &[1, 2]))
                .unwrap()
                .is_none());
        }
        assert!(
            incomplete.codec_config().is_none(),
            "config is not complete without a PPS"
        );

        let mut p = AnnexBPacketizer::new(Codec::Hevc, Default::default());
        let mut data = Vec::new();
        // VPS, SPS and PPS all belong to the decoder configuration.
        data.extend_from_slice(&hevc_nal(HEVC_NAL_VPS, &[1, 2]));
        data.extend_from_slice(&hevc_nal(HEVC_NAL_SPS, &[3, 4]));
        data.extend_from_slice(&hevc_nal(HEVC_NAL_PPS, &[5, 6]));
        data.extend_from_slice(&hevc_slice(19, true)); // IDR_W_RADL
        let out = p.complete_packet(&mut data).unwrap();
        assert!(p.codec_config().is_some(), "VPS+SPS+PPS should complete it");
        assert!(
            out.unwrap().is_idr,
            "IDR_W_RADL must be marked as a keyframe"
        );
    }
    #[test]
    fn hevc_cra_counts_as_a_join_point() {
        // A decoder may start at any IRAP picture, not only an IDR. Treating
        // CRA as an ordinary frame would leave a joining client waiting for a
        // keyframe the encoder never sends.
        let mut p = AnnexBPacketizer::new(Codec::Hevc, Default::default());
        let out = p.complete_packet(&mut hevc_slice(21, true)).unwrap(); // CRA_NUT
        assert!(out.unwrap().is_idr, "CRA is a valid random access point");
    }
    #[test]
    fn hevc_splits_pictures_on_the_first_slice_flag() {
        let mut p = AnnexBPacketizer::new(Codec::Hevc, Default::default());
        let mut data = Vec::new();
        data.extend_from_slice(&hevc_slice(1, true)); // picture 1 starts
        data.extend_from_slice(&hevc_slice(1, false)); // ...continues
        let next = hevc_slice(1, true);
        let first = p.complete_packet(&mut data.clone()).unwrap().unwrap();
        let second = p.complete_packet(&mut next.clone()).unwrap().unwrap();
        assert_eq!(first.data.as_ref(), data);
        assert_eq!(second.data.as_ref(), next);
        assert_eq!(second.seq, first.seq + 1);
        assert!(p.complete_packet(&mut [data, next].concat()).is_err());
    }
    #[tokio::test]
    async fn packetizer_handles_start_code_split_across_reads() {
        let frame = nal(NAL_TYPE_IDR, &[0x80]);
        let wire = stream(Codec::H264, std::slice::from_ref(&frame));
        let out = collect(Codec::H264, &wire, 2).await.unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].data.as_ref(), frame);
    }
    #[tokio::test]
    async fn packetizer_splits_multiple_access_units_in_one_buffer() {
        let first = [nal(NAL_TYPE_AUD, &[0x10]), nal(NAL_TYPE_IDR, &[0x80])].concat();
        let second = [nal(NAL_TYPE_AUD, &[0x10]), nal(NAL_TYPE_NON_IDR, &[0x80])].concat();
        let pictures = [first, second];
        let wire = stream(Codec::H264, &pictures);
        let out = collect(Codec::H264, &wire, wire.len()).await.unwrap();
        assert_eq!(out.len(), 2);
        for (frame, expected) in out.iter().zip(pictures) {
            assert_eq!(frame.data.as_ref(), expected);
        }
    }
    #[test]
    fn packetizer_prepends_sps_pps_to_idr() {
        let mut packetizer = AnnexBPacketizer::new(Codec::H264, Default::default());
        let mut data = nal(NAL_TYPE_SPS, &[0x64, 0x00]);
        data.extend_from_slice(&nal(NAL_TYPE_PPS, &[0xac]));
        assert!(packetizer.complete_packet(&mut data).unwrap().is_none());
        let config = packetizer.codec_config().expect("codec config");
        assert_eq!(
            &config[..],
            &[
                0,
                0,
                0,
                1,
                NAL_TYPE_SPS,
                0x64,
                0x00,
                0,
                0,
                0,
                1,
                NAL_TYPE_PPS,
                0xac
            ]
        );

        let out = packetizer
            .complete_packet(&mut nal(NAL_TYPE_IDR, &[0x80]))
            .unwrap();
        // IDR frame should now have SPS+PPS prepended
        assert_eq!(
            &out.unwrap().data[..],
            &[
                // SPS
                0,
                0,
                0,
                1,
                NAL_TYPE_SPS,
                0x64,
                0x00,
                // PPS
                0,
                0,
                0,
                1,
                NAL_TYPE_PPS,
                0xac,
                // IDR
                0,
                0,
                0,
                1,
                NAL_TYPE_IDR,
                0x80
            ]
        );
    }
    #[test]
    fn t2603_complete_key_rewrite_allocates_final_capacity_once() {
        let mut reader = AnnexBPacketizer::new(Codec::H264, Default::default());
        let sps = nal(NAL_TYPE_SPS, &[0x42, 0x11]);
        let pps = nal(NAL_TYPE_PPS, &[0x38, 0x22]);
        let mut parameter_sets = [sps.clone(), pps.clone()].concat();
        assert!(reader
            .complete_packet(&mut parameter_sets)
            .unwrap()
            .is_none());
        let config = reader.codec_config().unwrap();
        let prefix = nal(NAL_TYPE_SEI, &vec![0x55; 256 * 1024]);
        let first = nal(NAL_TYPE_IDR, &[0x80, 0x41]);
        let continuation = nal(NAL_TYPE_IDR, &[0x40, 0x61]);
        let mut input = [prefix.clone(), first.clone(), continuation.clone()].concat();
        let expected = [sps, pps, prefix, first, continuation].concat();
        let (packet, measured) =
            crate::allocation_probe::measure(|| reader.complete_packet(&mut input));
        let packet = packet.unwrap().unwrap();
        assert!(packet.is_idr);
        assert_eq!(packet.seq, 0);
        assert_eq!(packet.codec_config.as_ref(), Some(&config));
        assert_eq!(packet.data.as_ref(), expected);
        assert_eq!(
            (measured.reallocations, measured.explicit_copy_bytes),
            (0, expected.len() as u64)
        );
    }

    #[test]
    fn t2603_rewrite_keeps_exact_bytes_above_the_span_limit() {
        let mut reader = AnnexBPacketizer::new(Codec::Hevc, Default::default());
        let headers = [hevc_nal(32, &[1]), hevc_nal(33, &[2]), hevc_nal(34, &[3])].concat();
        assert!(reader
            .complete_packet(&mut headers.clone())
            .unwrap()
            .is_none());
        let retained = reader.codec_config().unwrap();
        for prefixes in [15, 16, 40] {
            let prefix = hevc_nal(39, &[0x51]).repeat(prefixes);
            let slice = hevc_slice(19, true);
            let mut input = [prefix.clone(), slice.clone()].concat();
            let packet = reader.complete_packet(&mut input).unwrap().unwrap();
            assert_eq!(
                packet.data.as_ref(),
                [headers.clone(), prefix, slice].concat()
            );
            assert_eq!(packet.codec_config.as_ref(), Some(&retained));
        }
        assert_eq!(retained.as_ref(), headers);
    }

    #[test]
    fn t2603_rewrite_validates_a_prefix_and_joined_size_before_publication() {
        let mut reader = AnnexBPacketizer::new(Codec::H264, Default::default());
        let headers = [nal(NAL_TYPE_SPS, &[0x42]), nal(NAL_TYPE_PPS, &[0x38])].concat();
        assert!(reader
            .complete_packet(&mut headers.clone())
            .unwrap()
            .is_none());
        let slice = nal(NAL_TYPE_IDR, &[0x80]);
        let mut input = [slice.clone(), vec![0, 0, 1, 0, 0, 1]].concat();
        assert!(reader.complete_packet(&mut input).is_err());

        let mut reader = AnnexBPacketizer::new(Codec::H264, Default::default());
        assert!(reader
            .complete_packet(&mut headers.clone())
            .unwrap()
            .is_none());
        let mut input = slice;
        input.resize(MAX_FRAME_BYTES, 0x55);
        let error = reader.complete_packet(&mut input).err().unwrap();
        assert!(error.to_string().contains("wire limit"));
    }

    fn verify_original_key_backing(codec: Codec, sets: Vec<u8>, picture: Vec<u8>) {
        let expected = [sets.clone(), picture].concat();
        let mut input = expected.clone().into_boxed_slice().into_vec();
        let pointer = input.as_ptr();
        let mut reader = AnnexBPacketizer::new(codec, Default::default());
        let (packet, measured) =
            crate::allocation_probe::measure(|| reader.complete_packet(&mut input));
        let packet = packet.unwrap().unwrap();
        assert!(packet.is_idr);
        assert_eq!(packet.seq, 0);
        assert_eq!(packet.data.as_ref(), expected);
        assert_eq!(packet.codec_config.as_ref().unwrap().as_ref(), sets);
        assert_eq!(packet.data.as_ptr(), pointer);
        assert_eq!(measured.explicit_copy_bytes, (2 * sets.len()) as u64);
        assert_eq!(input.capacity(), 0);
        verify_retained_key_backing(&mut reader, packet, &expected);
    }

    fn verify_retained_key_backing(
        reader: &mut AnnexBPacketizer,
        packet: VideoPacket,
        expected: &[u8],
    ) {
        let budget = crate::media_storage::Budget::new(expected.len());
        assert!(packet.data.charge(&budget));
        let still_viewed = packet.data.slice(expected.len() - 3..);
        drop(packet);
        assert_eq!(budget.usage().0, expected.len());
        let next = reader
            .complete_packet(&mut expected.to_vec())
            .unwrap()
            .unwrap();
        assert_eq!(next.seq, 1);
        assert_eq!(next.data.as_ref(), expected);
        assert!(!next.data.charge(&budget));
        assert_eq!(still_viewed.as_ref(), &expected[expected.len() - 3..]);
        drop(still_viewed);
        assert_eq!(budget.usage().0, 0);
        assert!(next.data.charge(&budget));
    }

    #[test]
    fn t2731_canonical_keys_preserve_the_exact_original_backing_and_charge() {
        verify_original_key_backing(
            Codec::H264,
            [nal(NAL_TYPE_SPS, &[0x42]), nal(NAL_TYPE_PPS, &[0x38])].concat(),
            [nal(NAL_TYPE_SEI, &[0x12]), nal(NAL_TYPE_IDR, &[0x80, 0x57])].concat(),
        );
        verify_original_key_backing(
            Codec::Hevc,
            [hevc_nal(32, &[1]), hevc_nal(33, &[2]), hevc_nal(34, &[3])].concat(),
            [hevc_nal(39, &[0x12]), hevc_slice(19, true)].concat(),
        );
    }

    #[test]
    fn t2731_noncanonical_headers_or_spare_capacity_keep_bounded_rewrite() {
        let sps = nal(NAL_TYPE_SPS, &[0x42]);
        let pps = nal(NAL_TYPE_PPS, &[0x38]);
        let prefix = nal(NAL_TYPE_SEI, &[0x12]);
        let idr = nal(NAL_TYPE_IDR, &[0x80, 0x57]);
        let expected = [&sps[..], &pps, &prefix, &idr].concat();
        for (pieces, padding) in [
            ([&pps[..], &sps, &prefix, &idr], 0),
            ([&sps[..], &pps, &prefix, &idr], 512),
            ([&sps[1..], &pps, &prefix, &idr], 0),
            ([&sps[..], &prefix, &pps, &idr], 0),
            ([&[&sps[..], &sps].concat(), &pps, &prefix, &idr], 0),
        ] {
            let mut reader = AnnexBPacketizer::new(Codec::H264, Default::default());
            let mut input =
                Vec::with_capacity(pieces.iter().map(|p| p.len()).sum::<usize>() + padding);
            for piece in pieces {
                input.extend_from_slice(piece);
            }
            let pointer = input.as_ptr();
            let packet = reader.complete_packet(&mut input).unwrap().unwrap();
            assert_ne!(packet.data.as_ptr(), pointer);
            assert_eq!(packet.data.as_ref(), expected);
            assert!(packet
                .data
                .charge(&crate::media_storage::Budget::new(expected.len())));
        }
    }

    #[test]
    fn t2526_one_ordinary_picture_needs_only_its_original_media_backing() {
        let mut parser = AnnexBPacketizer::new(Codec::H264, Default::default());
        let ordinary = nal(NAL_TYPE_NON_IDR, &[0x80, 0x11]);
        let mut frame = ordinary.clone();
        let pointer = frame.as_ptr();
        let control = ordinary.clone();
        let (_retained, media) =
            crate::allocation_probe::measure(|| crate::media_storage::MediaBytes::from(control));
        let (packet, result) =
            crate::allocation_probe::measure(|| parser.complete_packet(&mut frame));
        let packet = packet.unwrap().unwrap();
        assert_eq!(packet.data.as_ref(), ordinary);
        assert_eq!(packet.data.as_ptr(), pointer);
        assert_eq!(result.allocations, media.allocations);
        assert_eq!(result.requested_bytes, media.requested_bytes);
    }

    #[tokio::test]
    async fn packetizer_does_not_emit_partial_nals() {
        let frames = [
            nal(NAL_TYPE_IDR, &[0x80, 0x11, 0x22]),
            nal(NAL_TYPE_NON_IDR, &[0x80]),
        ];
        let wire = stream(Codec::H264, &frames);
        let first_end = stream(Codec::H264, &frames[..1]).len();
        let mut reader = &wire[..wire.len() - 1];
        let mut parser = crate::framed_annex_b::FramedAnnexB::new(Codec::H264, Default::default());
        let (size, out) = parser.read_from(&mut reader).await.unwrap();
        assert_eq!(size, first_end);
        assert_eq!(out.unwrap().data.as_ref(), frames[0]);
        assert!(parser.read_from(&mut reader).await.is_err());
    }
    fn t285_sei(codec: Codec, suffix: bool, marker: u8) -> Vec<u8> {
        // user_data_unregistered: sixteen UUID bytes plus one data byte.
        let mut payload = vec![5, 17];
        payload.extend_from_slice(b"0123456789abcdef");
        payload.extend_from_slice(&[marker, 0x80]);
        match codec {
            Codec::H264 => nal(6, &payload),
            Codec::Vp9 | Codec::Av1 => unreachable!("Framed codecs use IVF"),
            Codec::Hevc => hevc_nal(if suffix { 40 } else { 39 }, &payload),
        }
    }
    fn t285_pictures(codec: Codec, with_aud: bool) -> (Vec<u8>, Vec<u8>) {
        let first = match codec {
            Codec::H264 => nal(NAL_TYPE_NON_IDR, &[0x80, 0x11]),
            Codec::Vp9 | Codec::Av1 => unreachable!("Framed codecs use IVF"),
            Codec::Hevc => hevc_nal(1, &[0x80, 0x11]),
        };
        let mut next = if with_aud {
            match codec {
                Codec::H264 => nal(NAL_TYPE_AUD, &[0x10]),
                Codec::Vp9 | Codec::Av1 => unreachable!("Framed codecs use IVF"),
                Codec::Hevc => hevc_nal(HEVC_NAL_AUD, &[0x10]),
            }
        } else {
            Vec::new()
        };
        next.extend(t285_sei(codec, false, b'A'));
        next.extend(t285_sei(codec, false, b'B'));
        next.extend_from_slice(&first);
        if codec == Codec::Hevc {
            next.extend(t285_sei(codec, true, b'C'));
        }
        (first, next)
    }
    #[tokio::test]
    async fn t285_prefix_sei_belongs_to_next_picture_across_fragmentation() {
        // Boundary rules also used by FFmpeg's h264_find_frame_end and
        // hevc_find_frame_end; prefix SEI starts a new AU, suffix SEI does not.
        for codec in [Codec::H264, Codec::Hevc] {
            for with_aud in [false, true] {
                let (first, next) = t285_pictures(codec, with_aud);
                let wire = stream(codec, &[first.clone(), next.clone()]);
                for chunk_size in 1..=wire.len() {
                    let packets = collect(codec, &wire, chunk_size).await.unwrap();
                    let actual: Vec<_> =
                        packets.iter().map(|packet| packet.data.as_ref()).collect();
                    assert_eq!(
                        actual,
                        [first.as_slice(), next.as_slice()],
                        "T285 {codec:?}, AUD={with_aud}, chunks={chunk_size}"
                    );
                }
            }
        }
    }
    #[test]
    fn t285_prefix_sei_header_releases_previous_picture_promptly() {
        for codec in [Codec::H264, Codec::Hevc] {
            let (first, _) = t285_pictures(codec, false);
            let sei = t285_sei(codec, false, b'A');
            let mut packetizer = AnnexBPacketizer::new(codec, Default::default());
            let packets = packetizer.complete_packet(&mut first.clone()).unwrap();
            let packet = packets.expect("T285 prefix header must finish prior AU");
            assert_eq!(packet.data.as_ref(), first.as_slice());
            assert!(packetizer
                .complete_packet(&mut sei.clone())
                .unwrap()
                .is_none());
            assert_eq!(
                packetizer
                    .complete_packet(&mut first.clone())
                    .unwrap()
                    .unwrap()
                    .data
                    .as_ref(),
                [sei, first].concat()
            );
        }
    }
}

#[cfg(test)]
#[path = "packetizer_profile.rs"]
mod profile;

#[cfg(test)]
#[path = "packetizer_decode_tests.rs"]
pub(crate) mod decode_tests;

#[cfg(test)]
#[path = "packetizer_read_profile.rs"]
mod read_profile;
