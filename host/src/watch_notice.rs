//! Notifications armed before a caller reads its independently owned state.
use std::{future::Future, pin::Pin};
use tokio::sync::watch;

/// Observe publication or closure after arming. An absent or already closed
/// source supplies a pending notice and does not retain a receiver.
pub(crate) fn notice<T: Send + Sync + 'static>(
    source: Option<&watch::Receiver<T>>,
) -> Pin<Box<dyn Future<Output = ()> + Send>> {
    let Some(mut source) = source
        .filter(|source| source.has_changed().is_ok())
        .cloned()
    else {
        return Box::pin(std::future::pending());
    };
    source.borrow_and_update();
    Box::pin(async move {
        let _ = source.changed().await;
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        sync::Arc,
        task::{Context, Waker},
    };

    #[test]
    fn t2412_notice_uses_initial_snapshot_and_wakes_once_on_closure() {
        let mut context = Context::from_waker(Waker::noop());
        let (sender, source) = watch::channel(Arc::new(0));
        sender.send_replace(Arc::new(1));
        let mut now = notice(Some(&source));
        assert!(now.as_mut().poll(&mut context).is_pending());
        sender.send_replace(Arc::new(2));
        assert!(now.as_mut().poll(&mut context).is_ready());
        drop(now);

        let mut closure = notice(Some(&source));
        drop(sender);
        assert!(closure.as_mut().poll(&mut context).is_ready());
        drop(closure);
        let mut already_closed = notice(Some(&source));
        let last = Arc::downgrade(&source.borrow());
        drop(source);
        for _ in 0..3 {
            assert!(already_closed.as_mut().poll(&mut context).is_pending());
        }
        assert!(last.upgrade().is_none());
    }
}
