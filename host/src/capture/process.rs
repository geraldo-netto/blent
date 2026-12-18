//! Same-user capture process retirement and bounded child termination.
use anyhow::Result;
use blent_config::commands::{OwnedChild as Child, RetirementPhase};
use std::{path::Path, process::ExitStatus};
use tracing::{info, warn};

/// SIGTERM first, then reap. The helper installs a SIGTERM handler and uses
/// it to run `evdi_disconnect`; SIGKILL skips that and leaves the connector
/// attached until the kernel gets around to releasing the fd.
pub(super) async fn terminate(child: Child, what: &str) -> blent_config::commands::Retirement {
    if let Some(pid) = child.id() {
        unsafe {
            libc::kill(pid as libc::pid_t, libc::SIGTERM);
        }
    }
    let retired = child.retire(std::time::Duration::from_millis(1500)).await;
    log_retirement(what, retired.phase, retired.exit_status);
    retired
}

fn log_retirement(what: &str, phase: RetirementPhase, exit_status: Option<ExitStatus>) {
    match (phase, exit_status) {
        (RetirementPhase::Incomplete, _) => {
            warn!(
                ?exit_status,
                "{} retirement unconfirmed; capacity retained", what
            )
        }
        (RetirementPhase::Exited, Some(status)) if status.success() => {
            info!("{} exited cleanly", what)
        }
        (RetirementPhase::Exited, Some(status)) => {
            warn!("{} exited unsuccessfully ({})", what, status)
        }
        (RetirementPhase::ReapedAfterSignal, Some(status)) => {
            warn!("{} required forced retirement ({})", what, status)
        }
        (_, None) => warn!("{} retired without an observed exit status", what),
    }
}
pub(super) fn ensure_retired(pending: &Option<blent_config::retirement::Completion>) -> Result<()> {
    anyhow::ensure!(
        pending
            .as_ref()
            .is_none_or(|completion| completion.is_complete()),
        "previous capture resource is still retiring"
    );
    Ok(())
}

pub(super) async fn retire_orphan_capture(path: &Path) -> Result<()> {
    use blent_config::linux::processes;
    let selected: Vec<_> = processes::same_user_processes()?
        .into_iter()
        .filter(|process| process.capture_role(path).is_some())
        .collect();
    let retired = processes::retire(
        &selected,
        std::time::Duration::from_millis(1500),
        std::time::Duration::from_millis(500),
    )
    .await?;
    if retired > 0 {
        warn!(
            "Retired {} stray capture process(es) before starting",
            retired
        );
    }
    Ok(())
}

/// Forward the original resource proof to the bound session before another
/// fallible step or await. Standalone capture owners have no enclosing session.
pub(super) fn retain(
    retirement: &Option<std::sync::Arc<dyn blent::capture_contract::NativeRetirement>>,
    original: blent_config::retirement::Completion,
) {
    if let Some(retirement) = retirement {
        retirement.retain(original);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Seek};
    use std::os::unix::process::ExitStatusExt;
    use std::process::Stdio;
    use tokio::io::AsyncBufReadExt;

    fn log_file() -> (std::fs::File, tracing::subscriber::DefaultGuard) {
        let output = tempfile::tempfile().unwrap();
        let writer = output.try_clone().unwrap();
        let subscriber = tracing_subscriber::fmt()
            .without_time()
            .with_ansi(false)
            .with_writer(move || writer.try_clone().unwrap())
            .finish();
        (output, tracing::subscriber::set_default(subscriber))
    }

    async fn staged_child(script: &str) -> Child {
        let mut command = tokio::process::Command::new("/bin/sh");
        command
            .args(["-c", script])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        let mut child = Child::spawn(&mut command).unwrap();
        let stdout = child.take_stdout().unwrap();
        let mut output = tokio::io::BufReader::new(stdout);
        let mut line = String::new();
        tokio::time::timeout(
            std::time::Duration::from_secs(2),
            output.read_line(&mut line),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(line, "ready\n");
        child
    }

    #[tokio::test]
    async fn t2486_capture_retirement_reports_actual_process_exit() {
        let (mut output, _subscriber) = log_file();
        for (name, script, expected_status) in [
            (
                "clean fixture",
                "trap 'exit 0' TERM; printf 'ready\\n'; while :; do read ignored; done",
                (Some(0), None),
            ),
            (
                "nonzero fixture",
                "trap 'exit 17' TERM; printf 'ready\\n'; while :; do read ignored; done",
                (Some(17), None),
            ),
            (
                "signal fixture",
                "printf 'ready\\n'; exec /bin/sleep 10",
                (None, Some(libc::SIGTERM)),
            ),
            (
                "forced fixture",
                "trap '' TERM; printf 'ready\\n'; exec /bin/sleep 10",
                (None, Some(libc::SIGKILL)),
            ),
        ] {
            let report = terminate(staged_child(script).await, name).await;
            assert!(report.completion.is_complete(), "{name}");
            let status = report.exit_status.unwrap();
            assert_eq!((status.code(), status.signal()), expected_status);
        }
        log_retirement(
            "unconfirmed fixture",
            RetirementPhase::Incomplete,
            Some(ExitStatus::from_raw(17 << 8)),
        );
        output.rewind().unwrap();
        let mut log = String::new();
        output.read_to_string(&mut log).unwrap();
        for expected in [
            "clean fixture exited cleanly",
            "nonzero fixture exited unsuccessfully (exit status: 17)",
            "signal fixture exited unsuccessfully (signal: 15",
            "forced fixture required forced retirement (signal: 9",
            "unconfirmed fixture retirement unconfirmed; capacity retained",
        ] {
            assert!(log.contains(expected), "missing {expected:?} in {log}");
        }
    }
}
