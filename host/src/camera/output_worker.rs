//! Original-file output workflow. One admitted blocking worker owns all ioctls
//! and writes; its async controller owns cancellation, progress deadlines and join.
use super::{
    output_device::{self, ConfiguredOutput, Spec},
    output_writer::Writer,
    outputs,
};
use crate::{
    camera_control::{NativeResource, Report},
    owned_task::Task,
};
use anyhow::Result;
use blent_config::{camera::CameraProfile, retirement::Completion};
use std::{fs::File, sync::Arc, time::Duration};
use tokio::{sync::watch, time::Instant};

mod progress;

type Configure = fn(File, Spec) -> Result<ConfiguredOutput>;
type Frames = watch::Receiver<Option<outputs::Frame>>;

/// A validated session owns one immutable black image shared through
/// the last write of both workers, even when only one starts successfully.
pub struct Output {
    spec: Spec,
    black: Arc<Vec<u8>>,
}

impl Output {
    pub fn new(profile: &CameraProfile) -> Result<Self> {
        Ok(Self {
            spec: Spec::from_profile(profile)?,
            black: Arc::new(outputs::blank(profile)?),
        })
    }
}

/// Admit both observations before effects. Dropping the returned controller
/// closes the worker's stop authority; Completion fences actual native return,
/// owned-file destruction and join, including failed/cancelled startup.
pub fn start(
    lease: Arc<File>,
    output: &Output,
    frames: Frames,
    report: &Report,
) -> Result<(Task, Completion)> {
    start_with(
        lease,
        output,
        frames,
        report,
        output_device::configure_blocking,
    )
}

pub(super) fn start_with(
    lease: Arc<File>,
    output: &Output,
    frames: Frames,
    report: &Report,
    configure: Configure,
) -> Result<(Task, Completion)> {
    let native_slot = report.reserve_native(NativeResource::Producer)?;
    let controller_slot = report.reserve_native(NativeResource::Producer)?;
    let (running, stopped) = watch::channel(false);
    let (operation, mut observed) = watch::channel(None);
    let job = Job {
        lease,
        spec: output.spec,
        black: output.black.clone(),
        frames,
        stopped,
        configure,
        operation,
    };
    let mut native = Task::spawn_blocking(move || job.run())?;
    let completion = native.completion();
    native_slot.bind(completion.clone());
    let controller = Task::spawn(async move {
        // Retained even before the first poll; Drop also handles rejected admission.
        let cancellation = running;
        let result = progress::monitor(&mut native, &mut observed).await;
        drop(cancellation);
        result
    })?;
    controller_slot.bind(controller.completion());
    Ok((controller, completion))
}

struct Job {
    lease: Arc<File>,
    spec: Spec,
    black: Arc<Vec<u8>>,
    frames: Frames,
    stopped: watch::Receiver<bool>,
    configure: Configure,
    operation: progress::Sender,
}
impl Job {
    fn run(mut self) -> Result<()> {
        if self.stopped.has_changed().is_err() {
            return Ok(());
        }
        let configured = {
            let _operation =
                progress::Span::begin(&mut self.operation, progress::Kind::Configuration);
            (self.configure)(self.lease.try_clone()?, self.spec)?
        };
        if self.stopped.has_changed().is_err() {
            return Ok(());
        }
        tokio::runtime::Handle::current().block_on(feed(
            Writer::new(configured),
            self.frames,
            self.stopped,
            self.black,
            self.operation,
        ))
    }
}

enum Event {
    Render,
    Stop,
}
async fn next(frames: &mut Frames, stop: &mut watch::Receiver<bool>, deadline: Instant) -> Event {
    tokio::select! {
        biased;
        _ = crate::camera_control::cancelled(stop) => Event::Stop,
        change = frames.changed() => if change.is_ok() { Event::Render } else { Event::Stop },
        _ = tokio::time::sleep_until(deadline) => Event::Render,
    }
}
async fn feed(
    mut writer: Writer,
    mut frames: Frames,
    mut stop: watch::Receiver<bool>,
    black: Arc<Vec<u8>>,
    mut operation: progress::Sender,
) -> Result<()> {
    let mut deadline = Instant::now();
    loop {
        if matches!(next(&mut frames, &mut stop, deadline).await, Event::Stop) {
            return write_frame(&mut writer, &black, &mut operation);
        }
        let newest = frames.borrow_and_update().clone();
        let observed_at = Instant::now();
        let expires = newest
            .as_ref()
            .map(|frame| frame.published + outputs::FRESH_FRAME_AGE)
            .filter(|deadline| *deadline > observed_at);
        let bytes = outputs::current_frame(
            newest.as_ref().map(|frame| frame.pixels.as_slice()),
            &black,
            newest.as_ref().map_or(outputs::FRESH_FRAME_AGE, |frame| {
                observed_at.saturating_duration_since(frame.published)
            }),
        );
        write_frame(&mut writer, bytes, &mut operation)?;
        record_write(newest, expires);
        let refresh = Instant::now() + Duration::from_secs(1);
        deadline = expires.map_or(refresh, |expiry| expiry.min(refresh));
    }
}

fn record_write(newest: Option<outputs::Frame>, expires: Option<Instant>) {
    if let Some(frame) = newest.filter(|_| expires.is_some()) {
        if let Some((id, metrics)) = frame.tracking {
            metrics.written(id, frame.published, Instant::now());
        }
    }
}

fn write_frame(writer: &mut Writer, frame: &[u8], operation: &mut progress::Sender) -> Result<()> {
    let _operation = progress::Span::begin(operation, progress::Kind::Write);
    Ok(writer.write(frame)?)
}

#[cfg(test)]
mod tests;
