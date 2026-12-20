//! Capture supervision: settings, startup cancellation, retry and teardown ordering.
#[cfg(not(feature = "inproc-encoder"))]
mod cli_encoder;
mod config;
mod device_selection;
pub(crate) mod discovery;
pub(crate) use device_selection::{initial_encoder, select_gpu};
mod activity;
mod display_pause;
mod encoding;
mod fifo;
mod helper;
#[cfg(not(feature = "inproc-encoder"))]
mod idle;
mod placement;
#[cfg(not(feature = "inproc-encoder"))]
pub(crate) mod probe;
mod quiescence;
mod supervision;
#[cfg(not(feature = "inproc-encoder"))]
use blent::probe_format;
#[cfg(not(feature = "inproc-encoder"))]
mod probe_quality;
mod process;

use crate::media::CodecConfig;
#[cfg(test)]
use crate::media::VideoPacket;
use crate::media::{EncoderSettings, StreamKey};
#[cfg(all(test, not(feature = "inproc-encoder")))]
use crate::media_storage::MediaBytes as Bytes;
use crate::runtime::fifo_path_for;
use anyhow::Result;
pub use config::CaptureConfig;
use encoding::{EncoderOutput, EncoderProcess};
use helper::{DetectedMode, HelperProcess};
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::watch;
use tracing::{error, info, warn};
fn capture_backoff() -> blent_config::backoff::Backoff {
    use std::time::Duration;
    blent_config::backoff::Backoff::new(Duration::from_secs(2), Duration::from_secs(30)).unwrap()
}

pub struct CaptureManager {
    // Read-only source view; display policy consumption is T1015.
    activity: Option<watch::Receiver<blent_config::host_activity::Publication>>,
    display_work: Option<Arc<blent::display_work::View>>,
    profile: Option<Arc<dyn blent::capture_contract::ProfileSource>>,
    quiescence: Option<blent::display_quiescence::Participant>,
    config: CaptureConfig,
    layout: Option<Arc<crate::layout_session::Session>>,
    helper: HelperProcess,
    encoder: EncoderProcess,
    codec_config: CodecConfig,
    latency: crate::latency::LatencyTracker,
    idr_wanted: Arc<crate::media::KeyframeRequests>,
}
impl CaptureManager {
    pub fn new(config: CaptureConfig) -> Self {
        Self {
            activity: None,
            display_work: None,
            profile: None,
            quiescence: None,
            config,
            layout: None,
            helper: HelperProcess::new(),
            encoder: EncoderProcess::default(),
            codec_config: CodecConfig::default(),
            latency: crate::latency::LatencyTracker::new(),
            idr_wanted: Default::default(),
        }
    }
    pub(crate) fn bind_activity(
        &mut self,
        activity: Option<watch::Receiver<blent_config::host_activity::Publication>>,
    ) {
        self.activity = activity;
    }
    pub(crate) fn bind_display_work(&mut self, work: Arc<blent::display_work::View>) {
        self.display_work = Some(work);
    }
    pub(crate) fn bind_profile(
        &mut self,
        profile: Arc<dyn blent::capture_contract::ProfileSource>,
    ) {
        self.profile = Some(profile);
    }
    pub(crate) fn bind_quiescence(&mut self, participant: blent::display_quiescence::Participant) {
        self.quiescence = Some(participant);
    }
    /// The session construction adapter binds its original recorder before the
    /// fresh manager can expose native work. Both owners share that same scope.
    pub(crate) fn bind_retirement(
        &mut self,
        retirement: Arc<dyn blent::capture_contract::NativeRetirement>,
    ) {
        self.helper.retirement = Some(retirement.clone());
        self.encoder.retirement = Some(retirement);
    }
    async fn start_helper(&mut self) -> Result<()> {
        if self.display_work.is_some() {
            self.helper.enable_activity();
        }
        self.helper.start(&self.config).await
    }
    fn active_mode(&self) -> (u32, u32) {
        self.helper.active_mode(&self.config)
    }
    async fn start_session_encoder(&mut self) -> Result<(u32, u32)> {
        self.encoder.ensure_retired()?;
        self.helper.recover_fifo()?;
        let mode = self.active_mode();
        let scope = self.encoder.begin_generation()?;
        let result = self.encoder.start(&self.config, mode, scope).await;
        if let Some(child) = self.encoder.child.as_mut() {
            child.keep_alive(self.helper.fifo.clone());
        }
        result
    }
    /// Active helper assignment. Withdrawn on retirement, even if the next helper prefers the same card.
    pub fn card_rx(&self) -> watch::Receiver<Option<u32>> {
        self.helper.card_tx.subscribe()
    }

