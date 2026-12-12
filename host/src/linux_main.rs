use blent::adb_inventory;
#[cfg(test)]
use blent::adb_inventory::package_presence;
use blent::annex_scan;
use blent::bounded_line;
#[cfg(all(test, not(feature = "inproc-encoder")))]
use blent::ffmpeg_args;
use blent::transport::{attachment_identity, current_transport, select_device_transports};
use blent::usb::Adb;
use blent::wifi::Reconnect as WifiReconnect;
use blent_config::android::{app_launch_command, token_delivery_command};
#[cfg(test)]
#[allow(dead_code)] // Shared counter helpers also serve library transport tests.
mod allocation_probe;
#[cfg(not(feature = "inproc-encoder"))]
mod annex_b;
use blent::attachment;
mod capture;
mod display_cursor;
use blent::config;
mod daemon_activity;
mod daemon_instance;
mod daemon_run;
use daemon_run::run_daemon_with;
mod settings_persistence;
use capture::discovery::find_helper;
#[cfg(test)]
use capture::discovery::select_helper;
#[cfg(any(test, feature = "accessory-transport"))]
use session::prepare_extra_session;
#[cfg(test)]
use session::slot_capture_config;
use session::{spawn_extra_session, ExtraSessionTemplate};
use settings_persistence::effective_config;
#[cfg(test)]
use settings_persistence::{
    heal_config, mode_channel, persist_settings, persist_settings_with, CliOverrides,
};

mod daemon_pid;
mod daemon_shutdown;
#[cfg(test)]
use blent::command_signals::wait_for_shutdown;
mod daemon_supervision;
use blent::device_tasks;
mod discovery;
mod doctor;
mod edid;
mod encoded_publisher;
#[cfg(feature = "inproc-encoder")]
mod encoder;
#[cfg_attr(not(feature = "inproc-encoder"), allow(dead_code))]
mod encoder_io;
#[cfg(any(test, feature = "inproc-encoder"))]
mod encoder_parameter_sets;
#[cfg(feature = "inproc-encoder")]
mod encoder_worker;
#[cfg(not(feature = "inproc-encoder"))]
mod framed_annex_b;
use blent::input;
#[cfg(not(feature = "inproc-encoder"))]
mod ivf;
use blent::display_desktop;
use blent::kwin;
use blent::latency;
use blent::media;
use blent::media_storage;
mod monitor;
#[cfg(test)]
use blent::config_jobs::SettingsWorker;
use blent::osk;
#[cfg(feature = "inproc-encoder")]
mod raw_memory;
#[cfg(feature = "inproc-encoder")]
mod raw_socket;
mod runtime;
mod selection;
mod session;
#[cfg(test)]
use blent::stream;
#[cfg(test)]
mod test_logging;
mod tray;
use blent::update;
use blent::vdisplay;
#[cfg(any(test, not(feature = "inproc-encoder")))]
use blent::video_queue;

use anyhow::{Context, Result};
use clap::Parser;
#[cfg(test)]
mod discovery_tests;

use blent_config::adb::{transport_of, Transport};
use blent_config::cli::{Cli, Commands};
use blent_config::commands::AsyncCommandExt;
use blent_config::linux::daemon::PidFile;
#[cfg(test)]
use monitor::test_support::{deliver_extra_token, tick_assigned_apps};
#[cfg(test)]
use session::start_servers;
use session::Runtime as ExtraSession;
use std::path::PathBuf;
use tokio::sync::watch;
#[cfg(not(feature = "accessory-transport"))]
use tracing::error;
use tracing::{info, warn};

#[cfg(test)]
#[path = "../tests/support/wifi_adb.rs"]
mod wifi_adb_fixture;

fn main() -> Result<()> {
    if let Some(result) = blent::adb_server::dispatch(std::env::args_os().skip(1)) {
        return result;
    }
    if let Some(result) = blent::dpms_probe::dispatch(std::env::args_os().skip(1)) {
        return result;
    }
    if let Some(result) = display_cursor::dispatch(std::env::args_os().skip(1)) {
        return result;
    }
    #[cfg(feature = "inproc-encoder")]
    if let Some(result) = encoder_worker::dispatch(std::env::args_os().skip(1)) {
        return result;
    }
    let mut lifetime = daemon_shutdown::Lifetime::default();
    blent::runtime_owner::run(run_cli(&mut lifetime))?
}
async fn run_cli(lifetime: &mut daemon_shutdown::Lifetime) -> Result<()> {
    let cli = Cli::parse();
    setup_logging();

    match &cli.command {
        Some(Commands::Start) | None => {
            info!("Starting blent daemon");
            run_daemon(cli, lifetime).await?;
        }
        Some(Commands::Stop) => stop_daemon().await?,
        Some(Commands::Status) => show_status().await?,
        Some(Commands::ListDisplays) => list_displays().await?,
        Some(Commands::Wifi { off }) => setup_wifi(*off).await?,
        Some(Commands::Doctor) => doctor::run().await?,
        Some(Commands::Cameras(options)) => lifetime.camera(options).await?,
        Some(Commands::Audio(options)) => lifetime.audio(options.options()).await?,
    }

    Ok(())
}

