//! The decoder connection borrows its own stdout pipe for one best-effort growth request.
use std::{
    io,
    os::fd::{AsRawFd, BorrowedFd},
};

const MAX_KIB: usize = 1024;

pub(super) fn configure(fd: BorrowedFd<'_>, frame_bytes: usize) -> io::Result<()> {
    let default_kib = if frame_bytes >= MAX_KIB * 1024 {
        MAX_KIB
    } else {
        1
    };
    let kib = blent_config::retirement_limits::configured(
        "BLENT_CAMERA_DECODER_PIPE_KIB",
        default_kib,
        MAX_KIB,
    )?;
    grow(fd, frame_bytes.min(kib * 1024));
    Ok(())
}

fn grow(fd: BorrowedFd<'_>, desired: usize) {
    // These fcntl operations borrow the live descriptor and retain no pointers.
    let raw = fd.as_raw_fd();
    let current = unsafe { libc::fcntl(raw, libc::F_GETPIPE_SZ) };
    if current <= 0 || desired <= current as usize {
        return;
    }
    let ceiling = blent_config::linux::pipe::ceiling_bytes().map_or(desired, |n| n as usize);
    let request = desired.min(ceiling);
    if request > current as usize {
        // A per-user pipe quota or unavailable kernel operation leaves the current size usable.
        unsafe { libc::fcntl(raw, libc::F_SETPIPE_SZ, request as libc::c_int) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::os::fd::AsFd;

    #[test]
    fn t1590_small_requests_keep_the_existing_pipe_and_contents() {
        let (mut reader, mut writer) = io::pipe().unwrap();
        writer.write_all(b"live").unwrap();
        let size = || unsafe { libc::fcntl(writer.as_raw_fd(), libc::F_GETPIPE_SZ) };
        let original = size();
        assert!(original > 0);
        configure(writer.as_fd(), 1).unwrap();
        assert_eq!(size(), original);
        let mut payload = [0; 4];
        reader.read_exact(&mut payload).unwrap();
        assert_eq!(&payload, b"live");
        grow(
            std::fs::File::open("/dev/null").unwrap().as_fd(),
            MAX_KIB * 1024,
        );
    }

    #[test]
    fn t1590_large_requests_match_kernel_admission_and_preserve_the_pipe() {
        let (reader, _) = io::pipe().unwrap();
        let (control, _) = io::pipe().unwrap();
        let requested = blent_config::linux::pipe::ceiling_bytes()
            .unwrap_or(1048576)
            .min(1048576);
        let original = unsafe { libc::fcntl(control.as_raw_fd(), libc::F_GETPIPE_SZ) };
        let granted = unsafe {
            libc::fcntl(
                control.as_raw_fd(),
                libc::F_SETPIPE_SZ,
                requested as libc::c_int,
            )
        };
        drop(control);
        grow(reader.as_fd(), MAX_KIB * 1024);
        let observed = unsafe { libc::fcntl(reader.as_raw_fd(), libc::F_GETPIPE_SZ) };
        assert_eq!(observed, granted.max(original));
    }
}
