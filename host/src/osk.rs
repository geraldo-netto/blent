//! Suppressing the desktop's on-screen keyboard while Blent touch devices exist.
//!
//! The tablet's touch device is a genuine touchscreen as far as the desktop is
//! concerned, so KDE offers the virtual keyboard whenever a text field takes
//! focus. On a screen being used as a monitor — or one you are only drawing on
//! — that is never wanted.
//!
//! Done over KWin's D-Bus interface rather than by writing kwinrc. Writing the
//! config file looks like the obvious route and does change the value on disk,
//! but KWin does not re-read it: verified by setting `VirtualKeyboardMode=0` in
//! the file and finding the live property still reporting 1, with the keyboard
//! duly appearing. Setting the property takes effect immediately, and has the
//! further advantage of leaving the user's saved configuration untouched.
//!
//! The previous value still goes to disk, so a daemon that was killed rather
//! than stopped can be undone by the next run.

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use tracing::{info, warn};

const OBJECT: &str = "/VirtualKeyboard";
const IFACE: &str = "org.kde.kwin.VirtualKeyboard";
/// Only when explicitly asked for, rather than on touch input.
const MODE_MANUAL: &str = "0";
const RESTORED: &str = "restored";

#[derive(Debug, PartialEq, Eq)]
enum SavedPreference {
    Pending(String),
    Restored,
}

mod backup;
mod operation;
mod restoration;
use crate::native_commands::CommandPort;
use backup::save as save_backup_with;
use blent_config::retirement::Completion;
use operation::Gate;
pub use restoration::Restoration;

static KEYBOARD_OPERATION: std::sync::LazyLock<Gate> = std::sync::LazyLock::new(Gate::default);
type Observer<'a> = &'a (dyn Fn(Completion) -> io::Result<()> + Send + Sync);

fn state_path() -> Option<PathBuf> {
    match blent_config::paths::data_dir() {
        Ok(directory) => Some(directory.join("osk-restore")),
        Err(error) => {
            warn!("Cannot locate keyboard restore state: {error}");
            None
        }
    }
}

async fn get_mode(commands: &dyn CommandPort) -> Option<String> {
    let raw = crate::kwin::get_property_with(commands, OBJECT, IFACE, "mode").await?;
    valid_mode(&raw).map(str::to_owned)
}

async fn set_mode(commands: &dyn CommandPort, mode: &str) -> bool {
    // The native property request carries mode as a D-Bus int32.
    crate::kwin::set_property_with(commands, OBJECT, IFACE, "mode", "i", mode).await
}

/// Turn the on-screen keyboard off, remembering how it was set.
async fn disable(commands: &dyn CommandPort) {
    let Some(path) = state_path() else { return };
    disable_from(
        &path,
        || get_mode(commands),
        || set_mode(commands, MODE_MANUAL),
    )
    .await;
}

async fn disable_from<Get, GetFuture, Apply, ApplyFuture>(
    path: &std::path::Path,
    get: Get,
    apply: Apply,
) where
    Get: FnOnce() -> GetFuture,
    GetFuture: std::future::Future<Output = Option<String>>,
    Apply: FnOnce() -> ApplyFuture,
    ApplyFuture: std::future::Future<Output = bool>,
{
    if !backup_ready(path, get).await {
        return;
    }
    if apply().await {
        info!("On-screen keyboard suppressed while Blent touch devices exist");
    }
}

// KWin InputMethod::VirtualKeyboardVisibility: Never, NonMouseInput, AnyInput.
// https://github.com/KDE/kwin/blob/master/src/inputmethod.h
fn valid_mode(raw: &str) -> Option<&str> {
    match raw.trim() {
        mode @ ("0" | "1" | "2") => Some(mode),
        _ => None,
    }
}

fn read_backup(path: &Path) -> io::Result<Option<SavedPreference>> {
    backup::read(path)?.as_deref().map(parse_backup).transpose()
}

