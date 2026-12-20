//! Fixed, bounded camera uplink. Each connection owns one camera generation.
use anyhow::{ensure, Result};
use bytes::BufMut;
use tokio::io::{AsyncRead, AsyncReadExt};

pub const MAGIC: &[u8; 8] = b"BLCAM009";
pub const MAX_PACKET: usize = 2 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq)]
pub struct Header {
    pub encoder: String,
    pub fps: u8,
    pub initial_kbps: u16,
    pub lens: usize,
    pub geometry: blent_config::camera::geometry::Geometry,
    pub rotation: u8,
    pub capabilities: blent_config::camera::tuning::Capabilities,
}

async fn encoder_report(reader: &mut (impl AsyncRead + Unpin)) -> Result<(String, u16)> {
    let count = usize::from(reader.read_u8().await?);
    ensure!((1..=128).contains(&count), "invalid encoder name length");
    let mut name = vec![0; count];
    reader.read_exact(&mut name).await?;
    ensure!(
        name.iter().all(u8::is_ascii_graphic),
        "invalid encoder name"
    );
    let bitrate = reader.read_u16().await?;
    ensure!(
        (256..=20000).contains(&bitrate),
        "invalid camera encoder bitrate"
    );
    Ok((String::from_utf8(name)?, bitrate))
}

pub async fn header(reader: &mut (impl AsyncRead + Unpin), token: &str) -> Result<Header> {
    let mut bytes = [0u8; 74];
    reader.read_exact(&mut bytes).await?;
    ensure!(&bytes[..8] == MAGIC, "unsupported camera protocol");
    let presented = std::str::from_utf8(&bytes[8..72])?;
    ensure!(
        blent_config::credentials::token_matches(token, presented),
        "camera authentication failed"
    );
    ensure!(bytes[72] <= 1, "invalid camera identity");
    ensure!(bytes[73] <= 3, "invalid camera rotation");
    let mut capabilities = [0; 20];
    reader.read_exact(&mut capabilities).await?;
    let mut dimensions = [0; 8];
    reader.read_exact(&mut dimensions).await?;
    let (encoder, initial_kbps) = encoder_report(reader).await?;
    let fps = reader.read_u8().await?;
    ensure!((5..=60).contains(&fps), "invalid accepted camera rate");
    Ok(Header {
        fps,
        encoder,
        initial_kbps,
        geometry: blent_config::camera::geometry::Geometry::decode(dimensions)?,
        lens: bytes[72] as usize,
        rotation: bytes[73],
        capabilities: blent_config::camera::tuning::Capabilities::decode(capabilities)?,
    })
}

/// One connection owns the largest admitted payload until retirement. A decoder
/// may borrow only a complete packet, and must release it before the next read.
#[derive(Default)]
pub(crate) struct PacketBuffer {
    bytes: Vec<u8>,
}

impl PacketBuffer {
    pub async fn received(
        &mut self,
        reader: &mut (impl AsyncRead + Unpin),
        live: &crate::camera_live::Session,
    ) -> Result<&[u8]> {
        let mut receipt = [0; 10];
        reader.read_exact(&mut receipt).await?;
        let [revision @ .., status, starts] = receipt;
        live.receipt(u64::from_be_bytes(revision), status)?;
        let payload = self.packet(reader).await?;
        if let Some(metrics) = live.metrics() {
            metrics.capture(starts, tokio::time::Instant::now(), payload);
        }
        Ok(payload)
    }

    pub async fn packet(&mut self, reader: &mut (impl AsyncRead + Unpin)) -> Result<&[u8]> {
        let length = reader.read_u32().await? as usize;
        ensure!(
            (1..=MAX_PACKET).contains(&length),
            "invalid camera packet size"
        );
        if length > self.bytes.len() {
            self.read_growth(reader, length).await?;
        } else {
            reader.read_exact(&mut self.bytes[..length]).await?;
        }
        Ok(&self.bytes[..length])
    }

