//! Bounded retirement ownership, independent of process/thread/task adapters.
//! Reserve before starting a resource. Transfer its admission together with its
//! owner; release capacity only after observation and destruction both complete.
use std::{
    io,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc, Arc,
    },
};

#[cfg(test)]
use std::time::Duration;

pub mod observations;
mod pool_cache;
pub use pool_cache::PoolCache;

/// Implementations must poll without blocking. True confirms actual completion,
/// including any required join/reap. A deadline alone must never return true.
pub trait Observe: Send + 'static {
    fn poll_complete(&mut self) -> bool;
    /// Terminal unknown obligations have no future observation path. Keep their
    /// admission and owner forever; do not wake merely to retry a settled failure.
    fn quarantined(&self) -> bool {
        false
    }
}
#[derive(Clone, Debug)]
pub struct Completion(Arc<AtomicBool>);
impl Completion {
    pub fn is_complete(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
    #[cfg(feature = "commands")]
    pub async fn settled(&self) {
        wait_for_settlement(|| self.is_complete()).await
    }

    #[cfg(feature = "commands")]
    pub async fn settled_within(
        &self,
        budget: std::time::Duration,
    ) -> Result<(), tokio::time::error::Elapsed> {
        tokio::time::timeout(budget, self.settled()).await
    }
}

/// Poll an original proof or a bounded set of proofs. Each waiter owns only
/// its cadence. Cancelling the wait leaves every native admission intact.
#[cfg(feature = "commands")]
pub async fn wait_for_settlement(mut settled: impl FnMut() -> bool) {
    let mut cadence = crate::idle_wait::Backoff::retirement();
    while !settled() {
        tokio::time::sleep(cadence.next()).await;
    }
}

/// Returned by consuming a resource controller. Complete is for an owner that
/// has synchronously settled all work; Pending retains the original admission's
/// exact native exit/join evidence. Neither logical Stop nor a deadline suffices.
pub enum Fence {
    Complete,
    Pending(Completion),
}
impl Fence {
    pub fn is_complete(&self) -> bool {
        match self {
            Self::Complete => true,
            Self::Pending(completion) => completion.is_complete(),
        }
    }
}

#[cfg(test)]
mod fence_tests {
    use super::*;

    #[cfg(feature = "commands")]
    #[tokio::test(start_paused = true)]
    async fn t2169_timeout_and_waiter_cancellation_preserve_original_admission() {
        let pool = Pool::new(1).unwrap();
        let owner = pool.reserve().unwrap();
        let proof = owner.completion();
        assert!(proof
            .settled_within(Duration::from_millis(12))
            .await
            .is_err());
        assert!(!proof.is_complete());
        assert!(pool.reserve().is_err());
        let observer = proof.clone();
        let waiter = tokio::spawn(async move { observer.settled().await });
        tokio::task::yield_now().await;
        assert!(!waiter.is_finished());
        drop(owner);
        waiter.await.unwrap();
        assert!(proof.settled_within(Duration::ZERO).await.is_ok());
        assert!(pool.reserve().is_ok());
    }

