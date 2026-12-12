//! One owned save at a time. File locks/fsync and an optional restart run off
//! the render thread; completion carries the exact submitted/saved snapshots.
use blent_config::{model::FileConfig, persistence_contract::SettingsEdits};
use std::thread::JoinHandle;

pub type PipeApply = Box<dyn FnOnce(u32) -> Result<(), String> + Send>;

pub type Restart = Box<dyn FnOnce() -> Result<(), String> + Send>;

pub fn apply_label(restart: bool) -> &'static str {
    if restart {
        "Save & restart all displays"
    } else {
        "Save"
    }
}

pub struct Saved {
    pub submitted: FileConfig,
    pub config: FileConfig,
    pub durability_warning: Option<String>,
    pub restart: Option<Result<(), String>>,
    pub pipe: Option<Result<(), String>>,
}

impl Saved {
    pub fn requires_attention(&self) -> bool {
        self.durability_warning.is_some()
            || matches!(self.pipe, Some(Err(_)))
            || matches!(self.restart, Some(Err(_)))
    }

    pub fn message(&self) -> String {
        let mut message = match &self.durability_warning {
            Some(error) => format!("Settings applied. Disk durability is unconfirmed: {error}"),
            None => String::from("Settings saved"),
        };
        match &self.pipe {
            None => {}
            Some(Ok(())) => message
                .push_str(" — pipe size requested. See effective capacity below the selector."),
            Some(Err(error)) => message.push_str(&format!(" — pipe request failed: {error}.")),
        }
        match &self.restart {
            None => {}
            Some(Ok(())) => {
                message.push_str(" — daemon restart requested. Check the service status.")
            }
            Some(Err(error)) => message.push_str(&format!(" — restart failed: {error}")),
        }
        message
    }
}

pub struct PendingSave {
    worker: JoinHandle<Result<Saved, String>>,
}

// The window intercepts close while this original transaction is pending and
// collects its result before approved exit. Dropping a handle is not rollback;
// abnormal process termination still relies on atomic old/new file replacement.

impl PendingSave {
    #[cfg(test)]
    pub(super) fn completed_for_test(saved: Saved) -> Self {
        Self {
            worker: std::thread::spawn(move || Ok(saved)),
        }
    }

    pub fn start(
        store: impl SettingsEdits + 'static,
        submitted: FileConfig,
        baseline: FileConfig,
        restart: Option<Restart>,
    ) -> Self {
        Self::start_with_pipe(
            store,
            submitted,
            baseline,
            restart,
            Box::new(crate::platform::publish_pipe),
        )
    }

    fn start_with_pipe(
        store: impl SettingsEdits + 'static,
        submitted: FileConfig,
        baseline: FileConfig,
        restart: Option<Restart>,
        apply_pipe: PipeApply,
    ) -> Self {
        let pipe_edited = submitted.pipe_capacity_mib != baseline.pipe_capacity_mib;
        let worker = std::thread::spawn(move || {
            let mut pipe = None;
            let commit = store
                .merge_and_publish(
                    &submitted,
                    &baseline,
                    Box::new(|config| {
                        pipe = (pipe_edited
                            && config.pipe_capacity_mib != baseline.pipe_capacity_mib)
                            .then(|| apply_pipe(config.pipe_capacity_mib));
                    }),
                )
                .map_err(|error| format!("Save failed: {error}"))?;
            // Exactly one restart, only after the transaction has committed.
            let restart = restart.map(|action| action());
            Ok(Saved {
                submitted,
                config: commit.config,
                durability_warning: commit.durability_warning,
                restart,
                pipe,
            })
        });
        Self { worker }
    }

    pub fn is_finished(&self) -> bool {
        self.worker.is_finished()
    }

