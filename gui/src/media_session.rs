//! GUI control of one manually requested media resource. The backend owns
//! native work; this session retains the original start receipt and close fence.
use crate::media_owner::Owner;
use blent_config::{
    connection::media::Transports,
    media_start::Start,
    retirement::Fence,
    tablets::Identity,
    workspace::{project, Activity, Observation, ResourceView},
};

pub(super) trait Options: Clone {
    type Context;
    const TRANSPORT_UNAVAILABLE: &'static str;

    fn validate_request(&self, context: Self::Context) -> Result<(), String>;
    fn target(&self) -> Result<Option<Identity>, String>;
    fn set_target(&mut self, selected: &Identity);
}

pub(super) trait Native<O> {
    type Status: Clone;
    fn start_session(&self, options: O) -> Result<Start, String>;
    fn close_session(self: Box<Self>) -> Fence;
    fn native_status(&self) -> Self::Status;
    fn stopped_status() -> Self::Status;
    fn activity(status: &Self::Status) -> Activity;
}

pub(super) trait Medium {
    type Options: Options;
    type Backend: Native<Self::Options> + ?Sized;
    fn context(&self) -> <Self::Options as Options>::Context;
    fn transports(&self) -> Transports;
    fn clear(&mut self) {}
}

pub(super) struct Session<M: Medium> {
    pub(super) owner: Owner,
    pub(super) pending: Option<M::Options>,
    pub(super) backend: Option<Box<M::Backend>>,
    // Once the backend is consumed, keep only the last terminal UI detail.
    pub(super) terminal: Option<(Option<Identity>, <M::Backend as Native<M::Options>>::Status)>,
    pub(super) error: Option<String>,
    pub(super) error_target: Option<Identity>,
    pub(super) create: fn() -> Result<Box<M::Backend>, String>,
    pub(super) medium: M,
}

impl<M: Medium> Session<M> {
    pub(super) fn with_medium(medium: M, create: fn() -> Result<Box<M::Backend>, String>) -> Self {
        Self {
            owner: Owner::default(),
            pending: None,
            backend: None,
            terminal: None,
            error: None,
            error_target: None,
            create,
            medium,
        }
    }

    pub(super) fn is_sharing(&mut self) -> bool {
        self.pending.is_some() || self.observe().0.is_active()
    }

    pub(super) fn transports(&self) -> Transports {
        self.medium.transports()
    }

    fn validate_start(&self, options: &M::Options) -> Result<Option<Identity>, String> {
        if self.pending.is_some() {
            return Err("A replacement start is already waiting for cleanup.".into());
        }
        options.validate_request(self.medium.context())?;
        let target = options.target()?;
        if !self.transports().supports(&target) {
            return Err(M::Options::TRANSPORT_UNAVAILABLE.into());
        }
        Ok(target)
    }

    pub(super) fn start(&mut self, options: M::Options) -> Result<(), String> {
        let target = self.validate_start(&options)?;
        let backend = self.backend.as_deref();
        if self.owner.needs_release(&target, || observed(backend))
            || (self.terminal.is_some() && self.owner.retiring())
        {
            self.stop();
            self.pending = Some(options);
            return Ok(());
        }
        self.owner.prepare(&target)?;
        if self.backend.is_none() {
            self.backend = Some((self.create)()?);
        }
        let start = self.backend.as_ref().unwrap().start_session(options);
        if start.is_err() && !self.owner.admitted() {
            self.close_backend();
        }
        let start = start?;
        self.terminal = None;
        self.owner.admit(target, start);
        Ok(())
    }

    pub(super) fn stop(&mut self) {
        self.pending = None;
        self.terminal = None;
        self.close_backend();
    }

    fn close_backend(&mut self) {
        self.medium.clear();
        if let Some(backend) = self.backend.take() {
            self.owner.release(backend.close_session());
        }
    }

    pub(super) fn resume(&mut self) {
        if let Some(options) = self.owner.take_ready(&mut self.pending) {
            self.request_start(options);
        }
    }