/// Wi-Fi command cancellation drops its producer before process-entry retirement.
async fn setup_wifi(off: bool) -> Result<()> {
    let shutdown = daemon_shutdown::Listener::new()?;
    shutdown
        .cancel_on_signal(blent::wifi::linux::setup(off))
        .await
}

fn setup_logging() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "blent=info".into()),
        )
        .with_target(true)
        .with_line_number(true)
        .init();
}

#[cfg(test)]
mod cli_tests;

async fn run_daemon(cli: Cli, lifetime: &mut daemon_shutdown::Lifetime) -> Result<()> {
    lifetime.signals = Some(daemon_shutdown::Listener::new()?);
    let shutdown = lifetime.signals.as_ref().unwrap();
    let result = run_daemon_with(
        cli,
        std::sync::Arc::new(blent::activity::Factory::default()),
        |quit| shutdown.wait(quit),
        &mut lifetime.publication,
    )
    .await;
    shutdown.finish(result)
}

fn create_session_token() -> Result<String> {
    // ADB delivers credentials automatically; remembered fingerprint approval
    // belongs to the direct connection trust store, not this per-run secret.
    runtime::new_session_token()
        .context("Display authentication credential unavailable; fix the runtime directory")
}

/// Recover same-user daemons even when their PID file is missing.
fn other_daemons() -> Vec<u32> {
    blent_config::linux::daemon::discover(None)
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
async fn adb_monitor_using(
    video_port: u16,
    input_port: u16,
    auto_launch: bool,
    tablet_tx: attachment::Attachment,
    token_dir: Option<PathBuf>,
    relaunch: std::sync::Arc<tokio::sync::Notify>,
    extra: ExtraSessionTemplate,
    adb: &str,
) {
    monitor::run(
        monitor::Config {
            ports: (video_port, input_port),
            auto_launch,
            tablet: tablet_tx,
            token_dir,
            relaunch,
            extra,
            adb: adb.to_owned(),
            package_interval: std::time::Duration::ZERO,
            #[cfg(feature = "accessory-transport")]
            usb: None,
        },
        watch::channel(None).0,
    )
    .await;
}

fn session_ledger() -> Option<runtime::SessionLedger> {
    match runtime::runtime_dir()
        .and_then(|dir| runtime::SessionLedger::new(dir.join("sessions.json")))
    {
        Ok(ledger) => Some(ledger),
        Err(error) => {
            warn!("Could not publish tablet sessions: {error}");
            None
        }
    }
}

fn add_fake_tablets(devices: &mut Vec<String>) {
    // Test hook: pretend a serial is attached so a second pipeline can be
    // exercised with one physical tablet and a loopback client.
    if let Ok(fake) = std::env::var("BLENT_FAKE_TABLET") {
        for f in fake.split(',').map(str::trim).filter(|f| !f.is_empty()) {
            if !devices.iter().any(|d| d == f) {
                devices.push(f.to_string());
            }
        }
    }
}

async fn wait_extra_relaunch(
    requests: Vec<(String, std::sync::Arc<tokio::sync::Notify>)>,
) -> String {
    if requests.is_empty() {
        return std::future::pending::<String>().await;
    }
    let futures = requests.iter().map(|(serial, notify)| {
        Box::pin(async move {
            notify.notified().await;
            serial.clone()
        })
    });
    futures_util::future::select_all(futures).await.0
}

struct RelaunchBackoff {
    next: Option<std::time::Instant>,
    delay: std::time::Duration,
}
impl Default for RelaunchBackoff {
    fn default() -> Self {
        Self {
            next: None,
            delay: std::time::Duration::from_secs(5),
        }
    }
}
impl RelaunchBackoff {
    fn ready(&self, now: std::time::Instant) -> bool {
        self.next.is_none_or(|next| now >= next)
    }

    fn allow(&mut self, now: std::time::Instant) -> bool {
        if !self.ready(now) {
            return false;
        }
        self.next = Some(now + self.delay);
        self.delay = (self.delay * 2).min(std::time::Duration::from_secs(600));
        true
    }
}

/// Historical upstream test (docs/benchmarks.md): median 32.0 ms without
/// the radio lock, 22.8 ms with it, versus 22.0 ms over USB. Locked Wi-Fi
/// still had a 78.6 ms p95 and multi-second outliers. Other networks differ.
fn announce_transport(serial: &str) {
    if transport_of(serial) == Transport::Network {
        warn!("Using network ADB. USB is preferred when both transports identify the same tablet.");
    }
}

struct TabletConnection<'a> {
    routes: monitor::RouteOwner,
    serial: &'a str,
    video_port: u16,
    input_port: u16,
    auto_launch: bool,
    token: Option<&'a str>,
    adb: &'a str,
}

