//! Linux clocks and owned start barriers for isolated benchmark workers.
#![allow(dead_code)] // Each scratch program uses a subset.

use std::{
    mem::MaybeUninit,
    sync::{Arc, Barrier},
    time::Instant,
};

pub(super) fn clock_ns(clock: libc::clockid_t) -> u64 {
    let mut stamp = MaybeUninit::<libc::timespec>::uninit();
    assert_eq!(unsafe { libc::clock_gettime(clock, stamp.as_mut_ptr()) }, 0);
    let stamp = unsafe { stamp.assume_init() };
    stamp.tv_sec as u64 * 1_000_000_000 + stamp.tv_nsec as u64
}

pub(super) fn resource_usage(who: libc::c_int) -> libc::rusage {
    let mut usage = MaybeUninit::<libc::rusage>::uninit();
    assert_eq!(unsafe { libc::getrusage(who, usage.as_mut_ptr()) }, 0);
    unsafe { usage.assume_init() }
}

pub(super) fn timeval_us(time: libc::timeval) -> i64 {
    time.tv_sec * 1_000_000 + time.tv_usec
}

pub(super) fn elapsed_ns(start: Instant) -> u64 {
    start.elapsed().as_nanos() as u64
}

pub(super) fn start_barrier(workers: usize, coordinator: bool) -> Arc<Barrier> {
    assert!(workers > 0, "a start barrier needs at least one worker");
    let participants = workers
        .checked_add(usize::from(coordinator))
        .expect("start barrier participant count overflow");
    Arc::new(Barrier::new(participants))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn t2260_controller_release_starts_waiting_worker() {
        let barrier = start_barrier(1, true);
        let worker_gate = barrier.clone();
        let (ready, admitted) = mpsc::channel();
        let (complete, received) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            ready.send(()).unwrap();
            worker_gate.wait();
            complete.send(()).unwrap();
        });
        admitted.recv().unwrap();
        assert_eq!(received.try_recv(), Err(mpsc::TryRecvError::Empty));
        barrier.wait();
        worker.join().unwrap();
        received.recv().unwrap();
    }

    #[test]
    fn t2260_rejects_empty_and_overflowing_barriers() {
        assert!(std::panic::catch_unwind(|| start_barrier(0, true)).is_err());
        assert!(std::panic::catch_unwind(|| start_barrier(usize::MAX, true)).is_err());
    }

    #[test]
    fn t2260_distinguishes_native_process_and_thread_measurement() {
        for (clock, who) in [
            (libc::CLOCK_PROCESS_CPUTIME_ID, libc::RUSAGE_SELF),
            (libc::CLOCK_THREAD_CPUTIME_ID, libc::RUSAGE_THREAD),
        ] {
            let before = clock_ns(clock);
            let usage = resource_usage(who);
            assert!(clock_ns(clock) >= before);
            assert!(timeval_us(usage.ru_utime) >= 0);
        }
        let start = Instant::now();
        let before = elapsed_ns(start);
        assert!(elapsed_ns(start) >= before);
    }
}
