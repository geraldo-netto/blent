//! A packet retains its original generation and immutable headers through delivery.
use crate::latency::{EncoderEvidence, LatencyTracker, ReportCheck};
use crate::media::VideoPacket;
use blent::capture_contract::VideoOutput;
use std::sync::Arc;

pub(crate) struct Publisher<'a> {
    pub output: &'a VideoOutput,
    pub latency: &'a LatencyTracker,
    pub evidence: &'a Arc<EncoderEvidence>,
}

impl Publisher<'_> {
    /// Record ACK intent from the admission sample before exposing the packet.
    pub fn publish(&self, packet: VideoPacket, media_pts_us: Option<i64>) -> ReportCheck {
        let expect_ack = self.output.receiver_count() > 0;
        let report = self.latency.on_encoded_packet_for(
            packet.seq,
            self.evidence,
            media_pts_us,
            packet.is_idr,
            expect_ack,
        );
        if expect_ack {
            let _ = self.output.send(packet);
        }
        report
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
            headers.publish_annex_b_headers(&data, codec);
        }
        let report = self.publish(
            VideoPacket {
                seq: self.latency.next_sequence(),
                data,
                is_idr,
                codec_config: headers.current(),
                generation: generation.active.clone(),
            },
            None,
        );
        self.latency.maybe_report_after(report);
    }
}

#[cfg(all(test, feature = "inproc-encoder"))]
mod tests {
    use super::*;
    use crate::{
        media::{Codec, CodecConfig, EncoderGeneration},
        media_storage::MediaBytes,
    };

    #[test]
    fn t2604_repeated_idrs_keep_cached_headers_without_allocating() {
        let cases: [(Codec, &'static [u8], &'static [u8]); 2] = [
            (
                Codec::H264,
                &[
                    0, 0, 1, 103, 42, 0, 0, 1, 104, 43, 0, 0, 0, 1, 103, 88, 0, 0, 1, 101, 128,
                ],
                &[0, 0, 0, 1, 103, 88, 0, 0, 1, 104, 43],
            ),
            (
                Codec::Hevc,
                &[
                    0, 0, 1, 64, 1, 21, 0, 0, 1, 66, 1, 22, 0, 0, 1, 68, 1, 23, 0, 0, 0, 1, 66, 1,
                    24, 0, 0, 1, 38, 1, 128,
                ],
                &[
                    0, 0, 1, 64, 1, 21, 0, 0, 0, 1, 66, 1, 24, 0, 0, 1, 68, 1, 23,
                ],
            ),
        ];
        let counts =
            cases.map(|(codec, frame, expected)| repeated_idr_cost(codec, frame, expected));
        assert_eq!(counts, [(0, 0, 0); 2]);
    }

    fn repeated_idr_cost(codec: Codec, frame: &'static [u8], expected: &[u8]) -> (u64, u64, u64) {
        let (sender, receiver) =
            crate::video_queue::channel(8, Default::default(), Default::default());
        drop(receiver);
        let output = VideoOutput::new(sender);
        let latency = LatencyTracker::new();
        let evidence = latency.encoder_started("test", (640, 480, 60, 20000, 18));
        let publisher = Publisher {
            output: &output,
            latency: &latency,
            evidence: &evidence,
        };
        let generation = EncoderGeneration::new();
        let headers = CodecConfig::default();
        let frame = MediaBytes::from_static(frame);
        for _ in 0..512 {
            publisher.encoded(codec, &headers, &generation, frame.clone(), true);
        }
        let cached = headers.current().unwrap();
        let (_, counts) = crate::allocation_probe::measure(|| {
            publisher.encoded(codec, &headers, &generation, frame.clone(), true);
        });
        let observed = headers.current().unwrap();
        assert_eq!(observed.as_ref(), expected);
        assert_eq!(observed.as_ptr(), cached.as_ptr());
        let budget = crate::media_storage::Budget::new(expected.len());
        assert!(observed.charge(&budget));
        assert_eq!(budget.usage().0, expected.len());
        (
            counts.allocations,
            counts.reallocations,
            counts.requested_bytes,
        )
    }
}
