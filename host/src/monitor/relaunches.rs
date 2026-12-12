//! One notification future per live extra display. Losing a select race leaves
//! that future armed. Replacement drops the old registration before polling.
use std::{future::Future, pin::Pin, sync::Arc, task::Poll};
use tokio::sync::{futures::OwnedNotified, Notify};

struct Listener {
    serial: String,
    signal: Arc<Notify>,
    notified: Pin<Box<OwnedNotified>>,
}

#[derive(Default)]
pub(crate) struct Relaunches(Vec<Listener>);

impl Relaunches {
    pub(crate) fn update<'a>(
        &mut self,
        requests: impl Iterator<Item = (&'a String, &'a Arc<Notify>)>,
    ) {
        let mut count = 0;
        for (index, (serial, signal)) in requests.enumerate() {
            count += 1;
            if self.0.get(index).is_some_and(|listener| {
                listener.serial == *serial && Arc::ptr_eq(&listener.signal, signal)
            }) {
                continue;
            }
            let listener = Listener {
                serial: serial.clone(),
                signal: signal.clone(),
                notified: Box::pin(signal.clone().notified_owned()),
            };
            if let Some(slot) = self.0.get_mut(index) {
                *slot = listener;
            } else {
                self.0.push(listener);
            }
        }
        self.0.truncate(count);
    }

    pub(crate) async fn next(&mut self) -> String {
        std::future::poll_fn(|cx| {
            for listener in &mut self.0 {
                if listener.notified.as_mut().poll(cx).is_ready() {
                    listener
                        .notified
                        .set(listener.signal.clone().notified_owned());
                    return Poll::Ready(listener.serial.clone());
                }
            }
            Poll::Pending
        })
        .await
    }
}