fn parse_backup(raw: &str) -> io::Result<SavedPreference> {
    if raw == RESTORED {
        return Ok(SavedPreference::Restored);
    }
    valid_mode(raw)
        .map(|mode| SavedPreference::Pending(mode.to_owned()))
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "invalid keyboard restore state"))
}

async fn backup_ready<Get, GetFuture>(path: &Path, get: Get) -> bool
where
    Get: FnOnce() -> GetFuture,
    GetFuture: std::future::Future<Output = Option<String>>,
{
    let saved = match read_backup(path) {
        Ok(saved) => saved,
        Err(error) => {
            warn!("Cannot use keyboard restore state at {:?}: {} — leaving keyboard unchanged; repair the saved state before retrying", path, error);
            return false;
        }
    };
    let current = get().await;
    let Some(mode) = current.as_deref().and_then(valid_mode) else {
        warn!("KWin's virtual keyboard mode is unavailable or unsupported — leaving it alone");
        return false;
    };
    if mode == MODE_MANUAL {
        return false;
    }
    if let Err(error) = save_current_preference(path, saved, mode) {
        warn!("Could not durably save keyboard state: {error} — leaving it alone");
        return false;
    }
    true
}

fn save_current_preference(
    path: &Path,
    saved: Option<SavedPreference>,
    mode: &str,
) -> io::Result<()> {
    match saved {
        None => save_backup_with(path, |file| file.write_all(mode.as_bytes())),
        Some(SavedPreference::Pending(previous)) if previous == mode => Ok(()),
        Some(_) => backup::replace(path, mode),
    }
}

async fn restore_unlocked(commands: &dyn CommandPort) {
    let Some(path) = state_path() else { return };
    restore_from(
        &path,
        || get_mode(commands),
        |saved| async move { set_mode(commands, &saved).await },
    )
    .await;
}

async fn restore_from<Get, GetFuture, Apply, ApplyFuture>(path: &Path, get: Get, apply: Apply)
where
    Get: FnOnce() -> GetFuture,
    GetFuture: std::future::Future<Output = Option<String>>,
    Apply: FnOnce(String) -> ApplyFuture,
    ApplyFuture: std::future::Future<Output = bool>,
{
    restore_with_cleanup(path, get, apply, backup::remove).await;
}

async fn restore_with_cleanup<Get, GetFuture, Apply, ApplyFuture>(
    path: &Path,
    get: Get,
    apply: Apply,
    remove: impl FnOnce(&Path) -> io::Result<()>,
) where
    Get: FnOnce() -> GetFuture,
    GetFuture: std::future::Future<Output = Option<String>>,
    Apply: FnOnce(String) -> ApplyFuture,
    ApplyFuture: std::future::Future<Output = bool>,
{
    let saved = match read_backup(path) {
        Ok(Some(saved)) => saved,
        Ok(None) => return,
        Err(error) => {
            warn!("Keyboard restore state is unusable: {error} — retained for repair");
            return;
        }
    };
    if let SavedPreference::Pending(saved) = saved {
        if !restore_pending(saved, get, apply).await {
            return;
        }
        // Durably retire the preference before unlink so cleanup can retry after restart.
        if let Err(error) = backup::replace(path, RESTORED) {
            warn!("Could not durably settle keyboard restore state: {error}");
            return;
        }
    }
    if let Err(error) = remove(path) {
        warn!("Could not clean up settled keyboard restore state: {error}");
    }
}

async fn restore_pending<Get, GetFuture, Apply, ApplyFuture>(
    saved: String,
    get: Get,
    apply: Apply,
) -> bool
where
    Get: FnOnce() -> GetFuture,
    GetFuture: std::future::Future<Output = Option<String>>,
    Apply: FnOnce(String) -> ApplyFuture,
    ApplyFuture: std::future::Future<Output = bool>,
{
    let current = get().await;
    match current.as_deref().and_then(valid_mode) {
        Some(MODE_MANUAL) => {
            if apply(saved).await {
                info!("On-screen keyboard setting restored");
                true
            } else {
                warn!("Keyboard restoration failed — saved setting retained for retry");
                false
            }
        }
        Some(_) => true,
        None => {
            warn!("KWin's virtual keyboard mode is unavailable — saved setting retained for retry");
            false
        }
    }
}

