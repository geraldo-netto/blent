//! Start one primary session, supervise its auxiliaries and retire them in order.
use crate::{
    capture, config, create_session_token, daemon_activity, daemon_pid, daemon_supervision,
    forwarding_instructions, monitor, osk, runtime, session, settings_persistence, Cli,
};
use anyhow::Result;
use auxiliary::Auxiliary;
use blent::{activity_follow::Following, config_jobs::SettingsWorker, session::Prepared};
use blent_config::host_activity::SourceFactory;
use settings_persistence::{mode_channel, persist_settings_with, CliOverrides};
use startup::Settings;
use std::{sync::Arc, time::Duration};
use tokio::sync::watch;
use tracing::{info, warn};

mod auxiliary;
mod display;
mod startup;

pub(crate) async fn run_daemon_with<S, F>(
    cli: Cli,
    activity_factory: Arc<dyn SourceFactory>,
    shutdown: S,
    publication: &mut Option<daemon_pid::Publication>,
) -> Result<()>
where
    S: FnOnce(watch::Receiver<bool>) -> F,
    F: std::future::Future<Output = Result<()>>,
{
    let settings = Settings::load(&cli)?;
    let (keyboard, helper) = startup::claim(
        cli.helper.as_deref(),
        settings.saved.scheduling_priority,
        publication,
    )?;
    display::prepare(
        &settings.effective,
        std::path::Path::new("/usr/local/libexec/blent/provision-display"),
    )
    .await;
    settings_persistence::heal_config(settings.needs_repair);
    blent_config::linux::pipe::publish_current()?;
    let mut capture =
        capture::CaptureConfig::for_daemon(&settings.effective, helper, cli.edid.clone());
    capture::select_gpu(&mut capture, &settings.saved.encoding_gpu).await;
    let token = create_session_token()?;
    let token_dir = runtime::runtime_dir()?;
    let (mode, mode_persistence) = mode_channel(settings.effective.pen_only);
    let activity = daemon_activity::start(activity_factory, settings.saved.host_activity)?;
    let (stop, _) = watch::channel(false);
    let sessions = Sessions::prepare(
        &settings,
        capture,
        token,
        mode,
        stop.subscribe(),
        &activity,
        token_dir,
    )?;

    // Snapshot the initial settings before a producer can publish.
    let persistence = SettingsWorker::new(config::storage::ConfigStore::default())?;
    let save = persist_settings_with(
        sessions.primary.settings.subscribe(),
        CliOverrides::new(&cli),
        persistence.writer(),
    );
    let tablet = sessions.primary.tablet.subscribe();
    log_start(&settings.effective);
    let (primary, listeners) = sessions.primary.start_exported(stop.subscribe()).await?;
    let monitor = monitor::with_usb(sessions.monitor, &primary, listeners);
    let workers = Auxiliary::start(
        monitor,
        stop.clone(),
        tablet,
        persistence,
        save,
        mode_persistence.0,
        settings.saved.check_updates,
    );
    print_banner(settings.effective.video_port, settings.effective.input_port);

    let result = daemon_supervision::wait(
        primary.status.clone(),
        workers.monitor_failure.clone(),
        shutdown(stop.subscribe()),
    )
    .await;
    blent::runtime_owner::request_shutdown();
    if let Err(error) = &result {
        warn!("Daemon liveness failed; stopping original sessions: {error:#}");
    }
    retire(
        primary,
        activity,
        stop,
        keyboard,
        workers,
        settings.stop_budget,
    )
    .await;
    result
}

