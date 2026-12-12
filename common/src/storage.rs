//! Filesystem adapter for transactional configuration persistence.
use crate::model::FileConfig;
use crate::persistence_contract::SettingsCommit;
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};
mod diff;
#[cfg(test)]
mod load_tests;
#[cfg(test)]
mod merge_tests;
mod observe;
#[cfg(test)]
mod write_tests;

pub fn config_path() -> Result<PathBuf> {
    Ok(crate::paths::config_home()?.join("blent/config.toml"))
}

/// A filesystem adapter with an explicit location, shared by UI and daemon
/// workers. Keep synchronous transactions off their event/render threads.
#[derive(Clone, Debug)]
pub struct ConfigStore {
    path: std::result::Result<PathBuf, String>,
}

impl Default for ConfigStore {
    fn default() -> Self {
        Self {
            path: config_path().map_err(|error| error.to_string()),
        }
    }
}

impl ConfigStore {
    pub fn new(path: PathBuf) -> Self {
        Self { path: Ok(path) }
    }

    pub fn path(&self) -> Result<&Path> {
        self.path
            .as_deref()
            .map_err(|error| anyhow::anyhow!(error.clone()))
    }

    pub fn load(&self) -> FileConfig {
        let mut config = self.read();
        config.sanitize();
        config
    }

    /// Return the sanitized startup settings and whether this same bounded
    /// snapshot needed correction. No second open is needed to decide on repair.
    pub fn load_for_repair(&self) -> (FileConfig, bool) {
        let original = self.read();
        let mut config = original.clone();
        config.sanitize();
        let changed = config != original;
        (config, changed)
    }

    fn read(&self) -> FileConfig {
        self.path().map(read_at).unwrap_or_else(|error| {
            tracing::warn!("Cannot locate configuration: {error}");
            FileConfig::default()
        })
    }

    pub fn update(&self, edit: impl FnOnce(&mut FileConfig) -> Result<()>) -> Result<FileConfig> {
        update_at(self.path()?, edit)
    }

    /// Cooperative cancellation while waiting for a lock. Once filesystem
    /// commit begins, callers must await completion rather than assume abort
    /// undoes a write/fsync already in progress.
    pub fn update_cancellable(
        &self,
        cancelled: &std::sync::atomic::AtomicBool,
        edit: impl FnOnce(&mut FileConfig) -> Result<()>,
    ) -> Result<FileConfig> {
        use std::sync::atomic::Ordering;
        let path = self.path()?;
        let lock = open_lock_at(path)?;
        while !cancelled.load(Ordering::Acquire) {
            match lock.try_lock() {
                Ok(()) => {
                    anyhow::ensure!(!cancelled.load(Ordering::Acquire), "config save cancelled");
                    return update_locked_at(path, edit);
                }
                Err(std::fs::TryLockError::WouldBlock) => {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Err(std::fs::TryLockError::Error(error)) => return Err(error.into()),
            }
        }
        anyhow::bail!("config save cancelled")
    }

    pub fn save_edits(&self, edited: &FileConfig, baseline: &FileConfig) -> Result<FileConfig> {
        let (commit, ()) = self.save_edits_then(edited, baseline, |_| ())?;
        require_durability(commit)
    }

    /// Keep the cross-process lock through publication; release it before any
    /// daemon restart. Publication may fail after commit, so retain both results.
    pub fn save_edits_then<T>(
        &self,
        edited: &FileConfig,
        baseline: &FileConfig,
        publish: impl FnOnce(&FileConfig) -> T,
    ) -> Result<(SettingsCommit, T)> {
        self.save_edits_synced(edited, baseline, sync_directory, publish)
    }

    fn save_edits_synced<T>(
        &self,
        edited: &FileConfig,
        baseline: &FileConfig,
        sync: impl FnOnce(&Path) -> Result<()>,
        publish: impl FnOnce(&FileConfig) -> T,
    ) -> Result<(SettingsCommit, T)> {
        let path = self.path()?;
        let _lock = lock_at(path)?;
        let commit = update_locked_synced(path, sync, |latest| {
            *latest = edited.merge_edits(baseline, latest.clone())?;
            Ok(())
        })?;
        let result = publish(&commit.config);
        Ok((commit, result))
    }

    /// Read and act on the current persisted snapshot under the same lock used
    /// by saves. The callback must not recursively start a config transaction.
    pub fn read_locked<T>(&self, action: impl FnOnce(&FileConfig) -> Result<T>) -> Result<T> {
        let _lock = lock_at(self.path()?)?;
        action(&self.load())
    }
}

impl crate::persistence_contract::Snapshots for ConfigStore {
    fn snapshot(&self) -> FileConfig {
        self.load()
    }
}
impl crate::persistence_contract::Transactions for ConfigStore {
    fn transact(
        &self,
        cancelled: &std::sync::atomic::AtomicBool,
        edit: crate::persistence_contract::Edit<'_>,
    ) -> Result<FileConfig> {
        self.update_cancellable(cancelled, edit)
    }
}
impl crate::persistence_contract::SettingsEdits for ConfigStore {
    fn merge_and_publish(
        &self,
        edited: &FileConfig,
        baseline: &FileConfig,
        publish: crate::persistence_contract::Publication<'_>,
    ) -> Result<SettingsCommit> {
        self.save_edits_then(edited, baseline, publish)
            .map(|(commit, ())| commit)
    }
}

pub fn load_at(path: &Path) -> FileConfig {
    let mut cfg = read_at(path);
    cfg.sanitize();
    cfg
}

fn read_at(path: &Path) -> FileConfig {
    match observe::read_snapshot(path) {
        Ok(text) => toml::from_str(&text).unwrap_or_else(|e| {
            tracing::warn!("Invalid config at {:?}: {} — using defaults", path, e);
            FileConfig::default()
        }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => FileConfig::default(),
        Err(error) => {
            tracing::warn!(
                "Cannot read config at {:?}: {} — using defaults",
                path,
                error
            );
            FileConfig::default()
        }
    }
}

fn lock_at(path: &Path) -> Result<std::fs::File> {
    let lock = open_lock_at(path)?;
    lock.lock().context("lock config transaction")?;
    Ok(lock)
}

fn open_lock_at(path: &Path) -> Result<std::fs::File> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path.with_extension("lock"))?;
    Ok(lock)
}

