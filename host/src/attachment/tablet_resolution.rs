use super::{Attachment, Lease};
use anyhow::{ensure, Context, Result};
use blent_config::tablet_resolution::{Outcome, Pixels, Report, Request, View};
use std::sync::{Arc, Mutex};
use tokio::{
    sync::mpsc,
    time::{Duration, Instant},
};

const DEADLINE: Duration = Duration::from_secs(5);

#[derive(Default)]
pub(super) struct Hub(Mutex<Option<Channel>>);

struct Channel {
    controller: u64,
    tx: mpsc::Sender<Delivery>,
    report: Option<Report>,
    pending: Option<Delivery>,
    last: Option<Request>,
}

#[derive(Clone, Copy)]
struct Delivery {
    request: Request,
    deadline: Instant,
}

impl Channel {
    fn view(&mut self, now: Instant) -> Option<View> {
        self.expire(now);
        Some(View {
            controller: self.controller,
            report: self.report.clone()?,
            pending: self.pending.map(|delivery| delivery.request),
        })
    }

    fn expire(&mut self, now: Instant) {
        let Some(expired) = self.pending.filter(|delivery| delivery.deadline <= now) else {
            return;
        };
        self.pending = None;
        if let Some(report) = &mut self.report {
            report.id = Some(expired.request.id);
            report.result = Some(Outcome::Unapplied);
        }
    }

    fn request(&mut self, revision: u64, resolution: Option<Pixels>) -> Result<Request> {
        let now = Instant::now();
        self.expire(now);
        let report = self
            .report
            .as_ref()
            .context("Waiting for tablet display modes")?;
        ensure!(report.revision == revision, "Tablet display modes changed");
        ensure!(report.accepts(resolution), "Tablet resolution unavailable");
        ensure!(
            self.pending.is_none(),
            "Waiting for the previous tablet request"
        );
        let id = self.last.map_or(0, |request| request.id) + 1;
        ensure!(
            i64::try_from(id).is_ok(),
            "Tablet mode request capacity reached"
        );
        let request = Request {
            id,
            revision,
            resolution,
        };
        request.validate()?;
        let delivery = Delivery {
            request,
            deadline: now + DEADLINE,
        };
        self.tx
            .try_send(delivery)
            .context("Tablet controller unavailable")?;
        self.last = Some(request);
        self.pending = Some(delivery);
        Ok(request)
    }

    fn publish(&mut self, mut report: Report) {
        if self
            .report
            .as_ref()
            .is_some_and(|last| report.revision < last.revision || report.id < last.id)
            || report.id > self.last.map(|request| request.id)
        {
            return;
        }
        self.keep_terminal(&mut report);
        self.acknowledge(&report);
        self.confirm_readback(&mut report);
        self.report = Some(report);
    }

    fn keep_terminal(&self, report: &mut Report) {
        if report.result != Some(Outcome::Pending) {
            return;
        }
        if let Some(last) = self.report.as_ref().filter(|last| last.id == report.id) {
            report.result = last.result;
        }
    }

    fn acknowledge(&mut self, report: &Report) {
        if self
            .pending
            .is_some_and(|pending| Some(pending.request.id) == report.id)
            && report.result != Some(Outcome::Pending)
        {
            self.pending = None;
        }
    }

    fn confirm_readback(&self, report: &mut Report) {
        if let Some(request) = self.last.filter(|request| Some(request.id) == report.id) {
            if report.result == Some(Outcome::Applied) && !matches_readback(request, report) {
                report.result = Some(Outcome::Unapplied);
            }
        }
    }
}

fn matches_readback(request: Request, report: &Report) -> bool {
    request.resolution == report.selected
        && request
            .resolution
            .is_none_or(|pixels| pixels == report.current)
}

impl Hub {
    pub(super) fn clear(&self) {
        self.0.lock().unwrap().take();
    }
}

pub(crate) struct Controller {
    hub: Arc<Hub>,
    controller: u64,
    rx: mpsc::Receiver<Delivery>,
}

impl Controller {
    pub(crate) async fn next(&mut self) -> Option<Request> {
        loop {
            let item = self.rx.recv().await?;
            if item.deadline > Instant::now() {
                return Some(item.request);
            }
        }
    }
}

impl Drop for Controller {
    fn drop(&mut self) {
        let mut channel = self.hub.0.lock().unwrap();
        if channel
            .as_ref()
            .is_some_and(|channel| channel.controller == self.controller)
        {
            channel.take();
        }
    }
}

impl Lease {
    pub(crate) fn tablet_resolution_controller(
        &self,
        id: u64,
        current: impl FnOnce() -> bool,
    ) -> Option<Controller> {
        let hub = &self.attachment.0.tablet_resolution;
        let mut controller = None;
        self.apply(|| {
            if current() {
                let (tx, rx) = mpsc::channel(1);
                *hub.0.lock().unwrap() = Some(Channel {
                    controller: id,
                    tx,
                    report: None,
                    pending: None,
                    last: None,
                });
                controller = Some(Controller {
                    hub: hub.clone(),
                    controller: id,
                    rx,
                });
            }
        });
        controller
    }

