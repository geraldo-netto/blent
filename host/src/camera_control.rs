//! T543 manual host ownership. Preferences never start capture by themselves.
use crate::camera_live::Session;
pub use crate::media_control::cancelled;
use crate::{
    media_control::{self, Policy, Supervisor},
    start_request::Request,
};
use anyhow::Result;
use blent_config::camera::{CameraBackend, CameraPreview, CameraProfile, CameraState as State};
use std::{
    future::Future,
    sync::{Arc, Mutex},
};
use tokio::sync::watch;

pub(crate) mod native;
mod preview;
pub use native::Resource as NativeResource;
use preview::PreviewSink;
#[cfg(test)]
mod live_tests;
#[cfg(test)]
mod restart_tests;
#[cfg(test)]
mod retirement_tests;

#[derive(Clone)]
pub struct Report {
    state: watch::Sender<State>,
    preview: Option<Arc<PreviewSink>>,
    permit: Option<crate::report_scope::Permit>,
    original: Option<crate::report_scope::Permit>,
    native: Arc<Mutex<native::Tracker>>,
    pub(crate) live: Option<Arc<Session>>,
}
impl Report {
    pub fn new(
        state: watch::Sender<State>,
        preview: watch::Sender<Option<Arc<CameraPreview>>>,
    ) -> Self {
        Self::with_sink(
            state,
            Some(Arc::new(PreviewSink::new(preview, Some(Arc::new(|| {}))))),
        )
    }
    pub(crate) fn cli() -> Self {
        Self::with_sink(watch::channel(State::Starting).0, None)
    }
    fn with_sink(state: watch::Sender<State>, preview: Option<Arc<PreviewSink>>) -> Self {
        Self {
            state,
            preview,
            permit: None,
            original: None,
            native: Arc::new(Mutex::new(Default::default())),
            live: None,
        }
    }
    /// Native callbacks receive only their original attempt's publication permit.
    pub fn scoped(&self, permit: crate::report_scope::Permit) -> Self {
        Self {
            permit: Some(permit),
            ..self.clone()
        }
    }
    fn original(&self, permit: crate::report_scope::Permit) -> Self {
        let mut report = self.clone();
        report.original = Some(permit);
        report
    }
    fn publish(&self, action: impl FnOnce()) {
        match &self.original {
            Some(original) => original.publish(|| self.publish_current(action)),
            None => self.publish_current(action),
        }
    }
    fn publish_current(&self, action: impl FnOnce()) {
        match &self.permit {
            Some(permit) => permit.publish(action),
            None => action(),
        }
    }
    pub fn state(&self) -> State {
        self.state.borrow().clone()
    }
    /// Reserve before native effects, then bind their original proof before
    /// yielding/returning the creator. This observes; it never cancels or owns it.
    pub fn reserve_native(
        &self,
        resource: native::Resource,
    ) -> Result<blent_config::retirement::observations::Reservation> {
        let mut result = Err(anyhow::anyhow!(
            "Original camera attempt is no longer current"
        ));
        self.publish(|| {
            result = self
                .native
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .reserve(resource)
                .map_err(Into::into);
        });
        result
    }
    fn native_retired(&self) -> bool {
        self.native
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .complete()
    }
    pub(crate) async fn wait_native(&self) {
        media_control::wait_native(|| self.native_retired(), || self.update(State::Stopping)).await;
    }
    pub fn preview(&self) -> Option<Arc<CameraPreview>> {
        self.preview.as_ref()?.current()
    }

    /// Build outside all locks. Recheck session and visibility before handoff.
    pub fn publish_preview(&self, build: impl FnOnce() -> Option<Arc<CameraPreview>>) -> bool {
        let Some(sink) = &self.preview else {
            return false;
        };
        let mut ticket = None;
        self.publish(|| ticket = sink.ticket());
        let Some(ticket) = ticket else { return false };
        let frame = build();
        let mut committed = false;
        self.publish(|| committed = sink.commit(ticket.clone(), frame.clone()));
        // Never call into the desktop while holding visibility or session locks.
        if committed {
            if let Some(frame) = frame {
                frame.published();
            }
            ticket();
        }
        true
    }

