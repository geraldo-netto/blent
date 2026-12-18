use super::*;

#[tokio::test]
async fn t492_ivf_timestamps_preserve_sparse_gaps_and_reject_unknown_timebase() {
    for denominator in [0u32, 30, 1_000_000] {
        let mut data = header();
        data[16..20].copy_from_slice(&denominator.to_le_bytes());
        append_packet(&mut data, &[0x82, 0x49, 0x83, 0x42], 15);
        let mut parser = IvfPacketizer::new(Codec::Vp9, Default::default());
        assert_eq!(parser.timestamp_us(), None);
        let (_, frames) = parser.read_from(&mut data.as_slice()).await.unwrap();
        assert!(frames.is_some());
        assert_eq!(
            parser.timestamp_us(),
            match denominator {
                0 => None,
                30 => Some(500_000),
                _ => Some(15),
            }
        );
    }
}

#[tokio::test]
async fn t497_ivf_configuration_is_absent_until_validated_and_survives_frames() {
    let mut parser = IvfPacketizer::new(Codec::Vp9, Default::default());
    assert!(parser.codec_config().is_none());
    let data = fixture();
    let mut input = data.as_slice();
    let (_, frames) = parser.read_from(&mut input).await.unwrap();
    let config = parser.codec_config().unwrap();
    assert_eq!(Some(&config), frames.unwrap().codec_config.as_ref());
    assert_eq!(config.as_ref(), b"BLN1\x03\0\0\0\x40\0\0\0\x40");
    parser.read_from(&mut input).await.unwrap();
    assert_eq!(parser.codec_config().as_ref(), Some(&config));
}

fn header() -> Vec<u8> {
    b"DKIF\0\0\x20\0VP90\x40\0\x40\0\x1e\0\0\0\x01\0\0\0\x02\0\0\0\0\0\0\0".to_vec()
}

#[test]
fn t2608_ivf_configuration_owns_exact_payload_without_growth() {
    let mut header: [u8; 32] = header().try_into().unwrap();
    header[12..16].copy_from_slice(b"\x02\x00\x00\x10");
    for (codec, fourcc, expected) in [
        (Codec::Vp9, b"VP90", b"BLN1\x03\0\0\0\x02\0\0\x10\0"),
        (Codec::Av1, b"AV01", b"BLN1\x04\0\0\0\x02\0\0\x10\0"),
    ] {
        header[8..12].copy_from_slice(fourcc);
        let (config, counts) = crate::allocation_probe::measure(|| configuration(&header, codec));
        let config = config.unwrap();
        assert_eq!(config.as_ref(), expected);
        assert_eq!((counts.allocations, counts.reallocations), (2, 0));
        let budget = crate::media_storage::Budget::new(expected.len());
        let slice = config.slice(0..1);
        assert!(config.charge(&budget));
        assert!(slice.charge(&budget));
        drop(config);
        assert_eq!(budget.usage(), (13, 13));
        drop(slice);
        assert_eq!(budget.usage(), (0, 13));
    }
}

#[test]
fn t2608_ivf_configuration_rejects_each_invalid_dimension() {
    for offset in [12, 14] {
        for value in [0u16, 1, 4097, u16::MAX] {
            let mut header: [u8; 32] = header().try_into().unwrap();
            header[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
            let error = configuration(&header, Codec::Vp9).unwrap_err();
            assert_eq!(error.to_string(), "Unsupported IVF dimensions");
        }
    }
    let header = header().try_into().unwrap();
    assert_eq!(
        configuration(&header, Codec::H264).unwrap_err().to_string(),
        "Unsupported IVF codec"
    );
}

fn fixture() -> Vec<u8> {
    let mut data = header();
    append_packet(&mut data, &[0x82, 0x49, 0x83, 0x42, 1, 2], 0);
    append_packet(&mut data, &[0x86, 3, 4], 1);
    data
}
fn append_packet(data: &mut Vec<u8>, payload: &[u8], seq: u32) {
    data.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    data.extend_from_slice(&u64::from(seq).to_le_bytes());
    data.extend_from_slice(payload);
}
async fn packets(data: &[u8]) -> Result<Vec<VideoPacket>> {
    packets_for(Codec::Vp9, data).await
}
async fn packets_for(codec: Codec, data: &[u8]) -> Result<Vec<VideoPacket>> {
    let mut parser = IvfPacketizer::new(codec, Default::default());
    let mut input = data;
    let mut packets = Vec::new();
    loop {
        let (read, batch) = parser.read_from(&mut input).await?;
        packets.extend(batch);
        if read == 0 {
            return Ok(packets);
        }
    }
}

struct ReadRequests<R> {
    reader: R,
    sizes: Vec<usize>,
}

impl<R: AsyncRead + Unpin> AsyncRead for ReadRequests<R> {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buffer: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        self.sizes.push(buffer.remaining());
        std::pin::Pin::new(&mut self.reader).poll_read(cx, buffer)
    }
}

