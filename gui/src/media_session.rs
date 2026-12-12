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
    type Status;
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
    pub(super) error: Option<String>,
    pub(super) create: fn() -> Result<Box<M::Backend>, String>,
    pub(super) medium: M,
}

impl<M: Medium> Session<M> {
    pub(super) fn with_medium(medium: M, create: fn() -> Result<Box<M::Backend>, String>) -> Self {
        Self {
            owner: Owner::default(),
            pending: None,
            backend: None,
            error: None,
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
        if self.owner.needs_release(&target, || observed(backend)) {
            self.stop();
            self.pending = Some(options);
            return Ok(());
        }
        self.owner.prepare(&target)?;
        if self.backend.is_none() {
            self.backend = Some((self.create)()?);
        }
        let start = self.backend.as_ref().unwrap().start_session(options)?;
        self.owner.admit(target, start);
        Ok(())
    }

    pub(super) fn stop(&mut self) {
        self.pending = None;
        self.medium.clear();
        if let Some(backend) = self.backend.take() {
            self.owner.release(backend.close_session());
        }
    }

    pub(super) fn resume(&mut self) {
        if let Some(options) = self.owner.take_ready(&mut self.pending) {
            self.error = self.start(options).err();
        }
    }

    pub(super) fn maintain_start(&mut self, context: &eframe::egui::Context) {
        self.resume();
        if self.pending.is_some() {
            context.request_repaint_after(std::time::Duration::from_millis(50));
        }
    }

    pub(super) fn start_for(&mut self, selected: &Identity, options: &M::Options) {
        let mut options = options.clone();
        options.set_target(selected);
        self.error = self.start(options).err();
    }

    pub(super) fn observe(&mut self) -> (Activity, <M::Backend as Native<M::Options>>::Status) {
        let mut status = M::Backend::stopped_status();
        let activity = self.owner.activity(|| {
            if let Some(backend) = &self.backend {
                status = backend.native_status();
            }
            M::Backend::activity(&status)
        });
        (activity, status)
    }

    pub(super) fn view(&mut self, selected: &Identity) -> ResourceView {
        let activity = self.observe().0;
        let owner =
            (self.backend.is_some() || activity == Activity::Stopping).then_some(Observation {
                target: self.owner.target(),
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

    pub(super) fn target(&self) -> Option<&Identity> {
        self.owner.target()
    }
}

fn observed<O, B: Native<O> + ?Sized>(backend: Option<&B>) -> Activity {
    backend.map_or(Activity::Off, |backend| {
        B::activity(&backend.native_status())
    })
}
