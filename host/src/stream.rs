#[cfg(test)]
mod lag_tests;
mod liveness;
mod presence;
#[cfg(test)]
pub(crate) mod test_control;
#[cfg(test)]
mod wake_tests;
#[cfg(test)]
mod write_tests;

#[cfg(all(test, target_os = "linux"))]
mod resources;

use crate::listener_retry;
use crate::media::CodecConfig;
use crate::media::VideoPacket;
use crate::media_storage::MediaBytes as Bytes;
use anyhow::{Context, Result};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::broadcast;
use tracing::{error, info, warn};

const PACKET_TYPE_CONFIG: u8 = 0;
const PACKET_TYPE_FRAME: u8 = 1;

enum PacketHeader {
    Typed(u8),
    /// The tablet echoes the frame sequence when it renders the picture.
    Frame(u32),
}

/// If more than this many frames are queued for a client, skip ahead to the
/// most recent IDR instead of letting latency accumulate.
const MAX_BACKLOG: usize = 2;

/// Kernel send-buffer cap, in bytes. Roughly a couple of frames' worth at the
/// rates this streams at — enough to absorb scheduling jitter, too small to
/// hide a genuinely slow link.
const SEND_BUFFER_BYTES: usize = 128 * 1024;

pub struct StreamConfig {
    pub video_port: u16,
    /// Fallback for standalone servers; production uses the attachment lease.
    pub token: Option<String>,
}

impl Default for StreamConfig {
    fn default() -> Self {
        Self {
            video_port: 8890,
            token: None,
        }
    }
}

/// How long a client gets to present the token before the socket is closed.
const AUTH_TIMEOUT: tokio::time::Duration = tokio::time::Duration::from_secs(3);
const MAX_CLIENTS: usize = 16;
const WRITE_TIMEOUT: tokio::time::Duration = tokio::time::Duration::from_secs(1);

pub struct StreamServer {
    config: StreamConfig,
    attachment: Option<crate::attachment::Attachment>,
    codec_config: CodecConfig,
    /// Raised on attachment or viewer lag for the optional in-process encoder's next-frame
    /// keyframe request. The CLI uses its one-second wall-clock IDR schedule.
    idr_wanted: Arc<crate::media::KeyframeRequests>,
}

impl StreamServer {
    pub fn new(
        config: StreamConfig,
        codec_config: CodecConfig,
        idr_wanted: Arc<crate::media::KeyframeRequests>,
    ) -> Self {
        Self {
            config,
            attachment: None,
            codec_config,
            idr_wanted,
        }
    }

    pub fn with_attachment(mut self, attachment: crate::attachment::Attachment) -> Self {
        self.attachment = Some(attachment);
        self
    }

    pub async fn bind(&self) -> Result<TcpListener> {
        // The tablet reaches loopback through adb reverse.
        let addr = format!("127.0.0.1:{}", self.config.video_port);
        let listener = TcpListener::bind(&addr).await?;
        info!("Stream server on tcp://{}", addr);
        Ok(listener)
    }

    pub async fn run_with_listener(
        &self,
        video_tx: crate::video_queue::VideoSender,
        listener: TcpListener,
    ) -> Result<()> {
        listener_retry::serve(
            listener,
            MAX_CLIENTS,
            |error| error!("Accept failed: {}", error),
            |peer| warn!("Video client limit reached — dropping {}", peer),
            |socket, peer| {
                info!("Client connected: {}", peer);
                let tx = video_tx.clone();
                let idr_wanted = self.idr_wanted.clone();
                let cc = self.codec_config.clone();
                let token = self.config.token.clone();
                let lease = self
                    .attachment
                    .as_ref()
                    .map(crate::attachment::Attachment::lease);
                async move {
                    if let Err(e) =
                        Self::handle_attached_client(socket, tx, cc, token, idr_wanted, lease).await
                    {
                        warn!("Client {} disconnected: {}", peer, e);
                    }
                    info!("Client {} session ended", peer);
                }
            },
            std::future::pending(),
        )
        .await
    }

    async fn handle_attached_client(
        socket: TcpStream,
        video: crate::video_queue::VideoSender,
        config: CodecConfig,
        fallback: Option<String>,
        idr: Arc<crate::media::KeyframeRequests>,
        lease: Option<crate::attachment::Lease>,
    ) -> Result<()> {
        match lease {
            Some(lease) => {
                let token = lease.token(fallback.as_deref())?.map(str::to_owned);
                lease
                    .run(Self::handle_client(socket, video, config, token, idr))
                    .await
            }
            None => Self::handle_client(socket, video, config, fallback, idr).await,
        }
    }

    async fn handle_client(
        mut socket: TcpStream,
        video_tx: crate::video_queue::VideoSender,
        codec_config: CodecConfig,
        token: Option<String>,
        idr_wanted: Arc<crate::media::KeyframeRequests>,
    ) -> Result<()> {
        // Disable Nagle's algorithm for lower latency
        socket.set_nodelay(true)?;

        // With authentication enabled, nothing leaves this socket until the
        // client has proved it is the tablet we launched. The first 64 bytes are the session token in
        // hex; anything else, or silence, and the connection is dropped.
        if let Some(expected) = token.as_deref() {
            use tokio::io::AsyncReadExt;
            let mut buf = [0u8; 64];
            let read = tokio::time::timeout(AUTH_TIMEOUT, socket.read_exact(&mut buf)).await;
            let ok = matches!(read, Ok(Ok(_)))
                && std::str::from_utf8(&buf)
                    .map(|t| blent_config::credentials::token_matches(expected, t))
                    .unwrap_or(false);
            if !ok {
                warn!("Video client did not present a valid session token — dropped.");
                return Ok(());
            }
        }

        // Cap the kernel send buffer. Linux auto-tunes this into the megabytes,
        // which on a link slower than the encoder means frames sit invisibly in
        // the socket instead of surfacing as backpressure — the skip-ahead
        // logic below never sees them, and the delay lands on screen instead.
        // A small buffer makes a slow link show up immediately as a blocked
        // write, which is exactly what the backlog handling needs to react to.
        Self::set_send_buffer(&socket, SEND_BUFFER_BYTES);

        // Only admitted peers count as viewers or request encoder work.
        let liveness = liveness::configured_interval()?;
        let (presence_owner, capabilities) = presence::channel();
        let rx = video_tx
            .subscribe(Some(Arc::new(capabilities.clone())))
            .context("Video viewer epochs exhausted")?;
        idr_wanted.request();
        let (mut reader, writer) = socket.into_split();
        tokio::select! {
            result = Self::stream_packets(writer, rx, codec_config, video_tx.budget(), liveness, capabilities, idr_wanted) => result,
            // EOF or unexpected client bytes retire this original viewer.
            _ = presence::watch(&mut reader, presence_owner) => Ok(()),
        }
    }

