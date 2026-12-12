use super::*;
use blent_config::audio::{AudioCapabilities, AudioProfile};
use std::process::Stdio;

async fn sockets() -> (TcpStream, TcpStream) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let client = TcpStream::connect(listener.local_addr().unwrap());
    let (client, accepted) = tokio::join!(client, listener.accept());
    (client.unwrap(), accepted.unwrap().0)
}
fn grant() -> blent_config::audio::AudioGrant {
    AudioGrant::issue(
        AudioProfile::new(Direction::Microphone),
        AudioCapabilities {
            microphone: true,
            speech: true,
            ..Default::default()
        },
    )
    .unwrap()
}
#[tokio::test]
async fn t718_partial_frame_has_one_deadline() {
    let (mut client, mut server) = sockets().await;
    let grant = grant();
    let packet = grant.encode(0, 1, &[0; 480]).unwrap();
    let sender = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(180)).await;
        client.write_all(&packet[..28]).await.unwrap();
        tokio::time::sleep(Duration::from_millis(180)).await;
        let _ = client.write_all(&packet[28..]).await;
    });
    let mut child = blent_config::commands::OwnedChild::spawn(
        Command::new("/bin/cat")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .kill_on_drop(true),
    )
    .unwrap();
    let mut reader = grant.reader();
    let result = tokio::time::timeout(
        Duration::from_millis(320),
        microphone(&mut server, &mut child, &mut reader),
    )
    .await;
    process::retire(child).await;
    sender.abort();
    assert!(
        matches!(result, Ok(Err(_))),
        "T718 partial packet extended the complete-frame deadline"
    );
}

#[tokio::test]
async fn t718_bootstrap_rejects_bad_peers_and_authenticates_grant() {
    use tokio::io::AsyncReadExt;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let token = "a".repeat(64);
    let request = [b"BLAUREQ2".as_slice(), token.as_bytes(), &[7, 1, 1, 1]].concat();
    let sender = tokio::spawn(async move {
        // T1588: a contradictory or unauthenticated unavailable response cannot end consent.
        for (credential_byte, aec) in [(b'a', 1), (b'b', 0)] {
            let mut bad = request.clone();
            bad[8] = credential_byte;
            bad[72] = 0;
            bad[73] = aec;
            TcpStream::connect(addr)
                .await
                .unwrap()
                .write_all(&bad)
                .await
                .unwrap();
        }
        for index in [0, 8, 72, 73, 74, 75] {
            let mut bad = request.clone();
            bad[index] = 255;
            let mut socket = TcpStream::connect(addr).await.unwrap();
            socket.write_all(&bad).await.unwrap();
        }
        let mut socket = TcpStream::connect(addr).await.unwrap();
        socket.write_all(&request).await.unwrap();
        let mut grant = [0; 156];
        socket.read_exact(&mut grant).await.unwrap();
        grant
    });
    let (mut socket, caps, mode, detail) =
        protocol::accept(&listener, &token, Direction::Microphone)
            .await
            .unwrap();
    assert!(caps.microphone && caps.raw && caps.background);
    assert_eq!(mode, blent_config::audio::Processing::Speech);
    assert!(detail.contains("enabled"));
    let grant = grant();
    protocol::grant(
        &mut socket,
        &token,
        &grant,
        tokio::time::Instant::now() + Duration::from_secs(5),
    )
    .await
    .unwrap();
    let bytes = sender.await.unwrap();
    assert_eq!(&bytes[..64], token.as_bytes());
    assert_eq!(&bytes[64..], grant.hello());
}

#[tokio::test(start_paused = true)]
async fn t717_t1576_readiness_and_partial_grant_share_one_original_deadline() {
    use tokio::io::AsyncReadExt;
    let grant = grant();
    let ticket = "ab".repeat(32);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    tokio::time::advance(Duration::from_millis(4999)).await;
    let (mut sending, mut peer) = tokio::io::duplex(1);
    let write = protocol::grant(&mut sending, &ticket, &grant, deadline);
    let observe = async {
        assert_eq!(peer.read_u8().await.unwrap(), b'a');
        tokio::time::advance(Duration::from_millis(1)).await;
        peer
    };
    let (result, mut peer) = tokio::join!(write, observe);
    assert!(result.is_err());
    assert_eq!(tokio::time::Instant::now(), deadline);
    drop(sending);
    let mut remainder = Vec::new();
    peer.read_to_end(&mut remainder).await.unwrap();
    assert!(remainder.len() <= 1);

    let mut late = Vec::new();
    assert!(protocol::grant(&mut late, &ticket, &grant, deadline)
        .await
        .is_err());
    assert!(late.is_empty());
}

