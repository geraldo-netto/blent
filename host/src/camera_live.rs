//! One bounded latest-value mailbox per original camera session. Old sessions
//! retain their own settings; no revision can address a replacement or borrow a frame.
use anyhow::{ensure, Result};
use blent_config::camera::{
    adjustments::{Image, Status},
    tuning::{
        balance::{Adjustment, Feedback},
        Capabilities, Command, Encoding, Sensor,
    },
    CameraProfile, ImageMode,
};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub(crate) struct Session {
    pub profile: CameraProfile,
    state: Mutex<State>,
    started: Instant,
    decoder: Mutex<Option<Arc<blent_config::camera::decoding::Choice>>>,
}
/// Holds the active peer slot until frame/transport work has stopped or been dropped.
pub(crate) struct Peer(Arc<Session>);

impl Peer {
    pub fn log_start(&self, encoder: &str, initial_kbps: u16) {
        let state = self.0.state.lock().unwrap();
        let geometry = state.geometry.expect("admitted camera peer");
        let (width, height) = geometry.capture;
        let (out_width, out_height) = geometry.output;
        let session = state.peer_id;
        let profile = &self.0.profile;
        let encoding = &state.encoding;
        tracing::info!("Camera session {session} lens={:?} capture={width}x{height} output={out_width}x{out_height} requested_fps={} agreed_fps={} encoder={encoder} initial_kbps={initial_kbps} ceiling_kbps={} floor_kbps={} adaptive={} tuning={:?}",
            profile.lens, profile.fps, profile.offered_fps(), encoding.ceiling, encoding.floor, encoding.adaptive, state.mode);
    }
    pub fn session(&self) -> Arc<Session> {
        self.0.clone()
    }
}

impl Drop for Peer {
    fn drop(&mut self) {
        self.0.state.lock().unwrap().clear_peer();
    }
}

#[path = "camera_live/metrics.rs"]
pub(crate) mod metrics;
static NEXT_PEER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

struct State {
    peer_id: u64,
    metrics: Option<Arc<metrics::Metrics>>,
    reported_revision: Option<u64>,
    closed: bool,
    image: Image,
    mode: ImageMode,
    manual: Sensor,
    effective: Adjustment,
    feedback: Feedback,
    encoding: Encoding,
    capabilities: Option<Capabilities>,
    geometry: Option<blent_config::camera::geometry::Geometry>,
    received: u64,
    receipt_status: u8,
    revision: u64,
    applied: u64,
    restart: bool,
}
impl Session {
    /// T2809 decoder choice of this start, shared with its connections.
    pub fn set_decoder(&self, choice: Arc<blent_config::camera::decoding::Choice>) {
        *self.decoder.lock().unwrap() = Some(choice);
    }
    pub fn decoder(&self) -> Option<blent_config::camera::decoding::Selection> {
        Some(self.decoder.lock().unwrap().as_ref()?.status())
    }
    pub fn metrics(&self) -> Option<Arc<metrics::Metrics>> {
        self.state.lock().unwrap().metrics.clone()
    }
    pub fn new(profile: CameraProfile) -> Arc<Self> {
        Arc::new(Self {
            started: Instant::now(),
            decoder: Mutex::new(None),
            state: Mutex::new(State {
                peer_id: 0,
                metrics: None,
                reported_revision: None,
                closed: false,
                image: Image::from_profile(&profile),
                mode: profile.image_mode,
                manual: profile.sensor,
                effective: preset(profile.image_mode, profile.sensor, None).unwrap_or_default(),
                feedback: Feedback::default(),
                encoding: Encoding::from_profile(&profile),
                capabilities: None,
                geometry: None,
                received: 0,
                receipt_status: 0,
                revision: 1,
                applied: 0,
                restart: false,
            }),
            profile,
        })
    }
    pub fn update(&self, profile: &CameraProfile) -> Result<Status> {
        profile.validate()?;
        let mut state = self.state.lock().unwrap();
        ensure!(!state.closed, "Camera session is stopping or stopped");
        // A different selected tablet must never alter the original tablet.
        ensure!(
            profile.target()? == self.profile.target()?,
            "Stop camera before changing tablet"
        );
        let requested = preset(profile.image_mode, profile.sensor, state.capabilities);
        let unsupported = requested.as_ref().err().map(ToString::to_string);
        if requested.is_ok() || state.mode != profile.image_mode {
            state.update(profile, requested.unwrap_or_default())?;
        }
        state.restart = restart_required(&self.profile, profile);
        let mut status = state.status();
        if unsupported.is_some() {
            status.error = unsupported;
        }
        Ok(status)
    }
    pub fn begin_peer(
        self: &Arc<Self>,
        capabilities: Capabilities,
        geometry: blent_config::camera::geometry::Geometry,
    ) -> Result<Peer> {
        let mut state = self.state.lock().unwrap();
        ensure!(!state.closed, "Camera session is stopping or stopped");
        ensure!(
            state.geometry.is_none(),
            "Camera peer still owns its connection"
        );
        ensure!(
            (u32::from(geometry.output.0), u32::from(geometry.output.1))
                == (self.profile.width, self.profile.height),
            "tablet encoded dimensions differ from the camera invitation"
        );
        // Preserve the requested preset across lenses. Rebind the effective
        // controls before committing the new peer or accepting its receipts.
        let effective = preset(state.mode, state.manual, Some(capabilities)).unwrap_or_default();
        if state.effective != effective {
            state.advance()?;
            state.effective = effective;
        }
        state.capabilities = Some(capabilities);
        state.geometry = Some(geometry);
        state.metrics = Some(Arc::default());
        state.peer_id = NEXT_PEER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Ok(Peer(self.clone()))
    }
    pub(crate) fn advice_limits(&self) -> CameraProfile {
        let state = self.state.lock().unwrap();
        let mut profile = self.profile.clone();
        profile.image_mode = state.mode;
        state.encoding.write_profile(&mut profile);
        profile
    }