    async fn stream_packets(
        socket: tokio::net::tcp::OwnedWriteHalf,
        mut rx: crate::video_queue::VideoReceiver,
        codec_config: CodecConfig,
        budget: Arc<crate::media_storage::Budget>,
        liveness: blent_config::video::liveness::Interval,
        capabilities: presence::View,
        idr_wanted: Arc<crate::media::KeyframeRequests>,
    ) -> Result<()> {
        let mut client = ClientPlayback {
            socket,
            last_write: tokio::time::Instant::now(),
            capabilities,
            viewer: ViewerPlayback::new(true),
            idr_wanted,
            scratch: VecDeque::with_capacity(crate::video_queue::QUEUE_PACKETS),
        };
        client.send_initial_config(&codec_config, &budget).await?;
        while let Some(first) = client.next_packet(&mut rx, liveness).await? {
            let batch = client.drain_batch(&mut rx, first);
            // Retained batch lifetime is bounded too, including a client
            // that makes tiny progress before each individual write deadline.
            tokio::time::timeout(WRITE_TIMEOUT, client.send_batch(batch)).await??;
        }
        Ok(())
    }

    /// Best-effort: a kernel that refuses the hint is not a reason to fail the
    /// connection, it just means latency behaves as it did before.
    fn set_send_buffer(socket: &TcpStream, bytes: usize) {
        if let Err(error) = socket2::SockRef::from(socket).set_send_buffer_size(bytes) {
            warn!("Could not set SO_SNDBUF: {error}");
        }
    }

    async fn write_packet(
        socket: &mut (impl tokio::io::AsyncWrite + Unpin),
        header: PacketHeader,
        payload: &[u8],
    ) -> Result<()> {
        tokio::time::timeout(
            WRITE_TIMEOUT,
            Self::write_packet_bytes(socket, header, payload),
        )
        .await?
    }

    async fn write_packet_bytes(
        socket: &mut (impl tokio::io::AsyncWrite + Unpin),
        header: PacketHeader,
        payload: &[u8],
    ) -> Result<()> {
        let mut bytes = [0; 9];
        let length = match header {
            PacketHeader::Typed(kind) => {
                bytes[4] = kind;
                5
            }
            PacketHeader::Frame(sequence) => {
                bytes[4] = PACKET_TYPE_FRAME;
                bytes[5..].copy_from_slice(&sequence.to_be_bytes());
                9
            }
        };
        let size = u32::try_from(payload.len())
            .ok()
            .and_then(|n| n.checked_add(length as u32 - 4))
            .context("Stream packet exceeds its wire length")?;
        bytes[..4].copy_from_slice(&size.to_be_bytes());
        Self::write_parts(socket, &bytes[..length], payload).await
    }

    async fn write_parts(
        socket: &mut (impl tokio::io::AsyncWrite + Unpin),
        header: &[u8],
        payload: &[u8],
    ) -> Result<()> {
        let mut slices = [
            std::io::IoSlice::new(header),
            std::io::IoSlice::new(payload),
        ];
        let mut remaining = &mut slices[..];
        while !remaining.is_empty() {
            let written = socket.write_vectored(remaining).await?;
            if written == 0 {
                return Err(std::io::Error::from(std::io::ErrorKind::WriteZero).into());
            }
            std::io::IoSlice::advance_slices(&mut remaining, written);
        }
        Ok(())
    }
}

struct ClientPlayback {
    socket: tokio::net::tcp::OwnedWriteHalf,
    last_write: tokio::time::Instant,
    capabilities: presence::View,
    idr_wanted: Arc<crate::media::KeyframeRequests>,
    viewer: ViewerPlayback,
    scratch: VecDeque<VideoPacket>,
}

/// Decode readiness and backlog state owned by one admitted viewer.
struct ViewerPlayback {
    last_sent_config: Option<Bytes>,
    last_generation: Option<Arc<AtomicBool>>,
    wait_for_idr: bool,
    dropped: u64,
}

enum ConfigurationIntent<'a> {
    Drop,
    Keep,
    Write(&'a Bytes),
}

enum FrameIntent {
    Drop,
    Write,
}

impl ViewerPlayback {
    fn new(wait_for_idr: bool) -> Self {
        Self {
            last_sent_config: None,
            last_generation: None,
            wait_for_idr,
            dropped: 0,
        }
    }

    fn wait_for_keyframe(&mut self) {
        self.wait_for_idr = true;
    }

    fn remember_config(&mut self, config: Bytes) {
        self.last_sent_config = Some(config);
    }

