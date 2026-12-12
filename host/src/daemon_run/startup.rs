//! Validate all startup choices before admitting resources or publishing a PID.
use crate::{
    capture, config, daemon_instance, daemon_pid, discovery, effective_config, osk, runtime, Cli,
    PidFile,
};
use anyhow::{Context, Result};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

pub(super) struct Settings {
    pub saved: config::FileConfig,
    pub needs_repair: bool,
    pub effective: config::FileConfig,
    pub stop_budget: Duration,
    pub package_interval: Duration,
}
impl Settings {
    pub(super) fn load(cli: &Cli) -> Result<Self> {
        // Validate the complete effective range before claiming resources.
        let (file_cfg, needs_repair) =
            blent_config::storage::ConfigStore::default().load_for_repair();
        let effective = effective_config(cli, &file_cfg);
        effective.validate()?;
        let stop_budget = config::retirement_limits::daemon_drain_budget()?;
        let package_ms = config::retirement_limits::configured(
            "BLENT_ADB_PACKAGE_MS",
            discovery::DEFAULT_PACKAGE_MS,
            60_000,
        )?;
        config::validate_encoder_for_build(capture::initial_encoder(
            &effective.encoder,
            &file_cfg.encoding_gpu,
        ))?;
        Ok(Self {
            saved: file_cfg,
            needs_repair,
            effective,
            stop_budget,
            package_interval: Duration::from_millis(package_ms as u64),
        })
    }
}

pub(super) fn claim(
    helper: Option<&Path>,
    priority: blent_config::scheduling::Priority,
    publication: &mut Option<daemon_pid::Publication>,
) -> Result<(osk::Restoration, PathBuf)> {
    blent::runtime_owner::check_running()?;
    let directory = runtime::runtime_dir().context("validate private runtime directory")?;
    let instance = daemon_instance::Lease::acquire(&directory)?;
    let keyboard_restoration = osk::Restoration::new()?;
    let helper_path = capture::discovery::find_helper(helper)?;
    let pid_file = PidFile::configured()?;
    if let Some(parent) = pid_file.path().parent() {
        let _ = std::fs::create_dir_all(parent);
    }

    blent_config::scheduling::apply_configured();
    blent_config::scheduling::apply_shared_adb(priority);

    // T1509: entry retains identity through success, error and unwind drain.
    *publication = Some(daemon_pid::Publication::new(pid_file, instance)?);

    Ok((keyboard_restoration, helper_path))
}