    /// Shared with the input server, which receives the tablet's render
    /// acknowledgements and closes the measurement loop.
    pub fn latency_tracker(&self) -> crate::latency::LatencyTracker {
        self.latency.clone()
    }

    /// Shared with the stream server so a connecting client can ask for a
    /// keyframe rather than waiting for one.
    #[cfg_attr(not(feature = "inproc-encoder"), allow(dead_code))]
    pub fn keyframe_requests(&self) -> Arc<crate::media::KeyframeRequests> {
        self.idr_wanted.clone()
    }

    pub fn codec_config(&self) -> CodecConfig {
        self.codec_config.clone()
    }

    async fn while_active<T>(
        display: &mut watch::Receiver<bool>,
        shutdown: &mut watch::Receiver<bool>,
        operation: impl std::future::Future<Output = T>,
    ) -> Option<T> {
        tokio::pin!(operation);
        loop {
            if !*display.borrow()
                || *shutdown.borrow()
                || display.has_changed().is_err()
                || shutdown.has_changed().is_err()
            {
                return None;
            }
            tokio::select! {
                biased;
                _ = shutdown.changed() => {},
                _ = display.changed() => {},
                result = &mut operation => return Some(result),
            }
        }
    }

    async fn while_settings_current<T>(
        settings: &mut watch::Receiver<EncoderSettings>,
        display: &mut watch::Receiver<bool>,
        shutdown: &mut watch::Receiver<bool>,
        operation: impl std::future::Future<Output = T>,
        helper_only: bool,
    ) -> Option<T> {
        let initial = settings.borrow().clone();
        let mut updated = false;
        tokio::pin!(operation);
        loop {
            tokio::select! {
                biased;
                changed = settings.changed() => {
                    if changed.is_err() { return None; }
                    updated = true;
                    let current = settings.borrow();
                    let different = if helper_only {
                        current.geometry != initial.geometry || !current.geometry_ready
                    } else {
                        !current.same_stream(&initial)
                    };
                    if different { return None; }
                }
                result = Self::while_active(display, shutdown, &mut operation) => {
                    if updated { settings.mark_changed(); }
                    return result;
                },
            }
        }
    }

    pub async fn stream_frames(
        &mut self,
        tx: blent::capture_contract::VideoOutput,
        settings_rx: watch::Receiver<EncoderSettings>,
        display_rx: watch::Receiver<bool>,
        shutdown_rx: watch::Receiver<bool>,
    ) -> Result<()> {
        let mut run = CaptureRun {
            settings_rx,
            display_rx,
            shutdown_rx,
            mode_rx: self.helper.mode_rx.clone(),
            stream_rx: self.helper.stream_rx.clone(),
            fifo_reset_rx: self.helper.fifo_reset_rx.clone(),
            retry: capture_backoff(),
            explained_evdi: false,
            pipeline_started_at: Instant::now(),
            encoder_mode: None,
        };
        self.follow_capture(&tx, &mut run).await
    }