    fn skip_older_frames(&mut self, batch: &mut VecDeque<VideoPacket>) {
        if batch.len() <= MAX_BACKLOG {
            return;
        }
        if let Some(position) = batch.iter().rposition(|packet| packet.is_idr) {
            self.dropped += position as u64;
            for _ in 0..position {
                batch.pop_front();
            }
        }
    }

    fn configuration<'a>(&mut self, packet: &'a VideoPacket) -> ConfigurationIntent<'a> {
        let active = packet.generation.load(Ordering::Acquire);
        if !active {
            self.wait_for_keyframe();
        }
        let Some(config) = packet.codec_config.as_ref().filter(|_| active) else {
            self.dropped += 1;
            return ConfigurationIntent::Drop;
        };
        if self
            .last_generation
            .as_ref()
            .is_none_or(|previous| !Arc::ptr_eq(previous, &packet.generation))
        {
            self.wait_for_keyframe();
            self.last_generation = Some(packet.generation.clone());
        }
        if self.last_sent_config.as_ref() == Some(config) {
            ConfigurationIntent::Keep
        } else {
            ConfigurationIntent::Write(config)
        }
    }

    fn frame(&mut self, packet: &VideoPacket) -> FrameIntent {
        // A configuration write can outlive the encoder that supplied it.
        if !packet.generation.load(Ordering::Acquire) || (self.wait_for_idr && !packet.is_idr) {
            self.dropped += 1;
            return FrameIntent::Drop;
        }
        FrameIntent::Write
    }

    fn frame_written(&mut self) -> u64 {
        if std::mem::take(&mut self.wait_for_idr) {
            std::mem::take(&mut self.dropped)
        } else {
            0
        }
    }
}

async fn publish_packet(
    socket: &mut (impl tokio::io::AsyncWrite + Unpin),
    viewer: &mut ViewerPlayback,
    last_write: &mut tokio::time::Instant,
    packet: &VideoPacket,
) -> Result<()> {
    match viewer.configuration(packet) {
        ConfigurationIntent::Drop => return Ok(()),
        ConfigurationIntent::Keep => {}
        ConfigurationIntent::Write(config) => {
            StreamServer::write_packet(socket, PacketHeader::Typed(PACKET_TYPE_CONFIG), config)
                .await?;
            *last_write = tokio::time::Instant::now();
            viewer.remember_config(config.clone());
            viewer.wait_for_keyframe();
        }
    }
    let FrameIntent::Write = viewer.frame(packet) else {
        return Ok(());
    };
    StreamServer::write_packet(socket, PacketHeader::Frame(packet.seq), &packet.data).await?;
    *last_write = tokio::time::Instant::now();
    let resumed_after = viewer.frame_written();
    if resumed_after > 0 {
        info!("Resumed at IDR after dropping {} frames", resumed_after);
    }
    Ok(())
}

enum PlaybackEvent {
    Packet(std::result::Result<VideoPacket, broadcast::error::RecvError>),
    Capability,
    Liveness,
}

impl ClientPlayback {
    fn recover_lag(&mut self, lost: u64) {
        warn!("Client lagged {} frames, resuming at next IDR", lost);
        self.viewer.wait_for_keyframe();
        self.idr_wanted.request();
    }
    async fn send_liveness(&mut self) -> Result<()> {
        use blent_config::video::liveness;
        if !self.capabilities.supported() {
            return Ok(());
        }
        StreamServer::write_packet(
            &mut self.socket,
            PacketHeader::Typed(liveness::PACKET_TYPE),
            &liveness::PAYLOAD,
        )
        .await?;
        self.last_write = tokio::time::Instant::now();
        Ok(())
    }
    async fn next_event(
        &mut self,
        rx: &mut crate::video_queue::VideoReceiver,
        interval: std::time::Duration,
    ) -> PlaybackEvent {
        let deadline = self.last_write + interval;
        let supported = self.capabilities.supported();
        let tick = async {
            if !supported {
                std::future::pending::<()>().await;
            }
            tokio::time::sleep_until(deadline).await;
        };
        tokio::select! {
            _ = self.capabilities.changed() => PlaybackEvent::Capability,
            _ = tick => PlaybackEvent::Liveness,
            packet = rx.recv() => PlaybackEvent::Packet(packet),
        }
    }

    async fn next_packet(
        &mut self,
        rx: &mut crate::video_queue::VideoReceiver,
        interval: blent_config::video::liveness::Interval,
    ) -> Result<Option<VideoPacket>> {
        let interval = interval.duration();
        loop {
            // Ready but obsolete producer traffic cannot postpone wire liveness.
            if self.capabilities.supported()
                && tokio::time::Instant::now() >= self.last_write + interval
            {
                self.send_liveness().await?;
            }
            match self.next_event(rx, interval).await {
                PlaybackEvent::Liveness => self.send_liveness().await?,
                PlaybackEvent::Capability => {}
                PlaybackEvent::Packet(Ok(packet)) => return Ok(Some(packet)),
                PlaybackEvent::Packet(Err(broadcast::error::RecvError::Lagged(n))) => {
                    self.recover_lag(n);
                }
                PlaybackEvent::Packet(Err(broadcast::error::RecvError::Closed)) => return Ok(None),
            }
        }
    }
    async fn send_initial_config(
        &mut self,
        codec_config: &CodecConfig,
        budget: &Arc<crate::media_storage::Budget>,
    ) -> Result<()> {
        let ready =
            tokio::time::timeout(std::time::Duration::from_secs(5), codec_config.wait_ready())
                .await;
        let Ok(Some(config)) = ready else {
            warn!("Codec config not available after 5s, starting stream without it");
            return Ok(());
        };
        anyhow::ensure!(
            config.len() <= crate::video_queue::MAX_CONFIG_BYTES && config.charge(budget),
            "Initial codec configuration exceeds encoded storage or packet limit"
        );
        info!("Sending codec config to client ({} bytes)", config.len());
        StreamServer::write_packet(
            &mut self.socket,
            PacketHeader::Typed(PACKET_TYPE_CONFIG),
            &config,
        )
        .await?;
        self.last_write = tokio::time::Instant::now();
        self.viewer.remember_config(config);
        Ok(())
    }

