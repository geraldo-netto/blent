//! Fill only unspecified H.264 color fields before FFmpeg decodes them.
//! One changed header borrows the surrounding packet and owns only its SPS.
//! Multiple changes assemble one bounded packet while preserving all start codes.
//! The decoder caches the last validated SPS and replacement, each up to 4096 bytes.
use anyhow::{ensure, Result};
use h264_reader::nal::{sps::SeqParameterSet, Nal, RefNal, WritableNal};
use std::borrow::Cow;

const MAX_SPS: usize = 4096;

pub(super) enum AccessBytes<'a> {
    Whole(Cow<'a, [u8]>),
    Runs {
        prefix: &'a [u8],
        rewritten: Vec<u8>,
        suffix: &'a [u8],
    },
}

impl AccessBytes<'_> {
    pub(super) fn segments(&self) -> [&[u8]; 3] {
        match self {
            Self::Whole(bytes) => [bytes.as_ref(), &[], &[]],
            Self::Runs {
                prefix,
                rewritten,
                suffix,
            } => [prefix, rewritten, suffix],
        }
    }
}

pub(super) struct Normalized<'a> {
    pub bytes: AccessBytes<'a>,
    pub picture: bool,
}

struct Replacement {
    start: usize,
    end: usize,
    bytes: Vec<u8>,
}

#[derive(Default)]
enum Rewrite {
    #[default]
    Original,
    One(Replacement),
    Packed {
        output: Vec<u8>,
        copied: usize,
    },
}

impl Rewrite {
    fn record(&mut self, packet: &[u8], start: usize, end: usize, header: &[u8]) -> Result<()> {
        let next = match std::mem::take(self) {
            Self::Original => {
                let mut bytes = Vec::new();
                append(&mut bytes, header)?;
                Self::One(Replacement { start, end, bytes })
            }
            Self::One(first) => Self::pack(packet, first, start, end, header)?,
            Self::Packed { mut output, copied } => {
                append(&mut output, &packet[copied..start])?;
                append(&mut output, header)?;
                Self::Packed {
                    output,
                    copied: end,
                }
            }
        };
        *self = next;
        Ok(())
    }

    fn pack(
        packet: &[u8],
        first: Replacement,
        start: usize,
        end: usize,
        header: &[u8],
    ) -> Result<Self> {
        let mut output = Vec::new();
        let projected = packet.len() - (first.end - first.start) + first.bytes.len();
        output.try_reserve_exact(projected.min(super::protocol::MAX_PACKET))?;
        append(&mut output, &packet[..first.start])?;
        append(&mut output, &first.bytes)?;
        append(&mut output, &packet[first.end..start])?;
        append(&mut output, header)?;
        Ok(Self::Packed {
            output,
            copied: end,
        })
    }

    fn complete(self, packet: &[u8]) -> Result<AccessBytes<'_>> {
        match self {
            Self::Original => Ok(AccessBytes::Whole(Cow::Borrowed(packet))),
            Self::One(first) => {
                let (prefix, suffix) = (&packet[..first.start], &packet[first.end..]);
                ensure!(
                    prefix.len() + first.bytes.len() + suffix.len() <= super::protocol::MAX_PACKET,
                    "Normalized camera packet exceeds budget"
                );
                Ok(AccessBytes::Runs {
                    prefix,
                    rewritten: first.bytes,
                    suffix,
                })
            }
            Self::Packed { mut output, copied } => {
                append(&mut output, &packet[copied..])?;
                Ok(AccessBytes::Whole(Cow::Owned(output)))
            }
        }
    }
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
        let mut plan = Rewrite::default();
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
            plan.record(packet, start, end, rewritten)?;
        }
        let bytes = plan.complete(packet)?;
        Ok(Normalized { bytes, picture })
    }
}

#[cfg(test)]
mod tests;