    /// Owning workflow progress: Paused/Finished require actual native settlement.
    pub fn activity(&self, phase: blent_config::auxiliary_activity::Phase) {
        use blent_config::auxiliary_activity::Phase;
        self.update(match phase {
            Phase::Paused => State::Paused,
            Phase::Starting => State::Starting,
            Phase::Retiring => State::Stopping,
            Phase::Finished => State::Stopped,
        });
    }
    pub(crate) fn streaming(&self) {
        self.publish(|| {
            self.state.send_if_modified(|current| {
                let changed = *current != State::Streaming;
                *current = State::Streaming;
                changed
            });
        });
    }

    pub fn update(&self, state: State) {
        self.publish(|| {
            if state != State::Streaming {
                if let Some(sink) = &self.preview {
                    sink.clear();
                }
            }
            self.state.send_replace(state);
        });
    }

    pub(crate) fn update_permission_required(&self, required: bool) {
        self.publish(|| {
            self.state.send_if_modified(|current| {
                let next = match (&*current, required) {
                    (State::Waiting, true) => State::PermissionRequired,
                    (State::PermissionRequired, false) => State::Waiting,
                    _ => return false,
                };
                *current = next;
                true
            });
        });
    }
}

pub struct Controller {
    active: Mutex<Option<Arc<Session>>>,
    supervisor: Supervisor<Arc<Session>>,
    state: watch::Receiver<State>,
    preview: Arc<PreviewSink>,
}

impl Controller {
    pub fn new<F, Fut>(session: F) -> Result<Self>
    where
        F: Fn(CameraProfile, watch::Receiver<bool>, Report) -> Fut + Send + 'static,
        Fut: Future<Output = Result<()>>,
    {
        Self::with_pool(crate::control_workers::WorkerPool::shared()?, session)
    }

    pub fn with_pool<F, Fut>(pool: crate::control_workers::WorkerPool, session: F) -> Result<Self>
    where
        F: Fn(CameraProfile, watch::Receiver<bool>, Report) -> Fut + Send + 'static,
        Fut: Future<Output = Result<()>>,
    {
        let (status, state) = watch::channel(State::Stopped);
        let preview = Arc::new(PreviewSink::new(watch::channel(None).0, None));
        let policy = CameraPolicy(Report::with_sink(status, Some(preview.clone())));
        let supervisor = Supervisor::spawn(pool, "blent-camera", policy, session)?;
        Ok(Self {
            active: Mutex::new(None),
            supervisor,
            state,
            preview,
        })
    }

    pub fn shutdown(self) -> crate::control_workers::Completion {
        self.supervisor.completion()
    }
}

impl CameraBackend for Controller {
    fn close(self: Box<Self>) -> blent_config::retirement::Fence {
        blent_config::retirement::Fence::Pending((*self).shutdown())
    }
    fn start(&self, mut options: CameraProfile) -> Result<blent_config::media_start::Start> {
        options.validate()?;
        if let Some(error) = blent_config::camera::calibration::attach_saved(&mut options) {
            tracing::warn!(%error, "Camera calibration unavailable; using 30 FPS at most");
        }
        let session = Session::new(options);
        let (request, start) = Request::new(session.clone());
        let mut active = self.active.lock().unwrap();
        self.supervisor.commands().send(Some(request))?;
        if let Some(original) = active.replace(session) {
            original.close();
        }
        Ok(start)
    }

    fn adjust(&self, profile: &CameraProfile) -> Result<blent_config::camera::adjustments::Status> {
        let active = self.active.lock().unwrap();
        active
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Camera is not running"))?
            .update(profile)
    }
    fn stop(&self) {
        if let Some(session) = self.active.lock().unwrap().take() {
            session.close();
        }
        let _ = self.supervisor.commands().send(None);
    }

    fn state(&self) -> State {
        self.state.borrow().clone()
    }
    fn set_preview_wake(&self, wake: Option<blent_config::camera::PreviewWake>) {
        self.preview.set_visible(wake);
    }
    fn statistics(&self) -> Option<blent_config::camera::CameraStatistics> {
        let session = self.active.lock().unwrap().clone()?;
        let mut statistics = session
            .metrics()?
            .snapshot(tokio::time::Instant::now(), &session.profile);
        statistics.decoder = session.decoder();
        Some(statistics)
    }
    fn preview(&self) -> Option<Arc<CameraPreview>> {
        self.preview.current()
    }
}