    fn projected_stream<'a>(&self, settings: &'a EncoderSettings) -> StreamKey<'a> {
        let encoder = self.config.gpu_policy.encoder(settings.effective_encoder());
        settings.stream_key_for_encoder(encoder)
    }

    fn helper_settings_changed(&self, stream: &StreamKey<'_>) -> bool {
        stream.geometry != self.config.geometry
            || self.config.shared_raw() != self.config.shared_raw_for(stream.encoder)
    }

    fn stream_settings_changed(&self, settings: &EncoderSettings) -> bool {
        let stream = self.projected_stream(settings);
        let changed = stream != self.config.stream_key() || self.helper_settings_changed(&stream);
        let Some(evidence) = self.latency.encoder_evidence() else {
            return changed;
        };
        if !changed {
            if let Some(selected) = settings
                .selection
                .as_ref()
                .filter(|s| settings.selection_matches(&s.key))
            {
                evidence.remember_avc(selected);
            }
            return false;
        }
        !self.awaiting_avc_report(settings, &evidence)
    }

    fn awaiting_avc_report(
        &self,
        settings: &EncoderSettings,
        evidence: &crate::latency::EncoderEvidence,
    ) -> bool {
        settings.encoder == "auto"
            && settings.geometry_ready
            && settings.selection.is_none()
            && settings.geometry == self.config.geometry
            && self.config.encoder == evidence.name
            && self.config.decoder == evidence.decoder
            && evidence.retry_avc(settings)
    }

    async fn apply_stream_settings(&mut self, run: &mut CaptureRun) {
        let settings = run.settings_rx.borrow_and_update().clone();
        let projection = self.projected_stream(&settings);
        // Geometry and raw transport are selected when the helper starts.
        let needs_helper_restart =
            self.helper_settings_changed(&projection) && self.helper.is_running();
        if needs_helper_restart {
            // fps is baked into the helper's pacing, and the
            // resolution into the EDID — restart with a fresh EDID
            info!(
                shared_memory = self.config.shared_raw_for(projection.encoder),
                "Capture helper configuration change: {}x{}@{} → {}x{}@{}",
                self.config.geometry.width,
                self.config.geometry.height,
                self.config.geometry.fps,
                projection.geometry.width,
                projection.geometry.height,
                projection.geometry.fps
            );
            self.helper.terminate().await;
            // Give the compositor a moment to process the unplug
            Self::while_active(
                &mut run.display_rx,
                &mut run.shutdown_rx,
                tokio::time::sleep(std::time::Duration::from_millis(500)),
            )
            .await;
        }
        self.config.apply_stream_key(&projection);
    }

    /// Keep the virtual monitor disconnected until a tablet uses it as a screen.
    async fn idle_until_screen_change(
        &mut self,
        run: &mut CaptureRun,
        notice: blent::capture_contract::Signal<'static>,
    ) -> Result<bool> {
        if self.helper.is_running() {
            info!("No tablet is a screen — disconnecting the virtual display");
            self.helper.terminate().await;
        }
        self.encoder.stop();
        run.encoder_mode = None;
        self.pause_requested(&run.shutdown_rx).await?;
        tokio::select! {
            _ = notice => {}
            _ = run.display_rx.changed() => {}
            _ = run.settings_rx.changed() => {}
            _ = run.shutdown_rx.changed() => {
                self.shutdown().await;
                return Ok(true);
            }
        }
        Ok(false)
    }

    async fn ensure_capture_helper(&mut self, run: &mut CaptureRun) -> bool {
        if self.helper.is_running() {
            return true;
        }
        let Some(result) = Self::while_settings_current(
            &mut run.settings_rx,
            &mut run.display_rx,
            &mut run.shutdown_rx,
            self.start_helper(),
            true,
        )
        .await
        else {
            return false;
        };
        if let Err(e) = result {
            error!(
                "Failed to start helper: {}. Retrying in {}ms...",
                e,
                run.retry.current().as_millis()
            );
            // Say why, once, instead of repeating an opaque line
            // forever. Retrying is right for a transient failure and
            // useless for a permissions problem, and the two look
            // identical from here without asking.
            run.explain_evdi_failure();
            run.back_off().await;
            return false;
        }
        run.explained_evdi = false;
        run.pipeline_started_at = Instant::now();
        true
    }

    async fn prepare_capture_pipeline(&mut self, run: &mut CaptureRun) -> bool {
        if !self.ensure_capture_helper(run).await || run.settings_rx.has_changed().unwrap_or(true) {
            return false;
        }
        if !self.ensure_layout(run).await {
            return false;
        }
        if !self.ensure_session_encoder(run).await {
            return false;
        }
        self.resume_capture(run).await
    }

    async fn ensure_layout(&mut self, run: &mut CaptureRun) -> bool {
        if self.layout.as_ref().is_some_and(|s| s.current()) {
            return true;
        }
        self.layout = None;
        // Enable the display via kscreen-doctor so KWin actively renders
        // to it (which is what makes evdi_grab_pixels produce anything).
        //
        // Only while a tablet is attached and being used as a screen:
        // enabling it unconditionally puts a monitor on the desktop that
        // nobody can see, and KDE may move windows onto it. The outer
        // supervisor admits preparation only for current display demand.
        if Self::while_settings_current(
            &mut run.settings_rx,
            &mut run.display_rx,
            &mut run.shutdown_rx,
            placement::enable_evdi_display(self.helper.card, self.config.position),
            false,
        )
        .await
        .is_none()
        {
            return false;
        }

        // Wait (briefly) for the helper to report the mode the compositor
        // settled on before configuring ffmpeg's frame size. Guessing here
        // and getting it wrong yields a skewed picture for the whole
        // session, so a short wait is cheap insurance.
        //
        // Skipped when nothing is using the virtual output: it is
        // disabled then, so no mode is ever reported and the wait would
        // just add three seconds and a warning to every daemon start.
        if Self::while_settings_current(
            &mut run.settings_rx,
            &mut run.display_rx,
            &mut run.shutdown_rx,
            self.helper.wait_stream_size(&self.config),
            false,
        )
        .await
        .is_none()
        {
            return false;
        }
        run.mode_rx.borrow_and_update();
        run.stream_rx.borrow_and_update();
        self.layout = self.profile.as_deref().and_then(|source| {
            crate::layout_session::Session::publish(
                self.config.instance,
                source,
                self.card_rx(),
                &run.display_rx,
                &run.shutdown_rx,
            )
        });
        true
    }

    async fn ensure_session_encoder(&mut self, run: &mut CaptureRun) -> bool {
        if self.encoder.is_running() {
            return true;
        }
        let Some(result) = Self::while_settings_current(
            &mut run.settings_rx,
            &mut run.display_rx,
            &mut run.shutdown_rx,
            self.start_session_encoder(),
            false,
        )
        .await
        else {
            return false;
        };
        match result {
            Ok(mode) => run.encoder_mode = Some(mode),
            Err(e) => {
                error!(
                    "Failed to start encoder: {}. Retrying in {}ms...",
                    e,
                    run.retry.current().as_millis()
                );
                run.back_off().await;
                return false;
            }
        }
        true
    }

    fn encoder_geometry_changed(&self, previous: Option<(u32, u32)>, source: &str) -> bool {
        let now = self.active_mode();
        if Some(now) == previous {
            // Repeated mode notifications retain the original reader and helper.
            return false;
        }
        info!(
            "{} changed to {}x{} — restarting encoder to match",
            source, now.0, now.1
        );
        true
    }

    async fn run_encoder_session(
        &mut self,
        tx: &blent::capture_contract::VideoOutput,
        run: &mut CaptureRun,
    ) -> Result<SessionChanges> {
        let output = EncoderOutput {
            #[cfg(feature = "inproc-encoder")]
            fifo: self.helper.fifo.clone(),
            #[cfg(feature = "inproc-encoder")]
            raw_socket: self.helper.raw_socket.clone(),
            tx: tx.clone(),
            codec_config: self.codec_config.clone(),
            latency: self.latency.clone(),
            idr_wanted: self.idr_wanted.clone(),
        };
        let mut encode_task = self
            .encoder
            .spawn_session(&self.config, run.encoder_mode, output)
            .await?;

        let _cursor = self
            .encoder
            .display_cursor(self.helper.card, self.config.cursor_scope);
        let mut settings_changed = false;
        let mut fifo_reset = false;
        // Distinct from `settings_changed`: the mode moved under us, so the
        // encoder must be rebuilt but the helper and the virtual display
        // are fine and must not be torn down.
        let mut mode_changed = false;
        // Display loss and shutdown revoke the enclosing attempt's authority.
        // The supervisor retires the original helper, which disconnects EVDI.

        // Events that need no restart at all send us back here without
        // rebuilding the encoder, which now owns the stream and must not be
        // torn down for something spurious.
        'session: loop {
            let mut resume_same_encoder = false;
            tokio::select! {
                status = self.helper.wait() => {
                    warn!("Capture helper exited: {:?}. Restarting...", status);
                }
                _ = encode_task.join() => {}
                _ = run.fifo_reset_rx.changed() => {
                    if self.helper.fifo_reset_pending(self.config.instance)? {
                        warn!("Partial capture frame — restarting reader on a fresh FIFO");
                        fifo_reset = true;
                    } else {
                        resume_same_encoder = true;
                    }
                }
                changed = run.settings_rx.changed() => {
                    settings_changed = changed.is_err() || self.stream_settings_changed(&run.settings_rx.borrow_and_update());
                    resume_same_encoder = !settings_changed;
                }
                _ = run.stream_rx.changed() => {
                    mode_changed = self.encoder_geometry_changed(run.encoder_mode, "Stream size");
                    resume_same_encoder = !mode_changed;
                }
                _ = run.mode_rx.changed() => {
                    mode_changed = self.encoder_geometry_changed(run.encoder_mode, "Virtual output");
                    resume_same_encoder = !mode_changed;
                }

            }

            if resume_same_encoder {
                // Nothing about the encoder changed, so it keeps running and we
                // simply go back to waiting on it. The task owns the stream, so
                // it must not be torn down and rebuilt for a spurious event.
                continue 'session;
            }

            // Retire the reader before the supervisor rebuilds the pipeline.
            self.finish_session_reader(&mut encode_task).await?;
            break;
        }

        Ok(SessionChanges {
            settings_changed,
            mode_changed,
            fifo_reset,
        })
    }

    async fn finish_session_reader(&mut self, reader: &mut encoding::EncoderTask) -> Result<()> {
        reader.finish_session().await?;
        Ok(())
    }

    async fn finish_encoder_session(
        &mut self,
        changes: SessionChanges,
        run: &mut CaptureRun,
    ) -> Result<()> {
        // Clean up and retry. On a settings or mode change, keep the helper
        // alive (an fps/resolution change is handled at the top of the loop)
        // so the virtual display doesn't flicker off.
        if !changes.keep_helper() {
            self.helper.terminate().await;
        }
        // Every replacement reader needs a whole-frame boundary, even when
        // the writer has not yet reported a partial write. Reap before rotation.
        self.encoder.shutdown().await;
        self.encoder.ensure_retired()?;
        process::ensure_retired(&self.helper.pending)?;
        if changes.keep_helper() && self.display_work.is_none() {
            self.helper.rotate_fifo()?;
        }
        run.encoder_mode = None;
        // Reset codec config so it gets re-extracted on restart
        self.codec_config.publish(None);
        Ok(())
    }

    pub fn stop(&mut self) {
        self.helper.stop();
        self.encoder.stop();
    }

    /// Stop the pipeline within bounded grace/reap budgets.
    ///
    /// The synchronous [`stop`] only *sends* signals, so the daemon could exit
    /// while ffmpeg was still holding the capture FIFO. That window collides
    /// with an immediate restart. Unconfirmed children retain their FIFO leases
    /// and completion tickets; replacement must check those tickets.
    pub async fn shutdown(&mut self) {
        self.helper.abort_stdout();
        self.encoder.shutdown().await;
        self.helper.terminate().await;
        self.helper.fifo.take();
    }
}