    async fn read_growth(
        &mut self,
        reader: &mut (impl AsyncRead + Unpin),
        length: usize,
    ) -> Result<()> {
        // Geometric capacity bounds reallocations without preinitializing payload bytes.
        let capacity = length.next_power_of_two().min(MAX_PACKET);
        self.bytes.reserve_exact(capacity - self.bytes.len());
        self.bytes.clear();
        let mut payload = (&mut self.bytes).limit(length);
        while payload.has_remaining_mut() {
            if reader.read_buf(&mut payload).await? == 0 {
                return Err(
                    std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "early eof").into(),
                );
            }
        }
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) const CAPS: [u8; 20] = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 1, 1, 0];

    pub(crate) const ENCODER: &[u8] = b"\x07fixture\x0b\xb8\x1e";
    pub(crate) const SMALL: [u8; 8] = [0, 160, 0, 120, 0, 160, 0, 120];
    pub(crate) fn dimensions(width: u16, height: u16) -> [u8; 8] {
        let [a, b] = width.to_be_bytes();
        let [c, d] = height.to_be_bytes();
        [a, b, c, d, a, b, c, d]
    }
    pub(super) fn greeting() -> Vec<u8> {
        [
            MAGIC.as_slice(),
            "a".repeat(64).as_bytes(),
            &[0, 0],
            &CAPS,
            &SMALL,
            ENCODER,
        ]
        .concat()
    }

    #[tokio::test]
    async fn t2760_legacy_greetings_and_invalid_acknowledgements_are_rejected() {
        let token = "a".repeat(64);
        let mut old = greeting();
        old[7] = b'7';
        old.pop();
        assert!(header(&mut old.as_slice(), &token).await.is_err());
        for fps in 0..=u8::MAX {
            let mut message = greeting();
            *message.last_mut().unwrap() = fps;
            assert_eq!(
                header(&mut message.as_slice(), &token).await.is_ok(),
                (5..=60).contains(&fps)
            );
        }
    }

    #[tokio::test]
    async fn t2134_camera_header_rejects_missing_or_oversized_encoder_identity() {
        let token = "a".repeat(64);
        for size in [0u8, 129, 255] {
            let mut message = greeting()[..102].to_vec();
            message.push(size);
            message.extend(vec![b'x'; usize::from(size)]);
            assert!(
                header(&mut message.as_slice(), &token).await.is_err(),
                "encoder length {size}"
            );
        }
    }

    #[tokio::test]
    async fn t2134_encoder_report_requires_a_printable_name_and_bounded_initial_rate() {
        for size in [1, 128] {
            for byte in [0, 10, 32, 33, 126, 127, 255] {
                for rate in [255u16, 256, 20000, 20001] {
                    let mut data = vec![size];
                    data.extend(vec![byte; usize::from(size)]);
                    data.extend(rate.to_be_bytes());
                    let valid = (33..=126).contains(&byte) && (256..=20000).contains(&rate);
                    assert_eq!(encoder_report(&mut data.as_slice()).await.is_ok(), valid);
                }
            }
        }
    }

    #[tokio::test]
    async fn t539_header_identity_authentication_and_bounds() {
        let token = "a".repeat(64);
        for lens in 0..2 {
            for rotation in 0..4 {
                let mut bytes = greeting();
                bytes[72] = lens;
                bytes[73] = rotation;
                assert_eq!(
                    header(&mut bytes.as_slice(), &token).await.unwrap(),
                    Header {
                        encoder: "fixture".into(),
                        initial_kbps: 3000,
                        fps: 30,
                        lens: lens as usize,
                        geometry: blent_config::camera::geometry::Geometry {
                            capture: (160, 120),
                            output: (160, 120)
                        },
                        rotation,
                        capabilities: blent_config::camera::tuning::Capabilities::decode(CAPS)
                            .unwrap(),
                    }
                );
            }
        }
        for index in 0..74 {
            let mut bytes = greeting();
            bytes[index] = 255;
            assert!(header(&mut bytes.as_slice(), &token).await.is_err());
        }
        for length in 0..greeting().len() {
            assert!(header(&mut &greeting()[..length], &token).await.is_err());
        }
    }

    #[tokio::test]
    async fn t1468_receipts_are_bounded_and_checked_before_payload() {
        let live = crate::camera_live::Session::new(Default::default());
        let mut storage = PacketBuffer::default();
        let bytes = [0, 0, 0, 0, 0, 0, 0, 1, 0, 60, 0, 0, 0, 1, 7];
        assert_eq!(
            storage
                .received(&mut bytes.as_slice(), &live)
                .await
                .unwrap(),
            vec![7]
        );
        for length in 0..bytes.len() {
            assert!(storage
                .received(&mut &bytes[..length], &live)
                .await
                .is_err());
        }
        let mut invalid = bytes;
        invalid[8] = 3;
        assert!(storage
            .received(&mut invalid.as_slice(), &live)
            .await
            .is_err());
    }

    struct ReceiptReads<'a> {
        remaining: &'a [u8],
        maximum: usize,
        reads: usize,
    }

    impl AsyncRead for ReceiptReads<'_> {
        fn poll_read(
            mut self: std::pin::Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
            output: &mut tokio::io::ReadBuf<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            let count = self
                .maximum
                .min(self.remaining.len())
                .min(output.remaining());
            output.put_slice(&self.remaining[..count]);
            self.remaining = &self.remaining[count..];
            self.reads += 1;
            std::task::Poll::Ready(Ok(()))
        }
    }

    #[tokio::test]
    async fn t2549_complete_and_fragmented_receipts_keep_body_reads_separate() {
        let live = crate::camera_live::Session::new(Default::default());
        let bytes = [0, 0, 0, 0, 0, 0, 0, 1, 0, 60, 0, 0, 0, 3, 0x11, 0xFE, 0x99];
        for maximum in [1, 3, 64] {
            let mut reader = ReceiptReads {
                remaining: &bytes,
                maximum,
                reads: 0,
            };
            let mut storage = PacketBuffer::default();
            let payload = storage.received(&mut reader, &live).await.unwrap();
            assert_eq!(payload, &[0x11, 0xFE, 0x99]);
            assert_eq!(
                reader.reads,
                10usize.div_ceil(maximum) + 4usize.div_ceil(maximum) + 3usize.div_ceil(maximum)
            );
        }

        let mut bad = bytes;
        bad[7] = 50;
        let mut reader = ReceiptReads {
            remaining: &bad,
            maximum: 64,
            reads: 0,
        };
        let mut storage = PacketBuffer::default();
        assert_eq!(
            storage
                .received(&mut reader, &live)
                .await
                .unwrap_err()
                .to_string(),
            "Unknown camera control revision"
        );
        assert_eq!(reader.remaining, &bad[10..]);
        assert_eq!(reader.reads, 1);
        assert_eq!(storage.bytes.capacity(), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn t2549_partial_receipt_stays_bound_to_the_frame_deadline() {
        use tokio::io::AsyncWriteExt;
        let live = crate::camera_live::Session::new(Default::default());
        let (mut peer, mut receiver) = tokio::io::duplex(16);
        let mut storage = PacketBuffer::default();
        peer.write_all(&[0; 8]).await.unwrap();
        let start = tokio::time::Instant::now();
        let deadline = std::time::Duration::from_secs(5);
        let result = tokio::time::timeout(deadline, storage.received(&mut receiver, &live)).await;
        assert!(result.is_err());
        assert_eq!(start.elapsed(), deadline);
        assert_eq!(storage.bytes.capacity(), 0);
    }

    #[tokio::test]
    async fn t539_packet_rejects_truncation_zero_and_oversize() {
        let mut storage = PacketBuffer::default();
        for length in [0, MAX_PACKET + 1, u32::MAX as usize] {
            assert!(storage
                .packet(&mut &(length as u32).to_be_bytes()[..])
                .await
                .is_err());
        }
        for length in 1..128u32 {
            let mut bytes = length.to_be_bytes().to_vec();
            bytes.resize(length as usize + 4, 7);
            assert_eq!(
                storage.packet(&mut bytes.as_slice()).await.unwrap(),
                vec![7; length as usize]
            );
            bytes.pop();
            assert!(storage.packet(&mut bytes.as_slice()).await.is_err());
        }
    }
    struct PayloadReads<'a> {
        remaining: &'a [u8],
        initialized: Vec<usize>,
    }

    impl AsyncRead for PayloadReads<'_> {
        fn poll_read(
            mut self: std::pin::Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
            output: &mut tokio::io::ReadBuf<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            self.initialized.push(output.initialized().len());
            let count = self.remaining.len().min(output.remaining());
            output.put_slice(&self.remaining[..count]);
            self.remaining = &self.remaining[count..];
            std::task::Poll::Ready(Ok(()))
        }
    }

    #[tokio::test]
    async fn t2619_packet_growth_fills_spare_capacity_and_steady_reads_reuse_initialized_bytes() {
        let mut storage = PacketBuffer::default();
        for (size, expected_initialized) in [(4096, 0), (1024, 1024), (MAX_PACKET, 0), (79, 79)] {
            let mut record = (size as u32).to_be_bytes().to_vec();
            record.resize(size + 4, 0xFE);
            let mut input = PayloadReads {
                remaining: &record,
                initialized: Vec::new(),
            };
            let received = storage.packet(&mut input).await.unwrap();
            assert_eq!(received.len(), size);
            assert!(received.iter().all(|&byte| byte == 0xFE));
            assert_eq!(&input.initialized[1..], &[expected_initialized]);
        }
    }

    #[tokio::test]
    async fn t2619_truncated_growth_cannot_publish_or_poison_the_next_packet() {
        let mut storage = PacketBuffer::default();
        let incomplete = [0, 0, 0, 8, 0xFE, 0xFE];
        let error = storage
            .packet(&mut incomplete.as_slice())
            .await
            .unwrap_err();
        assert_eq!(
            error.downcast_ref::<std::io::Error>().unwrap().kind(),
            std::io::ErrorKind::UnexpectedEof,
        );
        let complete = [0, 0, 0, 4, 1, 2, 3, 4];
        assert_eq!(
            storage.packet(&mut complete.as_slice()).await.unwrap(),
            &[1, 2, 3, 4]
        );
        assert_eq!(storage.bytes.capacity(), 8);
    }

    #[tokio::test]
    async fn t1870_only_complete_initialized_packets_are_exposed_on_reuse() {
        let mut storage = PacketBuffer::default();
        for size in [MAX_PACKET, 1, 4096, 15, MAX_PACKET - 1] {
            let mut bytes = (size as u32).to_be_bytes().to_vec();
            let sample = (size % 251) as u8;
            bytes.resize(4 + size, sample);
            {
                let packet = storage.packet(&mut bytes.as_slice()).await.unwrap();
                assert_eq!(packet.len(), size);
                assert!(packet.iter().all(|v| *v == sample));
            }
            assert_eq!(storage.bytes.len(), MAX_PACKET);
            assert_eq!(storage.bytes.capacity(), MAX_PACKET);
            bytes.pop();
            assert!(storage.packet(&mut bytes.as_slice()).await.is_err());
        }
    }
    #[tokio::test]
    async fn t1870_gradual_growth_uses_bounded_capacity_steps() {
        let mut storage = PacketBuffer::default();
        let mut previous = 0;
        let mut allocations = 0;
        for length in 1..=1025u32 {
            let mut bytes = length.to_be_bytes().to_vec();
            bytes.resize(4 + length as usize, 8);
            assert_eq!(
                storage.packet(&mut bytes.as_slice()).await.unwrap().len(),
                length as usize
            );
            let capacity = storage.bytes.capacity();
            allocations += usize::from(capacity != previous);
            previous = capacity;
        }
        assert!(allocations <= 12);
    }
    #[tokio::test]
    async fn t1870_pending_read_cannot_publish_partial_bytes() {
        use tokio::io::AsyncWriteExt;
        let mut storage = PacketBuffer::default();
        let (mut sender, mut input) = tokio::io::duplex(64);
        sender.write_all(&[0, 0, 0, 8, 42, 42]).await.unwrap();
        tokio::select! {
            biased;
            _ = storage.packet(&mut input) => panic!("partial packet was admitted"),
            _ = std::future::ready(()) => {}
        }
        drop(input);
        let next = [0, 0, 0, 3, 7, 8, 9];
        assert_eq!(
            storage.packet(&mut next.as_slice()).await.unwrap(),
            [7, 8, 9]
        );
    }
}