#[tokio::test(start_paused = true)]
async fn t718_late_request_cannot_extend_consent_deadline() {
    use futures_util::poll;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let token = "a".repeat(64);
    let accepting = protocol::accept(&listener, &token, Direction::Microphone);
    tokio::pin!(accepting);
    assert!(poll!(&mut accepting).is_pending());
    tokio::time::advance(Duration::from_secs(89)).await;
    // A blocking loopback connect does not advance the paused runtime clock.
    let _peer = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    tokio::task::yield_now().await;
    assert!(poll!(&mut accepting).is_pending());
    tokio::time::advance(Duration::from_millis(1100)).await;
    assert!(
        matches!(poll!(&mut accepting), std::task::Poll::Ready(Err(_))),
        "T718 partial request extended the 90-second consent deadline"
    );
}

#[tokio::test]
async fn t1588_authenticated_zero_mask_reports_the_unavailable_tablet_device() {
    let token = "a".repeat(64);
    for direction in [Direction::Microphone, Direction::Speakers] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut peer = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let record = [
            b"BLAUREQ2".as_slice(),
            token.as_bytes(),
            &[0, 0, direction as u8, 1],
        ]
        .concat();
        peer.write_all(&record).await.unwrap();
        let error = protocol::accept(&listener, &token, direction)
            .await
            .unwrap_err();
        assert!(
            error.to_string().contains("unavailable"),
            "{direction:?}: {error}"
        );
    }
}

#[tokio::test]
async fn t718_raw_request_reports_effective_capabilities() {
    let token = "a".repeat(64);
    for bits in [2, 3, 6, 7] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut peer = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let bytes = [b"BLAUREQ2".as_slice(), token.as_bytes(), &[bits, 0, 1, 2]].concat();
        peer.write_all(&bytes).await.unwrap();
        let (_, caps, mode, detail) = protocol::accept(&listener, &token, Direction::Microphone)
            .await
            .unwrap();
        assert!(caps.microphone && caps.raw && !caps.speakers);
        assert_eq!(caps.speech, bits & 1 != 0);
        assert_eq!(caps.background, bits & 4 != 0);
        assert_eq!(mode, blent_config::audio::Processing::Raw);
        assert!(detail.contains("AEC unavailable or raw processing selected"));
    }
}

#[tokio::test]
async fn t718_packet_bounds_native_retirement_and_readiness() {
    let grant = grant();
    let packet = grant.encode(0, 1, &[123; 480]).unwrap();
    for length in [0, 1, 27, 28, 500, 987] {
        let mut reader = grant.reader();
        assert!(
            protocol::packet(&mut packet[..length].as_ref(), &mut reader)
                .await
                .is_err()
        );
    }
    let mut reader = grant.reader();
    assert_eq!(
        protocol::packet(&mut packet.as_slice(), &mut reader)
            .await
            .unwrap(),
        [&[0][..], &packet[28..]].concat()
    );
    assert!(protocol::packet(&mut packet.as_slice(), &mut reader)
        .await
        .is_err());
    for body in [
        "printf 'READY\\n'; cat >/dev/null",
        "printf 'WRONG!'; cat >/dev/null",
        "sleep 10",
    ] {
        let mut child = blent_config::commands::OwnedChild::spawn(
            Command::new("sh")
                .args(["-c", body])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .kill_on_drop(true),
        )
        .unwrap();
        if !body.starts_with("sleep") {
            assert_eq!(
                process::ready(
                    &mut child,
                    tokio::time::Instant::now() + Duration::from_secs(5)
                )
                .await
                .is_ok(),
                body.contains("READY")
            );
        }
        let retired = process::retire(child).await;
        assert!(retired.completion.is_complete());
    }
    assert!(executable("blent-t718-never-installed").is_err());
    assert!(process::spawn(
        Path::new("/nonexistent/t718"),
        blent_config::audio::AudioProfile::new(Direction::Microphone),
        &"a".repeat(64)
    )
    .is_err());
}

#[tokio::test]
async fn t718_sequence_gap_reaches_native_queue() {
    let grant = grant();
    let mut reader = grant.reader();
    let first = grant.encode(0, 1, &[0; 480]).unwrap();
    protocol::packet(&mut first.as_slice(), &mut reader)
        .await
        .unwrap();
    let gap = grant.encode(2, 2, &[123; 480]).unwrap();
    let native = protocol::packet(&mut gap.as_slice(), &mut reader)
        .await
        .unwrap();
    assert_eq!(native[0], 1, "T718 sequence gap must flush native queue");
    assert_eq!(native.len(), 985);
}

