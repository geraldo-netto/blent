//! Daemon preferences and temporary CLI overrides.
use crate::{config, media, Cli};
#[cfg(test)]
use blent::config_jobs::SettingsWorker;
use blent::config_jobs::Writer;
use blent_config::persistence_contract::DurabilityUnconfirmed;
use tokio::sync::watch;
use tracing::{info, warn};

pub(crate) fn effective_config(cli: &Cli, saved: &config::FileConfig) -> config::FileConfig {
    let mut effective = config::FileConfig {
        encoder: cli.encoder.as_ref().unwrap_or(&saved.encoder).clone(),
        fps: cli.fps.unwrap_or(saved.fps),
        bitrate: cli.bitrate.unwrap_or(saved.bitrate),
        width: cli.width.unwrap_or(saved.width),
        height: cli.height.unwrap_or(saved.height),
        quality: cli.quality.unwrap_or(saved.quality),
        stream_scale: cli.stream_scale.unwrap_or(saved.stream_scale),
        conversion_threads: cli.conversion_threads.unwrap_or(saved.conversion_threads),
        encoder_workers: cli.encoder_workers.unwrap_or(saved.encoder_workers),
        video_port: cli.video_port.unwrap_or(saved.video_port),
        input_port: cli.input_port.unwrap_or(saved.input_port),
        pen_only: cli.pen_only || saved.pen_only,
        ..saved.clone()
    };
    effective.sanitize_requested();
    effective
}

pub(crate) fn heal_config(file_cfg: &config::FileConfig) {
    // `load()` clamps unusable values, but leaving the bad number on disk means
    // the GUI keeps showing it and writes it straight back. Heal the file once,
    // here, so every tool agrees on what the settings actually are.
    let raw: Option<config::FileConfig> = config::config_path()
        .ok()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .and_then(|t| toml::from_str(&t).ok());
    if raw.is_some_and(|r| &r != file_cfg) {
        match blent_config::storage::ConfigStore::default().update(|_| Ok(())) {
            Ok(_) => info!(
                "Rewrote out-of-range settings in {:?}",
                config::config_path()
            ),
            Err(e) => warn!("Could not rewrite the config file: {}", e),
        }
    }
}

pub(crate) fn persist_settings_with(
    mut settings_rx: watch::Receiver<media::EncoderSettings>,
    cli_overrides: CliOverrides,
    writer: Writer,
) -> impl std::future::Future<Output = ()> + Send {
    // Capture the baseline at construction, even if this future is polled
    // after a tablet has already published its first settings change.
    let mut previous = settings_rx.borrow().clone();
    async move {
        while settings_rx.changed().await.is_ok() {
            let s = settings_rx.borrow().clone();
            let next = s.clone();
            let baseline = previous.clone();
            let result = writer
                .update(move |cfg| {
                    cli_overrides.apply_encoder(cfg, &next, &baseline);
                    cli_overrides.apply_geometry(cfg, &next, &baseline);
                    Ok(())
                })
                .await;
            match result {
                Ok(_) => info!("Settings saved to {:?}", config::config_path()),
                Err(error) if error.is::<DurabilityUnconfirmed>() => {
                    warn!("{error}");
                }
                Err(error) => {
                    warn!("Failed to persist settings: {error}");
                    continue;
                }
            }
            // Only unpublished edits should be retried on the next change.
            previous = s;
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct CliOverrides {
    encoder: bool,
    fps: bool,
    bitrate: bool,
    width: bool,
    height: bool,
    quality: bool,
    stream_scale: bool,
}

impl CliOverrides {
    pub(crate) fn new(cli: &Cli) -> Self {
        Self {
            encoder: cli.encoder.is_some(),
            fps: cli.fps.is_some(),
            bitrate: cli.bitrate.is_some(),
            width: cli.width.is_some(),
            height: cli.height.is_some(),
            quality: cli.quality.is_some(),
            stream_scale: cli.stream_scale.is_some(),
        }
    }
    pub(crate) fn apply_encoder(
        &self,
        cfg: &mut config::FileConfig,
        s: &media::EncoderSettings,
        previous: &media::EncoderSettings,
    ) {
        if !self.encoder && s.encoder != previous.encoder {
            cfg.encoder = s.encoder.clone();
        }
        if !self.fps && s.fps != previous.fps {
            cfg.fps = s.fps;
        }
        if !self.bitrate && s.bitrate != previous.bitrate {
            cfg.bitrate = s.bitrate;
        }
        if !self.quality && s.quality != previous.quality {
            cfg.quality = s.quality;
        }
    }
    pub(crate) fn apply_geometry(
        &self,
        cfg: &mut config::FileConfig,
        s: &media::EncoderSettings,
        previous: &media::EncoderSettings,
    ) {
        if !self.width && s.width != previous.width {
            cfg.width = s.width;
        }
        if !self.height && s.height != previous.height {
            cfg.height = s.height;
        }
        if !self.stream_scale && s.stream_scale != previous.stream_scale {
            cfg.stream_scale = s.stream_scale;
        }
    }
}

// Subscribe at channel creation so server startup cannot hide an early switch.
// Hold the receiver until startup succeeds and the writer task can be launched.
pub(crate) struct ModePersistence(pub(crate) watch::Receiver<bool>);

pub(crate) fn mode_channel(initial: bool) -> (watch::Sender<bool>, ModePersistence) {
    let (sender, receiver) = watch::channel(initial);
    (sender, ModePersistence(receiver))
}

#[cfg(test)]
impl ModePersistence {
    pub(crate) fn run(self) -> impl std::future::Future<Output = ()> + Send {
        let worker = SettingsWorker::new(config::storage::ConfigStore::default()).unwrap();
        async move {
            persist_mode(self.0, worker.writer()).await;
            worker.shutdown().await;
        }
    }
}

pub(crate) async fn persist_mode(mut mode_rx: watch::Receiver<bool>, writer: Writer) {
    while mode_rx.changed().await.is_ok() {
        let pen_only = *mode_rx.borrow();
        if let Err(e) = writer
            .update(move |cfg| {
                cfg.pen_only = pen_only;
                Ok(())
            })
            .await
        {
            warn!("Failed to persist mode: {}", e);
        }
    }
}

#[cfg(test)]
pub(crate) fn persist_settings(
    settings_rx: watch::Receiver<media::EncoderSettings>,
    cli: CliOverrides,
) -> impl std::future::Future<Output = ()> + Send {
    let worker = SettingsWorker::new(config::storage::ConfigStore::default()).unwrap();
    let save = persist_settings_with(settings_rx, cli, worker.writer());
    async move {
        save.await;
        worker.shutdown().await;
    }
}
