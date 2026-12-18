//! Linux construction of the shared session and native capture adapter.
use crate::{capture, input, media};
use anyhow::Context;
#[cfg(test)]
pub(crate) use blent::session::start_servers;
pub(crate) use blent::session::Runtime;
#[cfg(test)]
use blent::session::{forward_shutdown, spawn_display_gate, spawn_server};
use blent::session::{CaptureBackend, CaptureContext, CaptureWorkers, Prepared, SessionResources};
use std::sync::Arc;
#[cfg(test)]
use std::time::Duration;
use tokio::sync::watch;

pub(crate) struct Spec {
    pub capture: capture::CaptureConfig,
    pub ports: (u16, u16),
    pub token: Option<String>,
    pub devices: blent_config::InputDevices,
}

impl Spec {
    fn settings(&self) -> media::EncoderSettings {
        let cfg = &self.capture;
        media::EncoderSettings {
            encoder: cfg.encoder.clone(),
            geometry: cfg.geometry,
            bitrate: cfg.bitrate,
            quality: cfg.quality,
            geometry_ready: false,
            decoders: None,
            decoder_epoch: 0,
            selection: None,
        }
    }

    pub fn prepare(self, mode: watch::Sender<bool>) -> anyhow::Result<Prepared> {
        let count = if cfg!(feature = "inproc-encoder") {
            1
        } else {
            2
        };
        let (quiescence, participants) = blent::display_quiescence::channel(count)
            .expect("fixed native display participant capacity");
        let settings = self.settings();
        let manager = capture::CaptureManager::new(self.capture.clone());
        let feedback = input::feedback::Feedback {
            rendered: manager.latency_tracker(),
            ..Default::default()
        };
        let backend = Arc::new(input::LinuxBackend::new(manager.card_rx())?);
        Ok(blent::session::Spec {
            settings,
            instance: self.capture.instance,
            ports: self.ports,
            token: self.token,
            devices: self.devices,
        }
        .prepare(
            mode,
            SessionResources {
                codec_config: manager.codec_config(),
                idr_wanted: manager.keyframe_requests(),
                feedback: feedback.clone(),
            },
            Box::new(LinuxCapture {
                #[cfg(not(feature = "inproc-encoder"))]
                feedback,
                manager,
                config: self.capture,
                participants,
            }),
            backend,
        )
        .with_quiescence(quiescence))
    }
}

struct LinuxCapture {
    #[cfg(not(feature = "inproc-encoder"))]
    feedback: input::feedback::Feedback,
    manager: capture::CaptureManager,
    config: capture::CaptureConfig,
    participants: Vec<blent::display_quiescence::Participant>,
}
impl CaptureBackend for LinuxCapture {
    fn start(self: Box<Self>, context: CaptureContext) -> CaptureWorkers {
        let Self {
            #[cfg(not(feature = "inproc-encoder"))]
            feedback,
            mut manager,
            config,
            mut participants,
        } = *self;
        let capture = participants.remove(0);
        let work = Arc::new(
            blent::display_work::View::new(
                context.activity.clone(),
                Some(context.video.viewers()),
                context.activity_preferences.pause_without_viewer,
            )
            .with_gate(capture.source()),
        );
        manager.bind_quiescence(capture);
        manager.bind_activity(context.activity);
        manager.bind_display_work(work.clone());
        manager.bind_profile(context.identity.clone());
        manager.bind_retirement(context.retirement.clone());
        #[cfg(feature = "inproc-encoder")]
        let _ = config;
        #[cfg(not(feature = "inproc-encoder"))]
        let selector = crate::selection::run(
            config.clone(),
            context.settings,
            context.display.clone(),
            context.stop.clone(),
            feedback,
            context.identity,
            crate::selection::WorkContext {
                scope: blent::native_scope::Scope::new(Some(context.retirement)),
                activity: work,
                quiescence: participants.pop(),
            },
        );
        let capture = Box::pin(async move {
            manager
                .stream_frames(
                    context.video,
                    context.settings_rx,
                    context.display,
                    context.stop,
                )
                .await
        });
        CaptureWorkers {
            capture,
            #[cfg(not(feature = "inproc-encoder"))]
            auxiliary: vec![Box::pin(async move {
                selector.await;
                Ok(())
            })],
            #[cfg(feature = "inproc-encoder")]
            auxiliary: vec![],
        }
    }
}

