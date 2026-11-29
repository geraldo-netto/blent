use anyhow::Result;
use std::time::Duration;
use tokio::time::Instant;

pub(super) async fn feedback(
    reader: &mut (impl tokio::io::AsyncRead + Unpin),
    writer: &mut (impl tokio::io::AsyncWrite + Unpin),
    stalled: &mut bool,
    started: Instant,
    stall_ms: u64,
) -> Result<()> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    // Keep a complete available feedback message together when injecting a delay.
    let mut bytes = [0; 8192];
    loop {
        let size = reader.read(&mut bytes).await?;
        if size == 0 {
            return Ok(());
        }
        if !*stalled && started.elapsed() >= Duration::from_secs(2) {
            *stalled = true;
            eprintln!(
                "inject feedback stall at {} ms",
                started.elapsed().as_millis()
            );
            tokio::time::sleep(Duration::from_millis(stall_ms)).await;
        }
        writer.write_all(&bytes[..size]).await?;
    }
}
