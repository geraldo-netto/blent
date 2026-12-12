//! Shared USB attachment policy. Native command/process behavior stays in adapters.
use anyhow::{ensure, Context, Result};
use blent_config::{
    adb::{transport_of, Transport},
    commands::{AsyncCommandExt, COMMAND_TIMEOUT},
};
use std::{future::Future, path::PathBuf, pin::Pin, process::Output, sync::Arc, time::Duration};

pub mod connection;
pub mod monitor;
mod network;
mod preview;
mod route_command;
mod route_lock;
pub use route_command::{RouteCommand, RouteFuture};
mod routes;
pub use routes::Routes;

pub type CommandFuture<'a> = Pin<Box<dyn Future<Output = Result<Output>> + Send + 'a>>;
pub trait Commands: Send + Sync {
    /// An explicitly absent adapter permits forgetting configuration only.
    /// This is not a probe of executable, server or transport readiness.
    fn is_configured(&self) -> bool {
        true
    }
    /// Lease the adapter's route namespace. Native adapters also coordinate
    /// across processes; in-memory adapters have no external namespace.
    fn route_lease(&self, _address: &str) -> Result<Box<dyn Send>> {
        Ok(Box::new(()))
    }

    /// Execute an ordinary command using the caller's deadline.
    fn execute_with_timeout(
        &self,
        arguments: Vec<String>,
        input: Option<Vec<u8>>,
        timeout: Duration,
    ) -> CommandFuture<'_> {
        Box::pin(
            async move { tokio::time::timeout(timeout, self.execute(arguments, input)).await? },
        )
    }

    /// Retain a native display endpoint/port namespace through exact settlement.
    /// In-memory adapters have no external namespace; shared fixtures may override.
    fn display_route_lease(&self, _identity: &str, _ports: (u16, u16)) -> Result<Box<dyn Send>> {
        Ok(Box::new(()))
    }

    fn execute(&self, arguments: Vec<String>, input: Option<Vec<u8>>) -> CommandFuture<'_>;

    /// In-memory adapters have no separate native lifetime. Native adapters must
    /// override this and await original child/collector fences before returning.
    /// Errors conservatively retain a possible delegated effect unless the
    /// adapter independently proves no creator started.
    fn execute_route(&self, arguments: Vec<String>, input: Option<Vec<u8>>) -> RouteFuture<'_> {
        Box::pin(async move {
            RouteCommand {
                output: self.execute(arguments, input).await,
                started: true,
            }
        })
    }
}

/// Uses the common native adapter: argument arrays and Windows job ownership,
/// never a host shell. Only Android shell commands are sent through stdin.
#[derive(Clone)]
pub struct NativeCommands {
    program: PathBuf,
    proofs: Option<Arc<route_command::Proofs>>,
}
impl NativeCommands {
    pub fn new(program: PathBuf) -> Self {
        Self {
            program,
            proofs: None,
        }
    }

    /// Keep both command proofs in the original serialized worker's control.
    /// The worker must await each command before issuing another.
    pub fn retained(program: PathBuf) -> Self {
        Self {
            program,
            proofs: Some(Arc::new(route_command::Proofs::default())),
        }
    }
}
impl Commands for NativeCommands {
    fn display_route_lease(&self, identity: &str, ports: (u16, u16)) -> Result<Box<dyn Send>> {
        route_lock::display(identity, ports)
    }

    fn execute_route(&self, arguments: Vec<String>, input: Option<Vec<u8>>) -> RouteFuture<'_> {
        Box::pin(route_command::native(
            &self.program,
            arguments,
            input,
            self.proofs.as_deref(),
        ))
    }
    fn route_lease(&self, address: &str) -> Result<Box<dyn Send>> {
        route_lock::acquire(address)
    }

    fn execute(&self, arguments: Vec<String>, input: Option<Vec<u8>>) -> CommandFuture<'_> {
        self.execute_with_timeout(arguments, input, COMMAND_TIMEOUT)
    }

    fn execute_with_timeout(
        &self,
        arguments: Vec<String>,
        input: Option<Vec<u8>>,
        timeout: Duration,
    ) -> CommandFuture<'_> {
        Box::pin(async move {
            Ok(tokio::process::Command::new(&self.program)
                .args(arguments)
                .output_input_timeout(input.as_deref(), timeout)
                .await?)
        })
    }
}

