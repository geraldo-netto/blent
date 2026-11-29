//! A failed accept funds one retry deadline; successful/idle accepts need no timer.
//! The server owns this scalar state. Each call borrows its listener; cancellation
//! preserves the deadline and admits no socket (Tokio accept is cancellation safe).
use std::{io, net::SocketAddr, time::Duration};
const RETRY_DELAY: Duration = Duration::from_millis(100);

use tokio::{
    net::{TcpListener, TcpStream},
    time::Instant,
};

#[derive(Default)]
pub(crate) struct Accept {
    retry: Option<Instant>,
}
impl Accept {
    pub(crate) async fn next(
        &mut self,
        listener: &TcpListener,
    ) -> io::Result<(TcpStream, SocketAddr)> {
        if let Some(deadline) = self.retry {
            tokio::time::sleep_until(deadline).await;
        }
        let result = listener.accept().await;
        self.retry = result.as_ref().err().map(|_| Instant::now() + RETRY_DELAY);
        result
    }
}

/// Media invitations retain the original listener through temporary native
/// errors. Dropping the future cancels both accept and its pending backoff.
#[cfg(target_os = "linux")]
pub(crate) async fn transient<T, F: std::future::Future<Output = io::Result<T>>>(
    mut accept: impl FnMut() -> F,
) -> io::Result<T> {
    loop {
        match accept().await {
            Err(error) if can_retry(&error) => tokio::time::sleep(RETRY_DELAY).await,
            result => return result,
        }
    }
}

#[cfg(target_os = "linux")]
fn can_retry(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::Interrupted
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::ConnectionReset
    ) || matches!(
        error.raw_os_error(),
        Some(libc::EMFILE | libc::ENFILE | libc::ENOBUFS | libc::ENOMEM)
    )
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn t1919_retry_classification_separates_transient_and_terminal_errors() {
        for code in [
            libc::EINTR,
            libc::ECONNABORTED,
            libc::ECONNRESET,
            libc::EMFILE,
            libc::ENFILE,
            libc::ENOBUFS,
            libc::ENOMEM,
        ] {
            assert!(can_retry(&io::Error::from_raw_os_error(code)));
        }
        for code in [
            libc::EBADF,
            libc::EINVAL,
            libc::EOPNOTSUPP,
            libc::EACCES,
            0,
            i32::MAX,
        ] {
            assert!(!can_retry(&io::Error::from_raw_os_error(code)));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn t1919_pending_backoff_cancels_without_another_accept() {
        let attempts = std::cell::Cell::new(0);
        let accept = || async {
            attempts.set(attempts.get() + 1);
            Err::<(), _>(io::Error::from_raw_os_error(libc::EMFILE))
        };
        let cutoff = RETRY_DELAY / 2;
        assert!(tokio::time::timeout(cutoff, transient(accept))
            .await
            .is_err());
        tokio::time::advance(RETRY_DELAY).await;
        assert_eq!(attempts.get(), 1);
    }
}

#[cfg(all(test, target_os = "linux"))]
pub(crate) mod fixtures;
