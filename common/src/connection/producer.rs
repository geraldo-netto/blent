//! One reusable producer allocation with no authority after the original owner drops.
use std::{
    ops::Deref,
    sync::{Arc, Mutex, Weak},
};

/// Owns the sole idle scratch buffer for a producer. The configured read
/// bound funds this allocation. Completed loans replace an empty slot only.
#[derive(Default)]
pub struct ProducerScratch(Arc<Mutex<Vec<u8>>>);

impl ProducerScratch {
    pub fn with_bytes<T>(&self, read: impl FnOnce(&mut Vec<u8>) -> T) -> T {
        read(&mut self.0.lock().unwrap())
    }

    /// The caller transferred the entire scratch buffer into exclusive ownership.
    pub fn loan(&self, bytes: Vec<u8>) -> ProducerBlock {
        ProducerBlock {
            bytes,
            owner: Some(Arc::downgrade(&self.0)),
        }
    }
}

/// A queued allocation. Refusal returns the original block and its return
/// identity intact. Ordinary drops, failures and unsent reservations do not recycle.
#[derive(Debug)]
pub struct ProducerBlock {
    bytes: Vec<u8>,
    owner: Option<Weak<Mutex<Vec<u8>>>>,
}

impl From<Vec<u8>> for ProducerBlock {
    fn from(bytes: Vec<u8>) -> Self {
        Self { bytes, owner: None }
    }
}

impl ProducerBlock {
    pub fn capacity(&self) -> usize {
        self.bytes.capacity()
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }

    /// Only the queue may return the allocation, after the final reserved fragment settles.
    pub(super) fn recycle(mut self) {
        let Some(owner) = self.owner.take().and_then(|owner| owner.upgrade()) else {
            return;
        };
        let mut scratch = owner.lock().unwrap();
        if scratch.capacity() == 0 {
            self.bytes.clear();
            *scratch = self.bytes;
        }
    }
}

impl Deref for ProducerBlock {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        &self.bytes
    }
}