    #[test]
    fn t1272_consumed_owner_fence_preserves_original_admission() {
        assert!(Fence::Complete.is_complete());
        let pool = Pool::new(1).unwrap();
        let admission = pool.reserve().unwrap();
        let fence = Fence::Pending(admission.completion());
        assert!(!fence.is_complete());
        assert!(pool.reserve().is_err());
        drop(admission);
        assert!(fence.is_complete());
        assert_eq!(pool.active(), 0);
    }
}
#[derive(Debug)]
struct State {
    capacity: usize,
    used: AtomicUsize,
    retired: mpsc::Sender<Record>,
}
#[derive(Clone, Debug)]
pub struct Pool(Arc<State>);
impl Pool {
    pub fn new(capacity: usize) -> io::Result<Self> {
        if !(1..=4096).contains(&capacity) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Resource capacity must be 1..4096",
            ));
        }
        let (retired, receiver) = mpsc::channel();
        std::thread::Builder::new()
            .name("blent-retirement".into())
            .spawn(move || reap(receiver))?;
        Ok(Self(Arc::new(State {
            capacity,
            used: AtomicUsize::new(0),
            retired,
        })))
    }
    pub fn capacity(&self) -> usize {
        self.0.capacity
    }
    pub fn active(&self) -> usize {
        self.0.used.load(Ordering::Acquire)
    }
    pub fn reserve(&self) -> io::Result<Admission> {
        self.0
            .used
            .try_update(Ordering::AcqRel, Ordering::Acquire, |used| {
                (used < self.0.capacity).then_some(used + 1)
            })
            .map_err(|_| {
                io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "Resources still active or retiring",
                )
            })?;
        Ok(Admission {
            pool: self.clone(),
            complete: Completion(Arc::new(AtomicBool::new(false))),
        })
    }
}
#[derive(Debug)]
pub struct Admission {
    pool: Pool,
    complete: Completion,
}
impl Admission {
    pub fn completion(&self) -> Completion {
        self.complete.clone()
    }
    pub fn retain(self, resource: impl Observe) {
        let sender = self.pool.0.retired.clone();
        // At most capacity records exist, because each owns a prior admission.
        assert!(
            sender
                .send(Record {
                    resource: Some(Box::new(resource)),
                    _admission: self,
                    poisoned: false,
                    failures: None,
                })
                .is_ok(),
            "Retirement owner outlives admissions"
        );
    }
}
impl Drop for Admission {
    fn drop(&mut self) {
        self.pool.0.used.fetch_sub(1, Ordering::AcqRel);
        self.complete.0.store(true, Ordering::Release);
    }
}
pub(crate) struct ContainedPanic {
    pub(crate) _work: Box<dyn std::any::Any + Send>,
    pub(crate) _report: std::thread::Result<()>,
}

/// The caller retains the captured payloads with the quarantined admission.
/// Reporting runs separately so its panic cannot unwind through the first one.
pub(crate) fn contain<T>(
    work: impl FnOnce() -> T,
    report: impl FnOnce(),
) -> Result<T, ContainedPanic> {
    use std::panic::{catch_unwind, AssertUnwindSafe};

    catch_unwind(AssertUnwindSafe(work)).map_err(|payload| ContainedPanic {
        _work: payload,
        _report: catch_unwind(AssertUnwindSafe(report)),
    })
}
struct Record {
    resource: Option<Box<dyn Observe>>,
    _admission: Admission,
    poisoned: bool,
    // At most one adapter/report pair per admitted, permanently quarantined owner.
    // Payload destructors are arbitrary code; never drop them on the reaper.
    failures: Option<ContainedPanic>,
}
impl Record {
    fn poll(&mut self) -> bool {
        if self.poisoned {
            return false;
        }
        let outcome = contain(
            || {
                if !self.resource.as_mut().unwrap().poll_complete() {
                    self.poisoned = self.resource.as_ref().unwrap().quarantined();
                    return false;
                }
                drop(self.resource.take());
                true
            },
            || tracing::error!("Retirement adapter panicked; capacity remains quarantined"),
        );
        match outcome {
            Ok(complete) => complete,
            Err(panic) => {
                self.poisoned = true;
                self.failures = Some(panic);
                false
            }
        }
    }
}
fn pollable(pending: &[Record]) -> bool {
    pending.iter().any(|record| !record.poisoned)
}

