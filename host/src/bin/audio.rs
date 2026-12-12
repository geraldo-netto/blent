//! Isolated native device adapter: absence of PipeWire never prevents display startup.
#[cfg(all(test, target_os = "linux"))]
#[path = "../../tests/support/count_alloc.rs"]
mod counts;

#[cfg(all(test, target_os = "linux"))]
fn allocations(operation: impl FnOnce()) -> u64 {
    use std::sync::atomic::Ordering;
    counts::ALLOCS.store(0, Ordering::Relaxed);
    counts::ACTIVE.store(true, Ordering::Relaxed);
    operation();
    counts::ACTIVE.store(false, Ordering::Relaxed);
    counts::ALLOCS.load(Ordering::Relaxed)
}

#[cfg(all(test, target_os = "linux"))]
fn isolated(operation: impl FnOnce()) {
    const CHILD: &str = "BLENT_AUDIO_ALLOC_TEST_CHILD";
    if std::env::var_os(CHILD).is_some() {
        operation();
        return;
    }
    let test_name = std::thread::current();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test_name.name().unwrap(), "--nocapture"])
        .env(CHILD, "1")
        .status()
        .unwrap();
    assert!(status.success());
}

#[cfg(target_os = "linux")]
#[path = "audio/native.rs"]
mod native;
#[cfg(target_os = "linux")]
fn main() -> anyhow::Result<()> {
    native::run()
}
#[cfg(not(target_os = "linux"))]
fn main() -> anyhow::Result<()> {
    anyhow::bail!("Native audio is unavailable on this operating system")
}
