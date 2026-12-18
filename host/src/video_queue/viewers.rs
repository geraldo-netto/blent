//! Original receiver membership and borrowed capability sources. No copied grants.
use crate::capture_contract::{
    LivenessCapability, Signal, ViewerActivity, ViewerMembership, ViewerPresence,
};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc, Mutex, Weak,
};
use tokio::{sync::watch, time::Instant};

pub(super) struct Entry {
    capability: Option<Arc<dyn LivenessCapability>>,
    admitted: bool,
}

pub(super) struct Registry {
    members: Mutex<Members>,
    pub(super) epoch: AtomicU64,
    changes: watch::Sender<()>,
    grace: std::time::Duration,
}

#[derive(Default)]
struct Members {
    entries: Vec<Weak<Entry>>,
    continuity: Arc<()>,
    /// T2505: an admitted group without viewers stays present until this deadline.
    held_until: Option<Instant>,
}

impl Members {
    fn held(&self, now: Instant) -> Option<Instant> {
        self.held_until
            .filter(|until| self.entries.is_empty() && now < *until)
    }

    fn presence(&self, now: Instant) -> ViewerPresence {
        // A held group counts as one viewer; it has no liveness source.
        let held = self.held(now).is_some();
        ViewerPresence::new(
            self.entries.len().max(usize::from(held)),
            self.continuity.clone(),
        )
    }

    fn liveness_ready(&self) -> bool {
        !self.entries.is_empty()
            && self.entries.iter().all(|entry| {
                entry.upgrade().is_some_and(|entry| {
                    entry
                        .capability
                        .as_ref()
                        .is_some_and(|source| source.supported())
                })
            })
    }
}

impl Registry {
    pub(super) fn new(grace: std::time::Duration) -> Arc<Self> {
        Arc::new(Self {
            members: Mutex::new(Members::default()),
            epoch: Default::default(),
            changes: watch::channel(()).0,
            grace,
        })
    }

    pub(super) fn add(
        &self,
        capability: Option<Arc<dyn LivenessCapability>>,
        admitted: bool,
    ) -> Arc<Entry> {
        let entry = Arc::new(Entry {
            capability,
            admitted,
        });
        let mut members = self.members.lock().unwrap();
        if members.entries.is_empty() && members.held(Instant::now()).is_none() {
            members.continuity = Arc::new(());
        }
        members.held_until = None;
        members.entries.push(Arc::downgrade(&entry));
        self.changes.send_modify(|_| {});
        entry
    }

    pub(super) fn remove(
        &self,
        original: &Arc<Entry>,
        receiver: &mut Option<tokio::sync::broadcast::Receiver<crate::media::VideoPacket>>,
    ) {
        // Retire actual subscription and membership together. Observation futures
        // may retain the source, but cannot retain membership after owner drop.
        let mut members = self.members.lock().unwrap();
        drop(receiver.take());
        let admitted = original.admitted;
        let original = Arc::downgrade(original);
        members
            .entries
            .retain(|entry| !Weak::ptr_eq(entry, &original));
        if members.entries.is_empty() && admitted && !self.grace.is_zero() {
            members.held_until = Instant::now().checked_add(self.grace);
        }
        self.changes.send_modify(|_| {});
    }
}

impl ViewerActivity for Registry {
    fn presence(&self) -> Option<ViewerPresence> {
        let members = self.members.lock().unwrap();
        Some(members.presence(Instant::now()))
    }

    fn epoch(&self) -> u64 {
        self.epoch.load(Ordering::Acquire)
    }

    fn membership(&self) -> ViewerMembership {
        let members = self.members.lock().unwrap();
        ViewerMembership {
            presence: Some(members.presence(Instant::now())),
            liveness_ready: members.liveness_ready(),
        }
    }

    fn changed(&self) -> Signal<'static> {
        // Arm structural observation before inspecting membership; arm each
        // original source before the caller reads current liveness readiness.
        let mut structural = self.changes.subscribe();
        let mut signals = vec![Box::pin(async move {
            let _ = structural.changed().await;
        }) as Signal<'static>];
        let members = self.members.lock().unwrap();
        if let Some(until) = members.held(Instant::now()) {
            // Lazy: the timer is created inside the runtime that polls it.
            signals.push(Box::pin(async move {
                tokio::time::sleep_until(until).await;
            }));
        }
        for entry in members.entries.iter().filter_map(Weak::upgrade) {
            if let Some(source) = &entry.capability {
                signals.push(source.changed());
            }
        }
        drop(members);
        Box::pin(async move {
            futures_util::future::select_all(signals).await;
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn t1041_retired_entries_are_removed_even_while_original_notices_survive() {
        let (video, initial) =
            crate::video_queue::channel(8, Default::default(), Default::default());
        drop(initial);
        for _ in 0..1000 {
            let original = video.subscribe(None).unwrap();
            assert_eq!(video.viewers.members.lock().unwrap().entries.len(), 1);
            let retained_notice = video.viewers.changed();
            drop(original);
            assert_eq!(video.viewers.members.lock().unwrap().entries.len(), 0);
            assert_eq!(video.receiver_count(), 0);
            drop(retained_notice);
        }
    }
}

#[cfg(test)]
mod exhaustion_tests;

#[cfg(test)]
mod grace_tests;