/// Everything needed to bring up a pipeline for a second (third, ...)
/// tablet on demand. Every slot uses the shared session runtime; only the
/// primary session participates in daemon configuration persistence.
#[derive(Clone)]
pub(crate) struct ExtraSessionTemplate {
    pub(crate) max_tablets: u32,
    pub(crate) cap_template: capture::CaptureConfig,
    pub(crate) video_port: u16,
    pub(crate) input_port: u16,
    pub(crate) token: Option<String>,
    /// Which virtual input devices each extra tablet gets; same switches as
    /// the first one.
    pub(crate) input_devices: blent_config::InputDevices,
    pub(crate) mode_tx: watch::Sender<bool>,
    pub(crate) shutdown_rx: watch::Receiver<bool>,
    pub(crate) activity: Option<watch::Receiver<blent_config::host_activity::Publication>>,
    pub(crate) activity_preferences: blent_config::host_activity::Settings,
}

/// Each automatic session has its own FIFO and acquires an exclusive helper
/// lease when capture starts. A template's explicit pin cannot be shared by slots.
pub(crate) fn slot_capture_config(
    mut config: capture::CaptureConfig,
    instance: u32,
) -> capture::CaptureConfig {
    config.instance = instance;
    config.card = None;
    config
}

/// Bring up capture, stream and input for tablet number `instance`.
/// Ports are the base ports plus 2 per instance; the tablet side keeps
/// using 8890/8891, since `adb reverse` maps them per device.
pub(crate) async fn spawn_extra_session(
    t: &ExtraSessionTemplate,
    instance: u32,
) -> anyhow::Result<Runtime> {
    let runtime = prepare_extra_session(t, instance)?
        .start(t.shutdown_rx.clone())
        .await?;
    let (video_port, input_port) = (runtime.video_port, runtime.input_port);
    tracing::info!(
        "Tablet slot {} ready: video port {}, input port {}",
        instance + 1,
        video_port,
        input_port,
    );
    Ok(runtime)
}