#[tokio::test]
async fn t719_speaker_transport_preserves_stereo_and_native_gaps() {
    use tokio::io::AsyncReadExt;
    let (mut client, mut server) = sockets().await;
    let grant = AudioGrant::issue(
        AudioProfile::new(Direction::Speakers),
        AudioCapabilities {
            speakers: true,
            speech: true,
            ..Default::default()
        },
    )
    .unwrap();
    let mut reader = grant.reader();
    let mut child = blent_config::commands::OwnedChild::spawn(
        Command::new("/bin/cat")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true),
    )
    .unwrap();
    let mut input = child.stdin.take().unwrap();
    for flag in [0, 1] {
        let mut bytes = vec![flag];
        bytes.extend_from_slice(&[0; 24]);
        for _ in 0..480 {
            bytes.extend_from_slice(&[0xd2, 0x04, 0x1f, 0xef]);
        }
        input.write_all(&bytes).await.unwrap();
    }
    drop(input);
    let send = speakers(&mut server, &mut child, grant);
    let receive = async {
        for discontinuity in [false, true] {
            let mut bytes = [0; 1972];
            client.read_exact(&mut bytes).await.unwrap();
            let frame = reader.decode(&bytes).unwrap();
            assert_eq!(frame.discontinuity, discontinuity);
            assert!(frame
                .samples()
                .as_chunks::<2>()
                .0
                .iter()
                .all(|pair| *pair == [1234, -4321]));
        }
    };
    let (result, ()) = tokio::time::timeout(Duration::from_secs(2), async {
        tokio::join!(send, receive)
    })
    .await
    .unwrap();
    assert!(result.is_err()); // EOF retires this session.
    process::retire(child).await;
}

#[test]
fn t719_native_speaker_packets_reject_bounded_invalid_flags_and_sizes() {
    for size in [0, 1, 1920, 1922, 4096] {
        assert!(
            blent_config::audio::PcmBlock::decode_pipe(Direction::Speakers, &vec![0; size])
                .is_err()
        );
    }
    for flag in 0..=255 {
        let mut bytes = [0; 1945];
        bytes[0] = flag;
        assert_eq!(
            blent_config::audio::PcmBlock::decode_pipe(Direction::Speakers, &bytes).is_ok(),
            flag <= 1
        );
    }
}

#[tokio::test]
async fn t720_native_clock_request_and_packet_transfer_are_explicit_and_atomic() {
    use blent_config::audio::ClockSample;
    let token = "a".repeat(64);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut peer = TcpStream::connect(listener.local_addr().unwrap())
        .await
        .unwrap();
    peer.write_all(&[b"BLAUREQ2".as_slice(), token.as_bytes(), &[7, 1, 1, 1]].concat())
        .await
        .unwrap();
    let (_, caps, _, _) = protocol::accept(&listener, &token, Direction::Microphone)
        .await
        .unwrap();
    let grant = AudioGrant::issue(AudioProfile::new(Direction::Microphone), caps).unwrap();
    let clock = ClockSample {
        epoch: 3,
        frames: 96000,
        nanos: 2_000_000_001,
    };
    let packet = grant
        .encode_with_clock(0, 1, &[123; 480], Some(clock))
        .unwrap();
    let mut reader = grant.reader();
    let mut bad = packet.clone();
    bad[28..36].fill(0);
    assert!(protocol::packet(&mut bad.as_slice(), &mut reader)
        .await
        .is_err());
    for size in [0, 27, 28, 51, 52, 1011] {
        assert!(protocol::packet(&mut &packet[..size], &mut reader)
            .await
            .is_err());
    }
    let native = protocol::packet(&mut packet.as_slice(), &mut reader)
        .await
        .unwrap();
    assert_eq!(native.len(), 985);
    assert_eq!(ClockSample::decode(&native[1..25]).unwrap(), Some(clock));
    assert_eq!(&native[25..], &packet[52..]);
    assert!(protocol::packet(&mut packet.as_slice(), &mut reader)
        .await
        .is_err());
    let mut captured = vec![1];
    captured.extend_from_slice(&ClockSample::encode(Some(clock)).unwrap());
    captured.extend_from_slice(&[1; 1920]);
    let block = blent_config::audio::PcmBlock::decode_pipe(Direction::Speakers, &captured).unwrap();
    assert_eq!(block.clock, Some(clock));
    assert!(block.discontinuity);
    captured[1..9].fill(0);
    assert!(blent_config::audio::PcmBlock::decode_pipe(Direction::Speakers, &captured).is_err());
}

