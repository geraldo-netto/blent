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

pub(crate) fn heal_config(needs_repair: bool) {
    // Sanitize the latest contents under lock so intervening edits survive.
    if needs_repair {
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
    let mut previous = cli_overrides.preferences(&settings_rx.borrow());
    async move {
        while settings_rx.changed().await.is_ok() {
            let next = cli_overrides.preferences(&settings_rx.borrow_and_update());
            let edit = next.changes(&previous);
            if edit == Preferences::default() {
                continue;
            }
            let result = writer
                .update(move |cfg| {
                    edit.apply(cfg);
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
            previous = next;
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
    pub(crate) fn preferences(self, s: &media::EncoderSettings) -> Preferences {
        Preferences {
            encoder: (!self.encoder).then(|| s.encoder.clone()),
            fps: (!self.fps).then_some(s.geometry.fps),
            bitrate: (!self.bitrate).then_some(s.bitrate),
            quality: (!self.quality).then_some(s.quality),
            width: (!self.width).then_some(s.geometry.width),
            height: (!self.height).then_some(s.geometry.height),
            stream_scale: (!self.stream_scale).then_some(s.geometry.stream_scale),
        }
    }
}

// None leaves the current on-disk value untouched, including concurrent edits.
#[derive(Default, PartialEq)]
pub(crate) struct Preferences {
    encoder: Option<String>,
    fps: Option<u32>,
    bitrate: Option<u32>,
    quality: Option<u32>,
    width: Option<u32>,
    height: Option<u32>,
    stream_scale: Option<u32>,
}

fn changed<T: PartialEq + Clone>(next: &Option<T>, previous: &Option<T>) -> Option<T> {
    if next == previous {
        None
    } else {
        next.clone()
    }
}

impl Preferences {
    pub(crate) fn changes(&self, before: &Self) -> Self {
        Self {
            encoder: changed(&self.encoder, &before.encoder),
            fps: changed(&self.fps, &before.fps),
            bitrate: changed(&self.bitrate, &before.bitrate),
            quality: changed(&self.quality, &before.quality),
            width: changed(&self.width, &before.width),
            height: changed(&self.height, &before.height),
            stream_scale: changed(&self.stream_scale, &before.stream_scale),
        }
    }

    pub(crate) fn apply(self, cfg: &mut config::FileConfig) {
        if let Some(value) = self.encoder {
            cfg.encoder = value;
        }
        if let Some(value) = self.fps {
            cfg.fps = value;
        }
        if let Some(value) = self.bitrate {
            cfg.bitrate = value;
        }
        if let Some(value) = self.quality {
            cfg.quality = value;
        }
        if let Some(value) = self.width {
            cfg.width = value;
        }
        if let Some(value) = self.height {
            cfg.height = value;
        }
        if let Some(value) = self.stream_scale {
            cfg.stream_scale = value;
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
