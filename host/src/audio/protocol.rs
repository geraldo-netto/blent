use anyhow::{ensure, Result};
use blent_config::audio::{AudioCapabilities, AudioGrant, Direction, Processing};
use std::time::Duration;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

pub(super) type Accepted = (TcpStream, AudioCapabilities, Processing, String);

pub(super) async fn accept(
    listener: &TcpListener,
    token: &str,
    direction: Direction,
) -> Result<Accepted> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(90);
    loop {
        let (mut socket, _) = tokio::time::timeout_at(
            deadline,
            crate::listener_retry::transient(|| listener.accept()),
        )
        .await??;
        socket.set_nodelay(true)?;
        let request_deadline = (tokio::time::Instant::now() + Duration::from_secs(2)).min(deadline);
        let result =
            tokio::time::timeout_at(request_deadline, request(&mut socket, token, direction)).await;
        if let Ok(Ok(admission)) = result {
            let (caps, mode, detail) = admission.ok_or_else(|| {
                let device = match direction {
                    Direction::Microphone => "microphone",
                    Direction::Speakers => "speaker",
                };
                anyhow::anyhow!(
                    "Tablet {device} unavailable. Check its permission and audio route."
                )
            })?;
            return Ok((socket, caps, mode, detail));
        }
        ensure!(
            tokio::time::Instant::now() < deadline,
            "Audio consent timed out"
        );
    }
}
async fn request(
    socket: &mut TcpStream,
    token: &str,
    direction: Direction,
) -> Result<Option<(AudioCapabilities, Processing, String)>> {
    let mut bytes = [0; 76];
    socket.read_exact(&mut bytes).await?;
    ensure!(
        &bytes[..8] == blent_config::audio::REQUEST_MAGIC,
        "Unknown audio request"
    );
    ensure!(
        blent_config::credentials::token_matches(token, std::str::from_utf8(&bytes[8..72])?),
        "Audio request authentication failed"
    );
    ensure!(
        bytes[72] <= 7
            && bytes[73] <= 1
            && bytes[74] == direction as u8
            && matches!(bytes[75], 1 | 2),
        "Invalid audio capabilities"
    );
    if bytes[72] == 0 {
        ensure!(
            bytes[73] == 0,
            "Unavailable audio device reported active AEC"
        );
        return Ok(None);
    }
    let capabilities = AudioCapabilities {
        microphone: direction == Direction::Microphone,
        speakers: direction == Direction::Speakers,
        speech: bytes[72] & 1 != 0,
        raw: bytes[72] & 2 != 0,
        background: bytes[72] & 4 != 0,
    };
    let detail = if direction == Direction::Speakers {
        "Speaker playback prepared; echo control belongs to the microphone session."
    } else if bytes[73] != 0 {
        "Speech AEC enabled; acoustic effectiveness is device-dependent."
    } else {
        "AEC unavailable or raw processing selected."
    };
    let processing = if bytes[75] == 1 {
        Processing::Speech
    } else {
        Processing::Raw
    };
    Ok(Some((
        capabilities,
        processing,
        format!("Effective {processing:?}. {detail}"),
    )))
}

pub(super) fn captured(bytes: &[u8]) -> Result<blent_config::audio::PcmBlock> {
    ensure!(bytes.len() == 1945, "invalid native speaker packet length");
    ensure!(bytes[0] <= 1, "invalid native speaker discontinuity");
    let pcm = bytes.len() - 1920;
    let mut block =
        blent_config::audio::PcmBlock::from_le_bytes(Direction::Speakers, &bytes[pcm..])?;
    block.discontinuity = bytes[0] != 0;
    block.clock = blent_config::audio::ClockSample::decode(&bytes[1..pcm])?;
    Ok(block)
}
pub(super) async fn grant(
    socket: &mut (impl tokio::io::AsyncWrite + Unpin),
    ticket: &str,
    grant: &AudioGrant,
    handshake_deadline: tokio::time::Instant,
) -> Result<()> {
    let now = tokio::time::Instant::now();
    ensure!(now < handshake_deadline, "audio handshake deadline expired");
    let deadline = handshake_deadline.min(now + Duration::from_secs(2));
    let bytes = [ticket.as_bytes(), grant.hello().as_slice()].concat();
    tokio::time::timeout_at(deadline, socket.write_all(&bytes)).await??;
    ensure!(
        tokio::time::Instant::now() < deadline,
        "audio grant write deadline expired"
    );
    Ok(())
}

