//! Linux process adapter for the optional native encoder. Raw slots cross exec
//! by descriptor; only compressed access units cross the bounded stdout pipe.
use anyhow::{ensure, Context, Result};
use blent::encoder_worker_contract::{self as wire, Job};
use std::{
    ffi::OsString,
    io::{IoSlice, Read, Write},
    path::Path,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex,
    },
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub(crate) struct Output {
    pub retirement: Option<Arc<dyn blent::capture_contract::NativeRetirement>>,
    pub video: blent::capture_contract::VideoOutput,
    pub headers: crate::media::CodecConfig,
    pub latency: crate::latency::LatencyTracker,
    pub refresh: Arc<crate::media::KeyframeRequests>,
}
pub(crate) fn nonce() -> Result<u64> {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    reserve_nonce(&NEXT)
}
fn reserve_nonce(counter: &AtomicU64) -> Result<u64> {
    counter
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
        .map_err(|_| anyhow::anyhow!("Encoder worker nonce exhausted"))
}
pub(crate) fn spawn(
    job: Job,
    fifo: &Path,
    socket: Option<crate::raw_socket::Socket>,
    output: Output,
    guard: impl Send + Sync + 'static,
) -> Result<(blent_config::commands::OwnedChild, blent::owned_task::Task)> {
    #[cfg(not(test))]
    let executable = std::env::current_exe()?;
    #[cfg(test)]
    let executable = test_executable(std::env::var_os("BLENT_TEST_ENCODER_EXECUTABLE"))?;
    spawn_at(&executable, job, fifo, socket, output, guard)
}

#[cfg(test)]
fn test_executable(value: Option<OsString>) -> Result<std::path::PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let path = std::path::PathBuf::from(
        value.context("set BLENT_TEST_ENCODER_EXECUTABLE to Cargo's production blent artifact")?,
    );
    ensure!(
        path.is_absolute(),
        "encoder worker fixture needs an absolute path"
    );
    let metadata = path.metadata()?;
    ensure!(
        metadata.is_file() && metadata.permissions().mode() & 0o111 != 0,
        "invalid encoder worker executable"
    );
    Ok(path)
}
fn spawn_at(
    executable: &Path,
    job: Job,
    fifo: &Path,
    socket: Option<crate::raw_socket::Socket>,
    output: Output,
    guard: impl Send + Sync + 'static,
) -> Result<(blent_config::commands::OwnedChild, blent::owned_task::Task)> {
    let mut command = tokio::process::Command::new(executable);
    command
        .args([wire::ARGUMENT, &job.encode()?])
        .arg(fifo)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped());
    if let Some(socket) = socket {
        socket.attach(&mut command)?;
    }
    let mut child = blent_config::commands::OwnedChild::spawn(&mut command)?;
    retain(&output.retirement, child.completion());
    child.keep_alive(guard);
    let input = child
        .take_stdin()
        .context("Encoder worker stdin unavailable")?;
    let stdout = child
        .take_stdout()
        .context("Encoder worker stdout unavailable")?;
    let retirement = output.retirement.clone();
    let handle = blent::owned_task::Task::spawn(receive(job, input, stdout, output))?;
    retain(&retirement, handle.completion());
    Ok((child, handle))
}
fn retain(
    retirement: &Option<Arc<dyn blent::capture_contract::NativeRetirement>>,
    original: blent_config::retirement::Completion,
) {
    if let Some(retirement) = retirement {
        retirement.retain(original);
    }
}

async fn receive(
    job: Job,
    input: tokio::process::ChildStdin,
    stdout: tokio::process::ChildStdout,
    output: Output,
) -> Result<()> {
    let refresh = output.refresh.clone();
    tokio::select! {
        result = packets(&job, stdout, output) => result,
        result = write_controls(input, &refresh) => result,
    }
}

async fn write_controls(
    mut input: impl tokio::io::AsyncWrite + Unpin,
    refresh: &crate::media::KeyframeRequests,
) -> Result<()> {
    loop {
        refresh.next().await;
        tokio::time::timeout(std::time::Duration::from_secs(1), input.write_all(b"I")).await??;
    }
}

async fn packets(
    job: &Job,
    input: impl tokio::io::AsyncRead + Unpin,
    output: Output,
) -> Result<()> {
    const READ_AHEAD: usize = 8 * 1024;
    let mut input = tokio::io::BufReader::with_capacity(READ_AHEAD, input);
    let mut previous_size = 0;
    let generation = crate::media::EncoderGeneration::new();
    let evidence = output.latency.encoder_started_with_budget(
        &job.encoder,
        (job.width, job.height, job.fps, job.bitrate, job.quality),
        None,
        job.workers,
        None,
    );
    let publisher = crate::encoded_publisher::Publisher {
        output: &output.video,
        latency: &output.latency,
        evidence: &evidence,
    };
    let codec = crate::media::Codec::from_encoder(&job.encoder);
    loop {
        // Buffered packets can complete without another cooperative I/O poll.
        tokio::task::consume_budget().await;
        // A run of large packets uses their destination storage directly
        // once any original prefetched bytes have been consumed.
        let (data, is_idr) = if previous_size >= READ_AHEAD && input.buffer().is_empty() {
            read_packet(input.get_mut()).await?
        } else {
            read_packet(&mut input).await?
        };
        previous_size = data.len();
        publisher.encoded(codec, &output.headers, &generation, data.into(), is_idr);
    }
}
async fn read_packet(mut input: impl tokio::io::AsyncRead + Unpin) -> Result<(Vec<u8>, bool)> {
    let mut header = [0; 5];
    input
        .read_exact(&mut header)
        .await
        .context("Encoder worker ended before packet")?;
    let (size, is_idr) = wire::packet_size(header)?;
    let data = blent::encoded_read::payload(&mut input, size)
        .await
        .context("Truncated encoder worker packet")?;
    Ok((data, is_idr))
}

