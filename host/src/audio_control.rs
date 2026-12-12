//! Manual audio ownership: no saved setting restores a capture session.
use crate::{
    media_control::{self, Policy, Supervisor},
    start_request::Request,
};
use anyhow::Result;
use blent_config::audio::{AudioController, AudioOptions, AudioState, AudioStatus};
use blent_config::retirement::observations::{Observations, Reservation};
use std::{
    future::Future,
    sync::{Arc, Mutex},
};
use tokio::sync::watch;

#[derive(Clone)]
pub struct Report {
    status: watch::Sender<AudioStatus>,
    // Each direction funds one connection and one native helper.
    retirement: Arc<Mutex<Observations<2>>>,
    permit: Option<crate::report_scope::Permit>,
}
#[cfg(test)]
mod retirement;
impl Report {
    pub fn new(status: watch::Sender<AudioStatus>) -> Self {
        Self {
            status,
            retirement: Arc::new(Mutex::new(Default::default())),
            permit: None,
        }
    }
    pub fn scoped(&self, permit: crate::report_scope::Permit) -> Self {
        Self {
            status: self.status.clone(),
            retirement: self.retirement.clone(),
            permit: Some(permit),
        }
    }
    fn publish(&self, action: impl FnOnce()) {
        match &self.permit {
            Some(permit) => permit.publish(action),
            None => action(),
        }
    }
    /// Reserve before starting native work. A retired attempt may not admit more effects.
    pub fn reserve_native(&self) -> Result<Reservation> {
        let mut result = Err(anyhow::anyhow!(
            "Original audio attempt is no longer current"
        ));
        self.publish(|| {
            result = self
                .retirement
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .reserve()
                .map_err(Into::into);
        });
        result
    }
    pub fn status(&self) -> AudioStatus {
        self.status.borrow().clone()
    }
    pub(crate) fn native_retired(&self) -> bool {
        self.retirement
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .complete()
    }
    pub(crate) async fn wait_native(&self) {
        media_control::wait_native(
            || self.native_retired(),
            || {
                self.update(
                    AudioState::Stopping,
                    "Waiting for actual audio resource cleanup…",
                );
            },
        )
        .await;
    }
    /// Workflow progress is independent of native streaming reports. Paused is
    /// published only after the previous attempt and native callbacks settle.
    pub fn activity(&self, phase: blent_config::auxiliary_activity::Phase) {
        use blent_config::auxiliary_activity::Phase;
        let (state, detail) = match phase {
            Phase::Paused => (
                AudioState::Paused,
                "Waiting for host availability. Stop cancels pending start or resume.",
            ),
            Phase::Starting => (AudioState::Starting, "Starting audio…"),
            Phase::Retiring => (AudioState::Stopping, "Waiting for audio resource cleanup…"),
            Phase::Finished => (AudioState::Stopped, "Stopped"),
        };
        self.update(state, detail);
    }
    pub fn update(&self, state: AudioState, detail: impl Into<String>) {
        self.publish(|| {
            self.status.send_replace(AudioStatus {
                state,
                detail: detail.into(),
            });
        });
    }
}

pub struct Controller {
    supervisor: Supervisor<AudioOptions>,
    status: watch::Receiver<AudioStatus>,
    admitted: Arc<Mutex<bool>>,
}
impl Controller {
    pub fn new<F, Fut>(run: F) -> Result<Self>
    where
        F: Fn(AudioOptions, watch::Receiver<bool>, Report) -> Fut + Send + 'static,
        Fut: Future<Output = Result<()>>,
    {
        Self::with_pool(crate::control_workers::WorkerPool::shared()?, run)
    }

    pub fn with_pool<F, Fut>(pool: crate::control_workers::WorkerPool, run: F) -> Result<Self>
    where
        F: Fn(AudioOptions, watch::Receiver<bool>, Report) -> Fut + Send + 'static,
        Fut: Future<Output = Result<()>>,
    {
        let (sender, status) = watch::channel(AudioStatus::default());
        let admitted = Arc::new(Mutex::new(false));
        let policy = AudioPolicy {
            report: Report::new(sender),
            admitted: admitted.clone(),
        };
        let supervisor = Supervisor::spawn(pool, "blent-audio-control", policy, run)?;
        Ok(Self {
            supervisor,
            status,
            admitted,
        })
    }

    pub fn shutdown(self) -> crate::control_workers::Completion {
        self.supervisor.completion()
    }
}

impl AudioController for Controller {
    fn close(self: Box<Self>) -> blent_config::retirement::Fence {
        blent_config::retirement::Fence::Pending((*self).shutdown())
    }
    fn start(&self, options: AudioOptions) -> Result<blent_config::media_start::Start> {
        start(options, &self.admitted, self.supervisor.commands())
    }
    fn stop(&self) {
        let _ = self.supervisor.commands().send(None);
    }
    fn status(&self) -> AudioStatus {
        self.status.borrow().clone()
    }
}