#[tokio::test]
async fn t2607_ivf_full_headers_need_one_read_each() {
    let data = fixture();
    let mut input = ReadRequests {
        reader: data.as_slice(),
        sizes: Vec::new(),
    };
    check_two_ivf_frames(&mut input).await;
    assert_eq!(input.sizes, [32, 12, 6, 12, 3, 12]);
}

#[tokio::test]
async fn t2607_ivf_empty_and_every_partial_frame_header() {
    let data = fixture();
    let prefix = 32 + 12 + 6;
    for available in 0..12 {
        let mut parser = IvfPacketizer::new(Codec::Vp9, Default::default());
        let mut input = &data[..prefix + available];
        assert_eq!(parser.read_from(&mut input).await.unwrap().0, prefix);
        let tail = parser.read_from(&mut input).await;
        if available == 0 {
            let (read, packets) = tail.unwrap();
            assert_eq!(read, 0);
            assert!(packets.is_none());
        } else {
            let error = tail.err().expect("a partial frame header must fail");
            assert_eq!(error.to_string(), "Truncated IVF frame header");
        }
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn t2607_buffered_ivf_reads_from_an_owned_native_pipe() {
    let data = fixture();
    let (writer, reader) = tokio::net::unix::pipe::pipe().unwrap();
    writer.writable().await.unwrap();
    assert_eq!(writer.try_write(&data).unwrap(), data.len());
    drop(writer);
    check_two_ivf_frames(&mut tokio::io::BufReader::new(reader)).await;
}

async fn check_two_ivf_frames(input: &mut (impl AsyncRead + Unpin)) {
    let mut parser = IvfPacketizer::new(Codec::Vp9, Default::default());
    for (bytes, timestamp, payload) in [
        (50, 0, &[0x82, 0x49, 0x83, 0x42, 1, 2][..]),
        (15, 33_333, &[0x86, 3, 4][..]),
    ] {
        let (read, packets) = parser.read_from(input).await.unwrap();
        assert_eq!(read, bytes);
        assert_eq!(packets.unwrap().data.as_ref(), payload);
        assert_eq!(parser.timestamp_us(), Some(timestamp));
    }
    let (read, packets) = parser.read_from(input).await.unwrap();
    assert_eq!(read, 0);
    assert!(packets.is_none());
}

#[tokio::test]
async fn t433_stock_av1_preserves_decode_hashes_and_late_join_points() {
    let profile = blent_config::encoding::Profile::new("libaom-av1", 30, 20000, 18).unwrap();
    let encoded = std::process::Command::new("ffmpeg")
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=64x64:rate=30",
            "-frames:v",
            "6",
            "-c:v",
            "libaom-av1",
        ])
        .args(
            profile
                .cli_options(false)
                .into_iter()
                .flat_map(|(key, value)| [key, value]),
        )
        .args(["-g", "3", "-f", "ivf", "pipe:1"])
        .output()
        .expect("T433: stock ffmpeg required");
    assert!(
        encoded.status.success(),
        "{}",
        String::from_utf8_lossy(&encoded.stderr)
    );
    let frames = packets_for(Codec::Av1, &encoded.stdout).await.unwrap();
    assert_eq!(frames.len(), 6);
    assert_eq!(
        frames.iter().map(|f| f.is_idr).collect::<Vec<_>>(),
        [true, false, false, true, false, false]
    );
    assert_eq!(
        frames[0].codec_config.as_ref().unwrap().as_ref(),
        b"BLN1\x04\0\0\0\x40\0\0\0\x40"
    );
    let reference = frame_hashes(&encoded.stdout);
    assert_eq!(reference.len(), 6);
    assert_eq!(frame_hashes(&av1_ivf(&frames)), reference);
    let joined = av1_ivf(&frames[3..]);
    assert_eq!(frame_hashes(&joined), reference[3..]);
    assert!(packets_for(Codec::Av1, &joined).await.unwrap()[0].is_idr);
    assert!(packets_for(Codec::Vp9, &encoded.stdout).await.is_err());
    for missing in 1..=12 {
        assert!(packets_for(
            Codec::Av1,
            &encoded.stdout[..encoded.stdout.len() - missing]
        )
        .await
        .is_err());
    }
}