/// Device counts can change while D-Bus is in flight. Serialize with shutdown
/// restoration and reconcile again before releasing ownership of the keyboard.
pub async fn sync_touch_state(devices: &std::sync::atomic::AtomicUsize, observe: Observer<'_>) {
    let commands = KEYBOARD_OPERATION.commands.as_ref();
    reconcile(devices, &KEYBOARD_OPERATION, observe, |wanted| async move {
        if wanted {
            disable(commands).await;
        } else {
            restore_unlocked(commands).await;
        }
    })
    .await;
}

async fn reconcile<F, Fut>(
    devices: &std::sync::atomic::AtomicUsize,
    serial: &Gate,
    observe: Observer<'_>,
    apply: F,
) where
    F: FnMut(bool) -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let operation = match serial.acquire().await {
        Ok(operation) => operation,
        Err(error) => {
            warn!("OSK synchronization admission failed: {error}; disk recovery retained");
            return;
        }
    };
    if let Err(error) = observe(operation.completion()) {
        warn!("OSK observation admission failed: {error}; disk recovery retained");
        return;
    }
    reconcile_current(devices, apply).await;
}

async fn reconcile_current<F, Fut>(devices: &std::sync::atomic::AtomicUsize, mut apply: F)
where
    F: FnMut(bool) -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    loop {
        let wanted = devices.load(std::sync::atomic::Ordering::SeqCst) > 0;
        apply(wanted).await;
        if wanted == (devices.load(std::sync::atomic::Ordering::SeqCst) > 0) {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    async fn manual_mode() -> Option<String> {
        Some(MODE_MANUAL.into())
    }

    struct NoKeyboardCommands;

    impl CommandPort for NoKeyboardCommands {
        fn output<'a>(
            &'a self,
            _: &'a str,
            _: &'a [&'a str],
        ) -> std::pin::Pin<
            Box<dyn std::future::Future<Output = io::Result<std::process::Output>> + Send + 'a>,
        > {
            panic!("T2245 invalid backup home reached a desktop command");
        }
    }

    struct SimulatedKeyboard(AtomicUsize);

    impl CommandPort for SimulatedKeyboard {
        fn output<'a>(
            &'a self,
            program: &'a str,
            args: &'a [&'a str],
        ) -> std::pin::Pin<
            Box<dyn std::future::Future<Output = io::Result<std::process::Output>> + Send + 'a>,
        > {
            use std::os::unix::process::ExitStatusExt;
            assert_eq!(program, "busctl");
            assert_eq!(&args[..2], &["--user", "get-property"]);
            let stdout = match args.last().copied() {
                Some("available") => b"b true".to_vec(),
                Some("mode") => b"i 0".to_vec(),
                _ => panic!("unexpected keyboard property"),
            };
            Box::pin(async move {
                Ok(std::process::Output {
                    status: std::process::ExitStatus::from_raw(0),
                    stdout,
                    stderr: Vec::new(),
                })
            })
        }

        fn set_property(
            &self,
            request: crate::native_commands::Property,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = io::Result<()>> + Send + '_>>
        {
            assert_eq!(request.path, OBJECT);
            assert_eq!(request.interface, IFACE);
            assert_eq!(request.name, "mode");
            self.0.fetch_add(1, Ordering::SeqCst);
            Box::pin(async { Ok(()) })
        }
    }

    #[tokio::test]
    async fn t2381_restoration_uses_the_native_keyboard_port_in_the_user_data_directory() {
        const CHILD: &str = "BLENT_T2381_OSK_CHILD";
        if std::env::var_os(CHILD).is_some() {
            let path = state_path().unwrap();
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, "1").unwrap();
            let commands = SimulatedKeyboard(AtomicUsize::new(0));
            restore_unlocked(&commands).await;
            assert_eq!(commands.0.load(Ordering::SeqCst), 1);
            assert!(!path.exists());
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "osk::tests::t2381_restoration_uses_the_native_keyboard_port_in_the_user_data_directory"])
            .env("HOME", root.path())
            .env(CHILD, "1")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
    }

    #[tokio::test]
    async fn t2245_invalid_home_rejects_keyboard_changes_before_native_commands() {
        if std::env::var_os("BLENT_T2245_OSK_CHILD").is_some() {
            disable(&NoKeyboardCommands).await;
            restore_unlocked(&NoKeyboardCommands).await;
            return;
        }
        let root = tempfile::tempdir().unwrap();
        for home in ["", "relative"] {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "osk::tests::t2245_invalid_home_rejects_keyboard_changes_before_native_commands"])
                .current_dir(root.path())
                .env("HOME", home)
                .env("BLENT_T2245_OSK_CHILD", "1")
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stdout)
            );
        }
    }

    #[tokio::test]
    async fn t334_invalid_existing_backup_never_suppresses_or_restores() {
        for contents in [
            b"".as_slice(),
            b"garbage",
            b"mode2",
            b"-1",
            b"3",
            b"2147483648",
            &[0xff],
        ] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("osk-restore");
            std::fs::write(&path, contents).unwrap();
            let suppressed = AtomicBool::new(false);
            disable_from(
                &path,
                || async { Some("2".into()) },
                || async {
                    suppressed.store(true, Ordering::SeqCst);
                    true
                },
            )
            .await;
            assert!(
                !suppressed.load(Ordering::SeqCst),
                "T334: suppressed with invalid backup {contents:?}"
            );
            restore_from(&path, manual_mode, |_| async {
                panic!("T334: invalid saved mode reached D-Bus")
            })
            .await;
            assert_eq!(std::fs::read(&path).unwrap(), contents);
        }
    }

    #[tokio::test]
    async fn t334_unreadable_state_never_changes_the_keyboard() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("osk-restore");
        std::fs::create_dir(&path).unwrap();
        let suppressed = AtomicBool::new(false);
        disable_from(
            &path,
            || async { Some("2".into()) },
            || async {
                suppressed.store(true, Ordering::SeqCst);
                true
            },
        )
        .await;
        assert!(
            !suppressed.load(Ordering::SeqCst),
            "T334: unreadable backup allowed suppression"
        );
        restore_from(&path, manual_mode, |_| async {
            panic!("T334: unreadable mode applied")
        })
        .await;
        assert!(path.is_dir());
    }

    #[tokio::test]
    async fn t2381_suppression_saves_the_live_preference_after_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("osk-restore");
        std::fs::write(&path, "1").unwrap();
        let suppressed = AtomicBool::new(false);
        disable_from(
            &path,
            || async { Some("2".into()) },
            || async {
                suppressed.store(true, Ordering::SeqCst);
                true
            },
        )
        .await;
        assert!(suppressed.load(Ordering::SeqCst));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "2");
    }

    #[tokio::test]
    async fn t2381_unlink_failure_survives_restart_without_reapplying_the_backup() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("osk-restore");
        std::fs::write(&path, "1").unwrap();
        restore_with_cleanup(
            &path,
            manual_mode,
            |saved| async move {
                assert_eq!(saved, "1");
                true
            },
            |_| Err(io::ErrorKind::PermissionDenied.into()),
        )
        .await;
        assert_eq!(std::fs::read_to_string(&path).unwrap(), RESTORED);
        // After the acknowledged restoration, the user explicitly selects manual mode.
        restore_from(&path, manual_mode, |_| async {
            panic!("a completed restoration cannot overwrite a later keyboard change")
        })
        .await;
        assert!(!path.exists());
    }

    #[tokio::test]
    async fn t2381_changed_live_mode_is_preserved_after_unavailable_query() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("osk-restore");
        std::fs::write(&path, "1").unwrap();
        restore_from(
            &path,
            || async { None },
            |_| async { panic!("an unavailable keyboard mode does not admit a write") },
        )
        .await;
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "1");
        restore_from(
            &path,
            || async { Some("2".into()) },
            |_| async { panic!("an old backup cannot overwrite a live user preference") },
        )
        .await;
        assert!(!path.exists());
    }

    #[test]
    fn t2381_cleanup_can_retry_after_removal_and_reports_other_errors() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("osk-restore");
        backup::remove(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert!(backup::remove(&path).is_err());
        assert!(path.is_dir());
    }

    #[tokio::test]
    async fn t334_valid_backup_is_preserved_and_restoration_can_retry() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("osk-restore");
        std::fs::write(&path, "2\n").unwrap();
        let mode = AtomicUsize::new(2);
        disable_from(
            &path,
            || async { Some("2".into()) },
            || async {
                mode.store(0, Ordering::SeqCst);
                true
            },
        )
        .await;
        assert_eq!(mode.load(Ordering::SeqCst), 0);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "2\n");
        restore_from(&path, manual_mode, |_| async { false }).await;
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "2\n");
        restore_from(&path, manual_mode, |saved| {
            mode.store(saved.parse().unwrap(), Ordering::SeqCst);
            async { true }
        })
        .await;
        assert_eq!(mode.load(Ordering::SeqCst), 2);
        assert!(!path.exists());
    }

    #[test]
    fn t334_failed_or_interrupted_writes_never_publish_empty_or_replace_valid_state() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("osk-restore");
        let failed = save_backup_with(&path, |file| {
            assert!(!path.exists(), "T334: incomplete state already published");
            file.write_all(b"2")?;
            Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "simulated interruption",
            ))
        });
        assert!(failed.is_err());
        assert!(
            !path.exists(),
            "T334: failed write published a restore file"
        );
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        save_backup_with(&path, |file| file.write_all(b"1")).unwrap();
        let replaced = save_backup_with(&path, |file| file.write_all(b"2"));
        assert_eq!(replaced.unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "1");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[tokio::test]
    async fn t334_new_state_must_be_saved_before_suppression() {
        for current in ["1", "2", "0", "bad", "3"] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("new-directory/osk-restore");
            let suppressed = AtomicBool::new(false);
            disable_from(
                &path,
                || async { Some(current.into()) },
                || async {
                    assert_eq!(
                        read_backup(&path).unwrap(),
                        Some(SavedPreference::Pending(current.into()))
                    );
                    suppressed.store(true, Ordering::SeqCst);
                    true
                },
            )
            .await;
            let expected = matches!(current, "1" | "2");
            assert_eq!(
                suppressed.load(Ordering::SeqCst),
                expected,
                "T334: {current}"
            );
            assert_eq!(path.exists(), expected);
        }
    }

    #[tokio::test]
    async fn t334_unwritable_state_destination_does_not_suppress() {
        let dir = tempfile::tempdir().unwrap();
        let parent = dir.path().join("not-a-directory");
        std::fs::write(&parent, "retained").unwrap();
        disable_from(
            &parent.join("osk-restore"),
            || async { Some("2".into()) },
            || async { panic!("T334: keyboard suppressed despite failed persistence") },
        )
        .await;
        assert_eq!(std::fs::read_to_string(parent).unwrap(), "retained");
    }

    #[tokio::test]
    async fn t334_saved_state_must_be_a_regular_file_without_symlinks() {
        use std::os::unix::ffi::OsStrExt;
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("target");
        std::fs::write(&target, "2").unwrap();
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let fifo = dir.path().join("fifo");
        let cpath = std::ffi::CString::new(fifo.as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(cpath.as_ptr(), 0o600) }, 0);
        for path in [&link, &fifo] {
            disable_from(
                path,
                || async { Some("2".into()) },
                || async { panic!("T334: nonregular backup allowed suppression") },
            )
            .await;
            restore_from(path, manual_mode, |_| async {
                panic!("T334: nonregular backup restored")
            })
            .await;
        }
        assert_eq!(std::fs::read_to_string(target).unwrap(), "2");
    }

    #[tokio::test]
    async fn t1433_rejected_operation_observation_prevents_keyboard_effects() {
        let devices = AtomicUsize::new(1);
        let gate = Gate::default();
        let applied = AtomicBool::new(false);
        reconcile(
            &devices,
            &gate,
            &|_| Err(io::ErrorKind::WouldBlock.into()),
            async |_| {
                applied.store(true, Ordering::SeqCst);
            },
        )
        .await;
        assert!(!applied.load(Ordering::SeqCst));
        reconcile(&devices, &gate, &|_| Ok(()), async |_| {
            applied.store(true, Ordering::SeqCst);
        })
        .await;
        assert!(applied.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn t148_detach_during_disable_reconciles_current_device_count() {
        let devices = AtomicUsize::new(1);
        let serial = Gate::default();
        let disabled = AtomicBool::new(false);
        let started = tokio::sync::Notify::new();
        let release = tokio::sync::Notify::new();
        tokio::join!(
            reconcile(&devices, &serial, &|_| Ok(()), async |wanted| {
                if wanted {
                    started.notify_one();
                    release.notified().await;
                }
                disabled.store(wanted, Ordering::SeqCst);
            }),
            async {
                started.notified().await;
                devices.store(0, Ordering::SeqCst);
                release.notify_one();
            }
        );
        assert!(
            !disabled.load(Ordering::SeqCst),
            "T148 late suppression survived detach"
        );
    }

    #[tokio::test]
    async fn t148_concurrent_device_changes_serialize_keyboard_writes() {
        let devices = AtomicUsize::new(1);
        let serial = Gate::default();
        let release = tokio::sync::Notify::new();
        let disabled = AtomicBool::new(false);
        let calls = std::sync::Mutex::new(Vec::new());
        let first = reconcile(&devices, &serial, &|_| Ok(()), async |wanted| {
            calls.lock().unwrap().push(wanted);
            if wanted {
                release.notified().await;
            }
            disabled.store(wanted, Ordering::SeqCst);
        });
        tokio::pin!(first);
        assert!(futures_util::poll!(&mut first).is_pending());
        devices.store(0, Ordering::SeqCst);
        let second = reconcile(&devices, &serial, &|_| Ok(()), async |wanted| {
            calls.lock().unwrap().push(wanted);
            disabled.store(wanted, Ordering::SeqCst);
        });
        tokio::pin!(second);
        assert!(
            futures_util::poll!(&mut second).is_pending(),
            "T148 overlapping keyboard writes"
        );
        // Another tablet arrives before either operation finishes.
        devices.store(1, Ordering::SeqCst);
        release.notify_one();
        tokio::join!(first, second);
        assert!(disabled.load(Ordering::SeqCst));
        assert_eq!(*calls.lock().unwrap(), [true, true]);
        devices.store(0, Ordering::SeqCst);
        reconcile(&devices, &serial, &|_| Ok(()), async |wanted| {
            disabled.store(wanted, Ordering::SeqCst);
        })
        .await;
        assert!(!disabled.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn t111_restore_retries_preserved_setting_until_confirmed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("osk-restore");
        std::fs::write(&path, "2").unwrap();
        restore_from(&path, manual_mode, |value| async move {
            assert_eq!(value, "2");
            false
        })
        .await;
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "2");
        restore_from(&path, manual_mode, |value| async move {
            assert_eq!(value, "2");
            true
        })
        .await;
        assert!(!path.exists());
        restore_from(&path, manual_mode, |_| async { panic!("already restored") }).await;
    }
}
