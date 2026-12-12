use super::*;
use crate::{accessory::Owner, secure_connection::IdentityRecord};
use blent_config::retirement::{Admission, Pool};
use std::{future::Future, pin::Pin};

struct Native(Admission);
impl Owner for Native {
    fn completion(&self) -> Completion {
        self.0.completion()
    }
    fn retire(self: Box<Self>) -> Pin<Box<dyn Future<Output = Result<()>> + Send>> {
        Box::pin(async move {
            drop(self);
            Ok(())
        })
    }
}
fn resource() -> (Resource, tokio::io::DuplexStream) {
    let (stream, peer) = tokio::io::duplex(8192);
    (
        Resource {
            stream: Box::new(stream),
            owner: Box::new(Native(Pool::new(1).unwrap().reserve().unwrap())),
        },
        peer,
    )
}
fn start_fixture(resource: Resource, settings: Settings) -> Result<Handle> {
    Handle::start_factory(&Pool::new(1)?, move || Ok(resource), settings)
}

fn settings() -> Settings {
    Settings {
        resource_timeout: AdmissionTimeout::default(),
        tls_timeout: blent_config::connection::handshake::Timeout::default(),
        identity: Arc::new(Identity::load(IdentityRecord::generate().unwrap()).unwrap()),
        limits: Limits::default(),
        block: 65536,
        setup_timeout: Duration::from_secs(1),
        approval_timeout: Duration::from_secs(120),
        origin: Instant::now(),
    }
}
#[tokio::test]
async fn t853_cancelled_discovery_drops_task_and_native_resource() {
    let (resource, _peer) = resource();
    let mut handle = start_fixture(resource, settings()).unwrap();
    let native = handle.native_completion();
    let task = handle.task_completion();
    assert!(!native.is_complete());
    handle.stop();
    assert!(tokio::time::timeout(
        Duration::from_secs(2),
        std::future::poll_fn(|cx| handle.poll_next(cx))
    )
    .await
    .unwrap()
    .is_err());
    drop(handle);
    task.settled_within(Duration::from_secs(2)).await.unwrap();
    native.settled_within(Duration::from_secs(2)).await.unwrap();
}
#[tokio::test]
async fn t853_t2375_invalid_setup_fails_without_native_leak() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let stopped = Arc::new(AtomicBool::new(false));
    let resource = factory::delayed(stopped.clone());
    let inner = resource.owner.completion();
    let pool = Pool::new(1).unwrap();
    let mut options = settings();
    options.setup_timeout = Duration::ZERO;
    let mut handle = Handle::start_factory(&pool, move || Ok(resource), options).unwrap();
    let native = handle.native_completion();
    assert!(tokio::time::timeout(
        Duration::from_secs(2),
        std::future::poll_fn(|cx| handle.poll_next(cx))
    )
    .await
    .unwrap()
    .is_err());
    let native_pending = !native.is_complete();
    let inner_pending = !inner.is_complete();
    let capacity_held = pool.reserve().is_err();
    stopped.store(true, Ordering::SeqCst);
    assert!(native_pending);
    assert!(inner_pending);
    assert!(capacity_held);
    native.settled_within(Duration::from_secs(3)).await.unwrap();
    assert!(inner.is_complete());
    assert!(pool.reserve().is_ok());
    assert!(now(Instant::now()).unwrap() < 1000);
    let (out, _input) = mpsc::channel(1);
    let peer = PeerId::parse("a".repeat(64)).unwrap();
    emit(&out, Event::Identified(peer.clone())).unwrap();
    assert!(emit(&out, Event::Identified(peer)).is_err());
}

#[tokio::test]
async fn t853_repeated_link_next_after_task_completion_does_not_panic() {
    use futures_util::FutureExt;
    let (resource, _peer) = resource();
    let mut options = settings();
    options.setup_timeout = Duration::ZERO;
    let mut handle = start_fixture(resource, options).unwrap();
    let (_keep_open, receiver) = mpsc::channel(1);
    handle.events = receiver;
    assert!(tokio::time::timeout(
        Duration::from_secs(3),
        std::future::poll_fn(|cx| handle.poll_next(cx))
    )
    .await
    .unwrap()
    .is_err());
    let result = tokio::time::timeout(
        Duration::from_secs(3),
        std::panic::AssertUnwindSafe(std::future::poll_fn(|cx| handle.poll_next(cx)))
            .catch_unwind(),
    )
    .await
    .unwrap();
    assert!(result.is_ok(), "completed task was polled again");
    assert!(result.unwrap().is_err());
}

mod factory;
mod handshake;

mod timeout;