impl Drop for Controller {
    fn drop(&mut self) {
        self.preview.set_visible(None);
        if let Some(session) = self.active.get_mut().unwrap().take() {
            session.close();
        }
    }
}

struct CameraPolicy(Report);

impl Policy for CameraPolicy {
    type Input = Arc<Session>;
    type Options = CameraProfile;
    type Report = Report;
    type Attempt = (Arc<Session>, crate::report_scope::Owner);

    fn idle(&self, _: &watch::Receiver<Option<Request<Arc<Session>>>>) {
        self.0.update(State::Stopped);
    }

    fn begin(&self, request: Request<Arc<Session>>) -> (CameraProfile, Report, Self::Attempt) {
        self.0.update(State::Starting);
        let live = request.begin();
        let options = live.profile.clone();
        let scope = crate::report_scope::Owner::default();
        scope.begin();
        let mut report = self
            .0
            .original(scope.permit().expect("new original camera scope"));
        report.live = Some(live.clone());
        (options, report, (live, scope))
    }

    fn revoke((live, scope): &Self::Attempt) {
        live.close();
        scope.revoke();
    }

    fn stopping(&self) {
        self.0.update(State::Stopping);
    }

    async fn wait_native(&self) {
        self.0.wait_native().await;
    }

    fn complete(&self, result: Result<()>) {
        self.0.update(match result {
            Ok(()) => State::Stopped,
            Err(error) => State::Failed(format!("{error:#}")),
        });
    }

    /// Reject the latest queued command after failed cleanup; require a fresh action.
    fn reject_replacement(&self, commands: &mut watch::Receiver<Option<Request<Arc<Session>>>>) {
        if let Some(request) = commands.borrow_and_update().as_ref() {
            request.reject();
        }
    }

