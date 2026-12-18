//! Plan one bounded complete key picture before allocating its final bytes.
use super::{annex_scan, AnnexBPacketizer, Bytes, NalKind, Result, MAX_FRAME_BYTES};
use anyhow::ensure;

const MAX_PLANNED_NALS: usize = 16;

#[derive(Clone, Copy, Default)]
struct Span {
    start: usize,
    header: usize,
    end: usize,
    parameter: Option<u8>,
}

#[derive(Default)]
struct KeyPlan {
    spans: [Span; MAX_PLANNED_NALS],
    seen: usize,
    has_vcl: bool,
    payload_bytes: usize,
}

impl KeyPlan {
    fn push(
        &mut self,
        span: Span,
        classification: (NalKind, bool),
        new_picture: bool,
    ) -> Option<()> {
        let destination = self.spans.get_mut(self.seen)?;
        match classification {
            (NalKind::Vcl, _) if new_picture => return None,
            (NalKind::Vcl, _) => self.has_vcl = true,
            _ if self.has_vcl => return None,
            _ => {}
        }
        if span.parameter.is_none() {
            self.payload_bytes += span.end - span.start;
        }
        *destination = span;
        self.seen += 1;
        Some(())
    }

    fn spans(&self) -> &[Span] {
        &self.spans[..self.seen]
    }
}

impl AnnexBPacketizer {
    pub(super) fn try_key_packet(&mut self, input: &mut Vec<u8>) -> Result<bool> {
        let Some(plan) = self.plan_key(input) else {
            return Ok(false);
        };
        for span in plan.spans() {
            if let Some(kind) = span.parameter {
                self.update_parameter_set(&input[span.header..span.end], kind)?;
            }
        }
        let config = self.codec_config();
        let data = plan.materialize(input, config.as_ref(), &mut self.pending_access_unit)?;
        self.pending_access_unit = data;
        self.pending_has_idr = true;
        self.pending_has_vcl = true;
        Ok(true)
    }

    fn plan_key(&self, input: &[u8]) -> Option<KeyPlan> {
        if !self.pending_access_unit.is_empty() {
            return None;
        }
        let mut plan = KeyPlan::default();
        let mut starts = annex_scan::annex_b_offsets(input).peekable();
        while let Some((start, header)) = starts.next() {
            let kind = annex_scan::nal_type(self.codec, *input.get(header)?)?;
            let classification = self.classify_nal(kind);
            if classification == (NalKind::Vcl, false) {
                return None;
            }
            let end = starts.peek().map_or(input.len(), |&(next, _)| next);
            if header >= end {
                return None;
            }
            let parameter = matches!(classification.0, NalKind::Sps | NalKind::Pps).then_some(kind);
            let span = Span {
                start,
                header,
                end,
                parameter,
            };
            self.plan_span(&mut plan, input, span, classification)?;
        }
        plan.has_vcl.then_some(plan)
    }

    fn plan_span(
        &self,
        plan: &mut KeyPlan,
        input: &[u8],
        span: Span,
        classification: (NalKind, bool),
    ) -> Option<()> {
        let new_picture = plan.has_vcl
            && classification.0 == NalKind::Vcl
            && self.picture_start(&input[span.start..span.end], span.header - span.start)
                == Some(true);
        plan.push(span, classification, new_picture)
    }
}

impl KeyPlan {
    fn materialize(
        &self,
        input: &mut Vec<u8>,
        config: Option<&Bytes>,
        staging: &mut Vec<u8>,
    ) -> Result<Vec<u8>> {
        let header = config.map_or(&[][..], AsRef::as_ref);
        let bytes = header
            .len()
            .checked_add(self.payload_bytes)
            .ok_or_else(|| {
                anyhow::anyhow!("Annex B keyframe configuration exceeds the wire limit")
            })?;
        ensure!(
            bytes <= MAX_FRAME_BYTES,
            "Annex B keyframe configuration exceeds the wire limit"
        );
        drop(std::mem::take(staging));
        if self.can_take(input, header, bytes) {
            return Ok(std::mem::take(input));
        }
        let mut data = Vec::with_capacity(bytes);
        data.extend_from_slice(header);
        for span in self.spans() {
            if span.parameter.is_none() {
                data.extend_from_slice(&input[span.start..span.end]);
            }
        }
        copied!(bytes);
        Ok(data)
    }

    fn can_take(&self, input: &Vec<u8>, header: &[u8], bytes: usize) -> bool {
        if input.len() != bytes || input.capacity() != bytes || header.is_empty() {
            return false;
        }
        let spans = self.spans();
        let Some(first) = spans.iter().position(|span| span.parameter.is_none()) else {
            return false;
        };
        spans[first].start == header.len()
            && spans[first..].iter().all(|span| span.parameter.is_none())
            && input.starts_with(header)
    }
}
