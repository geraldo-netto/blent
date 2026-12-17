//! Linux tuning cache. An open file pins one publication, even across a
//! rename or eviction. A marker never follows the path to its replacement.
use std::{fs::File, io, os::fd::AsRawFd};

const REJECTED: &std::ffi::CStr = c"user.blent.rejected";

pub(super) fn eligible(file: &File) -> bool {
    // SAFETY: the descriptor is borrowed for this call, the name is static
    // and a zero-size query writes no data. Only proven absence permits use.
    let result =
        unsafe { libc::fgetxattr(file.as_raw_fd(), REJECTED.as_ptr(), std::ptr::null_mut(), 0) };
    result < 0 && io::Error::last_os_error().raw_os_error() == Some(libc::ENODATA)
}

pub(super) fn reject(file: &File) -> io::Result<()> {
    // SAFETY: both borrows outlive the syscall. The marker has no payload.
    let result =
        unsafe { libc::fsetxattr(file.as_raw_fd(), REJECTED.as_ptr(), std::ptr::null(), 0, 0) };
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}