fn av1_ivf(frames: &[VideoPacket]) -> Vec<u8> {
    let mut data = header();
    data[8..12].copy_from_slice(b"AV01");
    data[24..28].copy_from_slice(&(frames.len() as u32).to_le_bytes());
    for (index, frame) in frames.iter().enumerate() {
        append_packet(&mut data, &frame.data, index as u32);
    }
    data
}

fn frame_hashes(data: &[u8]) -> Vec<String> {
    use std::io::Write;
    let mut file = tempfile::NamedTempFile::new().unwrap();
    file.write_all(data).unwrap();
    let decoded = std::process::Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-i"])
        .arg(file.path())
        .args(["-f", "framemd5", "pipe:1"])
        .output()
        .unwrap();
    assert!(
        decoded.status.success(),
        "{}",
        String::from_utf8_lossy(&decoded.stderr)
    );
    String::from_utf8_lossy(&decoded.stdout)
        .lines()
        .filter(|line| !line.starts_with('#'))
        .map(|line| line.rsplit(',').next().unwrap().trim().to_string())
        .collect()
}
#[tokio::test]
async fn t432_ivf_preserves_packet_flags_configuration_and_retirement() {
    let packets = packets(&fixture()).await.unwrap();
    assert_eq!(packets.len(), 2);
    assert!(packets[0].is_idr);
    assert!(!packets[1].is_idr);
    assert_eq!(packets[0].data.as_ref(), &[0x82, 0x49, 0x83, 0x42, 1, 2]);
    assert_eq!(packets[1].seq, packets[0].seq + 1);
    assert_eq!(
        packets[0].codec_config.as_ref().unwrap().as_ref(),
        b"BLN1\x03\0\0\0\x40\0\0\0\x40"
    );
    assert!(!packets[0]
        .generation
        .load(std::sync::atomic::Ordering::Acquire));
}
#[tokio::test]
async fn t432_ivf_fragmentation_and_eof_do_not_drop_or_join_frames() {
    use tokio::io::AsyncWriteExt;
    let (mut writer, mut reader) = tokio::io::duplex(1);
    let task = tokio::spawn(async move {
        for byte in fixture() {
            writer.write_all(&[byte]).await.unwrap();
        }
    });
    let mut parser = IvfPacketizer::new(Codec::Vp9, Default::default());
    assert!(
        parser
            .read_from(&mut reader)
            .await
            .unwrap()
            .1
            .unwrap()
            .is_idr
    );
    assert_eq!(
        parser
            .read_from(&mut reader)
            .await
            .unwrap()
            .1
            .unwrap()
            .data
            .as_ref(),
        &[0x86, 3, 4]
    );
    assert_eq!(parser.read_from(&mut reader).await.unwrap().0, 0);
    task.await.unwrap();
}
#[tokio::test]
async fn t432_ivf_rejects_truncation_bad_codec_and_sizes() {
    let data = fixture();
    for missing in 1..=14 {
        assert!(packets(&data[..data.len() - missing]).await.is_err());
    }
    for (offset, value) in [(8, b'X'), (4, 1), (32, 255), (44, 0), (45, 0)] {
        let mut corrupt = data.clone();
        corrupt[offset] = value;
        assert!(packets(&corrupt).await.is_err());
    }
    let mut oversized = header();
    oversized.extend_from_slice(&u32::MAX.to_le_bytes());
    oversized.extend_from_slice(&[0; 8]);
    assert!(packets(&oversized).await.is_err());
    assert!(!vp9_keyframe(&[0x88]).unwrap());
}
#[tokio::test]
async fn t432_stock_vp9_ivf_roundtrip() {
    let output = std::process::Command::new("ffmpeg")
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=64x64:rate=30",
            "-frames:v",
            "6",
            "-c:v",
            "libvpx-vp9",
            "-deadline",
            "realtime",
            "-cpu-used",
            "8",
            "-lag-in-frames",
            "0",
            "-auto-alt-ref",
            "0",
            "-g",
            "3",
            "-f",
            "ivf",
            "-flush_packets",
            "1",
            "pipe:1",
        ])
        .output()
        .expect("T432: stock ffmpeg required");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let packets = packets(&output.stdout).await.unwrap();
    assert_eq!(packets.len(), 6);
    assert!(packets[0].is_idr && packets[3].is_idr);
    assert!(!packets[1].is_idr && !packets[4].is_idr);
    decode_ivf(&packets);
}
fn decode_ivf(packets: &[VideoPacket]) {
    use std::io::Write;
    let mut ivf = tempfile::NamedTempFile::new().unwrap();
    let mut data = header();
    data[24..28].copy_from_slice(&(packets.len() as u32).to_le_bytes());
    for packet in packets {
        append_packet(&mut data, &packet.data, packet.seq);
    }
    ivf.write_all(&data).unwrap();
    let output = std::process::Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-i"])
        .arg(ivf.path())
        .args(["-f", "framemd5", "pipe:1"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let frames = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|line| !line.starts_with('#'))
        .count();
    assert_eq!(
        frames,
        packets.len(),
        "T432: frame payloads must decode completely"
    );
}

#[tokio::test]
async fn t1495_ivf_payload_uses_spare_capacity_without_zero_filling() {
    use std::{
        pin::Pin,
        task::{Context, Poll},
    };
    use tokio::io::{AsyncRead, ReadBuf};
    struct Probe<'a>(&'a [u8], bool);
    impl AsyncRead for Probe<'_> {
        fn poll_read(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            buf: &mut ReadBuf<'_>,
        ) -> Poll<std::io::Result<()>> {
            if buf.remaining() > 32 {
                self.1 |= buf.initialized().len() < buf.capacity();
            }
            Pin::new(&mut self.0).poll_read(cx, buf)
        }
    }
    let mut data = header();
    let mut payload = vec![0x55; 65536];
    payload[..4].copy_from_slice(&[0x82, 0x49, 0x83, 0x42]);
    append_packet(&mut data, &payload, 0);
    let mut input = Probe(&data, false);
    let mut parser = IvfPacketizer::new(Codec::Vp9, Default::default());
    let (_, packets) = parser.read_from(&mut input).await.unwrap();
    assert_eq!(packets.unwrap().data.as_ref(), payload);
    assert!(input.1, "T1495 payload unnecessarily zero-initialized");
}