    pub fn finish(self) -> Result<Saved, String> {
        self.worker
            .join()
            .map_err(|_| "Save worker failed".to_string())?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use blent_config::storage::ConfigStore;

    #[test]
    fn t2357_completion_returns_the_original_owned_submission() {
        let directory = tempfile::tempdir().unwrap();
        let store = ConfigStore::new(directory.path().join("config.toml"));
        let baseline = store.load();
        let mut edited = baseline.clone();
        edited.camera.options.serial = Some("tablet-fingerprint".to_owned());
        let identity = edited.camera.options.serial.as_ref().unwrap().as_ptr();
        let saved = PendingSave::start_with_pipe(
            store,
            edited,
            baseline,
            None,
            Box::new(|_| panic!("camera edit should not publish pipe capacity")),
        )
        .finish()
        .unwrap();
        let submitted = saved.submitted.camera.options.serial.unwrap();
        assert_eq!(submitted, "tablet-fingerprint");
        assert_eq!(submitted.as_ptr(), identity);
    }

    #[test]
    fn t1944_external_pipe_change_does_not_turn_camera_edit_into_pipe_request() {
        let directory = tempfile::tempdir().unwrap();
        let store = ConfigStore::new(directory.path().join("config.toml"));
        let baseline = store.load();
        store
            .update(|config| {
                config.pipe_capacity_mib = 8;
                Ok(())
            })
            .unwrap();
        let mut edited = baseline.clone();
        edited.camera.options.mirror = !baseline.camera.options.mirror;
        let saved = PendingSave::start_with_pipe(
            store,
            edited.clone(),
            baseline,
            None,
            Box::new(|_| Err("unrequested pipe publication".into())),
        )
        .finish()
        .unwrap();
        assert!(saved.pipe.is_none());
        assert_eq!(saved.config.pipe_capacity_mib, 8);
        assert_eq!(
            saved.config.camera.options.mirror,
            edited.camera.options.mirror
        );
    }

    #[test]
    fn t1929_accepted_restart_message_does_not_claim_readiness() {
        let saved = Saved {
            submitted: FileConfig::default(),
            config: FileConfig::default(),
            durability_warning: None,
            restart: Some(Ok(())),
            pipe: None,
        };
        assert!(saved.message().contains("restart requested"));
        assert!(!saved.message().contains("daemon restarted"));
    }

    #[test]
    fn t1926_settings_message_keeps_independent_operation_errors() {
        for (pipe, restart) in [(true, false), (false, true), (true, true)] {
            let saved = Saved {
                submitted: FileConfig::default(),
                config: FileConfig::default(),
                durability_warning: None,
                pipe: pipe.then(|| Err("pipe fixture".into())),
                restart: restart.then(|| Err("restart fixture".into())),
            };
            let message = saved.message();
            assert!(message.starts_with("Settings saved"));
            assert_eq!(message.contains("pipe fixture"), pipe);
            assert_eq!(message.contains("restart fixture"), restart);
        }
    }

    #[test]
    fn t824_save_accepts_independent_adapter_and_restarts_only_after_commit() {
        use blent_config::persistence_contract::SettingsCommit;
        struct Memory {
            failed: bool,
            durability_warning: Option<String>,
            events: std::sync::Arc<std::sync::Mutex<Vec<&'static str>>>,
        }
        impl SettingsEdits for Memory {
            fn merge_and_publish(
                &self,
                edited: &FileConfig,
                _: &FileConfig,
                publish: blent_config::persistence_contract::Publication<'_>,
            ) -> blent_config::persistence_contract::PersistenceResult<SettingsCommit> {
                if self.failed {
                    return Err(std::io::Error::other("fixture rejected").into());
                }
                self.events.lock().unwrap().push("commit");
                publish(edited);
                self.events.lock().unwrap().push("unlock");
                Ok(SettingsCommit {
                    config: edited.clone(),
                    durability_warning: self.durability_warning.clone(),
                })
            }
        }
        for (failed, warning) in [
            (false, None),
            (true, None),
            (false, Some("directory sync fixture")),
        ] {
            let events = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            let restart = events.clone();
            let pipe = events.clone();
            let initial = FileConfig::default();
            let mut edited = initial.clone();
            edited.pipe_capacity_mib = 8;
            let pending = PendingSave::start_with_pipe(
                Memory {
                    failed,
                    durability_warning: warning.map(String::from),
                    events: events.clone(),
                },
                edited.clone(),
                initial,
                Some(Box::new(move || {
                    restart.lock().unwrap().push("restart");
                    Ok(())
                })),
                Box::new(move |_| {
                    pipe.lock().unwrap().push("publish");
                    Ok(())
                }),
            );
            if warning.is_some() {
                assert_gui_adopts_published_settings(pending, edited);
                assert_eq!(
                    *events.lock().unwrap(),
                    ["commit", "publish", "unlock", "restart"]
                );
                continue;
            }
            let outcome = pending.finish();
            if failed {
                assert!(outcome.is_err());
                assert!(events.lock().unwrap().is_empty());
            } else {
                let saved = outcome.expect("visible settings must be acknowledged");
                assert_eq!(saved.config.pipe_capacity_mib, 8);
                assert_eq!(
                    saved.message().contains("Disk durability is unconfirmed"),
                    warning.is_some()
                );
                assert_eq!(
                    *events.lock().unwrap(),
                    ["commit", "publish", "unlock", "restart"]
                );
            }
        }
    }

    fn assert_gui_adopts_published_settings(pending: PendingSave, edited: FileConfig) {
        use crate::tests::{settings_test_app, wait_for_work};
        let (_root, mut app) = settings_test_app(crate::Tab::Settings);
        app.draft.edited = edited;
        app.draft.pending = Some(pending);
        wait_for_work(&mut app);
        assert_eq!(app.draft.saved.pipe_capacity_mib, 8);
        assert!(app.draft.edited == app.draft.saved);
        assert!(app
            .message
            .contains("Disk durability is unconfirmed: directory sync fixture"));
        assert!(app.message.contains("pipe size requested"));
        assert!(app.message.contains("daemon restart requested"));
    }

    #[test]
    fn t474_save_preserves_capacity_and_restarts_once_after_commit() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::new(dir.path().join("config.toml"));
        let baseline = store.load();
        let edited = FileConfig {
            conversion_threads: 128,
            ..baseline.clone()
        };
        assert_eq!(
            apply_label(edited.requires_restart_from(&baseline)),
            "Save & restart all displays"
        );
        let readback = store.clone();
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let restarted = calls.clone();
        let saved = PendingSave::start_with_pipe(
            store.clone(),
            edited,
            baseline,
            Some(Box::new(move || {
                assert_eq!(readback.load().conversion_threads, 128);
                restarted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Ok(())
            })),
            Box::new(|_| panic!("T474: capacity-only edit must not publish pipe settings")),
        )
        .finish()
        .unwrap();
        assert_eq!(saved.config.conversion_threads, 128);
        assert!(saved.restart.unwrap().is_ok());
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(store.load().conversion_threads, 128);
    }
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };

    #[test]
    fn t429_profile_switches_persist_before_one_restart_and_report_failure() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::new(dir.path().join("config.toml"));
        let mut baseline = store
            .update(|cfg| {
                cfg.encoder = "h264_vaapi".into();
                cfg.vaapi_device = "/dev/dri/renderD129".into();
                Ok(())
            })
            .unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        for (index, (name, fail)) in [
            ("h264_vaapi_baseline", false),
            ("h264_vaapi", false),
            ("h264_vaapi_baseline", true),
        ]
        .into_iter()
        .enumerate()
        {
            let edited = FileConfig {
                encoder: name.into(),
                ..baseline.clone()
            };
            assert_eq!(
                apply_label(edited.requires_restart_from(&baseline)),
                "Save & restart all displays",
                "T429"
            );
            let expected = edited.clone();
            let readback = store.clone();
            let count = calls.clone();
            let restart: Restart = Box::new(move || {
                assert_eq!(
                    readback.load(),
                    expected,
                    "T429: persist exact profile before restart"
                );
                count.fetch_add(1, Ordering::SeqCst);
                if fail {
                    Err("isolated restart failure".into())
                } else {
                    Ok(())
                }
            });
            let saved = PendingSave::start(store.clone(), edited.clone(), baseline, Some(restart))
                .finish()
                .unwrap();
            assert_eq!(
                calls.load(Ordering::SeqCst),
                index + 1,
                "T429: one restart invocation per edit"
            );
            assert_eq!(saved.config, edited);
            assert_eq!(store.load(), edited, "T429: no silent profile reversion");
            assert_eq!(saved.message().contains("restart failed"), fail);
            baseline = saved.config;
        }
    }

    #[test]
    fn t332_invalid_display_mode_cannot_save_or_restart() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::new(dir.path().join("config.toml"));
        let saved = store
            .update(|cfg| {
                cfg.width = 3840;
                cfg.height = 2160;
                cfg.fps = 60;
                Ok(())
            })
            .unwrap();
        let edited = FileConfig {
            fps: 90,
            ..saved.clone()
        };
        let count = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let calls = count.clone();
        let restart: Restart = Box::new(move || {
            calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        });
        let result =
            PendingSave::start(store.clone(), edited, saved.clone(), Some(restart)).finish();
        assert!(result.is_err(), "T332: invalid display mode accepted");
        assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 0);
        assert_eq!(store.load(), saved);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn t463_concurrent_saves_cannot_publish_older_pipe_request_last() {
        use std::sync::mpsc;
        use std::time::Duration;
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::new(dir.path().join("config.toml"));
        let baseline = FileConfig::default();
        let request = dir.path().join("request");
        let first_path = request.clone();
        let (entered, waiting) = mpsc::channel();
        let (release, paused) = mpsc::channel();
        let first = PendingSave::start_with_pipe(
            store.clone(),
            FileConfig {
                pipe_capacity_mib: 2,
                ..baseline.clone()
            },
            baseline.clone(),
            None,
            Box::new(move |mib| {
                entered.send(()).unwrap();
                paused.recv_timeout(Duration::from_secs(5)).unwrap();
                blent_config::linux::pipe::publish_at(&first_path, mib).map_err(|e| e.to_string())
            }),
        );
        waiting.recv_timeout(Duration::from_secs(2)).unwrap();
        let second_path = request.clone();
        let (published, completion) = mpsc::channel();
        let second = PendingSave::start_with_pipe(
            store.clone(),
            FileConfig {
                pipe_capacity_mib: 4,
                ..baseline.clone()
            },
            baseline,
            None,
            Box::new(move |mib| {
                blent_config::linux::pipe::publish_at(&second_path, mib)
                    .map_err(|e| e.to_string())?;
                published.send(()).unwrap();
                Ok(())
            }),
        );
        // The original implementation lets the newer request overtake the paused
        // older publisher. A serialized publisher must wait until it is released.
        let _ = completion.recv_timeout(Duration::from_millis(250));
        release.send(()).unwrap();
        assert!(first.finish().unwrap().pipe.unwrap().is_ok());
        assert!(second.finish().unwrap().pipe.unwrap().is_ok());
        assert_eq!(store.load().pipe_capacity_mib, 4);
        assert_eq!(
            std::fs::read_to_string(request).unwrap(),
            "4\n",
            "T463: old request overwrote newer save"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn t415_live_pipe_save_persists_then_publishes_without_restart() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::new(dir.path().join("config.toml"));
        let mut baseline = FileConfig::default();
        for mib in [2, 4, 8, 1] {
            let edited = FileConfig {
                pipe_capacity_mib: mib,
                ..baseline.clone()
            };
            assert!(!edited.requires_restart_from(&baseline));
            assert_eq!(apply_label(edited.requires_restart_from(&baseline)), "Save");
            let reader = store.clone();
            let path = dir.path().join("request");
            let request = path.clone();
            let publish: PipeApply = Box::new(move |value| {
                assert_eq!(
                    reader.load().pipe_capacity_mib,
                    value,
                    "T415: publish follows commit"
                );
                blent_config::linux::pipe::publish_at(&request, value).map_err(|e| e.to_string())
            });
            let saved =
                PendingSave::start_with_pipe(store.clone(), edited, baseline, None, publish)
                    .finish()
                    .unwrap();
            assert!(saved.restart.is_none());
            assert!(saved.pipe.unwrap().is_ok());
            assert_eq!(std::fs::read_to_string(path).unwrap(), format!("{mib}\n"));
            baseline = saved.config;
        }
        let mixed = FileConfig {
            fps: 30,
            pipe_capacity_mib: 8,
            ..baseline.clone()
        };
        assert!(mixed.requires_restart_from(&baseline));
        assert_eq!(
            apply_label(mixed.requires_restart_from(&baseline)),
            "Save & restart all displays"
        );
    }

    #[test]
    fn t415_publish_failure_does_not_lose_saved_preferences() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::new(dir.path().join("config.toml"));
        let baseline = FileConfig::default();
        let edited = FileConfig {
            pipe_capacity_mib: 8,
            ..baseline.clone()
        };
        let saved = PendingSave::start_with_pipe(
            store.clone(),
            edited,
            baseline,
            None,
            Box::new(|_| Err("runtime unavailable".into())),
        )
        .finish()
        .unwrap();
        assert_eq!(store.load().pipe_capacity_mib, 8);
        assert!(saved.message().contains("pipe request failed"));
    }

    #[test]
    fn t378_restart_runs_once_after_commit_and_never_after_save_failure() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let store = ConfigStore::new(path.clone());
        let count = Arc::new(AtomicUsize::new(0));
        for fail in [true, false] {
            let baseline = FileConfig::default();
            std::fs::write(&path, if fail { "invalid = [" } else { "" }).unwrap();
            let edited = FileConfig {
                fps: 30,
                encoding_gpu: "vaapi:stable-one".into(),
                ..baseline.clone()
            };
            let counter = count.clone();
            let readback = store.clone();
            let restart: Restart = Box::new(move || {
                assert_eq!(readback.load().fps, 30, "T378: restart precedes commit");
                assert_eq!(
                    readback.load().encoding_gpu,
                    "vaapi:stable-one",
                    "T727: GPU restart precedes saved selection"
                );
                counter.fetch_add(1, Ordering::SeqCst);
                Ok(())
            });
            let result =
                PendingSave::start(store.clone(), edited, baseline, Some(restart)).finish();
            assert_eq!(result.is_err(), fail);
            assert_eq!(count.load(Ordering::SeqCst), usize::from(!fail));
        }
    }
}