/// Fixed staging owned by one connection. A borrow prevents overwrite while the
/// native writer still consumes the packet. Partial I/O retires the connection.
pub(super) struct Staging {
    bytes: [u8; 1 + blent_config::audio::CLOCK_BYTES + blent_config::audio::MAX_SAMPLES * 2],
}
impl Staging {
    pub(super) fn new() -> Self {
        Self {
            bytes: [0; 1 + blent_config::audio::CLOCK_BYTES + blent_config::audio::MAX_SAMPLES * 2],
        }
    }
    /// One deadline belongs around this whole operation, including partial reads.
    pub(super) async fn packet(
        &mut self,
        reader: &mut (impl tokio::io::AsyncRead + Unpin),
        frames: &mut blent_config::audio::FrameReader,
    ) -> Result<&[u8]> {
        let mut header = [0; blent_config::audio::FRAME_HEADER_BYTES];
        reader.read_exact(&mut header).await?;
        let size = frames.payload_bytes(&header)?;
        reader.read_exact(&mut self.bytes[1..1 + size]).await?;
        let view = frames.validate_parts(&header, &self.bytes[1..1 + size])?;
        self.bytes[0] = u8::from(view.discontinuity);
        Ok(&self.bytes[..1 + size])
    }
}

#[cfg(test)]
pub(super) async fn packet(
    reader: &mut (impl tokio::io::AsyncRead + Unpin),
    frames: &mut blent_config::audio::FrameReader,
) -> Result<Vec<u8>> {
    Ok(Staging::new().packet(reader, frames).await?.to_vec())
}

#[cfg(test)]
mod version_tests {
    use super::*;

    #[tokio::test]
    async fn t1298_old_request_rejects_before_audio_admission() {
        let token = "a".repeat(64);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        for magic in [b"BLAUREQ1", b"BLAUREQ2"] {
            let mut peer = TcpStream::connect(listener.local_addr().unwrap())
                .await
                .unwrap();
            let (mut socket, _) = listener.accept().await.unwrap();
            peer.write_all(&[magic.as_slice(), token.as_bytes(), &[7, 1, 1, 1]].concat())
                .await
                .unwrap();
            assert_eq!(
                request(&mut socket, &token, Direction::Microphone)
                    .await
                    .is_ok(),
                magic == b"BLAUREQ2"
            );
        }
    }

    #[tokio::test]
    async fn t1920_audio_retries_native_accept_exhaustion_before_a_valid_peer() {
        if crate::test_logging::isolated(
            "audio::protocol::version_tests::t1920_audio_retries_native_accept_exhaustion_before_a_valid_peer",
        ) {
            return;
        }
        let token = "a".repeat(64);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut peer = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        peer.write_all(&[b"BLAUREQ2", token.as_bytes(), &[7, 1, 1, 1]].concat())
            .await
            .unwrap();
        let mut wait = Box::pin(accept(&listener, &token, Direction::Microphone));
        assert!(
            crate::listener_retry::fixtures::survives_exhausted_accept(&mut wait).await,
            "T1920 a transient error ended the consent wait",
        );
        let accepted = tokio::time::timeout(Duration::from_secs(2), wait)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(accepted.0.peer_addr().unwrap(), peer.local_addr().unwrap());
    }

    #[tokio::test(start_paused = true)]
    async fn t1920_audio_consent_preserves_the_original_deadline() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let token = "a".repeat(64);
        let start = tokio::time::Instant::now();
        let error = accept(&listener, &token, Direction::Microphone)
            .await
            .unwrap_err();
        assert!(error.is::<tokio::time::error::Elapsed>());
        assert_eq!(start.elapsed(), Duration::from_secs(90));
    }

    #[test]
    fn t1298_native_speaker_frame_has_one_fixed_layout() {
        assert!(captured(&[0; 1921]).is_err());
        assert_eq!(captured(&[0; 1945]).unwrap().clock, None);
    }
}