fn reap(receiver: mpsc::Receiver<Record>) {
    let mut pending: Vec<Record> = Vec::new();
    let mut backoff = crate::idle_wait::Backoff::retirement();
    loop {
        let message = if !pollable(&pending) {
            receiver
                .recv()
                .map_err(|_| mpsc::RecvTimeoutError::Disconnected)
        } else {
            receiver.recv_timeout(backoff.next())
        };
        let admitted = message.is_ok();
        let count = pending.len();
        if !reap_message(message, &mut pending) {
            return;
        }
        if admitted || pending.len() < count {
            backoff.reset();
        }
    }
}
// Dispatch only completed receives. Keeping this boundary after the blocking
// receive also makes live observer coverage snapshots consistent: an unfinished
// receive must not count as entry into the following match's inferred arms.
fn reap_message(
    message: Result<Record, mpsc::RecvTimeoutError>,
    pending: &mut Vec<Record>,
) -> bool {
    match message {
        Ok(record) => pending.push(record),
        Err(mpsc::RecvTimeoutError::Disconnected) => return false,
        Err(mpsc::RecvTimeoutError::Timeout) => {}
    }
    reap_ready(pending);
    true
}
fn reap_ready(pending: &mut Vec<Record>) {
    for index in (0..pending.len()).rev() {
        if pending[index].poll() {
            pending.swap_remove(index);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    pub(super) struct Held(pub(super) Arc<AtomicBool>);
    impl Observe for Held {
        fn poll_complete(&mut self) -> bool {
            self.0.load(Ordering::Acquire)
        }
    }
    pub(super) fn complete(ticket: &Completion) {
        let end = std::time::Instant::now() + Duration::from_secs(2);
        while !ticket.is_complete() {
            assert!(std::time::Instant::now() < end);
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    #[test]
    fn t841_completed_messages_preserve_retirement_ownership() {
        let pool = Pool::new(2).unwrap();
        let held = Arc::new(AtomicBool::new(false));
        let admission = pool.reserve().unwrap();
        let completion = admission.completion();
        let record = Record {
            resource: Some(Box::new(Held(held.clone()))),
            _admission: admission,
            poisoned: false,
            failures: None,
        };
        let mut pending = Vec::new();
        assert!(reap_message(Ok(record), &mut pending));
        assert_eq!(pending.len(), 1);
        assert!(pollable(&pending));
        assert!(!completion.is_complete());
        assert!(reap_message(
            Err(mpsc::RecvTimeoutError::Timeout),
            &mut pending
        ));
        assert!(!completion.is_complete());
        held.store(true, Ordering::Release);
        assert!(reap_message(
            Err(mpsc::RecvTimeoutError::Timeout),
            &mut pending
        ));
        assert!(completion.is_complete());
        assert!(pending.is_empty());

        let admission = pool.reserve().unwrap();
        let quarantined = admission.completion();
        let broken = Record {
            resource: Some(Box::new(Broken)),
            _admission: admission,
            poisoned: false,
            failures: None,
        };
        assert!(reap_message(Ok(broken), &mut pending));
        assert!(reap_message(
            Err(mpsc::RecvTimeoutError::Timeout),
            &mut pending
        ));
        assert_eq!(pending.len(), 1);
        assert!(!quarantined.is_complete());
        assert!(
            !pollable(&pending),
            "T1529 quarantined records must suspend observation"
        );
        assert!(!reap_message(
            Err(mpsc::RecvTimeoutError::Disconnected),
            &mut pending
        ));
        assert!(!quarantined.is_complete());
        // Production never disconnects while records own admissions. Retain the
        // deliberately poisoned owner in this direct-dispatch test as well.
        std::mem::forget(pending);
    }
    #[test]
    fn t814_retirement_retains_capacity_and_siblings_progress() {
        let pool = Pool::new(2).unwrap();
        let held = Arc::new(AtomicBool::new(false));
        let slot = pool.reserve().unwrap();
        let first = slot.completion();
        slot.retain(Held(held.clone()));
        let slot = pool.reserve().unwrap();
        let second = slot.completion();
        assert!(pool.reserve().is_err());
        assert_eq!(pool.active(), 2);
        slot.retain(Held(Arc::new(AtomicBool::new(true))));
        complete(&second);
        assert_eq!(pool.active(), 1);
        assert!(!first.is_complete());
        held.store(true, Ordering::Release);
        complete(&first);
        assert_eq!(pool.active(), 0);
        let slot = pool.reserve().unwrap();
        let unused = slot.completion();
        drop(slot);
        complete(&unused);
    }
    #[test]
    fn t814_capacity_boundaries_reject_invalid_values() {
        for n in [0, 4097, usize::MAX] {
            assert!(Pool::new(n).is_err());
        }
        for n in [1, 2, 64, 128, 4096] {
            assert_eq!(Pool::new(n).unwrap().active(), 0);
        }
    }
    struct Broken;
    impl Observe for Broken {
        fn poll_complete(&mut self) -> bool {
            panic!("T814 observation failure");
        }
    }
    #[test]
    fn t814_panicking_adapter_keeps_its_slot_without_stalling_siblings() {
        let pool = Pool::new(2).unwrap();
        let slot = pool.reserve().unwrap();
        let bad = slot.completion();
        slot.retain(Broken);
        let slot = pool.reserve().unwrap();
        let good = slot.completion();
        slot.retain(Held(Arc::new(AtomicBool::new(true))));
        complete(&good);
        assert!(!bad.is_complete());
        assert_eq!(pool.active(), 1);
    }
}

#[cfg(test)]
mod idle_tests {
    use super::*;
    struct Counted {
        calls: Arc<AtomicUsize>,
        done: Arc<AtomicBool>,
    }
    impl Observe for Counted {
        fn poll_complete(&mut self) -> bool {
            self.calls.fetch_add(1, Ordering::Relaxed);
            self.done.load(Ordering::Acquire)
        }
    }
    #[test]
    fn t1529_idle_retirement_backs_off_without_releasing_original_admission() {
        let pool = Pool::new(1).unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let done = Arc::new(AtomicBool::new(false));
        let admission = pool.reserve().unwrap();
        let completion = admission.completion();
        admission.retain(Counted {
            calls: calls.clone(),
            done: done.clone(),
        });
        std::thread::sleep(Duration::from_secs(1));
        let observed = calls.load(Ordering::Relaxed);
        assert_eq!(pool.active(), 1);
        assert!(!completion.is_complete());
        done.store(true, Ordering::Release);
        tests::complete(&completion);
        assert!(observed <= 20, "T1529 idle observation calls: {observed}");
    }
}

#[cfg(test)]
mod reporting_tests {
    use super::*;
    struct Payload(Arc<AtomicUsize>);
    impl Drop for Payload {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::Relaxed);
            panic!("T1812 payload destructor must not run");
        }
    }
    struct Broken(Arc<AtomicUsize>);
    impl Observe for Broken {
        fn poll_complete(&mut self) -> bool {
            std::panic::panic_any(Payload(self.0.clone()));
        }
    }
    fn broken_writer() -> std::io::Sink {
        panic!("T1812 subscriber failed");
    }
    #[test]
    fn t1812_subscriber_failure_cannot_unwind_the_quarantined_owner() {
        let pool = Pool::new(2).unwrap();
        let drops = Arc::new(AtomicUsize::new(0));
        let mut record = Record {
            resource: Some(Box::new(Broken(drops.clone()))),
            _admission: pool.reserve().unwrap(),
            poisoned: false,
            failures: None,
        };
        let completion = record._admission.completion();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(broken_writer)
            .finish();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            tracing::subscriber::with_default(subscriber, || record.poll())
        }));
        assert!(!completion.is_complete());
        assert_eq!(pool.active(), 1);
        let retained = record.resource.is_some();
        assert!(!record.poll());
        assert_eq!(drops.load(Ordering::Relaxed), 0);
        assert!(record.failures.as_ref().unwrap()._report.is_err());
        std::mem::forget(record); // Unknown adapter obligations remain funded.
        assert!(retained);
        assert!(
            matches!(result, Ok(false)),
            "T1812 reporting escaped the reaper"
        );
        let sibling = pool.reserve().unwrap();
        let done = sibling.completion();
        sibling.retain(tests::Held(Arc::new(AtomicBool::new(true))));
        tests::complete(&done);
    }
}
