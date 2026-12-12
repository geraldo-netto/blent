//! A spawned command keeps its private process group until the direct child is reaped.
use std::{io, os::unix::process::CommandExt, process::Command};

pub(super) fn prepare_group(command: &mut Command) {
    command.process_group(0);
}

pub(super) fn terminate_group(pid: u32) {
    // The direct child is still owned and unreaped, so its process-group ID cannot be reused.
    let result = unsafe { libc::kill(-(pid as libc::pid_t), libc::SIGKILL) };
    if result < 0 && io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH) {
        tracing::warn!(
            pid,
            "Command group could not be terminated; delegated work may continue"
        );
    }
}
