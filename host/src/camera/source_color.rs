//! Fill only unspecified H.264 color fields before FFmpeg decodes them.
//! One borrowed packet and optional rewritten packet <= MAX_PACKET. Each decoder
//! retains the last validated SPS and its replacement, each at most 4096 bytes.
use anyhow::{ensure, Result};
use h264_reader::nal::{sps::SeqParameterSet, Nal, RefNal, WritableNal};
use std::borrow::Cow;

const MAX_SPS: usize = 4096;

pub(super) struct Normalized<'a> {
    pub bytes: Cow<'a, [u8]>,
    pub picture: bool,
}

#[derive(Default)]
pub(super) struct Normalizer {
    sps: SpsCache,
}

#[derive(Default)]
struct SpsCache {
    bytes: Vec<u8>,
    input_len: usize,
}

impl SpsCache {
    fn rewrite(&mut self, input: &[u8]) -> Result<&[u8]> {
        if self.bytes[..self.input_len] != *input {
            let mut scratch = [0; MAX_SPS];
            let rewritten = sps(input, &mut scratch)?;
            self.remember(input, rewritten)?;
        }
        Ok(&self.bytes[self.input_len..])
    }

    fn remember(&mut self, input: &[u8], rewritten: &[u8]) -> Result<()> {
        let length = input.len() + rewritten.len();
        self.bytes
            .try_reserve_exact(length.saturating_sub(self.bytes.len()))?;
        self.bytes.clear();
        self.bytes.extend_from_slice(input);
        self.bytes.extend_from_slice(rewritten);
        self.input_len = input.len();
        Ok(())
    }
}

fn sps<'a>(bytes: &[u8], output: &'a mut [u8; MAX_SPS]) -> Result<&'a [u8]> {
    #[cfg(test)]
    tests::SPS_REWRITES.set(tests::SPS_REWRITES.get() + 1);
    ensure!(bytes.len() <= MAX_SPS, "Camera SPS exceeds metadata budget");
    let nal = RefNal::new(bytes, &[], true);
    let header = nal
        .header()
        .map_err(|error| anyhow::anyhow!("Invalid camera NAL: {error:?}"))?;
    let mut parsed = SeqParameterSet::from_bits(nal.rbsp_bits())
        .map_err(|error| anyhow::anyhow!("Invalid camera SPS: {error:?}"))?;
    defaults(&mut parsed);
    let mut writer = std::io::Cursor::new(output.as_mut_slice());
    parsed.write_with_header(header, &mut writer)?;
    let length = writer.position() as usize;
    Ok(&output[..length])
}

fn defaults(parsed: &mut SeqParameterSet) {
    use h264_reader::nal::sps::{ColourDescription, VideoFormat, VideoSignalType};
    let signal = parsed
        .vui_parameters
        .get_or_insert_with(Default::default)
        .video_signal_type
        .get_or_insert_with(|| VideoSignalType {
            video_format: VideoFormat::Unspecified,
            ..Default::default()
        });
    let description = signal.colour_description.get_or_insert(ColourDescription {
        colour_primaries: 2,
        transfer_characteristics: 2,
        matrix_coefficients: 2,
    });
    unspecified(&mut description.colour_primaries, 6);
    unspecified(&mut description.transfer_characteristics, 1);
    unspecified(&mut description.matrix_coefficients, 6);
}

fn unspecified(value: &mut u8, default: u8) {
    if *value == 2 {
        *value = default;
    }
}

fn append(output: &mut Vec<u8>, bytes: &[u8]) -> Result<()> {
    ensure!(
        output.len() + bytes.len() <= super::protocol::MAX_PACKET,
        "Normalized camera packet exceeds budget"
    );
    output.try_reserve_exact(bytes.len())?;
    output.extend_from_slice(bytes);
    Ok(())
}

impl Normalizer {
    /// Keep packet bytes borrowed until the first changed SPS. The decoder owns
    /// this view through the final asynchronous write, including the AUD delimiter.
    pub(super) fn normalize<'a>(&mut self, packet: &'a [u8]) -> Result<Normalized<'a>> {
        use super::protocol::MAX_PACKET;
        use crate::annex_scan::{annex_b_offsets, valid_h264_picture_header, NAL_TYPE_SPS};
        ensure!(packet.len() <= MAX_PACKET, "Camera packet exceeds budget");
        let mut starts = annex_b_offsets(packet).peekable();
        let mut picture = false;
        let mut output = Vec::new();
        let mut copied = 0;
        while let Some((_, start)) = starts.next() {
            let end = starts.peek().map_or(packet.len(), |&(next, _)| next);
            let nal = &packet[start..end];
            let Some(&header) = nal.first() else { continue };
            picture |= valid_h264_picture_header(header);
            if header & 31 != NAL_TYPE_SPS {
                continue;
            }
            let rewritten = self.sps.rewrite(nal)?;
            if rewritten == nal {
                continue;
            }
            if copied == 0 {
                let projected = packet.len() - nal.len() + rewritten.len();
                output.try_reserve_exact(projected.min(MAX_PACKET))?;
            }
            append(&mut output, &packet[copied..start])?;
            append(&mut output, rewritten)?;
            copied = end;
        }
        let bytes = if copied == 0 {
            Cow::Borrowed(packet)
        } else {
            append(&mut output, &packet[copied..])?;
            Cow::Owned(output)
        };
        Ok(Normalized { bytes, picture })
    }
}

#[cfg(test)]
mod tests;