#[tokio::test]
async fn t720_clocked_speaker_transport_preserves_native_counter_and_stereo() {
    use blent_config::audio::ClockSample;
    use tokio::io::AsyncReadExt;
    let (mut client, mut server) = sockets().await;
    let grant = AudioGrant::issue(
        AudioProfile::new(Direction::Speakers),
        AudioCapabilities {
            speakers: true,
            speech: true,
            ..Default::default()
        },
    )
    .unwrap();
    let mut reader = grant.reader();
    let clock = ClockSample {
        epoch: 1,
        frames: 480,
        nanos: 10_000_001,
    };
    let mut child = blent_config::commands::OwnedChild::spawn(
        Command::new("/bin/cat")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true),
    )
    .unwrap();
    let mut input = child.stdin.take().unwrap();
    input
        .write_all(
            &[
                &[0][..],
                &ClockSample::encode(Some(clock)).unwrap(),
                &[1; 1920],
            ]
            .concat(),
        )
        .await
        .unwrap();
    drop(input);
    let send = speakers(&mut server, &mut child, grant);
    let receive = async {
        let mut bytes = [0; 1972];
        client.read_exact(&mut bytes).await.unwrap();
        let block = reader.decode(&bytes).unwrap();
        assert_eq!(block.clock, Some(clock));
        assert!(block.samples().iter().all(|s| *s == 257));
    };
    let (result, ()) = tokio::time::timeout(Duration::from_secs(2), async {
        tokio::join!(send, receive)
    })
    .await
    .unwrap();
    assert!(result.is_err());
    process::retire(child).await;
}

#[tokio::test]
async fn t818_staging_reuse_keeps_packet_bytes_and_sequence_atomic() {
    let grant = grant();
    let mut reader = grant.reader();
    let mut staging = protocol::Staging::new();
    let first = grant.encode(0, 1, &[i16::MIN; 480]).unwrap();
    let packet = staging
        .packet(&mut first.as_slice(), &mut reader)
        .await
        .unwrap();
    let pointer = packet.as_ptr();
    assert_eq!(packet[0], 0);
    assert_eq!(&packet[1..], &first[28..]);
    let next = grant.encode(2, 2, &[i16::MAX; 480]).unwrap();
    for length in [0, 1, 27, 28, 29, next.len() - 1] {
        assert!(staging
            .packet(&mut &next[..length], &mut reader)
            .await
            .is_err());
    }
    let packet = staging
        .packet(&mut next.as_slice(), &mut reader)
        .await
        .unwrap();
    assert_eq!(packet.as_ptr(), pointer);
    assert_eq!(packet[0], 1);
    assert_eq!(&packet[1..], &next[28..]);
    assert!(staging
        .packet(&mut next.as_slice(), &mut reader)
        .await
        .is_err());
}

#[test]
fn t977_unimplemented_usb_audio_never_falls_back_to_adb_or_opens_native_devices() {
    if std::env::var_os("BLENT_T977_AUDIO_CHILD").is_some() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            for direction in [Direction::Microphone, Direction::Speakers] {
                if transport_capabilities(direction).usb {
                    continue;
                }
                let mut options = AudioOptions::new(direction);
                options.usb_peer = Some("a".repeat(64));
                let (_stop, stopped) = watch::channel(false);
                let report = Report::new(watch::channel(Default::default()).0);
                let error = run(options, stopped, report).await.unwrap_err();
                assert_eq!(
                    error.to_string(),
                    "direct-USB audio is not implemented",
                    "T977 USB must never use ADB or native audio"
                );
            }
        });
        return;
    }
    // An empty private PATH proves no real ADB/helper/desktop can be touched.
    let root = tempfile::tempdir().unwrap();
    let result = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "audio::tests::t977_unimplemented_usb_audio_never_falls_back_to_adb_or_opens_native_devices", "--nocapture"])
        .env("BLENT_T977_AUDIO_CHILD", "1").env("PATH", root.path())
        .env("XDG_RUNTIME_DIR", root.path().join("runtime"))
        .env("XDG_STATE_HOME", root.path().join("state"))
        .output().unwrap();
    assert!(
        result.status.success(),
        "{}{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
}
