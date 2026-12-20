//! Keep watching after xinput succeeds. The compositor can place the output later.
use anyhow::Result;
use std::os::fd::AsRawFd;
use tokio::io::unix::AsyncFd;
use x11rb::{
    connection::Connection,
    protocol::randr::{ConnectionExt, NotifyMask},
    rust_connection::RustConnection,
};

struct Socket(RustConnection);

impl AsRawFd for Socket {
    fn as_raw_fd(&self) -> i32 {
        self.0.stream().as_raw_fd()
    }
}

#[derive(Default)]
pub(crate) struct Layout(Option<AsyncFd<Socket>>);

impl Layout {
    pub(super) async fn open(
        desktop: blent_config::desktop::Desktop,
        guard: std::sync::Arc<super::lifetime::Lifetime>,
    ) -> Self {
        if !desktop.is_x11() {
            return Self::default();
        }
        let result = tokio::task::spawn_blocking(move || {
            let _guard = guard;
            Self::subscribe()
        })
        .await
        .map_err(anyhow::Error::from)
        .and_then(|result| result);
        result.unwrap_or_else(|error| {
            tracing::warn!(%error, "Cannot watch RandR input mapping changes");
            Self::default()
        })
    }

    pub(super) fn subscribe() -> Result<Self> {
        let (connection, screen) = RustConnection::connect(None)?;
        let root = connection.setup().roots[screen].root;
        connection.randr_query_version(1, 3)?.reply()?;
        let mask = NotifyMask::SCREEN_CHANGE | NotifyMask::CRTC_CHANGE | NotifyMask::OUTPUT_CHANGE;
        connection.randr_select_input(root, mask)?.check()?;
        Ok(Self(Some(AsyncFd::new(Socket(connection))?)))
    }

    pub(super) async fn changed(&mut self) {
        if let Some(socket) = &self.0 {
            match next_change(socket).await {
                Ok(()) => return,
                Err(error) => tracing::warn!(%error, "Lost RandR input mapping notifications"),
            }
            self.0 = None;
        }
        std::future::pending().await
    }
}

async fn next_change(socket: &AsyncFd<Socket>) -> Result<()> {
    let connection = &socket.get_ref().0;
    while connection.poll_for_event()?.is_none() {
        socket.readable().await?.clear_ready();
    }
    // One layout transaction typically reports several CRTCs and outputs.
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    for _ in 0..128 {
        if connection.poll_for_event()?.is_none() {
            break;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn t2810_no_subscription_outside_x11() {
        let mut layout = Layout::open(
            blent_config::desktop::Desktop::Wayland,
            super::super::lifetime::Lifetime::new().unwrap(),
        )
        .await;
        assert!(layout.0.is_none());
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(10), layout.changed())
                .await
                .is_err()
        );
    }
}

#[cfg(test)]
impl Layout {
    pub(super) async fn check_disconnect(&mut self) {
        let socket = self.0.as_ref().unwrap();
        assert_eq!(
            unsafe { libc::shutdown(socket.get_ref().as_raw_fd(), libc::SHUT_RDWR) },
            0
        );
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(300), self.changed())
                .await
                .is_err()
        );
        assert!(self.0.is_none());
    }
}
