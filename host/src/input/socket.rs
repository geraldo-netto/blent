//! Accept bounded WebSocket connections and authenticate before admitting input.
use super::InputEvent;
use anyhow::{Context, Result};
use futures_util::{SinkExt, StreamExt};
use tokio::sync::watch;
use tokio_tungstenite::{
    accept_async_with_config,
    tungstenite::{protocol::WebSocketConfig, Message},
};
use tracing::warn;

pub(super) struct PendingInput {
    pub(super) activity: Option<watch::Receiver<blent_config::host_activity::Publication>>,
    pub(super) fixed_mode: Option<bool>,
    pub(super) attachment: Option<crate::attachment::Lease>,
    pub(super) stream: tokio::net::TcpStream,
    pub(super) deadline: tokio::time::Instant,
}
impl PendingInput {
    pub(super) fn new(stream: tokio::net::TcpStream) -> Self {
        Self {
            activity: None,
            attachment: None,
            fixed_mode: None,
            stream,
            deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(3),
        }
    }
}

pub(super) type InputSocket = tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>;

pub(super) async fn send_controller_message(
    sender: &mut futures_util::stream::SplitSink<InputSocket, Message>,
    message: Message,
    ownership: &mut watch::Receiver<u64>,
) -> Result<bool> {
    // A non-reading retired peer must not retain an admission slot merely
    // because its socket is full. Cancellation drops this connection too.
    tokio::select! {
        biased;
        _ = ownership.changed() => Ok(false),
        result = sender.send(message) => {
            result?;
            Ok(true)
        }
    }
}

async fn authenticate_input(
    ws_sender: &mut futures_util::stream::SplitSink<InputSocket, Message>,
    ws_receiver: &mut futures_util::stream::SplitStream<InputSocket>,
    expected: Option<&str>,
    deadline: tokio::time::Instant,
    relaunch: &tokio::sync::Notify,
) -> bool {
    // Authenticate before anything else happens: no greeting, no events.
    if let Some(expected) = expected {
        let first = tokio::time::timeout_at(deadline, ws_receiver.next()).await;
        let ok = match first {
            Ok(Some(Ok(Message::Text(text)))) => matches!(
                serde_json::from_str::<InputEvent>(&text),
                Ok(InputEvent::Auth { token }) if blent_config::credentials::token_matches(expected, &token)
            ),
            _ => false,
        };
        if !ok {
            // The app reconnects every two seconds; after a handful of these
            // the log has made its point.
            static DROPS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            let n = DROPS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if n < 5 {
                warn!(
                    "Input client did not authenticate — dropped. Re-sending the token to the app."
                );
            } else if n == 5 {
                warn!("Further unauthenticated clients will be dropped quietly.");
            }
            // Most likely the app was started by hand and never received a
            // token. The protected broadcast delivers one without opening an Activity.
            relaunch.notify_one();
            let _ = tokio::time::timeout_at(deadline, ws_sender.send(Message::Close(None))).await;
            return false;
        }
    }

    true
}

pub(super) async fn accept(
    stream: tokio::net::TcpStream,
    deadline: tokio::time::Instant,
    attachment: Option<&crate::attachment::Lease>,
    configured_token: Option<&str>,
    relaunch: &tokio::sync::Notify,
) -> Result<
    Option<(
        futures_util::stream::SplitSink<InputSocket, Message>,
        futures_util::stream::SplitStream<InputSocket>,
    )>,
> {
    // Input events are a few hundred bytes. The library default of 64 MiB
    // per message is a memory bill nobody on this socket should be able to
    // run up.
    let ws_cfg = WebSocketConfig::default()
        .read_buffer_size(16 * 1024)
        .max_message_size(Some(64 * 1024))
        .max_frame_size(Some(64 * 1024));
    let ws_stream =
        tokio::time::timeout_at(deadline, accept_async_with_config(stream, Some(ws_cfg)))
            .await
            .context("WebSocket handshake timed out")?
            .context("WebSocket handshake failed")?;

    let (mut ws_sender, mut ws_receiver) = ws_stream.split();

    let token = match attachment {
        Some(lease) => lease.token(configured_token)?,
        None => configured_token,
    };
    if !authenticate_input(&mut ws_sender, &mut ws_receiver, token, deadline, relaunch).await {
        return Ok(None);
    }

    Ok(Some((ws_sender, ws_receiver)))
}