/// Watches and retry state for one capture pipeline.
struct CaptureRun {
    settings_rx: watch::Receiver<EncoderSettings>,
    display_rx: watch::Receiver<bool>,
    shutdown_rx: watch::Receiver<bool>,
    mode_rx: watch::Receiver<Option<DetectedMode>>,
    stream_rx: watch::Receiver<Option<(u32, u32)>>,
    fifo_reset_rx: watch::Receiver<Option<fifo::Identity>>,
    retry: blent_config::backoff::Backoff,
    explained_evdi: bool,
    pipeline_started_at: Instant,
    encoder_mode: Option<(u32, u32)>,
}

impl CaptureRun {
    fn stopped(&self) -> bool {
        *self.shutdown_rx.borrow()
            || self.shutdown_rx.has_changed().is_err()
            || self.display_rx.has_changed().is_err()
            || self.settings_rx.has_changed().is_err()
    }

    async fn pause(&mut self, delay: std::time::Duration) {
        CaptureManager::while_active(
            &mut self.display_rx,
            &mut self.shutdown_rx,
            tokio::time::sleep(delay),
        )
        .await;
    }

    async fn back_off(&mut self) {
        self.pause(self.retry.current()).await;
        self.retry.advance();
    }

    fn explain_evdi_failure(&mut self) {
        self.explain_evdi_failure_with(helper::evdi_setup_problem);
    }

