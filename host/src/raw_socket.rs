//! Linux descriptor transport. Packet boundaries and fd ownership are explicit.
use anyhow::{ensure, Context, Result};
use blent_config::linux::packet;
use blent_config::raw_frame::{Message, MESSAGE_BYTES};
use std::os::fd::{AsFd, AsRawFd, OwnedFd, RawFd};
use std::sync::Arc;

#[cfg(test)]
thread_local! {
    pub(crate) static WAIT_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[derive(Clone)]
pub(crate) struct Socket(Arc<OwnedFd>);

impl Socket {
    /// Take the one inherited descriptor before worker threads start.
    pub fn from_inherited(fd: RawFd) -> Result<Self> {
        ensure!(
            fd >= 3 && unsafe { libc::fcntl(fd, libc::F_GETFD) } >= 0,
            "Invalid inherited raw descriptor"
        );
        let descriptor = unsafe { packet::owned(fd) }?;
        let mut kind = 0i32;
        let mut len = std::mem::size_of::<i32>() as libc::socklen_t;
        ensure!(
            unsafe {
                libc::getsockopt(
                    fd,
                    libc::SOL_SOCKET,
                    libc::SO_TYPE,
                    (&mut kind as *mut i32).cast(),
                    &mut len,
                )
            } == 0
                && kind == libc::SOCK_SEQPACKET,
            "Inherited raw descriptor is not a packet socket"
        );
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        ensure!(
            flags >= 0 && flags & libc::O_NONBLOCK != 0,
            "Inherited raw packet socket is not nonblocking"
        );
        Ok(Self(Arc::new(descriptor)))
    }
    pub fn pair() -> Result<(Self, Self)> {
        let (parent, child) =
            packet::pair().map_err(|error| anyhow::anyhow!("socketpair: {error}"))?;
        Ok((Self(Arc::new(parent)), Self(Arc::new(child))))
    }

    /// Only the child endpoint crosses exec. The parent's endpoint stays CLOEXEC.
    pub fn attach(&self, command: &mut tokio::process::Command) -> Result<()> {
        Ok(packet::pass_to_child(
            self.0.as_fd(),
            "--capture-socket-fd",
            command,
        )?)
    }

    pub fn send(&self, message: Message, fd: Option<RawFd>) -> Result<()> {
        self.send_bytes(&message.encode(), fd)
    }

    pub fn send_bytes(&self, bytes: &[u8], fd: Option<RawFd>) -> Result<()> {
        Ok(packet::send(self.as_raw_fd(), bytes, fd.as_slice())?)
    }

    /// Native transport owns every delivered descriptor before decoding capture.
    pub fn receive(&self) -> Result<Option<(Message, Vec<OwnedFd>)>> {
        let mut bytes = [0u8; MESSAGE_BYTES];
        let Some(packet) = packet::receive(self.as_raw_fd(), &mut bytes)? else {
            return Ok(None);
        };
        let message = Message::decode(&bytes[..packet.length])?;
        Ok(Some((message, packet.descriptors)))
    }

    pub fn receive_or_stop(
        &self,
        stop: &crate::encoder_io::StopSignal,
    ) -> Result<Option<(Message, Vec<OwnedFd>)>> {
        while !stop.requested() {
            let received = self.receive();
            if stop.requested() {
                return Ok(None);
            }
            if let Some(packet) = received? {
                return Ok(Some(packet));
            }
            if !self.wait(stop)? {
                return Ok(None);
            }
        }
        Ok(None)
    }

    fn wait(&self, stop: &crate::encoder_io::StopSignal) -> Result<bool> {
        #[cfg(test)]
        {
            WAIT_CALLS.set(WAIT_CALLS.get() + 1);
            tests::announce_wait();
        }
        Ok(stop
            .poll(self.as_raw_fd(), -1)
            .context("poll raw capture")?
            .is_some())
    }
}

impl AsRawFd for Socket {
    fn as_raw_fd(&self) -> RawFd {
        self.0.as_raw_fd()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn t418_exec_handoff_preserves_unrelated_child_descriptor() {
        let (_parent, endpoint) = Socket::pair().unwrap();
        let sentinel = tempfile::tempfile().unwrap();
        let source = sentinel.as_raw_fd();
        let mut command = tokio::process::Command::new("/bin/sh");
        command.args([
            "-c",
            r#"test "$1" = --capture-socket-fd && test "$2" -ge 3 && test -S /proc/self/fd/"$2""#,
            "capture",
        ]);
        unsafe {
            command.pre_exec(move || {
                if libc::dup3(source, 198, 0) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        endpoint.attach(&mut command).unwrap();
        unsafe {
            command.pre_exec(move || {
                let mut expected: libc::stat = std::mem::zeroed();
                let mut actual: libc::stat = std::mem::zeroed();
                if libc::fstat(source, &mut expected) != 0 || libc::fstat(198, &mut actual) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                libc::close(198);
                if (actual.st_dev, actual.st_ino) != (expected.st_dev, expected.st_ino) {
                    return Err(std::io::Error::from_raw_os_error(libc::EINVAL));
                }
                Ok(())
            });
        }
        assert!(
            command.as_std_mut().status().unwrap().success(),
            "T418: inherited descriptor was overwritten"
        );
    }

    thread_local! {
        static WAIT_STARTED: std::cell::RefCell<Option<std::sync::mpsc::Sender<()>>> =
            const { std::cell::RefCell::new(None) };
    }

    pub(super) fn announce_wait() {
        if let Some(entered) = WAIT_STARTED.with(|slot| slot.borrow_mut().take()) {
            let _ = entered.send(());
        }
    }

    #[test]
    fn t2570_empty_socket_wait_wakes_for_packet_or_stop() {
        use blent_config::raw_frame::{Layout, RELEASE};
        let packet = Message {
            kind: RELEASE,
            generation: 1,
            nonce: 1,
            layout: Layout::new(64, 64, 4).unwrap(),
            sequence: 1,
            slot: 0,
            captured_us: 0,
        };
        for cancel in [false, true] {
            let (socket, peer) = Socket::pair().unwrap();
            let stop = crate::encoder_io::StopSignal::new().unwrap();
            let observer = stop.clone();
            let (entered, waiting) = std::sync::mpsc::channel();
            let reader = std::thread::spawn(move || {
                WAIT_STARTED.with(|slot| *slot.borrow_mut() = Some(entered));
                socket
                    .receive_or_stop(&stop)
                    .unwrap()
                    .map(|message| message.0)
            });
            let pending = waiting.recv_timeout(std::time::Duration::from_secs(2));
            if pending.is_err() || cancel {
                observer.request();
            } else {
                peer.send(packet, None).unwrap();
            }
            assert_eq!(reader.join().unwrap(), (!cancel).then_some(packet));
            pending.expect("reader did not reach the native wait");
        }
    }

    #[test]
    fn t2570_blocking_inherited_socket_is_rejected_and_closes_its_owned_fd() {
        use std::os::fd::IntoRawFd;
        let (endpoint, peer) = Socket::pair().unwrap();
        let fd = Arc::try_unwrap(endpoint.0).unwrap();
        let status = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_GETFL) };
        assert!(status >= 0);
        let cleared =
            unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFL, status & !libc::O_NONBLOCK) };
        assert_eq!(cleared, 0);
        let error = Socket::from_inherited(fd.into_raw_fd())
            .err()
            .expect("blocking fd");
        assert!(error.to_string().contains("nonblocking"));
        assert!(peer.receive().is_err());
    }

    #[test]
    fn t418_native_error_policy_and_exec_descriptor_ownership() {
        for error in [libc::EINTR, libc::EAGAIN, libc::EIO] {
            unsafe {
                *libc::__errno_location() = error;
            }
            assert_eq!(
                packet::retryable(&std::io::Error::from_raw_os_error(error)),
                error != libc::EIO
            );
        }
        let (a, b) = Socket::pair().unwrap();
        drop(b);
        assert!(a.receive().is_err());
    }
}