impl TabletConnection<'_> {
    async fn prepare(&self, retry: &mut RelaunchBackoff, now: std::time::Instant) -> bool {
        if is_fake_serial(self.serial) {
            return true;
        }
        if !retry.allow(now) {
            return false;
        }
        match self
            .routes
            .prepare(self.serial, (self.video_port, self.input_port), self.adb)
            .await
        {
            Ok(()) => {
                *retry = RelaunchBackoff::default();
                info!(
                    "ADB forwarding ready for {} ({}, {})",
                    self.serial, self.video_port, self.input_port
                );
                if self.auto_launch {
                    launch_app_using(self.serial, self.token, self.adb).await;
                }
                true
            }
            Err(error) => {
                warn!(
                    "ADB forwarding failed for {}: {error}; retry scheduled",
                    self.serial
                );
                false
            }
        }
    }
}

const APP_COMMAND_BUDGET: std::time::Duration = std::time::Duration::from_secs(15);

/// Start (or re-front) the app, handing it the session token as an intent
/// extra to the shell-permission-protected TokenActivity, which stores it and
/// fronts the singleTask launcher activity to refresh live connections.
///
/// The command goes to `adb shell` on stdin, not as arguments. Anything in
/// argv is readable by every local process for as long as the adb client
/// runs (/proc/<pid>/cmdline is world-readable), which would hand the token
/// to a local process that must not receive it. Failed input authentication
/// requests a protected broadcast, never an Activity launch.
async fn launch_app_using(serial: &str, token: Option<&str>, adb: &str) {
    let result = Adb::native(adb)
        .app_command(serial, app_launch_command(token), APP_COMMAND_BUDGET)
        .await;
    report_app_command("launch", result);
}

async fn redeliver_token_using(serial: &str, token: Option<&str>, adb: &str) -> bool {
    let result = Adb::native(adb)
        .app_command(serial, token_delivery_command(token), APP_COMMAND_BUDGET)
        .await;
    report_app_command("token delivery", result)
}

fn report_app_command(action: &str, result: anyhow::Result<()>) -> bool {
    if result.is_ok() {
        info!("Blent {action} command completed on tablet");
        true
    } else {
        warn!("Could not complete Blent {action} (is the matching app installed?)");
        false
    }
}

/// Test-only serials supplied through BLENT_FAKE_TABLET.
fn is_fake_serial(serial: &str) -> bool {
    std::env::var("BLENT_FAKE_TABLET")
        .map(|f| f.split(',').any(|x| x.trim() == serial))
        .unwrap_or(false)
}

/// Which of the attached devices to drive.
///
/// Stay with the physical tablet already in use; current_transport resolves
/// its preferred USB transport before this function selects a serial.
/// adb lists two devices in no fixed order, and taking `first()` on every
/// poll meant that any reshuffle — a phone's USB re-enumerating when its
/// screen sleeps is enough — looked like a different tablet being plugged in:
/// the port forwards moved, the stream on the real tablet froze on its last
/// frame, and the app went black when it reconnected. That is the shape of
/// the black screen in #10, reported with two Samsung devices attached.
///
/// For a fresh pick, prefer USB over the network, and among USB devices the
/// one that actually has the app installed: a phone charging next to the
/// tablet normally does not, and it is almost never the one meant.
async fn unique_devices(
    devices: &[String],
    current: Option<&str>,
    identities: &mut std::collections::HashMap<String, String>,
    adb: &str,
) -> Vec<String> {
    identities.retain(|serial, _| devices.contains(serial) || Some(serial.as_str()) == current);
    let missing: Vec<_> = devices
        .iter()
        .filter(|serial| !identities.contains_key(*serial))
        .collect();
    use futures_util::StreamExt;
    let adb = Adb::native(adb);
    let mut probes = futures_util::stream::iter(missing.into_iter().map(|serial| {
        let adb = &adb;
        async move { (serial, adb.identity(serial).await) }
    }))
    .buffer_unordered(4);
    while let Some((serial, identity)) = probes.next().await {
        if let Some(identity) = identity {
            identities.insert(serial.clone(), identity);
        }
    }
    select_device_transports(devices, current, identities)
}