    fn exited(&self) {
        self.0.update(State::Stopped);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    #[tokio::test]
    async fn t543_manual_start_switch_stop_and_owner_exit_retire_in_order() {
        let (command, commands) = watch::channel(None);
        let (status, mut state) = watch::channel(State::Stopped);
        let status = Report::new(status, watch::channel(None).0);
        let events = Arc::new(Mutex::new(Vec::new()));
        let recording = events.clone();
        let owner = tokio::spawn(async move {
            media_control::supervise(
                commands,
                &CameraPolicy(status),
                move |profile, mut stop, status| {
                    let events = recording.clone();
                    async move {
                        events
                            .lock()
                            .unwrap()
                            .push(format!("start {:?}", profile.lens));
                        status.update(State::Streaming);
                        cancelled(&mut stop).await;
                        events
                            .lock()
                            .unwrap()
                            .push(format!("stop {:?}", profile.lens));
                        Ok(())
                    }
                },
            )
            .await
        });
        tokio::task::yield_now().await;
        assert!(
            events.lock().unwrap().is_empty(),
            "T543 preferences must not start capture"
        );
        command
            .send(Some(Request::new(Session::new(CameraProfile::default())).0))
            .unwrap();
        state.wait_for(|s| *s == State::Streaming).await.unwrap();
        command
            .send(Some(
                Request::new(Session::new(CameraProfile {
                    lens: blent_config::camera::Lens::Rear,
                    ..Default::default()
                }))
                .0,
            ))
            .unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
        command.send(None).unwrap();
        state.wait_for(|s| *s == State::Stopped).await.unwrap();
        assert_eq!(
            *events.lock().unwrap(),
            ["start Front", "stop Front", "start Rear", "stop Rear"]
        );
        command
            .send(Some(Request::new(Session::new(CameraProfile::default())).0))
            .unwrap();
        state.wait_for(|s| *s == State::Streaming).await.unwrap();
        drop(command);
        owner.await.unwrap();
        assert_eq!(events.lock().unwrap().last().unwrap(), "stop Front");
    }

    #[tokio::test]
    async fn t543_failed_session_waits_for_explicit_retry() {
        let (command, commands) = watch::channel(None);
        let (status, mut state) = watch::channel(State::Stopped);
        let status = Report::new(status, watch::channel(None).0);
        let owner = tokio::spawn(async move {
            media_control::supervise(commands, &CameraPolicy(status), |_, _, _| async {
                anyhow::bail!("missing webcam")
            })
            .await
        });
        command
            .send(Some(Request::new(Session::new(CameraProfile::default())).0))
            .unwrap();
        state
            .wait_for(|s| matches!(s, State::Failed(_)))
            .await
            .unwrap();
        tokio::task::yield_now().await;
        assert_eq!(*state.borrow(), State::Failed("missing webcam".into()));
        command.send(None).unwrap();
        state.wait_for(|s| *s == State::Stopped).await.unwrap();
        drop(command);
        owner.await.unwrap();
        let (_sender, mut already_stopped) = watch::channel(true);
        cancelled(&mut already_stopped).await;
    }

    #[test]
    fn t811_drop_returns_while_native_retirement_is_held() {
        let (entered, ready) = std::sync::mpsc::channel();
        let (release, held) = std::sync::mpsc::channel();
        let held = Arc::new(std::sync::Mutex::new(held));
        let pool = crate::control_workers::WorkerPool::new(1).unwrap();
        let controller = Controller::with_pool(pool.clone(), move |_, mut stop, report| {
            let entered = entered.clone();
            let held = held.clone();
            async move {
                report.update(State::Streaming);
                entered.send(()).unwrap();
                crate::camera_control::cancelled(&mut stop).await;
                held.lock().unwrap().recv().unwrap();
                Ok(())
            }
        })
        .unwrap();
        controller.start(CameraProfile::default()).unwrap();
        ready
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        let complete = controller.supervisor.completion();
        let (dropped, done) = std::sync::mpsc::channel();
        let caller = std::thread::spawn(move || {
            drop(controller);
            dropped.send(()).unwrap();
        });
        let responsive = done
            .recv_timeout(std::time::Duration::from_millis(200))
            .is_ok();
        assert!(Controller::with_pool(pool.clone(), |_, _, _| async { Ok(()) }).is_err());
        release.send(()).unwrap();
        caller.join().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while !complete.is_complete() {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        let next = Controller::with_pool(pool, |_, _, _| async { Ok(()) }).unwrap();
        let retired = next.shutdown();
        while !retired.is_complete() {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert!(responsive, "T811 destructor waits for held native cleanup");
    }

    #[test]
    fn t2148_worker_reports_final_factory_drop_panic_before_completing_fence() {
        struct FinalFactory;
        impl Drop for FinalFactory {
            fn drop(&mut self) {
                panic!("T2148 final factory destructor");
            }
        }

        let factory = FinalFactory;
        let controller = Controller::new(move |_, _, _| {
            let _retained_factory = &factory;
            std::future::ready(Ok(()))
        })
        .unwrap();
        let state = controller.state.clone();
        let done = controller.shutdown();
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while !done.is_complete() {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(matches!(
            &*state.borrow(),
            State::Failed(message) if message.contains("T2148 final factory destructor")
        ));
    }

    #[test]
    fn t543_controller_owns_worker_and_validates_before_start() {
        let owner = Controller::new(|_, _, _| async { anyhow::bail!("missing webcam") }).unwrap();
        assert_eq!(owner.state(), State::Stopped);
        assert!(owner.preview().is_none());
        assert!(owner
            .start(CameraProfile {
                fps: 0,
                ..Default::default()
            })
            .is_err());
        owner
            .start(CameraProfile {
                ..Default::default()
            })
            .unwrap();
        for _ in 0..100 {
            if matches!(owner.state(), State::Failed(_)) {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(matches!(owner.state(), State::Failed(_)));
        owner.stop();
    }
}

#[cfg(test)]
mod workspace_close_tests {
    use super::*;

    #[test]
    fn t1272_camera_close_returns_the_original_worker_fence() {
        let pool = crate::control_workers::WorkerPool::new(1).unwrap();
        let controller = Controller::with_pool(pool.clone(), |_, _, _| async { Ok(()) }).unwrap();
        let fence = Box::new(controller).close();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !fence.is_complete() {
            assert!(
                std::time::Instant::now() < deadline,
                "T1272 camera worker did not retire"
            );
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert_eq!(pool.active(), 0);
    }
}
