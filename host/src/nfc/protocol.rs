//! T1668: authenticate one tablet connection and read exactly one bounded outcome.
use anyhow::{ensure, Context, Result};
use blent_config::nfc::{wire, Outcome, ACK, FRAME_HEADER_BYTES, GREETING_BYTES};
use blent_config::tablets::Identity;
use futures_util::{stream::FuturesUnordered, StreamExt};
use std::time::Duration;
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::Instant,
};

/// USB starts this budget at the first byte. ADB starts it at accept.
pub(super) const GREETING_DEADLINE: Duration = Duration::from_secs(2);
/// After the greeting the tablet holds its complete outcome.
pub(super) const OUTCOME_DEADLINE: Duration = Duration::from_secs(5);

/// Unauthenticated or stale connections are discarded; the first authenticated
/// connection decides the attempt, and its invalid frame fails the attempt.
pub(super) async fn receive(
    listener: &TcpListener,
    token: &str,
    deadline: Instant,
    target: Option<Identity>,
) -> Result<Outcome> {
    let usb = matches!(target, Some(Identity::UsbPeer(_)));
    let mut socket = tokio::time::timeout_at(deadline, authenticated_socket(listener, token, usb))
        .await
        .context("The tablet did not answer the NFC request in time")??;
    let complete = (Instant::now() + OUTCOME_DEADLINE).min(deadline);
    tokio::time::timeout_at(complete, async {
        let result = outcome(&mut socket).await?;
        if usb {
            ensure!(
                socket.read_u8().await? == ACK,
                "Invalid NFC acknowledgement receipt"
            );
        }
        Ok(result)
    })
    .await
    .context("The tablet did not finish sending its NFC result")?
}

/// One eager broker socket can wait for the user to present a tag. A bounded
/// set lets the original peer proceed alongside stale loopback connections.
/// Dropping the attempt releases every candidate socket and its greeting.
async fn authenticated_socket(listener: &TcpListener, token: &str, usb: bool) -> Result<TcpStream> {
    const MAX_CANDIDATES: usize = 4;
    let mut candidates = FuturesUnordered::new();
    loop {
        tokio::select! {
            biased;
            Some(candidate) = candidates.next(), if !candidates.is_empty() => {
                if let Ok(socket) = candidate { return Ok(socket); }
            }
            accepted = crate::listener_retry::transient(|| listener.accept()), if candidates.len() < MAX_CANDIDATES => {
                candidates.push(candidate(accepted?.0, token, usb));
            }
        }
    }
}

async fn candidate(mut socket: TcpStream, token: &str, usb: bool) -> Result<TcpStream> {
    if usb {
        ensure!(socket.peek(&mut [0]).await? > 0, "Closed NFC connection");
    }
    tokio::time::timeout(GREETING_DEADLINE, authenticate(&mut socket, token)).await??;
    Ok(socket)
}

pub(super) async fn authenticate(socket: &mut (impl AsyncRead + Unpin), token: &str) -> Result<()> {
    let mut greeting = [0; GREETING_BYTES];
    socket.read_exact(&mut greeting).await?;
    wire::check_greeting(&greeting, token)
}

/// Reads only the validated declared length, then acknowledges the complete outcome.
pub(super) async fn outcome(socket: &mut (impl AsyncRead + AsyncWrite + Unpin)) -> Result<Outcome> {
    let mut header = [0; FRAME_HEADER_BYTES];
    socket.read_exact(&mut header).await?;
    let (status, length) =
        wire::header(&header).context("The tablet sent an invalid NFC result")?;
    let mut body = vec![0; length];
    socket.read_exact(&mut body).await?;
    let outcome = wire::decode(status, &body).context("The tablet sent an invalid NFC result")?;
    socket.write_all(&[ACK]).await?;
    socket.flush().await?;
    Ok(outcome)
}