#[tokio::test]
async fn t2526_ivf_header_progress_and_picture_have_distinct_ownership() {
    let mut parser = IvfPacketizer::new(Codec::Vp9, Default::default());
    let prefix = header();
    let (progress, empty) = parser.read_from(&mut prefix.as_slice()).await.unwrap();
    assert_eq!(progress, 32);
    assert!(empty.is_none());
    // The configuration's first clone may allocate shared backing metadata.
    let config = parser.codec_config().unwrap();
    let payload = vec![0x82, 0x49, 0x83, 0x42, 0x55, 0x55];
    let mut wire = Vec::new();
    append_packet(&mut wire, &payload, 0);
    let (_retained, backing) =
        crate::allocation_probe::measure(|| MediaBytes::from(vec![0; payload.len()]));
    let mut source = wire.as_slice();
    let (result, observed) =
        crate::allocation_probe::measure_async(parser.read_from(&mut source)).await;
    let (read, picture) = result.unwrap();
    assert_eq!(read, wire.len());
    let picture = picture.unwrap();
    assert_eq!(picture.data.as_ref(), payload);
    assert_eq!(picture.codec_config.as_ref(), Some(&config));
    assert_eq!(observed.allocations, backing.allocations);
    assert_eq!(observed.requested_bytes, backing.requested_bytes);
    let (read, eof) = parser.read_from(&mut source).await.unwrap();
    assert_eq!(read, 0);
    assert!(eof.is_none());
}