#[derive(Clone)]
pub struct Adb<C>(pub C);
impl Adb<NativeCommands> {
    pub fn native(program: impl Into<PathBuf>) -> Self {
        Self(NativeCommands::new(program.into()))
    }
}

/// Preserve proof of pre-spawn failure separately from an unconfirmed snapshot.
pub struct TransportObservation {
    pub started: bool,
    /// None means absent. Some(false) means the transport exists without readiness.
    pub state: Result<Option<bool>>,
}

impl<C: Commands> Adb<C> {
    pub async fn inventory(&self) -> Option<Vec<String>> {
        self.all_devices().await.map(|devices| {
            devices
                .into_iter()
                .filter(|serial| transport_of(serial) == Transport::Usb)
                .collect()
        })
    }
    pub async fn all_devices(&self) -> Option<Vec<String>> {
        let output = self.0.execute(vec!["devices".into()], None).await.ok()?;
        if !output.status.success() || output.stdout.len() > 65536 {
            return None;
        }
        crate::adb_inventory::parse(std::str::from_utf8(&output.stdout).ok()?)
    }
    pub async fn identity(&self, serial: &str) -> Option<String> {
        let bytes = self.checked(identity_args(serial), None).await.ok()?;
        blent_config::adb::physical_identity(&bytes).map(str::to_owned)
    }
    pub async fn installed(&self, serial: &str) -> Option<bool> {
        let output = self
            .0
            .execute(
                args(
                    serial,
                    &["shell", "pm", "path", blent_config::android::PACKAGE],
                ),
                None,
            )
            .await
            .ok()?;
        crate::adb_inventory::package_presence(&output)
    }
    pub async fn checked(&self, arguments: Vec<String>, input: Option<Vec<u8>>) -> Result<Vec<u8>> {
        checked_output(self.0.execute(arguments, input).await?)
    }
    pub async fn execute_route(
        &self,
        arguments: Vec<String>,
        input: Option<Vec<u8>>,
    ) -> RouteCommand {
        self.0.execute_route(arguments, input).await
    }
    async fn fenced_query(&self, arguments: Vec<String>) -> Result<Vec<u8>> {
        checked_output(self.execute_route(arguments, None).await.output?)
    }
    pub async fn routes(&self, serial: &str) -> Result<String> {
        reverse_listing(self.checked(reverse_args(serial), None).await?)
    }
    pub async fn fenced_routes(&self, serial: &str) -> Result<String> {
        reverse_listing(self.fenced_query(reverse_args(serial)).await?)
    }
    pub async fn fenced_identity(&self, serial: &str) -> Result<String> {
        let bytes = self.fenced_query(identity_args(serial)).await?;
        blent_config::adb::physical_identity(&bytes)
            .map(str::to_owned)
            .context("ADB physical identity unavailable")
    }
    pub async fn transport_state(&self, matches: impl Fn(&str) -> bool) -> TransportObservation {
        let command = self.execute_route(vec!["devices".into()], None).await;
        TransportObservation {
            started: command.started,
            state: command
                .output
                .and_then(|output| transport_state(output, matches)),
        }
    }
    pub async fn app_command(&self, serial: &str, script: String, timeout: Duration) -> Result<()> {
        let reply = self
            .0
            .execute_with_timeout(
                args(serial, &["shell", "-T"]),
                Some(script.into_bytes()),
                timeout,
            )
            .await?;
        checked_output(reply)?;
        Ok(())
    }