    fn drain_batch(
        &mut self,
        rx: &mut crate::video_queue::VideoReceiver,
        first: VideoPacket,
    ) -> VecDeque<VideoPacket> {
        // Drain whatever else is already queued so we can see how far
        // behind this client is.
        let mut batch = std::mem::take(&mut self.scratch);
        batch.push_back(first);
        // A continuously producing encoder must not extend one drain forever.
        for _ in 1..crate::video_queue::QUEUE_PACKETS {
            match rx.try_recv() {
                Ok(p) => batch.push_back(p),
                Err(broadcast::error::TryRecvError::Lagged(n)) => {
                    self.recover_lag(n);
                    batch.clear();
                }
                Err(_) => break,
            }
        }

        // A keyframe lets a lagging viewer discard earlier dependencies.
        self.viewer.skip_older_frames(&mut batch);

        batch
    }

    async fn send_batch(&mut self, mut batch: VecDeque<VideoPacket>) -> Result<()> {
        while let Some(packet) = batch.pop_front() {
            publish_packet(
                &mut self.socket,
                &mut self.viewer,
                &mut self.last_write,
                &packet,
            )
            .await?;
        }
        self.scratch = batch;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::IoSlice,
        pin::Pin,
        task::{Context, Poll},
    };
    use tokio::io::AsyncReadExt;