    fn explain_evdi_failure_with(&mut self, inspect: impl FnOnce() -> Option<String>) {
        if !self.explained_evdi {
            if let Some(reason) = inspect() {
                self.explained_evdi = true;
                error!("{}", reason);
            }
        }
    }

    fn reset_backoff_if_stable(&mut self) {
        if self.pipeline_started_at.elapsed().as_secs() >= 30 {
            self.retry.reset();
        }
    }
}

#[derive(Clone, Copy)]
struct SessionChanges {
    settings_changed: bool,
    mode_changed: bool,
    fifo_reset: bool,
}
impl SessionChanges {
    fn keep_helper(self) -> bool {
        self.settings_changed || self.mode_changed || self.fifo_reset
    }
    fn crashed(self) -> bool {
        !self.keep_helper()
    }
}

impl Drop for CaptureManager {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
#[path = "capture_card_tests.rs"]
mod card_allocation_tests;
#[cfg(all(test, feature = "inproc-encoder"))]
#[path = "capture/inproc_tests.rs"]
mod inproc_tests;
#[cfg(test)]
#[path = "capture/native_path_tests.rs"]
mod native_path_tests;
#[cfg(test)]
#[path = "capture/orphan_tests.rs"]
mod orphan_tests;
#[cfg(test)]
#[path = "capture/ownership_tests.rs"]
mod ownership_tests;
#[cfg(all(test, not(feature = "inproc-encoder")))]
#[path = "capture/tests.rs"]
mod tests;

#[cfg(all(test, not(feature = "inproc-encoder")))]
#[path = "capture/coverage_tests.rs"]
mod coverage_tests;

#[cfg(test)]
#[path = "capture/fifo_tests.rs"]
mod fifo_tests;

#[cfg(all(test, not(feature = "inproc-encoder")))]
#[path = "capture/closed_settings_tests.rs"]
mod closed_settings_tests;

#[cfg(test)]
#[path = "capture/raw_transport_tests.rs"]
mod raw_transport_tests;

#[cfg(test)]
mod activity_tests;
