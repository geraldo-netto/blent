//! Bounded waits and explicitly retained executions; delegated effects are not transactional.
//! Linux commands get a private process group. Timeout/cancellation signals its
//! members and reaps the direct child when permitted. Windows commands enter
//! an owned kill-on-close job before their suspended initial thread resumes.
//! Work delegated to another service can outlive the owned process tree.
use std::io;
use std::process::{Command, ExitStatus, Output, Stdio};
use std::time::{Duration, Instant};

mod output;
mod output_limits;
mod output_pipe;
mod owned;
use output::CapturedOutput;
mod retirement;
#[cfg(windows)]
mod windows;
pub use owned::{OwnedChild, Retirement, RetirementError, RetirementPhase};

/// Observes one original independent child. Dropping this receipt neither kills
/// the child nor releases its bounded native reaper admission. PID is diagnostic;
/// only the retained child's try_wait result publishes an exit status.
pub struct Spawned {
    pub pid: u32,
    pub exit: tokio::sync::watch::Receiver<Option<ExitStatus>>,
}

pub fn spawn_reaped(command: &mut std::process::Command) -> std::io::Result<Spawned> {
    #[cfg(windows)]
    windows::child_priority(command, 0);
    let admission = retirement::reserve()?;
    let child = command.spawn()?;
    let pid = child.id();
    let (report, exit) = tokio::sync::watch::channel(None);
    admission.retain(retirement::SyncChild {
        child,
        report: Some(report),
    });
    Ok(Spawned { pid, exit })
}

pub const COMMAND_TIMEOUT: Duration = Duration::from_secs(5);

/// A client may have different environment settings from its running daemon.
/// Cover the maximum admitted session/reap budget plus command overhead.
pub const DAEMON_STOP_TIMEOUT: Duration =
    crate::retirement_limits::MAX_DAEMON_DRAIN.saturating_add(COMMAND_TIMEOUT);
/// Client response budget for managed commands, independent of service cleanup.
/// A timed-out client does not settle native work; systemd retains the service
/// until its original cleanup completes (T1417).
pub const MANAGED_COMMAND_TIMEOUT: Duration = DAEMON_STOP_TIMEOUT.saturating_add(COMMAND_TIMEOUT);

/// Bound the caller's wait, without imposing a native retirement deadline.
pub fn daemon_command_timeout(managed: bool) -> Duration {
    if managed {
        MANAGED_COMMAND_TIMEOUT
    } else {
        DAEMON_STOP_TIMEOUT + COMMAND_TIMEOUT
    }
}

pub trait SyncCommandExt {
    fn output_bounded(&mut self) -> io::Result<Output> {
        self.output_timeout(COMMAND_TIMEOUT)
    }
    fn output_timeout(&mut self, timeout: Duration) -> io::Result<Output>;
    /// Report each original child/collector before further creation or awaiting.
    /// The observer grants no execution authority and must not block.
    fn output_timeout_observed(
        &mut self,
        timeout: Duration,
        observer: &(dyn Fn(crate::retirement::Completion) + Send + Sync),
    ) -> io::Result<Output>;
}
fn command_deadline(timeout: Duration) -> io::Result<std::time::Instant> {
    std::time::Instant::now()
        .checked_add(timeout)
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "command timeout is out of range",
            )
        })
}

fn timed_out() -> io::Error {
    io::Error::new(
        io::ErrorKind::TimedOut,
        "command timed out; detached or privileged work may still be running",
    )
}

fn prepare_group(command: &mut Command) {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    #[cfg(not(target_os = "linux"))]
    let _ = command;
    #[cfg(windows)]
    {
        windows::child_priority(
            command,
            windows_sys::Win32::System::Threading::CREATE_SUSPENDED,
        );
    }
}