    // Input dispatch already holds the attachment and controller authorities.
    pub(crate) fn tablet_resolution_report(&self, id: u64, report: Report) {
        if report.validate().is_err() {
            return;
        }
        let mut current = self.attachment.0.tablet_resolution.0.lock().unwrap();
        if let Some(channel) = current.as_mut().filter(|channel| channel.controller == id) {
            channel.publish(report);
        }
    }
}

impl Attachment {
    pub fn tablet_resolution_view(&self) -> Option<View> {
        let mut state = self.0.tablet_resolution.0.lock().unwrap();
        state.as_mut()?.view(Instant::now())
    }

    pub fn request_tablet_resolution(
        &self,
        controller: u64,
        revision: u64,
        resolution: Option<Pixels>,
    ) -> Result<Request> {
        let mut state = self.0.tablet_resolution.0.lock().unwrap();
        state
            .as_mut()
            .filter(|channel| channel.controller == controller)
            .context("Tablet control session changed")?
            .request(revision, resolution)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::watch;

    const NATIVE: Pixels = Pixels {
        width: 1280,
        height: 800,
    };
    const SMALL: Pixels = Pixels {
        width: 960,
        height: 600,
    };

    fn report() -> Report {
        Report {
            revision: 1,
            current: NATIVE,
            choices: vec![SMALL, NATIVE],
            available: true,
            selected: None,
            id: None,
            result: None,
        }
    }

    #[tokio::test]
    async fn t2847_request_is_owned_until_reply_or_route_replacement() {
        let attachment = Attachment::new(watch::channel(crate::display_test_support::settings()).0);
        let route = attachment.lease();
        assert!(route.tablet_resolution_controller(1, || false).is_none());
        let mut controller = route.tablet_resolution_controller(1, || true).unwrap();
        assert!(attachment.request_tablet_resolution(1, 1, None).is_err());
        let mut initial = report();
        initial.current.width = 0;
        route.tablet_resolution_report(1, initial);
        assert!(attachment.tablet_resolution_view().is_none());
        route.tablet_resolution_report(1, report());
        assert!(attachment.request_tablet_resolution(2, 1, None).is_err());
        assert!(attachment.request_tablet_resolution(1, 2, None).is_err());
        let request = attachment
            .request_tablet_resolution(1, 1, Some(SMALL))
            .unwrap();
        assert_eq!(controller.next().await, Some(request));
        assert!(attachment.request_tablet_resolution(1, 1, None).is_err());
        let mut pending = report();
        pending.id = Some(request.id);
        pending.result = Some(Outcome::Pending);
        route.tablet_resolution_report(1, pending.clone());
        assert!(attachment
            .tablet_resolution_view()
            .unwrap()
            .pending
            .is_some());
        pending.result = Some(Outcome::Applied);
        pending.selected = Some(SMALL);
        route.tablet_resolution_report(1, pending.clone());
        assert_eq!(
            attachment.tablet_resolution_view().unwrap().report.result,
            Some(Outcome::Unapplied)
        );
        pending.result = Some(Outcome::Pending);
        route.tablet_resolution_report(1, pending.clone());
        assert_eq!(
            attachment.tablet_resolution_view().unwrap().report.result,
            Some(Outcome::Unapplied)
        );
        pending.result = Some(Outcome::Applied);
        pending.current = SMALL;
        route.tablet_resolution_report(1, pending.clone());
        route.tablet_resolution_report(1, report());
        let view = attachment.tablet_resolution_view().unwrap();
        assert_eq!(view.report, pending);
        assert!(view.pending.is_none());
        attachment.begin_route(None, None);
        assert!(attachment.tablet_resolution_view().is_none());
        assert!(controller.next().await.is_none());
        assert!(route.tablet_resolution_controller(2, || true).is_none());
    }

    #[tokio::test]
    async fn t2847_expired_command_is_not_delivered_and_drop_preserves_replacement() {
        let attachment = Attachment::new(watch::channel(crate::display_test_support::settings()).0);
        let route = attachment.lease();
        let mut original = route.tablet_resolution_controller(1, || true).unwrap();
        route.tablet_resolution_report(1, report());
        let request = attachment.request_tablet_resolution(1, 1, None).unwrap();
        {
            let mut channel = attachment.0.tablet_resolution.0.lock().unwrap();
            let state = channel.as_mut().unwrap();
            let now = Instant::now();
            let view = state.view(now + DEADLINE).unwrap();
            assert_eq!(view.report.result, Some(Outcome::Unapplied));
            assert_eq!(view.report.id, Some(request.id));
            assert!(view.pending.is_none());
            original.rx.try_recv().unwrap();
            state
                .tx
                .try_send(Delivery {
                    request,
                    deadline: now,
                })
                .unwrap();
        }
        let replacement = route.tablet_resolution_controller(2, || true).unwrap();
        assert!(original.next().await.is_none());
        drop(original);
        route.tablet_resolution_report(1, report());
        assert!(attachment.tablet_resolution_view().is_none());
        route.tablet_resolution_report(2, report());
        assert_eq!(attachment.tablet_resolution_view().unwrap().controller, 2);
        drop(replacement);
        assert!(attachment.tablet_resolution_view().is_none());
    }
}