struct Sessions {
    primary: Prepared,
    monitor: monitor::Config,
}
impl Sessions {
    fn prepare(
        settings: &Settings,
        capture: capture::CaptureConfig,
        token: String,
        mode: watch::Sender<bool>,
        stop: watch::Receiver<bool>,
        activity: &Following,
        token_dir: std::path::PathBuf,
    ) -> Result<Self> {
        let cfg = &settings.effective;
        let ports = (cfg.video_port, cfg.input_port);
        let spec = session::Spec {
            capture,
            ports,
            token: Some(token),
            devices: cfg.input_devices,
        };
        let extra = session::ExtraSessionTemplate {
            max_tablets: cfg.max_tablets,
            cap_template: capture::CaptureConfig {
                edid_path: None,
                ..spec.capture.clone()
            },
            video_port: ports.0,
            input_port: ports.1,
            input_devices: spec.devices,
            token: spec.token.clone(),
            mode_tx: mode.clone(),
            shutdown_rx: stop,
            activity: Some(activity.subscribe()),
            activity_preferences: cfg.host_activity,
        };
        let primary = spec
            .prepare(mode)?
            .with_activity(extra.activity.clone())
            .with_activity_preferences(cfg.host_activity);
        let monitor = monitor::Config {
            ports,
            auto_launch: cfg.auto_launch_app,
            tablet: primary.tablet.clone(),
            token_dir: Some(token_dir),
            relaunch: primary.relaunch.clone(),
            extra,
            adb: "adb".into(),
            package_interval: settings.package_interval,
            offline_reset_seconds: cfg.adb_offline_reset_seconds,
            usb_reset: blent::usb_reset::reset,
            #[cfg(feature = "accessory-transport")]
            usb: None,
        };
        Ok(Self { primary, monitor })
    }
}

async fn retire(
    primary: session::Runtime,
    activity: Following,
    stop: watch::Sender<bool>,
    keyboard: osk::Restoration,
    mut workers: Auxiliary,
    stop_budget: Duration,
) {
    info!("Shutting down...");
    let _ = stop.send(true);
    // Expiry leaves original native obligations with process retirement.
    if tokio::time::timeout(stop_budget, async {
        let _ = tokio::join!(
            primary.stop(),
            &mut workers.monitor,
            daemon_activity::retire(activity)
        );
    })
    .await
    .is_err()
    {
        warn!(
            ?stop_budget,
            "Capture pipelines still retiring after stop budget"
        );
        workers.monitor.abort();
    }
    // Covers shutdown with a tablet still attached.
    keyboard.run().await;
    workers.stop().await;
    info!("blent daemon stopped");
}

fn log_start(cfg: &config::FileConfig) {
    info!("=== blent daemon starting ===");
    info!(
        "  Resolution: {}x{} @ {}fps",
        cfg.width, cfg.height, cfg.fps
    );
    info!("  Encoder: {}", cfg.encoder);
    info!("  Bitrate: {} kbps", cfg.bitrate);
    info!("  Stream port: {}", cfg.video_port);
    info!("  Input port: {}", cfg.input_port);
    info!(
        "  Input devices: touch={} pen={} pointer={}",
        cfg.input_devices.touch, cfg.input_devices.pen, cfg.input_devices.pointer
    );
    if cfg.pen_only {
        info!("Starting in pen-only mode; no virtual display or encoding until requested");
    }
}

fn print_banner(video_port: u16, input_port: u16) {
    println!();
    println!("================================================");
    println!("  blent daemon running (PID: {})", std::process::id());
    println!("================================================");
    println!("  On your tablet, open the Blent app");
    println!("  ADB ports will be auto-forwarded if possible.");
    println!("  Otherwise, run:");
    println!("{}", forwarding_instructions(video_port, input_port));
    println!("================================================");
    println!();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn t2190_reports_effective_startup_settings() {
        if crate::test_logging::isolated(
            "daemon_run::tests::t2190_reports_effective_startup_settings",
        ) {
            return;
        }
        let cfg = config::FileConfig {
            width: 1440,
            height: 900,
            fps: 55,
            pen_only: true,
            ..Default::default()
        };
        log_start(&cfg);
        let text = crate::test_logging::text();
        assert!(text.contains("1440x900 @ 55fps"));
        assert!(text.contains("Starting in pen-only mode"));
    }
}
