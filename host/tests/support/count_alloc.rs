//! Measure allocations on the thread that owns the test's measurement scope.
use std::{
    alloc::{GlobalAlloc, Layout, System},
    cell::Cell,
    marker::PhantomData,
    rc::Rc,
};

#[derive(Clone, Copy, Default)]
pub(super) struct Totals {
    pub allocations: u64,
    pub bytes: u64,
}

thread_local! {
    static MEASUREMENT: Cell<Option<Totals>> = const { Cell::new(None) };
}

pub(super) struct Measurement(PhantomData<Rc<()>>);

impl Measurement {
    pub(super) fn begin() -> Self {
        MEASUREMENT.with(|scope| {
            assert!(
                scope.get().is_none(),
                "allocation measurement already active"
            );
            scope.set(Some(Totals::default()));
        });
        Self(PhantomData)
    }

    pub(super) fn finish(self) -> Totals {
        MEASUREMENT.with(|scope| scope.take().expect("active allocation measurement"))
    }
}

impl Drop for Measurement {
    fn drop(&mut self) {
        let _ = MEASUREMENT.try_with(|scope| scope.set(None));
    }
}

fn record(size: usize) {
    // Const TLS needs no allocation. Skip recording when the thread's TLS has retired.
    let _ = MEASUREMENT.try_with(|scope| {
        if let Some(mut totals) = scope.get() {
            totals.allocations = totals.allocations.saturating_add(1);
            totals.bytes = totals.bytes.saturating_add(size as u64);
            scope.set(Some(totals));
        }
    });
}

struct Count;

unsafe impl GlobalAlloc for Count {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        record(layout.size());
        System.alloc(layout)
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        record(layout.size());
        System.alloc_zeroed(layout)
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        System.dealloc(pointer, layout)
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        record(size);
        System.realloc(pointer, layout, size)
    }
}

#[global_allocator]
static ALLOCATOR: Count = Count;