fn terminate_group(pid: u32) {
    #[cfg(target_os = "linux")]
    {
        // The direct child is still owned and unreaped: its PID cannot have
        // been reused. prepare_group made that PID the new group's identity.
        let result = unsafe { libc::kill(-(pid as libc::pid_t), libc::SIGKILL) };
        if result < 0 && io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH) {
            tracing::warn!(
                pid,
                "Command group could not be terminated; delegated work may continue"
            );
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = pid;
}

fn retire_sync(mut child: std::process::Child, admission: crate::retirement::Admission) {
    if matches!(child.try_wait(), Ok(Some(_))) {
        return;
    }
    terminate_group(child.id());
    let signalled = child.kill();
    reap_reserved(child, signalled, admission);
}
#[cfg(test)]
fn reap_after_signal(child: std::process::Child, signalled: io::Result<()>) {
    reap_reserved(child, signalled, retirement::reserve().unwrap());
}
fn reap_reserved(
    mut child: std::process::Child,
    signalled: io::Result<()>,
    admission: crate::retirement::Admission,
) {
    // Poll only through the configured control budget, even after a successful
    // signal. A failed signal never authorizes an unbounded wait either.
    let budget = crate::retirement_limits::reap_budget().unwrap_or(Duration::from_millis(100));
    let end = Instant::now() + budget;
    if signalled.is_ok()
        && poll_sync(
            end,
            || Duration::from_millis(1),
            || {
                // A reaper never polls beyond its control budget. A failed
                // observation keeps the original child available for transfer.
                if Instant::now() >= end {
                    return Err(timed_out());
                }
                Ok(child.try_wait().ok().flatten())
            },
        )
        .is_ok()
    {
        return;
    }
    admission.retain(retirement::SyncChild {
        child,
        report: None,
    });
}

impl SyncCommandExt for Command {
    fn output_timeout(&mut self, timeout: Duration) -> io::Result<Output> {
        self.output_timeout_observed(timeout, &|_| {})
    }
    fn output_timeout_observed(
        &mut self,
        timeout: Duration,
        observer: &(dyn Fn(crate::retirement::Completion) + Send + Sync),
    ) -> io::Result<Output> {
        let admission = retirement::reserve()?;
        crate::retirement_limits::reap_budget()?;
        let deadline = command_deadline(timeout)?;
        let mut output = CapturedOutput::new(self, Some(deadline))?;
        output.observe(observer);
        #[cfg(windows)]
        let job = windows::Job::new()?;
        prepare_group(self);
        let mut child = self.stdin(Stdio::null()).spawn()?;
        let reported = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            observer(admission.completion());
        }));
        if let Err(panic) = reported {
            retire_sync(child, admission);
            std::panic::resume_unwind(panic);
        }
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawHandle;
            if let Err(error) = job.start(child.id(), child.as_raw_handle()) {
                retire_sync(child, admission);
                return Err(error);
            }
        }
        let result = wait_collected(&mut child, &mut output, deadline);
        if result.is_err() {
            retire_sync(child, admission);
        }
        result
    }
}
/// Wait for an owned predecessor with the bounded command cadence (T1886):
/// 1 ms for the first polls, then doubling to 10 ms. Cancelling the returned
/// future stops only this wait; it never proves that the predecessor completed.
pub async fn wait_until(mut ready: impl FnMut() -> bool) {
    let mut backoff = crate::idle_wait::Backoff::command();
    while !ready() {
        tokio::time::sleep(backoff.next()).await;
    }
}

fn wait_collected(
    child: &mut std::process::Child,
    output: &mut CapturedOutput,
    deadline: Instant,
) -> io::Result<Output> {
    let mut backoff = crate::idle_wait::Backoff::command();
    let status = poll_sync(
        deadline,
        || backoff.next(),
        || {
            if let Some(result) = output.poll_result() {
                return Err(result
                    .err()
                    .unwrap_or_else(|| io::Error::other("collector completed before child")));
            }
            child.try_wait()
        },
    )?;
    output.finish_sync(status, deadline)
}

/// Inspect once before checking expiry. A ready value or observation error has
/// priority over timeout; a caller with a strict cutoff guards its own poll.
fn poll_sync<T>(
    deadline: Instant,
    mut delay: impl FnMut() -> Duration,
    mut poll: impl FnMut() -> io::Result<Option<T>>,
) -> io::Result<T> {
    loop {
        if let Some(value) = poll()? {
            return Ok(value);
        }
        if Instant::now() >= deadline {
            return Err(timed_out());
        }
        sleep_before(Some(deadline), delay());
    }
}

fn sleep_before(deadline: Option<Instant>, delay: Duration) {
    std::thread::sleep(deadline.map_or(delay, |end| {
        delay.min(end.saturating_duration_since(Instant::now()))
    }));
}