fn start(
    options: AudioOptions,
    admitted: &Mutex<bool>,
    commands: &watch::Sender<Option<Request<AudioOptions>>>,
) -> Result<blent_config::media_start::Start> {
    options.validate()?;
    let mut admitted = admitted.lock().unwrap();
    anyhow::ensure!(!*admitted, "Stop audio before changing an active session");
    let (request, start) = Request::new(options);
    commands.send(Some(request))?;
    *admitted = true;
    Ok(start)
}

struct AudioPolicy {
    report: Report,
    admitted: Arc<Mutex<bool>>,
}

impl Policy for AudioPolicy {
    type Input = AudioOptions;
    type Options = AudioOptions;
    type Report = Report;
    type Attempt = ();

    fn idle(&self, commands: &watch::Receiver<Option<Request<AudioOptions>>>) {
        let mut reservation = self.admitted.lock().unwrap();
        // Start may have arrived after the earlier empty snapshot.
        if commands.borrow().is_none() {
            self.report.update(AudioState::Stopped, "Stopped");
            *reservation = false;
        }
    }

    fn begin(&self, request: Request<AudioOptions>) -> (AudioOptions, Report, ()) {
        self.report.update(AudioState::Starting, "Starting audio…");
        let options = request.begin();
        let detail = match options.profile.direction {
            blent_config::audio::Direction::Microphone => {
                "Open Blent on the tablet and allow microphone access."
            }
            blent_config::audio::Direction::Speakers => {
                "Open Blent on the tablet for speaker playback."
            }
        };
        self.report.update(AudioState::Starting, detail);
        (options, self.report.clone(), ())
    }

    fn stopping(&self) {
        self.report.update(AudioState::Stopping, "Stopping audio…");
    }

    async fn wait_native(&self) {
        self.report.wait_native().await;
    }

    fn complete(&self, result: Result<()>) {
        let mut reservation = self
            .admitted
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match result {
            Ok(()) => self.report.update(AudioState::Stopped, "Stopped"),
            Err(error) => self.report.update(AudioState::Failed, format!("{error:#}")),
        }
        *reservation = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use blent_config::audio::Direction;
    use std::{
        sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        },
        time::{Duration, Instant},
    };

