use super::super::source_color::{AccessBytes, Normalized, Normalizer};
use super::*;
use blent_config::commands::AsyncCommandExt;
use tokio::io::AsyncReadExt;

#[tokio::test]
async fn t1585_only_complete_valid_picture_headers_receive_a_delimiter() {
    let mut normalizer = Normalizer::default();
    for prefix in [&[0, 0, 1][..], &[0, 0, 0, 1][..]] {
        for header in 0..=255u8 {
            let packet = [prefix, &[header, 0x80]].concat();
            let mut output = Vec::new();
            // Exercise the writer for every possible header, including the
            // malformed two-byte SPS that the color parser would reject.
            let unit = if header & 31 == 7 {
                assert!(normalizer.normalize(&packet).is_err());
                Normalized {
                    bytes: AccessBytes::Whole(std::borrow::Cow::Borrowed(&packet)),
                    picture: crate::annex_scan::valid_h264_picture_header(header),
                }
            } else {
                normalizer.normalize(&packet).unwrap()
            };
            write_access_unit(&mut output, unit).await.unwrap();
            let picture = header < 128 && (1..=5).contains(&(header % 32));
            assert!(output.starts_with(&packet));
            assert_eq!(output.len(), packet.len() + if picture { 6 } else { 0 });
        }
        for end in 0..=prefix.len() {
            let packet = &prefix[..end];
            let mut output = Vec::new();
            write_access_unit(&mut output, normalizer.normalize(packet).unwrap())
                .await
                .unwrap();
            assert_eq!(output, packet);
        }
    }
}

#[tokio::test]
async fn t1585_pipe_failure_is_returned_without_retrying_the_packet() {
    let mut normalizer = Normalizer::default();
    let (mut input, output) = tokio::io::duplex(16);
    drop(output);
    assert_eq!(
        write_access_unit(&mut input, normalizer.normalize(&[0, 0, 1, 0x65]).unwrap())
            .await
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::BrokenPipe
    );
}

struct ShortPipe {
    bytes: Vec<u8>,
    calls: Vec<usize>,
    limit: usize,
    vectored: bool,
    interrupt: Option<usize>,
}

impl ShortPipe {
    fn send(&mut self, parts: &[std::io::IoSlice<'_>]) -> std::task::Poll<std::io::Result<usize>> {
        self.calls.push(parts.len());
        if self.interrupt == Some(self.calls.len()) {
            return std::task::Poll::Ready(Err(std::io::ErrorKind::Interrupted.into()));
        }
        let mut remaining = self.limit;
        for span in parts {
            let count = span.len().min(remaining);
            self.bytes.extend_from_slice(&span[..count]);
            remaining -= count;
        }
        std::task::Poll::Ready(Ok(self.limit - remaining))
    }
}

impl tokio::io::AsyncWrite for ShortPipe {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
        data: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        self.send(&[std::io::IoSlice::new(data)])
    }

    fn poll_write_vectored(
        mut self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
        parts: &[std::io::IoSlice<'_>],
    ) -> std::task::Poll<std::io::Result<usize>> {
        self.send(parts)
    }

    fn is_write_vectored(&self) -> bool {
        self.vectored
    }

    fn poll_flush(
        self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::task::Poll::Ready(Ok(()))
    }

    fn poll_shutdown(
        self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::task::Poll::Ready(Ok(()))
    }
}

#[tokio::test]
async fn t2550_picture_and_delimiter_share_the_first_submission_and_keep_partial_offsets() {
    let mut normalizer = Normalizer::default();
    let packet = [0, 0, 1, 0x65, 0x80];
    let delimiter = [0, 0, 0, 1, 9, 0xf0];
    let expected = [packet.as_slice(), delimiter.as_slice()].concat();
    for limit in [1, 3, 7, 11] {
        let mut pipe = ShortPipe {
            bytes: Vec::new(),
            calls: Vec::new(),
            limit,
            vectored: true,
            interrupt: None,
        };
        write_access_unit(&mut pipe, normalizer.normalize(&packet).unwrap())
            .await
            .unwrap();
        assert_eq!(pipe.calls[0], 2);
        assert_eq!(pipe.bytes, expected);
    }
    let partial = packet.len() + 2;
    let mut pipe = ShortPipe {
        bytes: Vec::new(),
        calls: Vec::new(),
        limit: partial,
        vectored: true,
        interrupt: Some(2),
    };
    let error = write_access_unit(&mut pipe, normalizer.normalize(&packet).unwrap())
        .await
        .unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::Interrupted);
    assert_eq!(pipe.bytes, expected[..partial]);
    assert_eq!(pipe.calls, [2, 1]);
}