fn select_tablet(devices: &[String], current: Option<&str>) -> Option<String> {
    current
        .filter(|cur| devices.iter().any(|d| d == cur))
        .map(String::from)
        .or_else(|| {
            devices
                .iter()
                .find(|d| transport_of(d) == Transport::Usb)
                .cloned()
        })
        .or_else(|| devices.first().cloned())
}

/// The ports the tablet app dials on its own loopback. Fixed in the app
/// (VideoReceiver.PORT, TouchCapture.WS_URL), so `adb reverse` maps them per
/// device onto whatever this daemon actually listens on: the configured
/// ports for the first tablet, base + 2 per instance for the others.
const APP_VIDEO_PORT: u16 = 8890;
const APP_INPUT_PORT: u16 = 8891;

async fn stop_processes(processes: &[config::linux::processes::Process]) -> Result<()> {
    anyhow::ensure!(
        config::linux::processes::request_stop(processes, config::commands::DAEMON_STOP_TIMEOUT)
            .await?,
        "daemon did not finish shutting down within {}s",
        config::commands::DAEMON_STOP_TIMEOUT.as_secs()
    );
    Ok(())
}

fn extra_devices(devices: &[String], primary: Option<&str>) -> Vec<String> {
    devices
        .iter()
        .filter(|serial| Some(serial.as_str()) != primary)
        .cloned()
        .collect()
}

fn disconnected_primary(current: &mut Option<String>, wifi_announced: &mut bool) {
    *current = None;
    *wifi_announced = false;
}

fn forwarding_instructions(video_port: u16, input_port: u16) -> String {
    format!("    adb reverse tcp:{APP_VIDEO_PORT} tcp:{video_port}\n    adb reverse tcp:{APP_INPUT_PORT} tcp:{input_port}")
}

async fn stop_daemon() -> Result<()> {
    stop_daemon_at(&PidFile::configured()?, other_daemons()).await
}

async fn stop_daemon_at(pid_file: &PidFile, mut pids: Vec<u32>) -> Result<()> {
    let uid = unsafe { libc::getuid() };
    let tracked = pid_file.tracked();
    if let Some(pid) = tracked {
        if !pids.contains(&pid) {
            pids.push(pid);
        }
    }
    let processes = pids
        .into_iter()
        .filter(|&pid| pid != std::process::id())
        .filter_map(|pid| config::linux::daemon::read(pid, uid))
        .collect::<Vec<_>>();
    stop_processes(&processes).await?;
    if let Some(pid) = tracked {
        pid_file.remove_if_ours(pid);
    }
    info!("blent daemon stopped");
    Ok(())
}

async fn show_status() -> Result<()> {
    let pid_file = PidFile::configured()?;
    // PID files can be lost, corrupt, or refer to a reused non-daemon PID.
    // Apply the same identity checks as start/stop in every case.
    let pids = other_daemons();
    let tracked = pid_file.tracked();
    if let Some(stale) = tracked.filter(|pid| !pids.contains(pid)) {
        pid_file.remove_if_ours(stale);
    }
    if pids.is_empty() {
        println!("blent is not running");
    } else {
        let pids = pids
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join(" ");
        println!("blent is running (PID: {})", pids);
    }
    Ok(())
}

async fn list_displays() -> Result<()> {
    println!("=== Available displays ===");
    let adapter = display_desktop::DisplayAdapter::from(blent_config::desktop::Desktop::current());
    match adapter.listing().await {
        Some(listing) => println!("{listing}"),
        None => println!("Display inventory is unavailable for this session."),
    }

    if let Ok(out) = tokio::process::Command::new("wpctl")
        .args(["status"])
        .output_bounded()
        .await
    {
        println!("--- PipeWire ---");
        println!("{}", String::from_utf8_lossy(&out.stdout));
    }
    Ok(())
}

#[cfg(test)]
mod runtime_coverage_tests;
