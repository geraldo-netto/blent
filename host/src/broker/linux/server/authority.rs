//! One process-owned admission domain, independent of broker attempt lifetime.
use anyhow::Result;
use blent_config::retirement::{Pool, PoolCache};

pub(super) fn shared() -> Result<&'static Pool> {
    static POOL: PoolCache = PoolCache::new();
    Ok(POOL.configured("BLENT_USB_AUTHORITY_WORKERS", 1, 4096, Pool::new)?)
}

#[cfg(test)]
pub(in crate::broker::linux) async fn test_guard() -> tokio::sync::MutexGuard<'static, ()> {
    static GATE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    GATE.lock().await
}

#[cfg(test)]
pub(in crate::broker::linux) async fn test_idle() {
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while shared().unwrap().active() != 0 {
            tokio::time::sleep(std::time::Duration::from_millis(1)).await;
        }
    })
    .await
    .unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn t1100_cache_preserves_original_pool_and_failed_initialization() {
        let cell = PoolCache::new();
        let original = cell.get_or_init(|| Pool::new(1)).unwrap();
        let admission = original.reserve().unwrap();
        let current = cell
            .get_or_init(|| panic!("must not replace original pool"))
            .unwrap();
        assert!(std::ptr::eq(original, current));
        assert!(current.reserve().is_err());
        drop(admission);
        assert_eq!(current.active(), 0);
        let failed = PoolCache::<Pool>::new();
        assert!(failed
            .get_or_init(|| Err(std::io::Error::other("fixture initialization failed")))
            .is_err());
        let retry = failed.get_or_init(|| panic!("must not replace failed process context"));
        assert_eq!(
            retry.unwrap_err().to_string(),
            "fixture initialization failed"
        );
    }
}
