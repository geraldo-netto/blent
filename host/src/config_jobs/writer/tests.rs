use super::*;
use blent_config::storage::ConfigStore;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

#[tokio::test]
async fn t824_owned_writer_uses_an_independent_transaction_adapter() {
    struct Memory(std::sync::Mutex<FileConfig>);
    impl Transactions for Memory {
        fn transact(
            &self,
            cancelled: &AtomicBool,
            edit: blent_config::persistence_contract::Edit<'_>,
        ) -> Result<FileConfig> {
            anyhow::ensure!(!cancelled.load(Ordering::Acquire), "cancelled");
            let mut config = self.0.lock().unwrap();
            edit(&mut config)?;
            Ok(config.clone())
        }
    }
    let worker = SettingsWorker::new(Memory(std::sync::Mutex::new(FileConfig::default()))).unwrap();
    assert_eq!(
        worker
            .writer()
            .update(|config| {
                config.fps = 30;
                Ok(())
            })
            .await
            .unwrap()
            .fps,
        30
    );
    worker.shutdown().await;
}

#[tokio::test(flavor = "current_thread")]
async fn t385_shutdown_cancels_lock_wait_and_queued_work_then_joins() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let store = ConfigStore::new(path.clone());
    let original = store.update(|_| Ok(())).unwrap();
    let lock = std::fs::File::open(path.with_extension("lock")).unwrap();
    lock.lock().unwrap();
    let worker = SettingsWorker::new(store.clone()).unwrap();
    let writer = worker.writer();
    let first = writer.update(|cfg| {
        cfg.fps = 30;
        Ok(())
    });
    tokio::pin!(first);
    assert!(futures_util::poll!(&mut first).is_pending());
    // The single queue slot becomes available only when the worker has
    // accepted the first transaction, which cannot acquire the held lock.
    let slot = writer
        .executor
        .sender()
        .unwrap()
        .reserve_owned()
        .await
        .unwrap();
    drop(slot);
    let second = writer.update(|cfg| {
        cfg.pen_only = true;
        Ok(())
    });
    tokio::pin!(second);
    assert!(futures_util::poll!(&mut second).is_pending());
    assert!(
        tokio::time::timeout(
            Duration::from_millis(20),
            writer.executor.sender().unwrap().reserve_owned()
        )
        .await
        .is_err(),
        "T385: queue admitted more than one waiting transaction"
    );
    tokio::time::timeout(Duration::from_secs(2), worker.shutdown())
        .await
        .unwrap();
    assert!(first.await.is_err());
    assert!(second.await.is_err());
    assert_eq!(
        store.load(),
        original,
        "T385: cancelled writes changed config"
    );
    drop(lock);
}

#[tokio::test]
async fn t385_settings_and_mode_transactions_share_one_ordered_worker() {
    let dir = tempfile::tempdir().unwrap();
    let store = ConfigStore::new(dir.path().join("config.toml"));
    let worker = SettingsWorker::new(store.clone()).unwrap();
    let first = worker.writer();
    let second = worker.writer();
    let (a, b) = tokio::join!(
        first.update(|cfg| {
            cfg.fps = 30;
            Ok(())
        }),
        second.update(|cfg| {
            cfg.input_devices.pen = true;
            cfg.pen_only = true;
            Ok(())
        }),
    );
    assert!(a.is_ok());
    assert!(b.is_ok());
    let saved = store.load();
    assert_eq!(saved.fps, 30);
    assert!(saved.pen_only);
    worker.shutdown().await;
}