pub trait AsyncCommandExt {
    fn output_bounded(&mut self) -> impl std::future::Future<Output = io::Result<Output>> + Send {
        self.output_timeout(COMMAND_TIMEOUT)
    }
    fn output_timeout(
        &mut self,
        timeout: Duration,
    ) -> impl std::future::Future<Output = io::Result<Output>> + Send;
    /// Feed sensitive command data through stdin, never process arguments.
    fn output_input_timeout(
        &mut self,
        input: Option<&[u8]>,
        timeout: Duration,
    ) -> impl std::future::Future<Output = io::Result<Output>> + Send;
    /// Retain exact child and collector proofs, including startup failure and
    /// cancellation. Independent caller tasks must retain their own creator
    /// lifetime until they can no longer start commands or report late proofs.
    /// On Linux, report one collector first and one direct child after successful
    /// spawn, synchronously before yielding again. No second report on an ordinary
    /// error means the command never spawned. A reported child/collector remains
    /// independently owned until its original completion, including after errors.
    fn output_input_timeout_observed(
        &mut self,
        input: Option<&[u8]>,
        timeout: Duration,
        observer: &(dyn Fn(crate::retirement::Completion) + Send + Sync),
    ) -> impl std::future::Future<Output = io::Result<Output>> + Send;
    /// No execution deadline: retain the original command and collector until their
    /// result, preserving byte/admission bounds and the same original proof reports.
    /// The execution future must remain owned. Dropping it still initiates native
    /// retirement, which cannot certify settlement of a delegated mutation.
    fn output_input_retained_observed(
        &mut self,
        input: Option<&[u8]>,
        observer: &(dyn Fn(crate::retirement::Completion) + Send + Sync),
    ) -> impl std::future::Future<Output = io::Result<Output>> + Send;
}
impl AsyncCommandExt for tokio::process::Command {
    async fn output_timeout(&mut self, timeout: Duration) -> io::Result<Output> {
        self.output_input_timeout(None, timeout).await
    }

    async fn output_input_timeout(
        &mut self,
        input: Option<&[u8]>,
        timeout: Duration,
    ) -> io::Result<Output> {
        self.output_input_timeout_observed(input, timeout, &|_| {})
            .await
    }

    async fn output_input_timeout_observed(
        &mut self,
        input: Option<&[u8]>,
        timeout: Duration,
        observer: &(dyn Fn(crate::retirement::Completion) + Send + Sync),
    ) -> io::Result<Output> {
        execute_observed(self, input, Some(command_deadline(timeout)?), observer).await
    }

    async fn output_input_retained_observed(
        &mut self,
        input: Option<&[u8]>,
        observer: &(dyn Fn(crate::retirement::Completion) + Send + Sync),
    ) -> io::Result<Output> {
        execute_observed(self, input, None, observer).await
    }
}

async fn execute_observed(
    command: &mut tokio::process::Command,
    input: Option<&[u8]>,
    deadline: Option<std::time::Instant>,
    observer: &(dyn Fn(crate::retirement::Completion) + Send + Sync),
) -> io::Result<Output> {
    let mut output = CapturedOutput::new(command.as_std_mut(), deadline)?;
    output.observe(observer);
    command.stdin(if input.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    });
    let mut child = OwnedChild::spawn(command)?;
    observer(child.completion());
    let operation = async {
        let status = tokio::select! {
            status = feed_and_wait(&mut child,input) => status?,
            result = output.result() => return Err(result.err().unwrap_or_else(|| io::Error::other("collector completed before child"))),
        };
        output.finish_async(status).await
    };
    let result = match deadline {
        Some(deadline) => {
            tokio::time::timeout_at(tokio::time::Instant::from_std(deadline), operation)
                .await
                .unwrap_or_else(|_| Err(timed_out()))
        }
        None => operation.await,
    };
    if result.is_err() {
        let retirement = child.retire(Duration::ZERO).await;
        if !retirement.completion.is_complete() {
            tracing::warn!("Command retirement incomplete; capacity remains reserved");
        }
    }
    result
}

async fn feed_and_wait(child: &mut OwnedChild, input: Option<&[u8]>) -> io::Result<ExitStatus> {
    use tokio::io::AsyncWriteExt;
    if let Some(input) = input {
        let mut stdin = child.take_stdin().expect("piped command input");
        stdin.write_all(input).await?;
        stdin.shutdown().await?;
    }
    child.wait().await
}

#[cfg(test)]
mod tests;

#[cfg(test)]
#[path = "commands/observation_tests.rs"]
mod observation_tests;

#[cfg(all(test, target_os = "linux"))]
#[path = "commands/retained_tests.rs"]
mod retained_tests;

#[cfg(all(test, target_os = "linux"))]
mod spawn_tests;
