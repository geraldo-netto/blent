//! PipeWire driver-clock adapter; no callback IO, allocation or blocking.
use blent_config::audio::ClockSample;
use pipewire::spa::sys;

#[derive(Default)]
pub(super) struct Clock {
    pointer: *const sys::spa_io_clock,
    epoch: u64,
    signature: Option<(u32, u32, u32)>,
}
impl Clock {
    pub(super) fn position(&mut self, id: u32, pointer: *mut std::ffi::c_void, size: u32) {
        if id != sys::SPA_IO_Position {
            return;
        }
        let minimum = std::mem::offset_of!(sys::spa_io_clock, duration) + 8;
        self.pointer = if size as usize >= minimum {
            pointer.cast()
        } else {
            std::ptr::null()
        };
        self.epoch = self.epoch % i64::MAX as u64 + 1;
        self.signature = None;
    }
    pub(super) fn sample(&mut self) -> Option<ClockSample> {
        if self.pointer.is_null() {
            return None;
        }
        // The pointer lifetime ends at io_changed. Read only the checked prefix.
        let (id, flags, rate, frames, nanos) = unsafe {
            (
                std::ptr::addr_of!((*self.pointer).id).read_unaligned(),
                std::ptr::addr_of!((*self.pointer).flags).read_unaligned(),
                std::ptr::addr_of!((*self.pointer).rate).read_unaligned(),
                std::ptr::addr_of!((*self.pointer).position).read_unaligned(),
                std::ptr::addr_of!((*self.pointer).nsec).read_unaligned(),
            )
        };
        if flags & sys::SPA_IO_CLOCK_FLAG_FREEWHEEL != 0 || rate.num == 0 || rate.denom == 0 {
            return None;
        }
        let signature = (id, rate.num, rate.denom);
        if self.signature != Some(signature) {
            self.signature = Some(signature);
            self.epoch = self.epoch % i64::MAX as u64 + 1;
        }
        let frames = u64::try_from(
            u128::from(frames) * u128::from(rate.num) * 48000 / u128::from(rate.denom),
        )
        .ok()?;
        let sample = ClockSample {
            epoch: self.epoch,
            frames,
            nanos,
        };
        sample.valid().then_some(sample)
    }
    pub(super) fn quantum(&self, maximum: usize) -> usize {
        if self.pointer.is_null() {
            return 480.min(maximum / 2) * 2;
        }
        let (duration, rate) = unsafe {
            (
                std::ptr::addr_of!((*self.pointer).duration).read_unaligned(),
                std::ptr::addr_of!((*self.pointer).rate).read_unaligned(),
            )
        };
        let frames = duration
            .saturating_mul(48000)
            .saturating_mul(rate.num as u64)
            / u64::from(rate.denom.max(1));
        (frames.min((maximum / 2) as u64) as usize) * 2
    }
}

/// One producer and one monitor share a single value. The low 11 bits
/// encode [-1000, 1000] as 1..=2001. Zero means unavailable. The upper
/// 53 bits hold the inclusive deadline relative to the same worker epoch.
#[derive(Default)]
pub(super) struct PublishedDrift(std::sync::atomic::AtomicU64);

impl PublishedDrift {
    const SCALE: u64 = 1 << 11;
    const OFFSET: i32 = blent_config::audio::MAX_DRIFT_PPM + 1;

    pub(super) fn publish(&self, queue: &blent_config::audio::PcmQueue) {
        let value = queue.measured_drift().and_then(|measurement| {
            let time = measurement.valid_through_ms.checked_mul(Self::SCALE)?;
            Some(time + (measurement.ppm + Self::OFFSET) as u64)
        });
        self.0.store(
            value.unwrap_or_default(),
            std::sync::atomic::Ordering::Relaxed,
        );
    }

    fn read(&self, now_ms: u64) -> Option<i32> {
        let value = self.0.load(std::sync::atomic::Ordering::Relaxed);
        if value == 0 || now_ms > value / Self::SCALE {
            return None;
        }
        Some((value % Self::SCALE) as i32 - Self::OFFSET)
    }
}

/// Numeric diagnostics run on an owned ordinary worker, outside queue locks.
pub(super) fn monitor(
    drift: std::sync::Arc<PublishedDrift>,
    epoch: std::time::Instant,
    running: std::sync::Arc<std::sync::atomic::AtomicBool>,
    enabled: bool,
) -> Option<std::thread::JoinHandle<()>> {
    if !enabled {
        return None;
    }
    std::thread::Builder::new()
        .name("blent-audio-clock".into())
        .spawn(move || {
            let mut next = std::time::Instant::now();
            while running.load(std::sync::atomic::Ordering::Acquire) {
                if std::time::Instant::now() >= next {
                    let value = drift.read(epoch.elapsed().as_millis() as u64);
                    eprintln!("{}", description(value));
                    next = std::time::Instant::now() + std::time::Duration::from_secs(5);
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        })
        .ok()
}
fn description(measured: Option<i32>) -> String {
    match measured {
        Some(ppm) => format!("Blent microphone native drift correction: {ppm} ppm"),
        None => {
            "Blent microphone native clock drift unmeasured (warming, reset or unavailable)".into()
        }
    }
}
pub(super) fn retire_monitor(monitor: Option<std::thread::JoinHandle<()>>) {
    if let Some(monitor) = monitor {
        let _ = monitor.join();
    }
}

#[cfg(test)]
#[path = "clock/tests.rs"]
mod tests;
