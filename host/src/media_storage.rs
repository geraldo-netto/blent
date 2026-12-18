//! T391: immutable bytes retain their full backing-allocation charge across slices.
use bytes::Bytes;
use std::ops::Deref;
use std::ops::{Bound, RangeBounds};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

pub struct Budget {
    limit: usize,
    used: AtomicUsize,
    peak: AtomicUsize,
}

impl Budget {
    pub fn new(limit: usize) -> Arc<Self> {
        Arc::new(Self {
            limit,
            used: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
        })
    }

    fn reserve(self: &Arc<Self>, bytes: usize) -> Option<Charge> {
        let old = self
            .used
            .try_update(Ordering::AcqRel, Ordering::Acquire, |used| {
                used.checked_add(bytes).filter(|total| *total <= self.limit)
            })
            .ok()?;
        self.peak.fetch_max(old + bytes, Ordering::Relaxed);
        Some(Charge {
            budget: self.clone(),
            bytes,
        })
    }

    pub fn usage(&self) -> (usize, usize) {
        (
            self.used.load(Ordering::Acquire),
            self.peak.load(Ordering::Relaxed),
        )
    }
}

impl Drop for Budget {
    fn drop(&mut self) {
        tracing::debug!(
            peak_bytes = self.peak.load(Ordering::Relaxed),
            "Encoded storage budget retired"
        );
    }
}

struct Charge {
    budget: Arc<Budget>,
    bytes: usize,
}

impl Drop for Charge {
    fn drop(&mut self) {
        self.budget.used.fetch_sub(self.bytes, Ordering::AcqRel);
    }
}

struct Backing {
    data: Bytes,
    bytes: usize,
    charge: Mutex<Option<Charge>>,
}

/// The raw Bytes never escapes this wrapper: cloning or slicing preserves the
/// backing identity and its charge, even when only one byte remains visible.
#[derive(Clone)]
pub struct MediaBytes {
    backing: Arc<Backing>,
    start: usize,
    end: usize,
}

impl Default for MediaBytes {
    fn default() -> Self {
        Self::owned(Bytes::new(), 0)
    }
}

impl MediaBytes {
    fn owned(data: Bytes, bytes: usize) -> Self {
        assert!(bytes >= data.len());
        let end = data.len();
        Self {
            backing: Arc::new(Backing {
                data,
                bytes,
                charge: Mutex::new(None),
            }),
            start: 0,
            end,
        }
    }

    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_static(data: &'static [u8]) -> Self {
        // Conservatively count static storage too; do not special-case tests.
        Self::owned(Bytes::from_static(data), data.len())
    }

    #[cfg(feature = "inproc-encoder")]
    pub fn copy_from_slice(data: &[u8]) -> Self {
        Self::owned(Bytes::copy_from_slice(data), data.len())
    }

    /// T402: callers must establish the complete retained data allocation,
    /// including padding; an arbitrary AVBufferRef view is not sufficient.
    #[cfg(feature = "inproc-encoder")]
    pub fn from_owner(owner: impl AsRef<[u8]> + Send + 'static, bytes: usize) -> Self {
        Self::owned(Bytes::from_owner(owner), bytes)
    }

    pub fn slice(&self, range: impl RangeBounds<usize>) -> Self {
        let start = match range.start_bound() {
            Bound::Included(&index) => index,
            Bound::Excluded(&index) => index.checked_add(1).expect("slice start overflow"),
            Bound::Unbounded => 0,
        };
        let end = match range.end_bound() {
            Bound::Included(&index) => index.checked_add(1).expect("slice end overflow"),
            Bound::Excluded(&index) => index,
            Bound::Unbounded => self.end - self.start,
        };
        assert!(
            start <= end && end <= self.end - self.start,
            "slice out of bounds"
        );
        Self {
            backing: self.backing.clone(),
            start: self.start + start,
            end: self.start + end,
        }
    }