    pub(super) fn maintain_start(&mut self, context: &eframe::egui::Context) {
        // Also poll hidden panels. A pending receipt masks stale terminal
        // samples, and the original close fence still gates reuse.
        if self.owner.admitted() && self.backend.is_some() {
            let (activity, status) = self.observe();
            if !activity.is_active() {
                let target = self.owner.target().cloned();
                self.close_backend();
                self.terminal = Some((target, status));
            }
        }
        self.resume();
        if self.pending.is_some() || self.owner.retiring() {
            context.request_repaint_after(std::time::Duration::from_millis(50));
        } else if self.backend.is_some() {
            context.request_repaint_after(std::time::Duration::from_millis(200));
        }
    }

    pub(super) fn start_for(&mut self, selected: &Identity, options: &M::Options) {
        let mut options = options.clone();
        options.set_target(selected);
        self.request_start(options);
    }

    pub(super) fn request_start(&mut self, options: M::Options) {
        let target = options.target().ok().flatten();
        self.error = self.start(options).err();
        self.error_target = self.error.as_ref().and(target);
    }

    pub(super) fn observe(&mut self) -> (Activity, <M::Backend as Native<M::Options>>::Status) {
        let mut status = M::Backend::stopped_status();
        let activity = self.owner.activity(|| {
            if let Some(backend) = &self.backend {
                status = backend.native_status();
            } else if let Some((_, terminal)) = &self.terminal {
                status.clone_from(terminal);
            }
            M::Backend::activity(&status)
        });
        (activity, status)
    }

    pub(super) fn view(&mut self, selected: &Identity) -> ResourceView {
        let activity = self.observe().0;
        let owner =
            (self.backend.is_some() || self.terminal.is_some() || activity == Activity::Stopping)
                .then_some(Observation {
                    target: self
                        .owner
                        .target()
                        .or_else(|| self.terminal.as_ref()?.0.as_ref()),
                    activity,
                });
        project(
            selected,
            crate::resource_workspace::supports(self.transports(), selected),
            owner,
        )
    }

    pub(super) fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub(super) fn error_for(&self, selected: &Identity) -> Option<&str> {
        self.error()
            .filter(|_| self.error_target.as_ref() == Some(selected))
    }

    pub(super) fn target(&self) -> Option<&Identity> {
        self.owner.target()
    }
}

fn observed<O, B: Native<O> + ?Sized>(backend: Option<&B>) -> Activity {
    backend.map_or(Activity::Off, |backend| {
        B::activity(&backend.native_status())
    })
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use blent::control_workers::WorkerPool;
    use blent_config::{
        audio::{AudioOptions, Direction},
        camera::{CameraProfile, CameraState},
    };

    fn wait_until(mut ready: impl FnMut() -> bool) {
        let start = std::time::Instant::now();
        while !ready() {
            assert!(start.elapsed() < std::time::Duration::from_secs(3));
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    #[test]
    fn t2289_failed_camera_frees_single_worker_for_audio_and_keeps_detail() {
        let workers = WorkerPool::new(1).unwrap();
        let camera =
            blent::camera_control::Controller::with_pool(workers.clone(), |_, _, _| async {
                Err(std::io::Error::other("camera unavailable").into())
            })
            .unwrap();
        let mut panel = crate::camera_settings::Panel {
            backend: Some(Box::new(camera)),
            ..Default::default()
        };
        let selected = Identity::Adb("tablet".into());
        panel.start_for(&selected, &CameraProfile::default());
        let failure = CameraState::Failed("camera unavailable".into());
        wait_until(|| panel.observe().1 == failure);
        let context = eframe::egui::Context::default();
        panel.maintain_start(&context);
        assert!(panel.backend.is_none());
        wait_until(|| workers.active() == 0);
        assert_eq!(panel.observe(), (Activity::Failed, failure));
        assert_eq!(panel.view(&selected), ResourceView::Here(Activity::Failed));
        let audio = blent::audio_control::Controller::with_pool(workers.clone(), |_, _, _| async {
            Ok(())
        })
        .unwrap();
        let mut microphone = crate::audio_settings::Panel {
            backend: Some(Box::new(audio)),
            ..crate::audio_settings::Panel::new(Direction::Microphone)
        };
        microphone
            .start(AudioOptions::new(Direction::Microphone))
            .unwrap();
        wait_until(|| {
            microphone.maintain_start(&context);
            workers.active() == 0
        });
        assert_eq!(microphone.observe().0, Activity::Off);
        panel.stop();
        assert_eq!(panel.observe().0, Activity::Off);
    }
}
