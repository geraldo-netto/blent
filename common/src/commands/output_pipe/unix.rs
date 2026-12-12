//! The collector owns this pipe through its final read. Preserve all existing status flags.
use std::{
    io::{self, PipeReader},
    os::fd::AsRawFd,
};

pub(super) fn set_nonblocking(pipe: &PipeReader) -> io::Result<()> {
    let fd = pipe.as_raw_fd();
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
