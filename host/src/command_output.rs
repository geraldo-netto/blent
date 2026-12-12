//! Shared byte/time bounds and native process-tree ownership.
use crate::native_scope::Scope;
use anyhow::{ensure, Context, Result};
use blent_config::commands::OwnedChild;
use std::{ffi::OsStr, ops::RangeInclusive, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::{ChildStdout, Command},
};

pub struct OutputLimit {
    pub size: RangeInclusive<usize>,
    pub error: &'static str,
}

pub(crate) async fn read(
    program: &OsStr,
    args: &[&str],
    limit: usize,
    deadline: Duration,
) -> Result<Vec<u8>> {
    ensure!(
        (1..=16_777_216).contains(&limit),
        "Invalid command output bound"
    );
    ensure!(!deadline.is_zero(), "Invalid command deadline");
    let operation = filter(
        program,
        args,
        None,
        None,
        OutputLimit {
            size: 0..=limit,
            error: "Oversized command output",
        },
        Some(deadline),
        "Owned command failed",
    );
    tokio::time::timeout(deadline, operation)
        .await
        .context("Owned command deadline")?
}

/// Pipe optional input through a bounded owned child. A scope receives the
/// original completion before the first await. Dropping this future closes its
/// pipes and leaves child settlement to the owned retirement adapter. The
/// finish budget begins after pipe I/O; callers can bound the whole operation.
pub async fn filter(
    program: &OsStr,
    args: &[&str],
    scope: Option<&Scope>,
    input: Option<&[u8]>,
    output: OutputLimit,
    finish: Option<Duration>,
    status_error: &'static str,
) -> Result<Vec<u8>> {
    ensure!(!output.size.is_empty(), "Invalid command output bound");
    let limit = u64::try_from(*output.size.end())?
        .checked_add(1)
        .context("Invalid command output bound")?;
    let mut command = Command::new(program);
    let stdin = input.map_or_else(Stdio::null, |_| Stdio::piped());
    command
        .args(args)
        .stdin(stdin)
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = match scope {
        Some(scope) => scope.spawn(&mut command),
        None => OwnedChild::spawn(&mut command),
    }?;
    let stdout = child.take_stdout().context("Missing command output")?;
    let ((), bytes) = tokio::try_join!(
        write_input(&mut child, input),
        read_output(stdout, limit, output),
    )?;
    let status = match finish {
        Some(deadline) => child.finish(deadline).await,
        None => child.wait().await,
    }?;
    ensure!(status.success(), "{status_error}");
    Ok(bytes)
}

async fn write_input(child: &mut OwnedChild, input: Option<&[u8]>) -> Result<()> {
    if let Some(bytes) = input {
        let mut stdin = child.take_stdin().context("Missing command input")?;
        stdin.write_all(bytes).await?;
        stdin.shutdown().await?;
    }
    Ok(())
}

async fn read_output(stdout: ChildStdout, limit: u64, output: OutputLimit) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    stdout.take(limit).read_to_end(&mut bytes).await?;
    ensure!(output.size.contains(&bytes.len()), "{}", output.error);
    Ok(bytes)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn t2178_scoped_filter_pipes_concurrently_and_checks_exact_bounds() {
        let input = vec![0xa5; 128 * 1024];
        let scope = Scope::default();
        for size in [input.len(), input.len() - 1, input.len() + 1] {
            let operation = filter(
                OsStr::new("/bin/cat"),
                &[],
                Some(&scope),
                Some(&input),
                OutputLimit {
                    size: size..=size,
                    error: "Unexpected fixture output size",
                },
                None,
                "Fixture failed",
            );
            let result = tokio::time::timeout(Duration::from_secs(2), operation)
                .await
                .unwrap();
            if size == input.len() {
                assert_eq!(result.unwrap(), input);
            } else {
                assert_eq!(
                    result.unwrap_err().to_string(),
                    "Unexpected fixture output size"
                );
            }
        }
    }

    #[tokio::test]
    async fn t2178_invalid_filter_bounds_reject_before_spawn() {
        let empty = std::iter::once(RangeInclusive::new(1, 0));
        let overflow = (usize::BITS >= 64).then_some(0..=usize::MAX);
        for size in empty.chain(overflow) {
            let error = filter(
                OsStr::new("/blent-test-missing-program"),
                &[],
                None,
                None,
                OutputLimit {
                    size,
                    error: "Unexpected fixture output size",
                },
                None,
                "Fixture failed",
            )
            .await
            .unwrap_err();
            assert_eq!(error.to_string(), "Invalid command output bound");
        }
    }
}
