//! Linux audio transport and isolated PipeWire adapter.
use crate::{audio_control::Report, camera_control::cancelled};
use anyhow::{ensure, Context, Result};
use blent_config::audio::connection::Connection;
use blent_config::audio::{AudioGrant, AudioOptions, AudioState, Direction};
use blent_config::tablets::Identity;
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
#[cfg(test)]
use tokio::process::Command;
use tokio::{
    io::AsyncWriteExt,
    net::{TcpListener, TcpStream},
    sync::watch,
};
mod adb;
mod process;
mod protocol;
#[cfg(feature = "accessory-transport")]
pub(crate) mod usb;

/// Implemented adapters only; physical qualification remains separate. Both
/// independent audio directions share the validated original USB media adapter.
pub const fn transport_capabilities(
    _direction: Direction,
) -> blent_config::audio::connection::Transports {
    blent_config::audio::connection::Transports {
        adb: true,
        usb: cfg!(feature = "accessory-transport"),
    }
}

pub async fn run(options: AudioOptions, stop: watch::Receiver<bool>, report: Report) -> Result<()> {
    let result = run_attempt(options, stop, report.clone()).await;
    report.wait_native().await;
    result
}

async fn run_attempt(
    options: AudioOptions,
    mut stop: watch::Receiver<bool>,
    report: Report,
) -> Result<()> {
    options.validate()?;
    if *stop.borrow() {
        return Ok(());
    }
    ensure!(
        transport_capabilities(options.profile.direction).supports(&options.target()?),
        "direct-USB audio is not implemented"
    );
    let helper = helper()?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let token = blent_config::credentials::random_token()?;
    let bridge = connection(&options, &listener, &token, &report).await?;
    let session = Session {
        listener: &listener,
        connection: bridge.as_ref(),
        helper: &helper,
        options: &options,
        token: &token,
    };
    let result = session.serve(&report, &mut stop).await;
    let cleanup = bridge.close().await;
    drop(bridge);
    result.and(cleanup)
}

async fn connection(
    options: &AudioOptions,
    listener: &TcpListener,
    _token: &str,
    _report: &Report,
) -> Result<Box<dyn Connection<blent_config::audio::AudioProfile>>> {
    match options.target()? {
        target @ (None | Some(Identity::Adb(_))) => Ok(Box::new(
            crate::adb_mapping::Lease::create(
                executable("adb")?,
                target.as_ref().and_then(Identity::adb_serial),
                listener,
                _report.reserve_native()?,
            )
            .await?,
        )),
        #[cfg(feature = "accessory-transport")]
        Some(Identity::UsbPeer(_)) => {
            use std::os::fd::AsFd;
            Ok(Box::new(usb::native(
                options,
                _token,
                || {
                    listener
                        .as_fd()
                        .try_clone_to_owned()
                        .map(std::net::TcpListener::from)
                },
                crate::broker::linux::client::Launch::from_environment()?,
                _report,
            )?))
        }
        #[cfg(not(feature = "accessory-transport"))]
        Some(Identity::UsbPeer(_)) => {
            anyhow::bail!("direct-USB audio requires accessory-transport support")
        }
    }
}

fn executable(name: &str) -> Result<PathBuf> {
    blent_config::linux::programs::find_in(name, &std::env::var_os("PATH").unwrap_or_default())
        .with_context(|| format!("Audio requires {name}"))
}
fn helper() -> Result<PathBuf> {
    let current = std::env::current_exe()?;
    current.parent().context("missing executable directory")?;
    blent_config::platform::programs::find_sibling_or_in(
        Some(&current),
        "blent-audio",
        &std::env::var_os("PATH").unwrap_or_default(),
        Path::is_file,
    )
    .context("Audio requires blent-audio")
}