    pub async fn deliver(&self, serial: &str, token: &str, launch: bool) -> Result<()> {
        ensure!(
            token.len() == 64 && token.bytes().all(|byte| byte.is_ascii_hexdigit()),
            "Invalid attachment credential"
        );
        let command = if launch {
            blent_config::android::app_launch_command(Some(token))
        } else {
            blent_config::android::token_delivery_command(Some(token))
        };
        self.app_command(serial, command, COMMAND_TIMEOUT).await
    }
}

fn checked_output(output: Output) -> Result<Vec<u8>> {
    // Android diagnostics may contain the credential command. Never log them.
    ensure!(
        output.status.success(),
        "ADB command failed (exit {:?})",
        output.status.code()
    );
    ensure!(output.stdout.len() <= 65536, "ADB reply exceeds 64 KiB");
    Ok(output.stdout)
}

fn identity_args(serial: &str) -> Vec<String> {
    args(serial, &["shell", "getprop", "ro.serialno"])
}

fn reverse_args(serial: &str) -> Vec<String> {
    args(serial, &["reverse", "--list"])
}

fn reverse_listing(bytes: Vec<u8>) -> Result<String> {
    String::from_utf8(bytes).context("ADB reverse listing is not UTF-8")
}

fn transport_state(output: Output, matches: impl Fn(&str) -> bool) -> Result<Option<bool>> {
    let bytes = checked_output(output)?;
    let listing = std::str::from_utf8(&bytes)?;
    let entries =
        crate::adb_inventory::entries(listing).context("ADB transport inventory is invalid")?;
    Ok(entries
        .iter()
        .find(|(serial, _)| matches(serial))
        .map(|(_, state)| *state == "device"))
}

pub fn args(serial: &str, arguments: &[&str]) -> Vec<String> {
    ["-s", serial]
        .into_iter()
        .chain(arguments.iter().copied())
        .map(str::to_owned)
        .collect()
}

fn valid_serial(serial: &str) -> bool {
    blent_config::tablets::validate_adb_serial(serial).is_ok()
        && transport_of(serial) == Transport::Usb
}

#[cfg(test)]
mod tests;

/// A missing optional executable still permits local configuration retirement.
impl<C: Commands> Commands for Option<C> {
    fn display_route_lease(&self, identity: &str, ports: (u16, u16)) -> Result<Box<dyn Send>> {
        self.as_ref()
            .context("ADB executable unavailable")?
            .display_route_lease(identity, ports)
    }

    fn is_configured(&self) -> bool {
        self.as_ref().is_some_and(Commands::is_configured)
    }
    fn execute_route(&self, arguments: Vec<String>, input: Option<Vec<u8>>) -> RouteFuture<'_> {
        match self {
            Some(commands) => commands.execute_route(arguments, input),
            None => Box::pin(async {
                RouteCommand {
                    output: Err(anyhow::anyhow!("ADB executable unavailable")),
                    started: false,
                }
            }),
        }
    }
    fn route_lease(&self, address: &str) -> Result<Box<dyn Send>> {
        match self {
            Some(commands) => commands.route_lease(address),
            None => anyhow::bail!("ADB executable unavailable"),
        }
    }

    fn execute_with_timeout(
        &self,
        arguments: Vec<String>,
        input: Option<Vec<u8>>,
        timeout: Duration,
    ) -> CommandFuture<'_> {
        match self {
            Some(commands) => commands.execute_with_timeout(arguments, input, timeout),
            None => Box::pin(async { anyhow::bail!("ADB executable unavailable") }),
        }
    }

    fn execute(&self, arguments: Vec<String>, input: Option<Vec<u8>>) -> CommandFuture<'_> {
        match self {
            Some(commands) => commands.execute(arguments, input),
            None => Box::pin(async { anyhow::bail!("ADB executable unavailable") }),
        }
    }
}