fn update_at(path: &Path, edit: impl FnOnce(&mut FileConfig) -> Result<()>) -> Result<FileConfig> {
    let _lock = lock_at(path)?;
    update_locked_at(path, edit)
}

fn update_locked_at(
    path: &Path,
    edit: impl FnOnce(&mut FileConfig) -> Result<()>,
) -> Result<FileConfig> {
    require_durability(update_locked_synced(path, sync_directory, edit)?)
}

fn require_durability(commit: SettingsCommit) -> Result<FileConfig> {
    if let Some(warning) = commit.durability_warning {
        anyhow::bail!(crate::persistence_contract::DurabilityUnconfirmed(warning));
    }
    Ok(commit.config)
}

fn update_locked_synced(
    path: &Path,
    sync: impl FnOnce(&Path) -> Result<()>,
    edit: impl FnOnce(&mut FileConfig) -> Result<()>,
) -> Result<SettingsCommit> {
    // A partial edit must never replace unreadable preferences with defaults.
    // Only a genuinely absent file starts a new configuration.
    let original = match observe::read_snapshot(path) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error).context("read config before update"),
    };
    let mut config: FileConfig = match original.as_deref() {
        Some(text) => toml::from_str(text).context("parse config before update")?,
        None => FileConfig::default(),
    };
    config.sanitize();
    edit(&mut config)?;
    config.sanitize_requested();
    let durability_warning = write_with_sync(&config, path, original.as_deref(), sync)?;
    Ok(SettingsCommit {
        config,
        durability_warning,
    })
}

fn write_with_sync(
    config: &FileConfig,
    path: &Path,
    original: Option<&str>,
    sync: impl FnOnce(&Path) -> Result<()>,
) -> Result<Option<String>> {
    config.validate()?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let text = toml::to_string_pretty(config).context("serialize config")?;
    observe::check_size(text.len() as u64)?;
    // Write-then-rename: a reader must never see a half-written file.
    let parent = path.parent().context("config directory")?;
    crate::file_storage::publish(
        path,
        text.as_bytes(),
        crate::file_storage::PublishOptions::REPLACE,
    )
    .context("publish config file")?;
    if let Err(error) = sync(parent) {
        tracing::warn!("Configuration published but directory sync failed: {error:#}");
        return Ok(Some(format!("{error:#}")));
    }
    if tracing::enabled!(tracing::Level::INFO) {
        if let Some(old) = original {
            log_committed_changes(old, &text);
        }
    }
    Ok(None)
}