pub(crate) fn dispatch(mut args: impl Iterator<Item = OsString>) -> Option<Result<()>> {
    if args.next()?.as_os_str() != wire::ARGUMENT {
        return None;
    }
    Some(arguments(args).and_then(|(job, path, socket)| run(job, &path, socket)))
}
fn arguments(
    mut args: impl Iterator<Item = OsString>,
) -> Result<(Job, std::path::PathBuf, Option<crate::raw_socket::Socket>)> {
    use std::os::unix::ffi::OsStrExt;
    let encoded = args.next().context("Missing encoder job")?;
    let job = Job::decode(encoded.as_bytes())?;
    let path = args.next().context("Missing encoder FIFO")?.into();
    let socket = match args.next() {
        Some(flag) => {
            ensure!(
                flag == "--capture-socket-fd",
                "Unexpected encoder worker argument"
            );
            let fd = args
                .next()
                .context("Missing raw descriptor")?
                .into_string()
                .map_err(|_| anyhow::anyhow!("Invalid raw descriptor"))?
                .parse()?;
            Some(crate::raw_socket::Socket::from_inherited(fd)?)
        }
        None => None,
    };
    ensure!(args.next().is_none(), "Extra encoder worker arguments");
    Ok((job, path, socket))
}
fn parent_guard(expected: u32) -> Result<()> {
    blent_config::linux::processes::kill_on_parent_exit()
        .context("Cannot bind encoder worker lifetime")?;
    ensure!(
        unsafe { libc::getppid() } as u32 == expected,
        "Encoder parent already retired"
    );
    Ok(())
}
fn run(job: Job, fifo: &Path, socket: Option<crate::raw_socket::Socket>) -> Result<()> {
    parent_guard(job.parent)?;
    let stop = crate::encoder_io::StopSignal::new()?;
    let refresh = Arc::new(AtomicBool::new(true));
    let controlled_stop = stop.clone();
    let controlled_refresh = refresh.clone();
    std::thread::Builder::new()
        .name("blent-encoder-control".into())
        .spawn(move || control(std::io::stdin().lock(), controlled_refresh, controlled_stop))?;
    use std::os::fd::AsFd;
    let bytes = std::fs::File::from(std::io::stdout().as_fd().try_clone_to_owned()?);
    let pipe = Pipe::new(bytes, stop.clone());
    let result = crate::encoder::encode_stream(
        fifo,
        &job.encoder,
        job.width,
        job.height,
        job.fps,
        job.bitrate,
        job.quality,
        refresh,
        stop,
        socket,
        job.slots,
        job.workers,
        &job.device,
        job.nonce,
        |data, key| pipe.write(data, key),
    );
    pipe.finish(result)
}
fn control(
    mut input: impl Read,
    refresh: Arc<AtomicBool>,
    stop: Arc<crate::encoder_io::StopSignal>,
) {
    let mut byte = [0];
    while input.read_exact(&mut byte).is_ok() {
        if byte != *b"I" {
            break;
        }
        refresh.store(true, Ordering::Release);
    }
    stop.request();
}
#[derive(Clone)]
struct Pipe {
    state: Arc<Mutex<PipeState>>,
    stop: Arc<crate::encoder_io::StopSignal>,
}
struct PipeState {
    bytes: std::fs::File,
    failure: Option<anyhow::Error>,
}
impl Pipe {
    fn new(bytes: std::fs::File, stop: Arc<crate::encoder_io::StopSignal>) -> Self {
        Self {
            state: Arc::new(Mutex::new(PipeState {
                bytes,
                failure: None,
            })),
            stop,
        }
    }
    /// The synchronous encoder must return every output clone before its first
    /// packet error can be consumed. Failed output never becomes writable again.
    fn finish(self, result: Result<()>) -> Result<()> {
        let state = Arc::try_unwrap(self.state)
            .map_err(|_| anyhow::anyhow!("Encoder packet output still owned"))?
            .into_inner()
            .map_err(|_| anyhow::anyhow!("Encoder packet output poisoned"))?;
        match state.failure {
            Some(error) => Err(error).context("Encoder packet output failed"),
            None => result,
        }
    }
}
impl Pipe {
    fn write(&self, data: &[u8], key: bool) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        ensure!(
            state.failure.is_none(),
            "Encoder packet output already failed"
        );
        if let Err(error) = write_packet(&mut state.bytes, data, key) {
            state.failure = Some(error);
            self.stop.request();
            anyhow::bail!("Encoder packet output failed");
        }
        Ok(())
    }
}
fn write_packet(output: &mut impl Write, data: &[u8], key: bool) -> Result<()> {
    let header = wire::packet_header(data.len(), key)?;
    let mut parts = [IoSlice::new(&header), IoSlice::new(data)];
    let mut pending = &mut parts[..];
    while !pending.is_empty() {
        let count = match output.write_vectored(pending) {
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            result => result?,
        };
        ensure!(count != 0, "Encoder packet write made no progress");
        IoSlice::advance_slices(&mut pending, count);
    }
    Ok(())
}
#[cfg(test)]
mod tests;
#[cfg(test)]
mod write_tests;
