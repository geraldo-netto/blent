//! A packet retains its original generation and immutable headers through delivery.
use crate::latency::{EncoderEvidence, LatencyTracker};
use crate::media::VideoPacket;
use blent::capture_contract::VideoOutput;
use std::sync::Arc;

pub(crate) struct Publisher<'a> {
    pub output: &'a VideoOutput,
    pub latency: &'a LatencyTracker,
    pub evidence: &'a Arc<EncoderEvidence>,
}

impl Publisher<'_> {
    /// Return whether a viewer was present at admission, even if it leaves during send.
    pub fn publish(&self, packet: VideoPacket, media_pts_us: Option<i64>) -> bool {
        let expect_ack = self.output.receiver_count() > 0;
        self.latency.on_encoded_packet_for(
            packet.seq,
            self.evidence,
            media_pts_us,
            packet.is_idr,
            expect_ack,
        );
        if !expect_ack {
            return false;
        }
        let _ = self.output.send(packet);
        true
    }

    #[cfg(feature = "inproc-encoder")]
    pub fn encoded(
        &self,
        codec: crate::media::Codec,
        headers: &crate::media::CodecConfig,
        generation: &crate::media::EncoderGeneration,
        data: crate::media_storage::MediaBytes,
        is_idr: bool,
    ) {
        if is_idr {
            if let Some(config) =
                crate::encoder_parameter_sets::extract_parameter_sets(&data, codec)
            {
                headers.publish(Some(config));
            }
        }
        self.publish(
            VideoPacket {
                seq: self.latency.next_sequence(),
                data,
                is_idr,
                codec_config: headers.current(),
                generation: generation.active.clone(),
            },
            None,
        );
        self.latency.maybe_report();
    }
}
