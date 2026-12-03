//! T1668: authenticate one tablet connection and read exactly one bounded outcome.
use anyhow::{Context, Result};
use blent_config::nfc::{wire, Outcome, ACK, FRAME_HEADER_BYTES, GREETING_BYTES};
use std::time::Duration;
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::TcpListener,
    time::Instant,
};

/// A connection must authenticate promptly; unauthenticated peers cannot hold the session.
pub(super) const GREETING_DEADLINE: Duration = Duration::from_secs(2);
/// The tablet connects only after it holds the complete outcome.
pub(super) const OUTCOME_DEADLINE: Duration = Duration::from_secs(5);

/// Unauthenticated or stale connections are discarded; the first authenticated
/// connection decides the attempt, and its invalid frame fails the attempt.
pub(super) async fn receive(
    listener: &TcpListener,
    token: &str,
    deadline: Instant,
) -> Result<Outcome> {
    loop {
        let (mut socket, _) = tokio::time::timeout_at(
            deadline,
            crate::listener_retry::transient(|| listener.accept()),
        )
        .await
        .context("The tablet did not answer the NFC request in time")??;
        let greeting = (Instant::now() + GREETING_DEADLINE).min(deadline);
        if let Ok(Ok(())) =
            tokio::time::timeout_at(greeting, authenticate(&mut socket, token)).await
        {
            let complete = (Instant::now() + OUTCOME_DEADLINE).min(deadline);
            return tokio::time::timeout_at(complete, outcome(&mut socket))
                .await
                .context("The tablet did not finish sending its NFC result")?;
        }
    }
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