    pub fn observe_frame(&self, frame: &[u8]) -> Result<(u64, Image)> {
        self.observe_at(self.started.elapsed(), frame)
    }
    fn observe_at(&self, now: Duration, frame: &[u8]) -> Result<(u64, Image)> {
        let mut state = self.state.lock().unwrap();
        ensure!(!state.closed, "Camera session is stopping or stopped");
        state.observe(now, frame, &self.profile)?;
        Ok((state.revision, state.image))
    }
    pub fn command(&self) -> Result<Command> {
        let mut state = self.state.lock().unwrap();
        ensure!(!state.closed, "Camera session is stopping or stopped");
        let command = Command {
            revision: state.revision,
            sensor: state.effective.sensor,
            detail: state.effective.detail,
            face_priority: state.mode == ImageMode::Auto
                && state.capabilities.is_some_and(|caps| caps.face_priority),
            encoding: state.encoding,
        };
        if state.reported_revision != Some(command.revision) {
            tracing::info!("Camera session {} tuning command revision={} mode={:?} sensor={:?} detail={:?} face_priority={} encoding={:?}",
                state.peer_id, command.revision, state.mode, command.sensor, command.detail, command.face_priority, command.encoding);
            state.reported_revision = Some(command.revision);
        }
        Ok(command)
    }
    pub fn receipt(&self, revision: u64, status: u8) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        ensure!(status <= 2, "Invalid camera control receipt");
        ensure!(
            revision <= state.revision,
            "Unknown camera control revision"
        );
        ensure!(
            revision >= state.received,
            "Camera control receipt moved backwards"
        );
        ensure!(
            revision != 0 || status == 0,
            "Unaddressed camera control error"
        );
        if (state.received, state.receipt_status) != (revision, status) {
            tracing::info!(
                "Camera session {} tuning receipt revision={} status={}",
                state.peer_id,
                revision,
                status
            );
        }
        state.received = revision;
        state.receipt_status = status;
        Ok(())
    }
    #[cfg(test)]
    pub fn snapshot(&self) -> (u64, Image) {
        let state = self.state.lock().unwrap();
        (state.revision, state.image)
    }
    pub fn applied(&self, revision: u64) {
        let mut state = self.state.lock().unwrap();
        if revision <= state.revision {
            state.applied = state.applied.max(revision);
        }
    }
    #[cfg(test)]
    pub fn status(&self) -> Status {
        self.state.lock().unwrap().status()
    }
    pub fn close(&self) {
        self.state.lock().unwrap().closed = true;
    }
}
fn preset(
    mode: ImageMode,
    sensor: Sensor,
    capabilities: Option<Capabilities>,
) -> Result<Adjustment> {
    if mode == ImageMode::Auto {
        return Ok(Adjustment::default());
    }
    if let Some(caps) = capabilities {
        caps.accepts(sensor)?;
    }
    Ok(Adjustment {
        sensor,
        ..Adjustment::default()
    })
}

