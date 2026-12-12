//! T1532: best-effort startup must disclose unreadable settings.
use super::*;

fn recorded_load(path: &Path) -> (FileConfig, String) {
    let log = tempfile::NamedTempFile::new().unwrap();
    let writer = log.reopen().unwrap();
    let subscriber = tracing_subscriber::fmt()
        .without_time()
        .with_ansi(false)
        .with_writer(move || writer.try_clone().unwrap())
        .finish();
    let config = tracing::subscriber::with_default(subscriber, || load_at(path));
    (config, std::fs::read_to_string(log.path()).unwrap())
}

#[test]
fn t1532_unreadable_config_reports_path_and_fallback_without_overwrite() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("config.toml");
    std::fs::write(&path, [0xff, 0xfe]).unwrap();
    for unreadable in [&path, directory.path()] {
        let (config, log) = recorded_load(unreadable);
        assert_eq!(config, FileConfig::default());
        assert!(log.contains("Cannot read config"), "T1532: {log}");
        assert!(log.contains(unreadable.to_str().unwrap()), "T1532: {log}");
        assert!(log.contains("using defaults"), "T1532: {log}");
    }
    assert_eq!(std::fs::read(&path).unwrap(), [0xff, 0xfe]);
}

#[test]
fn t1532_only_missing_or_valid_config_is_quiet() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("config.toml");
    let (_, log) = recorded_load(&path);
    assert!(log.is_empty(), "T1532: missing config: {log}");
    std::fs::write(&path, "fps = 30\n").unwrap();
    let (config, log) = recorded_load(&path);
    assert_eq!(config.fps, 30);
    assert!(log.is_empty(), "T1532: valid config: {log}");
    std::fs::write(&path, "fps = [not a number").unwrap();
    let (_, log) = recorded_load(&path);
    assert!(
        log.contains("Invalid config"),
        "T1532: malformed config: {log}"
    );
}

#[test]
fn t1916_oversized_config_is_refused_on_load_and_update() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("config.toml");
    let mut settings = b"fps = 30\n#".to_vec();
    settings.resize(1024 * 1024 + 1, b'a');
    std::fs::write(&path, &settings).unwrap();
    let (config, log) = recorded_load(&path);
    assert_eq!(config, FileConfig::default());
    assert!(log.contains("read limit"), "{log}");
    let store = ConfigStore::new(path.clone());
    assert!(store
        .update(|_| panic!("invalid input reached the editor"))
        .is_err());
    assert_eq!(std::fs::read(&path).unwrap(), settings);
    std::fs::remove_file(&path).unwrap();
    assert!(store
        .update(|config| {
            config.fps = 30;
            Ok(())
        })
        .is_ok());
}

#[cfg(unix)]
#[test]
fn t1916_fifo_is_refused_without_waiting_for_a_writer() {
    use std::os::unix::ffi::OsStrExt;
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("config.toml");
    let native = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(native.as_ptr(), 0o600) }, 0);
    let (config, log) = recorded_load(&path);
    assert_eq!(config, FileConfig::default());
    assert!(log.contains("regular file"), "{log}");
    assert!(ConfigStore::new(path)
        .update(|_| panic!("FIFO reached the editor"))
        .is_err());
}

#[test]
fn t2488_unavailable_config_path_never_requests_repair() {
    let store = ConfigStore {
        path: Err("no configured home".into()),
    };
    assert_eq!(store.load_for_repair(), (FileConfig::default(), false));
}
