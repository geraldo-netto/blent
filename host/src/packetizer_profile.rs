//! T384: deterministic, synthetic Annex B replay; no display/encoder/network access.
use super::*;
use crate::framed_annex_b::tests::{collect, replay, stream};

fn nal(codec: Codec, kind: u8, payload: usize, first: bool) -> Vec<u8> {
    let mut nal = vec![0, 0, 0, 1];
    match codec {
        Codec::H264 => nal.push(kind),
        Codec::Vp9 | Codec::Av1 => unreachable!("Annex B fixture"),
        Codec::Hevc => nal.extend_from_slice(&[kind << 1, 1]),
    }
    nal.push(if first { 0x80 } else { 0x40 });
    nal.extend(std::iter::repeat_n(0x55, payload));
    nal
}

pub(super) fn fixture(codec: Codec, frames: usize, payload: usize) -> Vec<Vec<u8>> {
    let (sets, idr, p): (&[u8], u8, u8) = match codec {
        Codec::H264 => (&[7, 8], 5, 1),
        Codec::Vp9 | Codec::Av1 => unreachable!("Annex B fixture"),
        Codec::Hevc => (&[32, 33, 34], 19, 1),
    };
    let mut pictures = Vec::new();
    for index in 0..frames {
        let mut picture = Vec::new();
        if index == 0 {
            for &kind in sets {
                picture.extend(nal(codec, kind, 24, true));
            }
        }
        let kind = if index % 10 == 0 { idr } else { p };
        picture.extend(nal(codec, kind, payload, true));
        picture.extend(nal(codec, kind, 12, false));
        pictures.push(picture);
    }
    pictures
}

fn assert_same(expected: &[VideoPacket], actual: &[VideoPacket]) {
    assert_eq!(actual.len(), expected.len());
    for (a, b) in actual.iter().zip(expected) {
        assert_eq!(a.data, b.data);
        assert_eq!((a.seq, a.is_idr), (b.seq, b.is_idr));
        assert_eq!(a.codec_config, b.codec_config);
    }
}

#[tokio::test]
async fn t384_fragmentation_keeps_access_units_and_immutable_headers() {
    for codec in [Codec::H264, Codec::Hevc] {
        let data = stream(codec, &fixture(codec, 24, 257));
        let expected = collect(codec, &data, data.len()).await.unwrap();
        assert_eq!(expected.len(), 24);
        for chunk in 1..=129 {
            assert_same(&expected, &collect(codec, &data, chunk).await.unwrap());
        }
    }
}

pub(super) async fn count_replayed(
    codec: Codec,
    data: &[u8],
    chunk: usize,
    repeats: usize,
) -> usize {
    let mut count = 0;
    for _ in 0..repeats {
        replay(codec, data, chunk, |packet| {
            std::hint::black_box(packet);
            count += 1;
        })
        .await
        .unwrap();
    }
    count
}

async fn profile(
    codec: Codec,
    name: &str,
    frames: usize,
    payload: usize,
    chunk: usize,
    repeats: usize,
) {
    let data = stream(codec, &fixture(codec, frames, payload));
    assert_eq!(count_replayed(codec, &data, chunk, 1).await, frames);
    for sample in 0..3 {
        let start = std::time::Instant::now();
        let (packets, counts) =
            crate::allocation_probe::measure_async(count_replayed(codec, &data, chunk, repeats))
                .await;
        let elapsed = start.elapsed().as_nanos();
        assert_eq!(packets, frames * repeats);
        println!(
            "T384_PROFILE {}",
            serde_json::json!({
                "codec": codec.muxer(), "workload": name, "sample": sample,
                "input_bytes": data.len() * repeats, "chunk_bytes": chunk, "packets": packets,
                "elapsed_ns": elapsed, "counts": counts
            })
        );
    }
}

#[tokio::test]
async fn t384_packetizer_profile() {
    for codec in [Codec::H264, Codec::Hevc] {
        profile(codec, "fragmented", 40, 512, 7, 3).await;
        profile(codec, "dense", 400, 512, 16384, 4).await;
        profile(codec, "large_nal", 2, 1024 * 1024, 4096, 2).await;
    }
}

fn mixed_prefixes(codec: Codec) -> Vec<Vec<u8>> {
    fixture(codec, 12, 129)
        .into_iter()
        .map(|picture| {
            let starts = crate::annex_scan::annex_b_starts(&picture);
            let mut mixed = Vec::new();
            for (index, &(start, _)) in starts.iter().enumerate() {
                let end = starts
                    .get(index + 1)
                    .map_or(picture.len(), |&(next, _)| next);
                mixed.extend_from_slice(&picture[start + index % 2..end]);
            }
            mixed
        })
        .collect()
}

#[tokio::test]
async fn t384_three_and_four_byte_prefixes_survive_every_tail_boundary() {
    for codec in [Codec::H264, Codec::Hevc] {
        for tail in [vec![], vec![0], vec![0, 0], vec![0, 0, 1], vec![0, 0, 0, 1]] {
            let mut pictures = mixed_prefixes(codec);
            pictures.last_mut().unwrap().extend(&tail);
            let wire = stream(codec, &pictures);
            let reference = collect(codec, &wire, wire.len()).await;
            if tail.last() == Some(&1) {
                assert!(reference.is_err(), "empty trailing NAL");
                for chunk in 1..=33 {
                    assert!(collect(codec, &wire, chunk).await.is_err());
                }
            } else {
                let expected = reference.unwrap();
                assert_eq!(expected.len(), 12);
                for chunk in 1..=33 {
                    assert_same(&expected, &collect(codec, &wire, chunk).await.unwrap());
                }
            }
        }
    }
}

#[tokio::test]
async fn t384_large_fragmented_nals_preserve_every_payload_byte() {
    for codec in [Codec::H264, Codec::Hevc] {
        let data = stream(codec, &fixture(codec, 2, 1024 * 1024));
        let expected = collect(codec, &data, data.len()).await.unwrap();
        for chunk in [4093, 16384] {
            assert_same(&expected, &collect(codec, &data, chunk).await.unwrap());
        }
    }
}