    #[tokio::test]
    async fn t497_lagged_batch_forgets_old_dependencies_and_uses_the_latest_idr() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let _viewer = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (server, _) = listener.accept().await.unwrap();
        let (_, socket) = server.into_split();
        let mut playback = ClientPlayback {
            socket,
            last_write: tokio::time::Instant::now(),
            capabilities: presence::channel().1,
            viewer: ViewerPlayback::new(false),
            idr_wanted: Default::default(),
            scratch: VecDeque::new(),
        };
        let generation = crate::media::EncoderGeneration::new();
        let packet = |seq| VideoPacket {
            data: Bytes::from(vec![1]),
            is_idr: seq == 5,
            seq,
            codec_config: None,
            generation: generation.active.clone(),
        };
        let (sender, mut receiver) =
            crate::video_queue::channel(4, Default::default(), Default::default());
        assert!(sender.send(packet(0)).is_ok());
        let first = receiver.try_recv().unwrap();
        for seq in 1..=6 {
            assert!(sender.send(packet(seq)).is_ok());
        }
        let batch = playback.drain_batch(&mut receiver, first);
        assert_eq!(batch.iter().map(|p| p.seq).collect::<Vec<_>>(), [5, 6]);
        assert!(playback.viewer.wait_for_idr);
        assert_eq!(playback.viewer.dropped, 2);
        assert!(receiver.try_recv().is_err());
    }

    #[tokio::test]
    async fn t391_initial_config_counts_backing_before_first_frame() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut viewer = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (socket, _) = listener.accept().await.unwrap();
        let mut storage = Vec::with_capacity(8192);
        storage.push(1);
        let cache = CodecConfig::new(Some(Bytes::from(storage)));
        let (tx, _) = crate::video_queue::channel(8, Default::default(), Default::default());
        let task = tokio::spawn(StreamServer::handle_client(
            socket,
            tx.clone(),
            cache.clone(),
            None,
            Default::default(),
        ));
        assert_eq!(
            t227_read_packet(&mut viewer).await,
            (PACKET_TYPE_CONFIG, vec![1])
        );
        let retained = tx.usage().0;
        task.abort();
        let _ = task.await;
        drop(cache);
        assert_eq!(
            retained, 8192,
            "T391: initial codec cache escaped the storage budget"
        );
        assert_eq!(tx.usage().0, 0);
    }

    #[tokio::test]
    async fn t391_stalled_frame_and_config_writes_have_a_deadline() {
        for frame in [false, true] {
            let (mut writer, _unread) = tokio::io::duplex(1);
            let result = tokio::time::timeout(std::time::Duration::from_millis(1250), async {
                if frame {
                    StreamServer::write_packet(&mut writer, PacketHeader::Frame(1), b"frame").await
                } else {
                    StreamServer::write_packet(
                        &mut writer,
                        PacketHeader::Typed(PACKET_TYPE_CONFIG),
                        b"config",
                    )
                    .await
                }
            })
            .await;
            assert!(
                result.is_ok(),
                "T391: stalled write retained its packet indefinitely"
            );
            assert!(
                result.unwrap().is_err(),
                "T391: incomplete frame reported success"
            );
        }
    }

    #[tokio::test]
    async fn t391_replay_batch_allocations() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let _viewer = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (server, _) = listener.accept().await.unwrap();
        let (_, socket) = server.into_split();
        let mut playback = ClientPlayback {
            socket,
            last_write: tokio::time::Instant::now(),
            capabilities: presence::channel().1,
            viewer: ViewerPlayback::new(true),
            idr_wanted: Default::default(),
            scratch: VecDeque::with_capacity(crate::video_queue::QUEUE_PACKETS),
        };
        let generation = crate::media::EncoderGeneration::new();
        let packet = VideoPacket {
            data: Bytes::from(vec![1; 64 * 1024]),
            is_idr: false,
            seq: 0,
            codec_config: Some(Bytes::from_static(b"config")),
            generation: generation.active.clone(),
        };
        let (tx, mut rx) = crate::video_queue::channel(8, Default::default(), Default::default());
        let (_, counts) = crate::allocation_probe::measure(|| {
            for _ in 0..10000 {
                for _ in 0..8 {
                    tx.send(packet.clone()).ok().unwrap();
                }
                let first = rx.try_recv().unwrap();
                let batch = playback.drain_batch(&mut rx, first);
                assert_eq!(batch.len(), 8);
                let mut batch = batch;
                batch.clear();
                playback.scratch = batch;
            }
        });
        assert!(
            counts.allocations <= 1 && counts.reallocations == 0,
            "T391: batch allocation returned"
        );
        println!(
            "T391 batches=10000 allocations={} reallocations={} requested_bytes={}",
            counts.allocations, counts.reallocations, counts.requested_bytes
        );
    }

    fn playback_packet(
        generation: &crate::media::EncoderGeneration,
        config: Bytes,
        seq: u32,
        key: bool,
    ) -> VideoPacket {
        VideoPacket {
            data: Bytes::from(vec![seq as u8; 3]),
            codec_config: Some(config),
            generation: generation.active.clone(),
            seq,
            is_idr: key,
        }
    }

    async fn read_configuration(socket: &mut (impl tokio::io::AsyncRead + Unpin), expected: &[u8]) {
        let kind = socket.read_u8().await.unwrap();
        assert_eq!(kind, PACKET_TYPE_CONFIG);
        let mut bytes = vec![0; expected.len()];
        socket.read_exact(&mut bytes).await.unwrap();
        assert_eq!(bytes, expected);
    }

    #[tokio::test]
    async fn t2732_generation_retired_during_config_publishes_only_the_successor_key() {
        let (mut output, mut input) = tokio::io::duplex(8);
        let original = crate::media::EncoderGeneration::new();
        let old_config = Bytes::from(vec![31; 32]);
        let packet = playback_packet(&original, old_config.clone(), 7, true);
        let first = tokio::spawn(async move {
            let mut viewer = ViewerPlayback::new(true);
            let mut last_write = tokio::time::Instant::now();
            publish_packet(&mut output, &mut viewer, &mut last_write, &packet)
                .await
                .unwrap();
            (output, viewer, last_write)
        });
        assert_eq!(input.read_u32().await.unwrap(), 33);
        // Configuration is bigger than the owned pipe. It cannot settle while unread.
        assert!(!first.is_finished());
        original.active.store(false, Ordering::Release);
        read_configuration(&mut input, &old_config).await;
        let (mut output, mut viewer, mut last_write) = first.await.unwrap();
        assert_eq!(viewer.dropped, 1);
        assert_eq!(viewer.last_sent_config, Some(old_config));
        let successor = crate::media::EncoderGeneration::new();
        let config = Bytes::from(vec![93; 32]);
        let delta = playback_packet(&successor, config.clone(), 8, false);
        let key = playback_packet(&successor, config.clone(), 9, true);
        let flush = async {
            publish_packet(&mut output, &mut viewer, &mut last_write, &delta)
                .await
                .unwrap();
            publish_packet(&mut output, &mut viewer, &mut last_write, &key)
                .await
                .unwrap();
            output.shutdown().await.unwrap();
        };
        let read = async {
            assert_eq!(input.read_u32().await.unwrap(), 33);
            read_configuration(&mut input, &config).await;
            assert_eq!(input.read_u32().await.unwrap(), 8);
            assert_eq!(input.read_u8().await.unwrap(), PACKET_TYPE_FRAME);
            assert_eq!(input.read_u32().await.unwrap(), 9);
            let mut tail = Vec::new();
            input.read_to_end(&mut tail).await.unwrap();
            assert_eq!(tail, [9; 3]);
        };
        tokio::join!(flush, read);
        assert_eq!(viewer.dropped, 0);
        assert!(!viewer.wait_for_idr);
    }

    #[tokio::test]
    async fn t2732_failed_configuration_write_keeps_the_last_settled_receipt() {
        let (mut wire, reader) = tokio::io::duplex(8);
        drop(reader);
        let old = Bytes::from(vec![3]);
        let generation = crate::media::EncoderGeneration::new();
        let packet = playback_packet(&generation, Bytes::from(vec![7; 32]), 1, true);
        let mut viewer = ViewerPlayback::new(false);
        viewer.remember_config(old.clone());
        let previous_write = tokio::time::Instant::now();
        let mut last_write = previous_write;
        let error = publish_packet(&mut wire, &mut viewer, &mut last_write, &packet)
            .await
            .unwrap_err();
        assert_eq!(
            error.downcast_ref::<std::io::Error>().unwrap().kind(),
            std::io::ErrorKind::BrokenPipe
        );
        assert_eq!(viewer.last_sent_config, Some(old));
        assert_eq!(last_write, previous_write);
    }

    #[tokio::test]
    async fn t2732_failed_idr_write_keeps_wait_and_drop_receipts() {
        let (mut output, input) = tokio::io::duplex(8);
        drop(input);
        let generation = crate::media::EncoderGeneration::new();
        let config = Bytes::from(vec![14]);
        let key = playback_packet(&generation, config.clone(), 43, true);
        let mut viewer = ViewerPlayback::new(true);
        viewer.remember_config(config.clone());
        viewer.dropped = 3;
        let previous_write = tokio::time::Instant::now();
        let mut last_write = previous_write;

        let error = publish_packet(&mut output, &mut viewer, &mut last_write, &key)
            .await
            .unwrap_err();
        assert_eq!(
            error.downcast_ref::<std::io::Error>().unwrap().kind(),
            std::io::ErrorKind::BrokenPipe
        );
        assert!(viewer.wait_for_idr);
        assert_eq!(viewer.dropped, 3);
        assert_eq!(viewer.last_sent_config, Some(config));
        assert_eq!(last_write, previous_write);
    }

    async fn t227_read_packet(socket: &mut TcpStream) -> (u8, Vec<u8>) {
        use tokio::io::AsyncReadExt;
        let len = socket.read_u32().await.unwrap();
        let kind = socket.read_u8().await.unwrap();
        let mut data = vec![0; len as usize - 1];
        socket.read_exact(&mut data).await.unwrap();
        (kind, data)
    }

    #[tokio::test]
    async fn t227_queued_frame_keeps_its_codec_configuration() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut viewer = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (server, _) = listener.accept().await.unwrap();
        let (_, writer) = server.into_split();
        let old = Bytes::from_static(b"h264-1280x800");
        let new = Bytes::from_static(b"hevc-1920x1080");
        let (tx, rx) = crate::video_queue::channel(8, Default::default(), Default::default());
        tx.send(VideoPacket {
            seq: 0,
            is_idr: true,
            data: old.clone(),
            codec_config: Some(old.clone()),
            generation: Arc::new(AtomicBool::new(true)),
        })
        .ok()
        .unwrap();
        // The cache changes after encoding/queueing, before this client runs.
        let playback = tokio::spawn(StreamServer::stream_packets(
            writer,
            rx,
            CodecConfig::new(Some(new.clone())),
            tx.budget(),
            blent_config::video::liveness::interval(2000).unwrap(),
            presence::channel().1,
            Default::default(),
        ));
        assert_eq!(
            t227_read_packet(&mut viewer).await,
            (PACKET_TYPE_CONFIG, new.to_vec())
        );
        assert_eq!(
            t227_read_packet(&mut viewer).await,
            (PACKET_TYPE_CONFIG, old.to_vec()),
            "T227: each frame must follow its own encoder's configuration"
        );
        let (kind, frame) = t227_read_packet(&mut viewer).await;
        assert_eq!(kind, PACKET_TYPE_FRAME);
        assert_eq!(&frame[4..], old.as_ref());
        drop(tx);
        playback.await.unwrap().unwrap();
    }

    async fn t227_retirement_case(new: &'static [u8]) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut viewer = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (server, _) = listener.accept().await.unwrap();
        let (_, socket) = server.into_split();
        let mut playback = ClientPlayback {
            socket,
            last_write: tokio::time::Instant::now(),
            capabilities: presence::channel().1,
            viewer: ViewerPlayback::new(true),
            idr_wanted: Default::default(),
            scratch: VecDeque::with_capacity(crate::video_queue::QUEUE_PACKETS),
        };
        let old = crate::media::EncoderGeneration::new();
        let fresh = crate::media::EncoderGeneration::new();
        let packet =
            |seq, is_idr, data: &'static [u8], generation: &crate::media::EncoderGeneration| {
                VideoPacket {
                    seq,
                    is_idr,
                    data: Bytes::from_static(data),
                    codec_config: Some(Bytes::from_static(data)),
                    generation: generation.active.clone(),
                }
            };
        let (tx, mut rx) = crate::video_queue::channel(8, Default::default(), Default::default());
        tx.send(packet(0, true, b"h264-1280x800", &old))
            .ok()
            .unwrap();
        let first = rx.recv().await.unwrap();
        let mut delayed = playback.drain_batch(&mut rx, first);
        drop(old); // restart after drain, while this client was delayed
        delayed.push_back(packet(1, false, new, &fresh));
        delayed.push_back(packet(2, true, new, &fresh));
        playback.send_batch(delayed).await.unwrap();
        drop(playback);
        assert_eq!(
            t227_read_packet(&mut viewer).await,
            (PACKET_TYPE_CONFIG, new.to_vec())
        );
        let (kind, frame) = t227_read_packet(&mut viewer).await;
        assert_eq!(kind, PACKET_TYPE_FRAME);
        assert_eq!(&frame[..4], &2u32.to_be_bytes());
        assert_eq!(&frame[4..], new);
        use tokio::io::AsyncReadExt;
        assert_eq!(
            viewer.read(&mut [0]).await.unwrap(),
            0,
            "T227: retired frames escaped"
        );
    }

    #[tokio::test]
    async fn t227_retired_batches_are_discarded_across_codec_and_resolution_changes() {
        t227_retirement_case(b"h264-1920x1080").await;
        t227_retirement_case(b"hevc-1920x1080").await;
    }

    async fn t267_connection(
        expected: Option<String>,
    ) -> (
        TcpStream,
        crate::video_queue::VideoSender,
        tokio::task::JoinHandle<Result<()>>,
    ) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let viewer = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (socket, _) = listener.accept().await.unwrap();
        let (tx, _) = crate::video_queue::channel(8, Default::default(), Default::default());
        let task = tokio::spawn(StreamServer::handle_client(
            socket,
            tx.clone(),
            CodecConfig::new(Some(Bytes::from_static(b"headers"))),
            expected,
            Default::default(),
        ));
        (viewer, tx, task)
    }

    async fn t267_expect_stream(expected: Option<String>, saved: Option<&str>) {
        use tokio::time::{timeout, Duration};
        let (mut viewer, tx, task) = t267_connection(expected).await;
        if let Some(token) = saved {
            // Android writes the saved token before reading any video. TCP
            // fragmentation must not turn that authentication record into extra input.
            for chunk in token.as_bytes().chunks(3) {
                viewer.write_all(chunk).await.unwrap();
                tokio::task::yield_now().await;
            }
        }
        assert_eq!(
            timeout(Duration::from_secs(1), t227_read_packet(&mut viewer))
                .await
                .unwrap(),
            (PACKET_TYPE_CONFIG, b"headers".to_vec())
        );
        // Ensure the monitor has consumed the prefix before sending a new IDR.
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert_eq!(
            tx.receiver_count(),
            1,
            "T267 saved token disconnected a viewer"
        );
        tx.send(VideoPacket {
            seq: 42,
            is_idr: true,
            data: Bytes::from_static(b"frame"),
            codec_config: Some(Bytes::from_static(b"headers")),
            generation: Arc::new(AtomicBool::new(true)),
        })
        .ok()
        .unwrap();
        let (kind, data) = timeout(Duration::from_secs(1), t227_read_packet(&mut viewer))
            .await
            .unwrap();
        assert_eq!(kind, PACKET_TYPE_FRAME);
        assert_eq!(&data[..4], &42u32.to_be_bytes());
        assert_eq!(&data[4..], b"frame");
        drop(viewer);
        timeout(Duration::from_secs(1), task)
            .await
            .expect("T267 idle disconnect leaked capture")
            .unwrap()
            .unwrap();
        assert_eq!(tx.receiver_count(), 0);
    }

    async fn t267_reject_obsolete_prefix(saved: &str) {
        let (mut viewer, tx, task) = t267_connection(None).await;
        let _ = viewer.write_all(saved.as_bytes()).await;
        tokio::time::timeout(std::time::Duration::from_secs(1), task)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(
            tx.receiver_count(),
            0,
            "T1567 obsolete prefix retained viewer"
        );
    }

    #[tokio::test]
    async fn t267_current_token_rotation_preserves_fragmented_authentication() {
        let saved = "a".repeat(64);
        t267_expect_stream(Some(saved.clone()), Some(&saved)).await;
        t267_reject_obsolete_prefix(&saved).await;
        t267_expect_stream(Some(saved.clone()), Some(&saved)).await;
        let rotated = "b".repeat(64);
        t267_expect_stream(Some(rotated.clone()), Some(&rotated)).await;
    }

    #[tokio::test]
    async fn t267_explicit_standalone_stream_has_no_prefix_and_cleans_up_when_idle() {
        t267_expect_stream(None, None).await;
    }

    #[tokio::test]
    async fn t267_enabled_auth_rejects_stale_and_missing_tokens_before_video() {
        use tokio::io::AsyncReadExt;
        for presented in ["a".repeat(64), String::new()] {
            let (mut viewer, tx, task) = t267_connection(Some("b".repeat(64))).await;
            viewer.write_all(presented.as_bytes()).await.unwrap();
            viewer.shutdown().await.unwrap();
            assert_eq!(
                tokio::time::timeout(AUTH_TIMEOUT, viewer.read(&mut [0]))
                    .await
                    .unwrap()
                    .unwrap(),
                0
            );
            task.await.unwrap().unwrap();
            assert_eq!(tx.receiver_count(), 0);
        }
    }

    #[tokio::test]
    async fn t267_disabled_auth_bounds_optional_prefix_and_rejects_extra_input() {
        use tokio::io::AsyncReadExt;
        for prefix in [
            b"x".to_vec(),
            [vec![b'a'; 63], vec![b'z']].concat(),
            [vec![b'a'; 64], vec![b'x']].concat(),
            vec![b'a'],
        ] {
            let (mut viewer, tx, task) = t267_connection(None).await;
            let _ = viewer.write_all(&prefix).await;
            let mut received = Vec::new();
            let closed = tokio::time::timeout(
                AUTH_TIMEOUT + std::time::Duration::from_secs(1),
                viewer.read_to_end(&mut received),
            )
            .await;
            assert!(
                closed.is_ok(),
                "T267 malformed/partial prefix retained viewer"
            );
            // No frames were offered; disabled authentication may send its
            // cached header before the prefix monitor rejects the connection.
            assert!(received.len() <= 12);
            task.await.unwrap().unwrap();
            assert_eq!(tx.receiver_count(), 0);
        }
    }

    async fn authenticated_test_server() -> (
        Arc<StreamServer>,
        futures_util::future::AbortHandle,
        crate::video_queue::VideoSender,
        std::net::SocketAddr,
        tokio::task::JoinHandle<Result<()>>,
    ) {
        let server = Arc::new(StreamServer::new(
            StreamConfig {
                token: Some("a".repeat(64)),
                ..Default::default()
            },
            CodecConfig::new(Some(Bytes::from_static(b"headers"))),
            Default::default(),
        ));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (tx, _) = crate::video_queue::channel(8, Default::default(), Default::default());
        let (cancel, work) = test_control::controlled({
            let server = server.clone();
            let tx = tx.clone();
            async move { server.run_with_listener(tx, listener).await }
        });
        let task = tokio::spawn(work);
        (server, cancel, tx, address, task)
    }

    #[tokio::test]
    async fn t139_only_authenticated_clients_request_capture() {
        use tokio::io::AsyncReadExt;
        use tokio::time::{sleep, timeout, Duration};
        let (server, cancel, tx, address, task) = authenticated_test_server().await;
        let mut client = TcpStream::connect(address).await.unwrap();
        sleep(Duration::from_millis(20)).await;
        assert_eq!(
            tx.receiver_count(),
            0,
            "pending token subscribed to capture"
        );
        assert!(!server.idr_wanted.take());
        client.write_all("b".repeat(64).as_bytes()).await.unwrap();
        assert_eq!(
            timeout(Duration::from_secs(1), client.read(&mut [0]))
                .await
                .unwrap()
                .unwrap(),
            0
        );
        assert_eq!(tx.receiver_count(), 0);
        assert!(!server.idr_wanted.take());
        let mut client = TcpStream::connect(address).await.unwrap();
        client.write_all("a".repeat(64).as_bytes()).await.unwrap();
        timeout(Duration::from_secs(1), client.read_exact(&mut [0; 12]))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(tx.receiver_count(), 1);
        assert!(server.idr_wanted.take());
        cancel.abort();
        task.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn t139_pending_admission_is_bounded_and_reusable() {
        use tokio::io::AsyncReadExt;
        use tokio::time::{sleep, timeout, Duration};
        let (_server, cancel, _, address, task) = authenticated_test_server().await;
        let mut clients = Vec::new();
        for _ in 0..16 {
            clients.push(TcpStream::connect(address).await.unwrap());
            tokio::task::yield_now().await;
        }
        let mut excess = TcpStream::connect(address).await.unwrap();
        assert_eq!(
            timeout(Duration::from_secs(1), excess.read(&mut [0]))
                .await
                .expect("excess unauthenticated connection stayed open")
                .unwrap(),
            0
        );
        drop(clients);
        timeout(Duration::from_secs(1), async {
            loop {
                let mut client = TcpStream::connect(address).await.unwrap();
                if client.write_all("a".repeat(64).as_bytes()).await.is_ok()
                    && client.read_exact(&mut [0; 12]).await.is_ok()
                {
                    break;
                }
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("closed pending clients did not free admission capacity");
        cancel.abort();
        task.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn t139_idle_authenticated_disconnect_frees_capture() {
        use tokio::io::AsyncReadExt;
        use tokio::time::{timeout, Duration};
        let (_server, cancel, tx, address, task) = authenticated_test_server().await;
        let mut client = TcpStream::connect(address).await.unwrap();
        client.write_all("a".repeat(64).as_bytes()).await.unwrap();
        timeout(Duration::from_secs(1), client.read_exact(&mut [0; 12]))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(tx.receiver_count(), 1);
        drop(client);
        timeout(Duration::from_secs(1), async {
            while tx.receiver_count() != 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("idle disconnected client retained capture subscription");
        cancel.abort();
        task.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn t138_server_shutdown_retires_authenticated_clients() {
        use tokio::io::AsyncReadExt;
        use tokio::time::{timeout, Duration};
        for abort in [false, true] {
            let token = "a".repeat(64);
            let server = Arc::new(StreamServer::new(
                StreamConfig {
                    token: Some(token.clone()),
                    ..Default::default()
                },
                CodecConfig::new(Some(Bytes::from_static(b"headers"))),
                Default::default(),
            ));
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let (tx, _) = crate::video_queue::channel(8, Default::default(), Default::default());
            let (cancel, work) = test_control::controlled({
                let server = server.clone();
                let tx = tx.clone();
                async move { server.run_with_listener(tx, listener).await }
            });
            let task = tokio::spawn(work);
            let mut client = TcpStream::connect(address).await.unwrap();
            client.write_all(token.as_bytes()).await.unwrap();
            let mut config = [0; 12];
            timeout(Duration::from_secs(1), client.read_exact(&mut config))
                .await
                .unwrap()
                .unwrap();
            assert_eq!(&config[5..], b"headers");
            assert_eq!(tx.receiver_count(), 1);
            if abort {
                task.abort();
            } else {
                cancel.abort();
            }
            let result = timeout(Duration::from_secs(1), task).await.unwrap();
            if !abort {
                result.unwrap().unwrap();
            }
            let mut byte = [0];
            assert_eq!(
                timeout(Duration::from_secs(1), client.read(&mut byte))
                    .await
                    .expect("server shutdown left a video socket alive")
                    .unwrap(),
                0
            );
            assert_eq!(tx.receiver_count(), 0);
        }
    }

    #[tokio::test]
    async fn t056_idle_server_does_not_count_as_a_video_client() {
        let server = StreamServer::new(
            StreamConfig::default(),
            Default::default(),
            Default::default(),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (tx, _) = crate::video_queue::channel(8, Default::default(), Default::default());
        let mut running = Box::pin(server.run_with_listener(tx.clone(), listener));
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(20), &mut running)
                .await
                .is_err()
        );
        assert_eq!(
            tx.receiver_count(),
            0,
            "only connected clients should subscribe"
        );
    }

    #[derive(Default)]
    struct Writer {
        bytes: Vec<u8>,
        writes: usize,
        max_write: usize,
    }
    impl tokio::io::AsyncWrite for Writer {
        fn poll_write(
            mut self: Pin<&mut Self>,
            _: &mut Context<'_>,
            bytes: &[u8],
        ) -> Poll<std::io::Result<usize>> {
            let n = if self.max_write == 0 {
                bytes.len()
            } else {
                bytes.len().min(self.max_write)
            };
            self.writes += 1;
            self.bytes.extend_from_slice(&bytes[..n]);
            Poll::Ready(Ok(n))
        }
        fn poll_write_vectored(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            slices: &[IoSlice<'_>],
        ) -> Poll<std::io::Result<usize>> {
            let data: Vec<u8> = slices.iter().flat_map(|s| s.iter().copied()).collect();
            self.as_mut().poll_write(cx, &data)
        }
        fn is_write_vectored(&self) -> bool {
            true
        }
        fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }
        fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    #[tokio::test]
    async fn t071_frame_header_and_payload_share_one_write_and_handle_short_writes() {
        for max_write in [0, 2, 7, 10] {
            let mut writer = Writer {
                max_write,
                ..Default::default()
            };
            StreamServer::write_packet(&mut writer, PacketHeader::Frame(0x12345678), &[9, 8, 7])
                .await
                .unwrap();
            assert_eq!(
                writer.bytes,
                [0, 0, 0, 8, 1, 0x12, 0x34, 0x56, 0x78, 9, 8, 7]
            );
            if max_write == 0 {
                assert_eq!(writer.writes, 1);
            }
        }
    }
}

#[cfg(test)]
mod liveness_tests;

#[cfg(test)]
mod presence_tests;

#[cfg(test)]
mod viewer_tests;