    #[test]
    fn t977_invalid_target_is_rejected_before_control_admission() {
        let controller = Controller::new(|_, _, _| async {
            panic!("T977 invalid target reached original audio adapter");
        })
        .unwrap();
        let mut options = AudioOptions::new(Direction::Speakers);
        options.usb_peer = Some("a".repeat(64));
        options.serial = Some("other-tablet".into());
        assert!(
            controller.start(options).is_err(),
            "T977 ambiguous target admitted"
        );
        assert!(controller.supervisor.commands().borrow().is_none());
        assert!(!*controller.admitted.lock().unwrap());
        assert_eq!(controller.status().state, AudioState::Stopped);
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
                report.update(AudioState::Streaming, "ready");
                entered.send(()).unwrap();
                media_control::cancelled(&mut stop).await;
                held.lock().unwrap().recv().unwrap();
                Ok(())
            }
        })
        .unwrap();
        controller
            .start(AudioOptions::new(Direction::Microphone))
            .unwrap();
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
    fn t718_pending_start_reserves_admission_before_worker_status() {
        let (sender, receiver) = watch::channel(None);
        let admitted = Mutex::new(false);
        let options = AudioOptions::new(Direction::Microphone);
        start(options.clone(), &admitted, &sender).unwrap();
        assert!(receiver.borrow().is_some());
        assert!(
            start(options.clone(), &admitted, &sender).is_err(),
            "T718 second Start was admitted before worker published Starting"
        );
        sender.send(None).unwrap();
        assert!(
            start(options, &admitted, &sender).is_err(),
            "T718 Start was admitted before Stop retirement was acknowledged"
        );
    }
    fn wait(controller: &Controller, state: AudioState) {
        let deadline = Instant::now() + Duration::from_secs(2);
        while controller.status().state != state {
            assert!(Instant::now() < deadline, "{:?}", controller.status());
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    type HeldAudio = (blent_config::retirement::Admission, watch::Receiver<bool>);

    fn retained_audio() -> (Controller, std::sync::mpsc::Receiver<HeldAudio>) {
        let (sent, received) = std::sync::mpsc::channel();
        let native = blent_config::retirement::Pool::new(1).unwrap();
        let controller = Controller::new(move |_, mut stop, report| {
            let native = native.clone();
            let sent = sent.clone();
            async move {
                let reserved = report.reserve_native()?;
                let owner = native.reserve()?;
                reserved.bind(owner.completion());
                report.update(AudioState::Streaming, "streaming");
                sent.send((owner, stop.clone())).unwrap();
                media_control::cancelled(&mut stop).await;
                Ok(())
            }
        })
        .unwrap();
        (controller, received)
    }

    #[test]
    fn t717_t1576_duplex_stop_requires_original_retirement_before_restarting() {
        let (microphone, mic_runs) = retained_audio();
        let (speaker, speaker_runs) = retained_audio();
        let options = AudioOptions::new(Direction::Microphone);
        assert_eq!(microphone.status().state, AudioState::Stopped);
        assert!(mic_runs.try_recv().is_err());
        microphone.start(options.clone()).unwrap();
        let (old_owner, old_stop) = mic_runs.recv_timeout(Duration::from_secs(3)).unwrap();
        let old_proof = old_owner.completion();
        speaker
            .start(AudioOptions::new(Direction::Speakers))
            .unwrap();
        let (speaker_owner, speaker_stop) =
            speaker_runs.recv_timeout(Duration::from_secs(3)).unwrap();

        microphone.stop();
        microphone.stop();
        wait(&microphone, AudioState::Stopping);
        assert!(microphone.start(options.clone()).is_err());
        assert!(!old_proof.is_complete());
        assert_eq!(speaker.status().state, AudioState::Streaming);
        assert!(!*speaker_stop.borrow());
        drop(old_owner);
        wait(&microphone, AudioState::Stopped);

        microphone.start(options).unwrap();
        let (replacement, current_stop) = mic_runs.recv_timeout(Duration::from_secs(3)).unwrap();
        assert!(old_proof.is_complete());
        assert!(*old_stop.borrow());
        assert!(!*current_stop.borrow());
        assert!(!replacement.completion().is_complete());
        assert_eq!(microphone.status().state, AudioState::Streaming);
        speaker.stop();
        drop(speaker_owner);
        wait(&speaker, AudioState::Stopped);
        assert_eq!(microphone.status().state, AudioState::Streaming);
        microphone.stop();
        drop(replacement);
        wait(&microphone, AudioState::Stopped);
    }

    #[test]
    fn t718_explicit_start_stop_failure_and_drop_retire() {
        let retired = Arc::new(AtomicUsize::new(0));
        let count = retired.clone();
        let controller = Controller::new(move |options, mut stop, report| {
            let count = count.clone();
            async move {
                if options.serial.as_deref() == Some("fail") {
                    anyhow::bail!("unavailable");
                }
                report.update(AudioState::Streaming, "ready");
                media_control::cancelled(&mut stop).await;
                count.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }
        })
        .unwrap();
        let options = AudioOptions::new(Direction::Microphone);
        let mut bad = options.clone();
        bad.profile.buffer_ms = 1;
        assert!(controller.start(bad).is_err());
        assert_eq!(controller.status().state, AudioState::Stopped);
        controller.start(options.clone()).unwrap();
        wait(&controller, AudioState::Streaming);
        assert!(controller.start(options.clone()).is_err());
        controller.stop();
        wait(&controller, AudioState::Stopped);
        assert_eq!(retired.load(Ordering::SeqCst), 1);
        let mut failure = options.clone();
        failure.serial = Some("fail".into());
        controller.start(failure).unwrap();
        wait(&controller, AudioState::Failed);
        assert!(controller.status().detail.contains("unavailable"));
        controller.start(options).unwrap();
        wait(&controller, AudioState::Streaming);
        let complete = controller.shutdown();
        let deadline = Instant::now() + Duration::from_secs(2);
        while !complete.is_complete() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(retired.load(Ordering::SeqCst), 2);
        drop(Controller::new(|_, _, _| async { Ok(()) }).unwrap());
    }
}

#[cfg(test)]
mod workspace_close_tests {
    use super::*;

    #[test]
    fn t1272_audio_close_returns_the_original_worker_fence() {
        let pool = crate::control_workers::WorkerPool::new(1).unwrap();
        let controller = Controller::with_pool(pool.clone(), |_, _, _| async { Ok(()) }).unwrap();
        let fence = Box::new(controller).close();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !fence.is_complete() {
            assert!(
                std::time::Instant::now() < deadline,
                "T1272 audio worker did not retire"
            );
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert_eq!(pool.active(), 0);
    }
}

#[cfg(test)]
mod close_tests {
    use super::*;

    #[tokio::test]
    async fn t2286_closed_owner_cannot_launch_unconsumed_audio() {
        let (sender, commands) = watch::channel(None);
        let policy = AudioPolicy {
            report: Report::new(watch::channel(AudioStatus::default()).0),
            admitted: Arc::new(Mutex::new(false)),
        };
        let options = AudioOptions::new(blent_config::audio::Direction::Microphone);
        let receipt = start(options, &policy.admitted, &sender).unwrap();
        drop(sender);
        let calls = std::cell::Cell::new(0);
        media_control::supervise(commands, &policy, |_, _, _| {
            calls.set(calls.get() + 1);
            std::future::ready(Ok(()))
        })
        .await;
        assert_eq!(calls.get(), 0);
        assert_eq!(
            receipt.outcome(),
            blent_config::media_start::Outcome::Rejected
        );
    }
}