fn log_committed_changes(before: &str, after: &str) {
    let changes = diff::changes(before, after);
    if !changes.is_empty() {
        tracing::info!("Config written: {}", changes.join(", "));
    }
}

fn sync_directory(path: &Path) -> Result<()> {
    #[cfg(unix)]
    std::fs::File::open(path)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn t321_missing_or_malformed_saved_configuration_has_supported_default_timing() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("config.toml");
        let missing = load_at(&path);
        assert!(missing.validate().is_ok());
        std::fs::write(&path, "fps = [not a number").unwrap();
        let malformed = load_at(&path);
        assert!(malformed.validate().is_ok());
        assert_eq!(missing, malformed);
        assert_eq!(
            std::fs::read_to_string(path).unwrap(),
            "fps = [not a number"
        );
    }

    #[test]
    fn t321_explicit_edit_rejects_low_clock_without_overwriting_preferences() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("config.toml");
        let initial = FileConfig {
            width: 640,
            height: 480,
            fps: 30,
            ..Default::default()
        };
        ConfigStore::new(path.clone())
            .save_edits(&initial, &FileConfig::default())
            .unwrap();
        let before = std::fs::read(&path).unwrap();
        let store = ConfigStore::new(path.clone());
        let edited = FileConfig {
            fps: 10,
            ..initial.clone()
        };
        assert!(
            store.save_edits(&edited, &initial).is_err(),
            "T321: explicit save silently raised requested refresh"
        );
        assert!(update_at(&path, |config| {
            config.fps = 10;
            Ok(())
        })
        .is_err());
        assert_eq!(std::fs::read(&path).unwrap(), before);
        std::fs::write(&path, "width = 640\nheight = 480\nfps = 10\n").unwrap();
        assert_eq!(load_at(&path).fps, 25);
    }

    #[test]
    fn t332_invalid_joint_mode_save_preserves_last_valid_configuration() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let store = ConfigStore::new(path.clone());
        let saved = store
            .update(|cfg| {
                cfg.width = 3840;
                cfg.height = 2160;
                cfg.fps = 60;
                Ok(())
            })
            .unwrap();
        let previous = std::fs::read(&path).unwrap();
        let invalid = FileConfig {
            fps: 90,
            ..saved.clone()
        };
        assert!(
            store.save_edits(&invalid, &saved).is_err(),
            "T332: invalid clock was saved"
        );
        assert_eq!(std::fs::read(&path).unwrap(), previous);
        assert_eq!(store.load(), saved);
    }

    #[test]
    fn t288_invalid_pen_mode_save_preserves_previous_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let store = ConfigStore::new(path.clone());
        let saved = store
            .update(|cfg| {
                cfg.input_devices.pen = false;
                Ok(())
            })
            .unwrap();
        let previous = std::fs::read(&path).unwrap();
        let invalid = FileConfig {
            pen_only: true,
            ..saved.clone()
        };
        assert!(
            store.save_edits(&invalid, &saved).is_err(),
            "T288: incompatible save must fail"
        );
        assert_eq!(std::fs::read(&path).unwrap(), previous);
        for pen_only in [false, true] {
            let valid = store
                .update(|cfg| {
                    cfg.input_devices.pen = true;
                    cfg.pen_only = pen_only;
                    Ok(())
                })
                .unwrap();
            assert_eq!(store.load(), valid);
        }
    }

    #[test]
    fn t264_positions_round_trip_and_obsolete_aliases_use_invalid_value_policy() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        for (input, expected) in [
            (" LEFT ", "left"),
            ("Above", "above"),
            (" top ", "right"),
            (" BELOW ", "below"),
            ("Bottom", "right"),
            (" right ", "right"),
            ("typo", "right"),
        ] {
            std::fs::write(&path, format!("position = {input:?}\n")).unwrap();
            let config = load_at(&path);
            // GUI and doctor consume this canonical value; runtime parsing
            // must select the same direction before and after persistence.
            assert_eq!(config.position, expected, "T264: {input:?}");
            assert_eq!(
                crate::Position::parse_or_default(&config.position),
                crate::Position::parse_or_default(input)
            );
            update_at(&path, |_| Ok(())).unwrap();
            assert_eq!(load_at(&path).position, expected);
        }
    }
    #[cfg(not(windows))]
    #[test]
    fn t140_xdg_config_isolation() {
        if let Ok(mode) = std::env::var("BLENT_T140_CHILD") {
            if mode == "absolute" {
                let expected = PathBuf::from(std::env::var_os("XDG_CONFIG_HOME").unwrap())
                    .join("blent/config.toml");
                assert_eq!(
                    config_path().unwrap(),
                    expected,
                    "config must stay inside test's XDG directory"
                );
                assert!(!crate::storage::ConfigStore::default().load().check_updates);
                crate::storage::ConfigStore::default()
                    .update(|config| {
                        config.fps = 30;
                        Ok(())
                    })
                    .unwrap();
                assert_eq!(crate::storage::ConfigStore::default().load().fps, 30);
            } else {
                let expected = PathBuf::from(std::env::var_os("HOME").unwrap())
                    .join(".config/blent/config.toml");
                assert_eq!(config_path().unwrap(), expected);
            }
            return;
        }
        let temp = tempfile::tempdir().unwrap();
        std::fs::create_dir(temp.path().join("blent")).unwrap();
        std::fs::write(
            temp.path().join("blent/config.toml"),
            "check_updates = false\n",
        )
        .unwrap();
        for (mode, value) in [
            ("absolute", temp.path()),
            ("relative", Path::new("relative-config")),
            ("empty", Path::new("")),
        ] {
            let result = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "storage::tests::t140_xdg_config_isolation",
                    "--nocapture",
                ])
                .env("BLENT_T140_CHILD", mode)
                .env("XDG_CONFIG_HOME", value)
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "{mode}: {}{}",
                String::from_utf8_lossy(&result.stdout),
                String::from_utf8_lossy(&result.stderr)
            );
        }
        assert_eq!(load_at(&temp.path().join("blent/config.toml")).fps, 30);
    }

    #[test]
    fn t137_partial_updates_preserve_invalid_existing_config() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let original = "encoder = 'libx264'\nbitrate = broken\n";
        std::fs::write(&path, original).unwrap();
        let result = update_at(&path, |config| {
            config.fps = 30;
            Ok(())
        });
        assert!(result.is_err(), "invalid config must reject partial edits");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);

        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        let mut edited = false;
        assert!(update_at(&path, |_| {
            edited = true;
            Ok(())
        })
        .is_err());
        assert!(!edited, "read failure must be detected before editing");
        assert!(path.is_dir());

        std::fs::remove_dir(&path).unwrap();
        let initialized = update_at(&path, |config| {
            config.fps = 30;
            Ok(())
        })
        .unwrap();
        assert_eq!(initialized.fps, 30);
        assert_eq!(load_at(&path).fps, 30);
    }

    // T104: concurrent transactions retain every edit; readers never see partial TOML.
    #[test]
    fn t104_concurrent_config_transactions() {
        let dir = std::env::temp_dir().join(format!("blent-t104-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        update_at(&path, |_| Ok(())).unwrap();
        let barrier = std::sync::Barrier::new(8);
        std::thread::scope(|scope| {
            let barrier = &barrier;
            let path = &path;
            for _ in 0..8 {
                scope.spawn(move || {
                    barrier.wait();
                    for _ in 0..4 {
                        update_at(path, |config| {
                            let old = config.bitrate;
                            std::thread::sleep(std::time::Duration::from_millis(5));
                            config.bitrate = old + 100;
                            Ok(())
                        })
                        .unwrap();
                        let text = std::fs::read_to_string(path).unwrap();
                        toml::from_str::<FileConfig>(&text).unwrap();
                    }
                });
            }
        });
        assert_eq!(load_at(&path).bitrate, 23_200);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