    pub fn charge(&self, budget: &Arc<Budget>) -> bool {
        let mut charge = self.backing.charge.lock().unwrap();
        if let Some(charge) = charge.as_ref() {
            return Arc::ptr_eq(&charge.budget, budget);
        }
        *charge = budget.reserve(self.backing.bytes);
        charge.is_some()
    }
}

impl From<Vec<u8>> for MediaBytes {
    fn from(data: Vec<u8>) -> Self {
        let bytes = data.capacity();
        Self::owned(Bytes::from(data), bytes)
    }
}

impl Deref for MediaBytes {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        &self.backing.data[self.start..self.end]
    }
}
impl AsRef<[u8]> for MediaBytes {
    fn as_ref(&self) -> &[u8] {
        self.deref()
    }
}
impl PartialEq for MediaBytes {
    fn eq(&self, other: &Self) -> bool {
        if Arc::ptr_eq(&self.backing, &other.backing)
            && (self.start, self.end) == (other.start, other.end)
        {
            return true;
        }
        self.as_ref() == other.as_ref()
    }
}
impl Eq for MediaBytes {}
impl std::fmt::Debug for MediaBytes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.start == 0 && self.end == self.backing.data.len() {
            self.backing.data.fmt(f)
        } else {
            self.backing.data.slice(self.start..self.end).fmt(f)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn t2614_first_view_keeps_the_original_backing_without_allocating() {
        let bytes = vec![17; 256].into_boxed_slice().into_vec();
        let pointer = bytes.as_ptr();
        let data = MediaBytes::from(bytes);
        let (view, measured) = crate::allocation_probe::measure(|| data.slice(8..=15));
        assert_eq!(view.as_ref(), [17; 8]);
        assert_eq!(view.as_ptr(), pointer.wrapping_add(8));
        assert_eq!(
            measured.allocations, 0,
            "T2614 first slice should only retain its owner"
        );
        assert_eq!(measured.requested_bytes, 0);
    }

    #[test]
    fn t2614_nested_ranges_use_the_visible_extent() {
        let bytes = b"0123456789";
        let data = MediaBytes::from_static(bytes);
        let view = data.slice(2..8);
        for start in 0..=view.len() {
            for end in start..=view.len() {
                let range = (Bound::Included(start), Bound::Excluded(end));
                assert_eq!(view.slice(range).as_ref(), &bytes[2 + start..2 + end]);
            }
        }
        let range = (Bound::Excluded(2), Bound::Included(4));
        assert_eq!(view.slice(range).as_ref(), b"56");
        assert_eq!(view.slice(..).as_ref(), view.as_ref());
        assert_eq!(format!("{view:?}"), r#"b"234567""#);
    }

    #[test]
    fn t2614_rejects_reversed_oversized_and_overflowing_view_bounds() {
        let data = MediaBytes::from_static(b"0123456789").slice(2..8);
        for range in [
            (Bound::Included(4), Bound::Excluded(3)),
            (Bound::Unbounded, Bound::Excluded(7)),
            (Bound::Excluded(usize::MAX), Bound::Unbounded),
            (Bound::Unbounded, Bound::Included(usize::MAX)),
        ] {
            assert!(std::panic::catch_unwind(|| data.slice(range)).is_err());
        }
    }

    #[test]
    fn t2527_equality_uses_the_visible_bytes_for_distinct_views() {
        let data = MediaBytes::from(b"abcabcxyz".to_vec());
        let first = data.slice(..3);
        assert_eq!(first, data.slice(..3));
        assert_eq!(first, data.slice(3..6));
        assert_eq!(first, MediaBytes::from(b"abc".to_vec()));
        assert_ne!(first, data.slice(..2));
        assert_ne!(first, data.slice(6..));
        assert_eq!(data.slice(..0), data.slice(3..3));
    }

    #[test]
    fn t497_debug_view_and_retirement_do_not_change_storage_ownership() {
        let data = MediaBytes::from(vec![1, 2, 255]);
        let budget = Budget::new(3);
        assert!(data.charge(&budget));
        assert_eq!(format!("{data:?}"), "b\"\\x01\\x02\\xff\"");
        assert_eq!(budget.usage(), (3, 3));
        drop(data);
        assert_eq!(budget.usage(), (0, 3));
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::DEBUG)
            .with_writer(std::io::sink)
            .finish();
        tracing::subscriber::with_default(subscriber, || drop(budget));
    }

    #[test]
    fn t391_slice_retains_full_capacity_once_until_final_release() {
        let budget = Budget::new(4096);
        let mut source = Vec::with_capacity(4096);
        source.extend_from_slice(b"small visible data");
        let data = MediaBytes::from(source);
        let slice = data.slice(1..2);
        assert!(slice.charge(&budget));
        assert!(data.charge(&budget));
        assert_eq!(budget.usage(), (4096, 4096));
        drop(data);
        assert_eq!(slice.as_ref(), b"m");
        assert_eq!(budget.usage().0, 4096);
        assert!(!MediaBytes::from_static(b"x").charge(&budget));
        drop(slice);
        assert_eq!(budget.usage(), (0, 4096));
        assert!(MediaBytes::from_static(b"x").charge(&budget));
        assert_eq!(budget.usage(), (0, 4096));
    }

    #[test]
    fn t391_shared_backing_cannot_escape_to_an_unaccounted_session() {
        let data = MediaBytes::from(vec![1; 32]);
        let first = Budget::new(32);
        let second = Budget::new(32);
        assert!(data.charge(&first));
        assert!(!data.clone().charge(&second));
        assert_eq!(first.usage().0, 32);
        assert_eq!(second.usage().0, 0);
    }

    #[test]
    fn t2528_concurrent_slices_share_one_charge_after_a_refusal() {
        let budget = Budget::new(16);
        let blocker = MediaBytes::from(vec![0; 16]);
        let data = MediaBytes::from(vec![1; 16]);
        assert!(blocker.charge(&budget));
        assert!(!data.charge(&budget));
        drop(blocker);

        let gate = std::sync::Barrier::new(4);
        std::thread::scope(|scope| {
            let workers = (0..4).map(|offset| data.slice(offset..=offset));
            let admitted: Vec<_> = workers
                .map(|view| {
                    let (budget, gate) = (&budget, &gate);
                    scope.spawn(move || {
                        gate.wait();
                        assert!(view.charge(budget));
                    })
                })
                .collect();
            for worker in admitted {
                worker.join().unwrap();
            }
        });
        assert_eq!(budget.usage(), (16, 16));
        let foreign = Budget::new(16);
        assert!(!data.slice(1..2).charge(&foreign));
        assert_eq!(foreign.usage(), (0, 0));
        drop(data);
        assert_eq!(budget.usage(), (0, 16));
    }

    #[test]
    fn t2528_concurrent_foreign_budgets_leave_no_failed_reservation() {
        let first = Budget::new(16);
        let second = Budget::new(16);
        let gate = std::sync::Barrier::new(2);
        let data = MediaBytes::from(vec![1; 16]);
        let (first_admitted, second_admitted) = std::thread::scope(|scope| {
            let left = scope.spawn(|| {
                gate.wait();
                data.slice(..1).charge(&first)
            });
            let right = scope.spawn(|| {
                gate.wait();
                data.slice(1..2).charge(&second)
            });
            (left.join().unwrap(), right.join().unwrap())
        });
        assert_ne!(first_admitted, second_admitted);
        let first_bytes = usize::from(first_admitted) * 16;
        let second_bytes = usize::from(second_admitted) * 16;
        assert_eq!(first.usage(), (first_bytes, first_bytes));
        assert_eq!(second.usage(), (second_bytes, second_bytes));
        drop(data);
        assert_eq!(first.usage(), (0, first_bytes));
        assert_eq!(second.usage(), (0, second_bytes));
    }
}
