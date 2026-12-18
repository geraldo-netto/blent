use super::*;
use futures_util::task::AtomicWaker;
use std::{
    sync::atomic::{AtomicBool, Ordering},
    task::{Wake, Waker},
};

/// The link owns its current task waker. Old per-channel receipts do not
/// contain access to a new pump and cannot retain the task after retirement.
#[derive(Clone, Default)]
pub(super) struct BridgeWake(Arc<AtomicWaker>);

impl BridgeWake {
    pub(super) fn register(&self, parent: &Waker) {
        self.0.register(parent);
    }

    pub(super) fn clear(&self) {
        drop(self.0.take());
    }
}

struct Readiness {
    notified: AtomicBool,
    parent: BridgeWake,
}

impl Wake for Readiness {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.notified.store(true, Ordering::Release);
        self.parent.0.wake();
    }
}

pub(super) struct ChannelPump {
    channel: Channel,
    pump: Pump<Box<dyn Stream>>,
    ready: Arc<Readiness>,
    waker: Waker,
    progressing: bool,
}

impl ChannelPump {
    pub(super) fn new(channel: Channel, pump: Pump<Box<dyn Stream>>, parent: BridgeWake) -> Self {
        let ready = Arc::new(Readiness {
            notified: AtomicBool::new(false),
            parent,
        });
        Self {
            channel,
            pump,
            waker: Waker::from(ready.clone()),
            ready,
            progressing: true,
        }
    }

    pub(super) fn poll<S: AsyncRead + AsyncWrite + Unpin>(
        &mut self,
        session: &mut Session<S>,
        lease: &Lease,
        activity: u8,
    ) -> Poll<Result<()>> {
        let changed = activity & (1 << (self.channel as u8 - 1)) != 0;
        if !self.progressing && !changed && !self.ready.notified.load(Ordering::Acquire) {
            return Poll::Pending;
        }
        // A wake after this swap remains pending for the next turn. Work
        // before it is observed by the immediately following I/O polls.
        self.ready.notified.swap(false, Ordering::AcqRel);
        let mut cx = Context::from_waker(&self.waker);
        let result = self
            .pump
            .poll(&mut cx, &mut session.endpoint(lease, self.channel));
        self.progressing = matches!(&result, Poll::Ready(Ok(())));
        result
    }
}