pub(crate) fn prepare_extra_session(
    t: &ExtraSessionTemplate,
    instance: u32,
) -> anyhow::Result<Prepared> {
    let ports = *blent_config::slot_ports(t.video_port, t.input_port, t.max_tablets)?
        .get(instance as usize)
        .context("tablet slot outside configured range")?;
    Ok(Spec {
        capture: slot_capture_config(t.cap_template.clone(), instance),
        ports,
        token: t.token.clone(),
        devices: t.input_devices,
    }
    .prepare(t.mode_tx.clone())?
    .with_activity(t.activity.clone())
    .with_activity_preferences(t.activity_preferences))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn t450_initial_or_already_seen_stop_is_forwarded() {
        for daemon_stops in [true, false] {
            for initially_set in [true, false] {
                let (daemon, mut daemon_rx) = watch::channel(daemon_stops && initially_set);
                let (local, mut local_rx) = watch::channel(!daemon_stops && initially_set);
                if !initially_set {
                    if daemon_stops {
                        daemon.send(true).unwrap();
                    } else {
                        local.send(true).unwrap();
                    }
                    daemon_rx.borrow_and_update();
                    local_rx.borrow_and_update();
                }
                let (capture, mut capture_rx) = watch::channel(false);
                let task = forward_shutdown(daemon_rx, local_rx, capture);
                let stopped = tokio::time::timeout(
                    Duration::from_millis(100),
                    capture_rx.wait_for(|stop| *stop),
                )
                .await;
                task.abort();
                assert!(
                    matches!(stopped, Ok(Ok(_))),
                    "T450: already-requested stop was missed"
                );
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn t450_false_update_keeps_capture_alive_until_true_or_channel_close() {
        for close in [false, true] {
            let (daemon, daemon_rx) = watch::channel(false);
            let (_local, local_rx) = watch::channel(false);
            let (capture, mut capture_rx) = watch::channel(false);
            let task = forward_shutdown(daemon_rx, local_rx, capture);
            daemon.send(false).unwrap();
            tokio::task::yield_now().await;
            assert!(
                !*capture_rx.borrow(),
                "T450: false is not a shutdown request"
            );
            if !close {
                daemon.send(true).unwrap();
            }
            drop(daemon);
            let stopped = tokio::time::timeout(
                Duration::from_millis(100),
                capture_rx.wait_for(|stop| *stop),
            )
            .await;
            task.abort();
            assert!(
                matches!(stopped, Ok(Ok(_))),
                "T450: stop/closure was missed"
            );
        }
    }

    fn spec(ports: (u16, u16)) -> Spec {
        Spec {
            capture: capture::CaptureConfig {
                helper_path: "/nonexistent-t368-helper".into(),
                ..Default::default()
            },
            ports,
            token: None,
            devices: blent_config::InputDevices::NONE,
        }
    }

    #[tokio::test]
    async fn t281_coalesced_detach_attach_cannot_reuse_previous_geometry() {
        let (mode, mode_rx) = watch::channel(false);
        let prepared = spec((0, 0)).prepare(mode).unwrap();
        let tablet = prepared.tablet;
        let settings = prepared.settings;
        let (gate, active) = watch::channel(false);
        let task = spawn_display_gate(gate, tablet.subscribe(), mode_rx);
        let _ = tablet.send(true);
        settings.send_modify(|s| s.geometry_ready = true);
        tokio::task::yield_now().await;
        assert!(*active.borrow());
        // Both notifications arrive before the consumer gets scheduled.
        let _ = tablet.send(false);
        let _ = tablet.send(true);
        tokio::task::yield_now().await;
        assert!(
            !settings.borrow().geometry_ready,
            "T281: a replacement must negotiate fresh geometry even when presence coalesces"
        );
        task.abort();
    }

    #[tokio::test]
    async fn t281_current_metadata_survives_delayed_gate_and_transport_migration() {
        let (mode, mode_rx) = watch::channel(false);
        let prepared = spec((0, 0)).prepare(mode).unwrap();
        let tablet = prepared.tablet;
        let settings = prepared.settings;
        let (gate, active) = watch::channel(false);
        let task = spawn_display_gate(gate, tablet.subscribe(), mode_rx);
        tablet.begin(Some("tablet-a".into()));
        let previous = tablet.lease();
        assert!(previous.apply(|| settings.send_modify(|s| s.geometry_ready = true)));
        tablet.send(true).unwrap();
        tokio::task::yield_now().await;
        // Replace without yielding; old authenticated metadata is rejected.
        tablet.begin(Some("tablet-b".into()));
        assert!(!settings.borrow().geometry_ready);
        assert!(!previous.apply(|| settings.send_modify(|s| s.geometry_ready = true)));
        let current = tablet.lease();
        current.apply(|| {
            settings.send_modify(|s| {
                s.geometry.width = 1280;
                s.geometry.height = 800;
                s.geometry.width_mm = 240;
                s.geometry.height_mm = 150;
                s.geometry_ready = true;
            })
        });
        tablet.send(true).unwrap();
        tokio::task::yield_now().await;
        assert!(*active.borrow());
        assert!(
            settings.borrow().geometry_ready,
            "T281: gate cleared current metadata"
        );
        assert_eq!(
            (
                settings.borrow().geometry.width,
                settings.borrow().geometry.height
            ),
            (1280, 800)
        );
        assert_eq!(
            (
                settings.borrow().geometry.width_mm,
                settings.borrow().geometry.height_mm
            ),
            (240, 150)
        );
        // Same physical tablet, new transport: preserve geometry but retire its
        // previous connection. Explicit absence requires a fresh negotiation.
        tablet.begin(Some("tablet-b".into()));
        assert!(settings.borrow().geometry_ready);
        assert!(!current.apply(|| panic!("T281: old transport lease survived")));
        tablet.send(false).unwrap();
        tablet.begin(Some("tablet-b".into()));
        assert!(!settings.borrow().geometry_ready);
        task.abort();
    }

    #[tokio::test]
    async fn t368_second_bind_failure_releases_first_listener() {
        let video = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let input = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let ports = (
            video.local_addr().unwrap().port(),
            input.local_addr().unwrap().port(),
        );
        drop(video);
        let (mode, _) = watch::channel(false);
        let (_shutdown, shutdown_rx) = watch::channel(false);
        assert!(spec(ports)
            .prepare(mode)
            .unwrap()
            .start(shutdown_rx)
            .await
            .is_err());
        tokio::net::TcpListener::bind(("127.0.0.1", ports.0))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn t368_runtime_owns_listeners_and_queued_initial_settings() {
        let video = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let input = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let ports = (
            video.local_addr().unwrap().port(),
            input.local_addr().unwrap().port(),
        );
        drop((video, input));
        let (mode, _) = watch::channel(false);
        let (_shutdown, shutdown_rx) = watch::channel(false);
        let prepared = spec(ports).prepare(mode).unwrap();
        let mut settings = prepared.settings.borrow().clone();
        settings.geometry.fps = 30;
        prepared.settings.send(settings).unwrap();
        assert!(prepared.settings_rx.has_changed().unwrap());
        let runtime = prepared.start(shutdown_rx).await.unwrap();
        assert!(tokio::net::TcpListener::bind(("127.0.0.1", ports.0))
            .await
            .is_err());
        runtime.stop().await;
        tokio::net::TcpListener::bind(("127.0.0.1", ports.0))
            .await
            .unwrap();
        tokio::net::TcpListener::bind(("127.0.0.1", ports.1))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn t1050_original_quiescence_owner_is_bound_before_startup_and_reaches_runtime() {
        let (mode, _) = watch::channel(false);
        let (_stop, stopped) = watch::channel(false);
        let prepared = spec((0, 0)).prepare(mode).unwrap();
        let control = prepared.quiescence.as_ref().unwrap().clone();
        let fence = control.pause();
        assert!(
            !fence.complete(),
            "T1050 unpublished startup was declared quiescent"
        );
        let runtime = prepared.start(stopped).await.unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            while !fence.complete() {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .unwrap();
        assert!(runtime.quiescence.as_ref().unwrap().resume(&fence));
        runtime.stop().await;
        assert!(!fence.complete());
        assert!(!control.resume(&fence));
    }
}

#[cfg(test)]
mod credential_tests;

#[cfg(test)]
#[tokio::test]
async fn t497_server_task_errors_keep_the_service_name_and_do_not_escape() {
    const TEST: &str = "session::t497_server_task_errors_keep_the_service_name_and_do_not_escape";
    if std::env::var_os("BLENT_T497_SERVER_REPORT").is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", TEST, "--nocapture"])
            .env("BLENT_T497_SERVER_REPORT", "1")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    crate::test_logging::enable();
    spawn_server("Successful", async { Ok(()) })
        .await
        .unwrap()
        .unwrap();
    assert!(!crate::test_logging::text().contains("Successful server failed"));
    for name in ["Stream", "Input"] {
        let result = spawn_server(name, async { anyhow::bail!("fixture failure") })
            .await
            .unwrap();
        assert_eq!(
            result.unwrap_err().to_string(),
            "fixture failure",
            "T820: worker outcome was erased"
        );
        assert!(
            crate::test_logging::text().contains(&format!("{name} server failed: fixture failure"))
        );
    }
}
