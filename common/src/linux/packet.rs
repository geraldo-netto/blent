//! Bounded Linux sequenced-packet descriptor transport shared by local adapters.
//! Every received descriptor becomes owned before payload/control rejection.
use std::io;
use std::os::fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd, RawFd};
use tokio::process::Command;
mod control;
pub const MAX_BYTES: usize = 4096;
pub const MAX_FDS: usize = 8;
pub struct Packet {
    pub length: usize,
    pub descriptors: Vec<OwnedFd>,
}

/// Create two independently owned, nonblocking local packet endpoints.
pub fn pair() -> io::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [-1; 2];
    let result = unsafe {
        libc::socketpair(
            libc::AF_UNIX,
            libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK,
            0,
            fds.as_mut_ptr(),
        )
    };
    if result < 0 {
        return Err(io::Error::last_os_error());
    }
    // A successful socketpair transfers ownership of both distinct descriptors.
    Ok(unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) })
}

/// Attach a duplicate above stdio. The command owns the duplicate until drop.
/// Clearing close-on-exec only in the child preserves the parent's descriptors
/// and avoids replacing another inherited resource or the exec-error pipe.
pub fn pass_to_child(
    endpoint: BorrowedFd<'_>,
    option: &str,
    command: &mut Command,
) -> io::Result<()> {
    let duplicate = unsafe { libc::fcntl(endpoint.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 3) };
    let child = unsafe { owned(duplicate) }?;
    command.arg(option).arg(child.as_raw_fd().to_string());
    // The pre-exec closure only issues an async-signal-safe descriptor syscall.
    unsafe { command.pre_exec(move || inherit(child.as_raw_fd())) };
    Ok(())
}

fn inherit(child: RawFd) -> io::Result<()> {
    if unsafe { libc::fcntl(child, libc::F_SETFD, 0) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Adopt a descriptor freshly returned by an ownership-transferring syscall.
/// # Safety
/// Every nonnegative descriptor must be live and exclusively owned by the caller;
/// ownership transfers here even if later validation fails.
/// ```compile_fail
/// let _ = blent_config::linux::packet::owned(3);
/// ```
pub unsafe fn owned(fd: i32) -> io::Result<OwnedFd> {
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}
pub fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
pub fn retryable(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
    )
}
pub fn send(socket: RawFd, bytes: &[u8], descriptors: &[RawFd]) -> io::Result<()> {
    if bytes.len() > MAX_BYTES || descriptors.len() > MAX_FDS {
        return Err(invalid("local packet exceeds bounds"));
    }
    let mut iov = libc::iovec {
        iov_base: bytes.as_ptr().cast_mut().cast(),
        iov_len: bytes.len(),
    };
    let mut header: libc::msghdr = unsafe { std::mem::zeroed() };
    header.msg_iov = &mut iov;
    header.msg_iovlen = 1;
    let mut control = [0usize; 16];
    control::sending(&mut header, &mut control, descriptors);
    let result = unsafe { libc::sendmsg(socket, &header, libc::MSG_NOSIGNAL) };
    if result < 0 {
        return Err(io::Error::last_os_error());
    }
    if result != bytes.len() as isize {
        return Err(invalid("incomplete local packet write"));
    }
    Ok(())
}
pub fn receive(socket: RawFd, bytes: &mut [u8]) -> io::Result<Option<Packet>> {
    if bytes.is_empty() || bytes.len() > MAX_BYTES {
        return Err(invalid("invalid local packet buffer"));
    }
    let mut iov = libc::iovec {
        iov_base: bytes.as_mut_ptr().cast(),
        iov_len: bytes.len(),
    };
    let mut header: libc::msghdr = unsafe { std::mem::zeroed() };
    let mut control = [0usize; 16];
    header.msg_iov = &mut iov;
    header.msg_iovlen = 1;
    header.msg_control = control.as_mut_ptr().cast();
    header.msg_controllen = std::mem::size_of_val(&control);
    let result = unsafe { libc::recvmsg(socket, &mut header, libc::MSG_CMSG_CLOEXEC) };
    if result < 0 {
        return receive_error();
    }
    let descriptors = control::received(&header)?;
    if result == 0 {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "local packet peer closed",
        ));
    }
    if header.msg_flags & (libc::MSG_TRUNC | libc::MSG_CTRUNC) != 0 {
        return Err(invalid("truncated local packet"));
    }
    Ok(Some(Packet {
        length: result as usize,
        descriptors,
    }))
}
fn receive_error() -> io::Result<Option<Packet>> {
    let error = io::Error::last_os_error();
    if retryable(&error) {
        return Ok(None);
    }
    Err(error)
}

#[cfg(test)]
mod tests;