#[tokio::test]
async fn t2550_zero_progress_does_not_retry_the_picture() {
    let mut normalizer = Normalizer::default();
    let packet = [0, 0, 1, 0x65, 0x80];
    let mut pipe = ShortPipe {
        bytes: Vec::new(),
        calls: Vec::new(),
        limit: 0,
        vectored: true,
        interrupt: None,
    };
    let error = write_access_unit(&mut pipe, normalizer.normalize(&packet).unwrap())
        .await
        .unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::WriteZero);
    assert!(pipe.bytes.is_empty());
    assert_eq!(pipe.calls, [2]);
}

#[tokio::test]
async fn t2550_scalar_writer_preserves_the_picture_and_delimiter() {
    let mut normalizer = Normalizer::default();
    let packet = [0, 0, 1, 0x65, 0x80];
    let mut pipe = ShortPipe {
        bytes: Vec::new(),
        calls: Vec::new(),
        limit: 16,
        vectored: false,
        interrupt: None,
    };
    write_access_unit(&mut pipe, normalizer.normalize(&packet).unwrap())
        .await
        .unwrap();
    assert_eq!(pipe.bytes, [0, 0, 1, 0x65, 0x80, 0, 0, 0, 1, 9, 0xf0]);
    assert_eq!(pipe.calls, [1, 1]);
}

pub(super) async fn encoded_frame(ffmpeg: &Path) -> Vec<u8> {
    let encoded = Command::new(ffmpeg)
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=red:s=160x120:r=30",
            "-frames:v",
            "1",
            "-c:v",
            "libx264",
            "-threads",
            "1",
            "-tune",
            "zerolatency",
            "-f",
            "h264",
            "pipe:1",
        ])
        .output_bounded()
        .await
        .unwrap();
    assert!(encoded.status.success());
    encoded.stdout
}

async fn single_packet(
    client: &mut TcpStream,
    output: &mut tokio::process::ChildStdout,
    packet: &[u8],
    frame: &mut [u8],
) -> bool {
    client.write_all(&[0; 10]).await.unwrap();
    client.write_u32(packet.len() as u32).await.unwrap();
    client.write_all(packet).await.unwrap();
    tokio::time::timeout(Duration::from_secs(3), output.read_exact(frame))
        .await
        .is_ok_and(|result| result.is_ok())
}

#[tokio::test]
async fn t1585_single_camera_packet_decodes_without_successor_or_eof() {
    let ffmpeg = crate::camera::executable("ffmpeg").unwrap();
    for threads in 1..=4 {
        single_frame_decodes(&ffmpeg, threads).await;
    }
}

async fn single_frame_decodes(ffmpeg: &Path, filter_threads: u8) {
    let packet = encoded_frame(ffmpeg).await;
    let profile = CameraProfile {
        filter_threads,
        ..crate::camera::tests::options().profile
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut client = TcpStream::connect(listener.local_addr().unwrap())
        .await
        .unwrap();
    let (mut socket, _) = listener.accept().await.unwrap();
    let mut child = blent_config::commands::OwnedChild::spawn(
        &mut command(ffmpeg, &profile, &Decoder::Software).unwrap(),
    )
    .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = child.stdout.take().unwrap();
    let live = crate::camera_live::Session::new(profile.clone());
    let mut frame = vec![0; profile.frame_bytes().unwrap()];
    let upload = async {
        let emitted = single_packet(&mut client, &mut output, &packet, &mut frame).await;
        client.shutdown().await.unwrap();
        emitted
    };
    let (received, emitted) = tokio::join!(
        receive_packets(&mut socket, &mut input, Duration::from_secs(3), &live),
        upload
    );
    drop(input);
    drop(output);
    assert!(retire(child).await.completion.is_complete());
    assert!(received.is_err());
    assert!(
        emitted,
        "T1585 single frame remained buffered until another access unit"
    );
    assert!(frame.iter().any(|byte| *byte != 0));
}

#[tokio::test]
async fn t2618_picture_sps_runs_and_delimiter_keep_short_write_order() {
    let sps = include_bytes!("../../../../testdata/camera-color-sps.h264")
        .strip_suffix(&[0])
        .unwrap();
    let body = [0, 0, 0, 1, 0x65, 0x80];
    let packet = [sps, &body].concat();
    let mut normalizer = Normalizer::default();
    let rewritten = normalizer.normalize(sps).unwrap().bytes.segments().concat();
    let aud = [0, 0, 0, 1, 9, 0xf0];
    let expected = [&rewritten[..], &body, &aud].concat();
    for vectored in [false, true] {
        let mut pipe = ShortPipe {
            bytes: Vec::new(),
            calls: Vec::new(),
            limit: 3,
            vectored,
            interrupt: None,
        };
        let unit = normalizer.normalize(&packet).unwrap();
        let AccessBytes::Runs { suffix, .. } = &unit.bytes else {
            panic!("a single rewritten SPS should borrow its picture suffix");
        };
        assert_eq!(suffix.as_ptr(), packet[sps.len()..].as_ptr());
        write_access_unit(&mut pipe, unit).await.unwrap();
        assert_eq!(pipe.calls[0], if vectored { 4 } else { 1 });
        assert_eq!(pipe.bytes, expected);
    }
}