/// Linux session orchestration depends on the independent typed connection port;
/// local device creation remains in the process adapter. It never selects a new
/// peer, consumes a new invitation or reconnects after original authority loss.
pub(crate) struct Session<'a> {
    pub(crate) listener: &'a TcpListener,
    pub(crate) connection: &'a dyn Connection<blent_config::audio::AudioProfile>,
    pub(crate) helper: &'a Path,
    pub(crate) options: &'a AudioOptions,
    pub(crate) token: &'a str,
}
/// Immutable result of this stream's authenticated negotiation. Moving it
/// transfers the original grant; it contains no device or process ownership.
struct NegotiatedStream {
    grant: blent_config::audio::AudioGrant,
    processing: String,
}
impl Session<'_> {
    pub(crate) async fn serve(
        &self,
        report: &Report,
        stop: &mut watch::Receiver<bool>,
    ) -> Result<()> {
        self.serve_with(report, stop, &process::spawn).await
    }
    // Internal Linux process boundary seam: tests can attach a real dependent
    // lease to OwnedChild without replacing retirement or connection semantics.
    async fn serve_with(
        &self,
        report: &Report,
        stop: &mut watch::Receiver<bool>,
        spawn: &process::Start<'_>,
    ) -> Result<()> {
        self.options.validate()?;
        ensure!(
            blent_config::connection::media::valid_credential(self.token),
            "invalid audio session credential"
        );
        if *stop.borrow() {
            return Ok(());
        }
        let setup = async {
            self.connection
                .invite(self.token, &self.options.profile)
                .await?;
            protocol::accept(self.listener, self.token, self.options.profile.direction).await
        };
        let accepted = tokio::select! {
            biased;
            _ = cancelled(stop) => return Ok(()),
            result = self.connection.monitor() => return lost(result),
            result = setup => result?,
        };
        self.stream(accepted, report, stop, spawn).await
    }
    async fn stream(
        &self,
        accepted: protocol::Accepted,
        report: &Report,
        stop: &mut watch::Receiver<bool>,
        spawn: &process::Start<'_>,
    ) -> Result<()> {
        let (mut socket, capabilities, mode, processing) = accepted;
        let mut profile = self.options.profile;
        profile.processing = mode;
        let grant = AudioGrant::issue(profile, capabilities)?;
        let original = report.reserve_native()?;
        let mut child = spawn(self.helper, self.options.profile, self.token)?;
        original.bind(child.completion());
        let stream = self.transfer(
            &mut socket,
            &mut child,
            NegotiatedStream { grant, processing },
            report,
        );
        let result = tokio::select! {
            biased;
            _ = cancelled(stop) => Ok(()),
            result = self.connection.monitor() => lost(result),
            result = stream => result,
        };
        let retired = process::retire(child).await;
        ensure!(
            retired.completion.is_complete(),
            "Audio process retirement incomplete; capacity retained"
        );
        result
    }
    async fn transfer(
        &self,
        socket: &mut TcpStream,
        child: &mut blent_config::commands::OwnedChild,
        negotiated: NegotiatedStream,
        report: &Report,
    ) -> Result<()> {
        let NegotiatedStream { grant, processing } = negotiated;
        // One deadline covers native readiness and the complete grant write.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        process::ready(child, deadline)
            .await
            .context("PipeWire unavailable or virtual audio device setup failed")?;
        protocol::grant(socket, self.token, &grant, deadline).await?;
        report.update(
            AudioState::Streaming,
            format!(
                "Blent {:?} available. {processing}",
                self.options.profile.direction
            ),
        );
        match self.options.profile.direction {
            Direction::Microphone => {
                let mut reader = grant.reader();
                microphone(socket, child, &mut reader).await
            }
            Direction::Speakers => speakers(socket, child, grant).await,
        }
    }
}
fn lost(result: Result<()>) -> Result<()> {
    result?;
    anyhow::bail!("original audio connection ended")
}

async fn microphone(
    socket: &mut TcpStream,
    child: &mut tokio::process::Child,
    reader: &mut blent_config::audio::FrameReader,
) -> Result<()> {
    let input = child.stdin.as_mut().context("missing audio helper input")?;
    let mut staging = protocol::Staging::new();
    loop {
        let packet =
            tokio::time::timeout(Duration::from_millis(250), staging.packet(socket, reader))
                .await??;
        tokio::time::timeout(Duration::from_millis(250), input.write_all(packet)).await??;
    }
}

async fn speakers(
    socket: &mut TcpStream,
    child: &mut tokio::process::Child,
    grant: blent_config::audio::AudioGrant,
) -> Result<()> {
    use tokio::io::AsyncReadExt;
    let output = child
        .stdout
        .as_mut()
        .context("missing audio helper output")?;
    let mut writer = blent_config::audio::FrameWriter::new(grant);
    let epoch = std::time::Instant::now();
    let mut bytes = vec![0; Direction::Speakers.pipe_record_bytes()];
    let mut packet = Vec::with_capacity(blent_config::audio::FRAME_HEADER_BYTES + bytes.len() - 1);
    loop {
        tokio::time::timeout(Duration::from_millis(250), output.read_exact(&mut bytes)).await??;
        let block = blent_config::audio::PcmBlock::decode_pipe(Direction::Speakers, &bytes)?;
        writer.encode_into(&block, epoch.elapsed().as_micros() as u64, &mut packet)?;
        tokio::time::timeout(Duration::from_millis(250), socket.write_all(&packet)).await??;
    }
}

/// CLI shares the exact GUI pipeline and retires only its owned direction.
pub async fn run_cli(options: AudioOptions, stopped: watch::Receiver<bool>) -> Result<()> {
    let (report, _) = watch::channel(Default::default());
    run(options, stopped, Report::new(report)).await
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod connection_tests;

#[cfg(test)]
pub(crate) mod session_tests;