fn restart_required(original: &CameraProfile, requested: &CameraProfile) -> bool {
    let mut baseline = original.clone();
    // The host attaches the calibration ceiling; the desktop request never carries it.
    baseline.rate_ceiling = requested.rate_ceiling;
    baseline.calibrate = requested.calibrate;
    Image::from_profile(requested).write_profile(&mut baseline);
    baseline.sensor = requested.sensor;
    baseline.image_mode = requested.image_mode;
    Encoding::from_profile(requested).write_profile(&mut baseline);
    baseline != *requested
}

impl State {
    fn clear_peer(&mut self) {
        self.metrics = None;
        self.reported_revision = None;
        self.capabilities = None;
        self.geometry = None;
        self.received = 0;
        self.receipt_status = 0;
        self.applied = 0;
        self.feedback = Feedback::default();
    }

    fn advance(&mut self) -> Result<()> {
        ensure!(
            self.revision < i64::MAX as u64,
            "Camera update revisions exhausted"
        );
        self.revision += 1;
        Ok(())
    }
    fn update(&mut self, profile: &CameraProfile, preset: Adjustment) -> Result<()> {
        let image = Image::from_profile(profile);
        let encoding = Encoding::from_profile(profile);
        if (image, encoding, profile.image_mode, profile.sensor)
            == (self.image, self.encoding, self.mode, self.manual)
        {
            return Ok(());
        }
        self.advance()?;
        if self.mode != profile.image_mode {
            self.feedback = Feedback::default();
        }
        if self.mode != profile.image_mode || profile.image_mode == ImageMode::Manual {
            self.effective = preset;
        }
        self.mode = profile.image_mode;
        self.manual = profile.sensor;
        self.image = image;
        self.encoding = encoding;
        Ok(())
    }
    fn observe(&mut self, now: Duration, frame: &[u8], profile: &CameraProfile) -> Result<()> {
        if self.mode != ImageMode::Auto
            || self.received != self.revision
            || self.receipt_status != 0
        {
            return Ok(());
        }
        if let Some(caps) = self.capabilities {
            let next = self
                .feedback
                .observe(now, frame, profile, caps, self.effective)?;
            if next != self.effective {
                self.advance()?;
                self.effective = next;
            }
        }
        Ok(())
    }
    fn error(&self) -> Option<String> {
        if let Err(error) = preset(self.mode, self.manual, self.capabilities) {
            return Some(error.to_string());
        }
        if self.received != self.revision {
            return None;
        }
        match self.receipt_status {
            1 => Some("Camera rejected an unsupported adjustment".into()),
            2 => Some("Camera could not apply all adjustments; restart camera to retry".into()),
            _ => None,
        }
    }
    fn status(&self) -> Status {
        Status {
            pending: self.applied != self.revision
                || (self.capabilities.is_some() && self.received != self.revision),
            restart_required: self.restart,
            error: self.error(),
            capabilities: self.capabilities,
            geometry: self.geometry,
        }
    }
}
#[cfg(test)]
#[path = "camera_live/tests.rs"]
pub(crate) mod tests;
