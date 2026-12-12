//! Bounded JSON records owned by one Linux process identity.
//! A persistent sidecar lock serializes publication, startup cleanup, and
//! identity-checked unlink so a stale writer cannot remove a replacement.
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ProcessStamp {
    pub pid: u32,
    pub start_ticks: u64,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Record<T> {
    #[serde(flatten)]
    pub owner: ProcessStamp,
    #[serde(flatten)]
    pub value: T,
}

pub fn read<T: DeserializeOwned>(
    path: &Path,
    max_bytes: u64,
    owner_uid: u32,
) -> io::Result<Record<T>> {
    let bytes = crate::file_storage::read_regular_file_with_owner(path, max_bytes, owner_uid)?;
    serde_json::from_slice(&bytes)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

pub fn publish<T: Serialize>(path: &Path, record: &Record<T>, max_bytes: u64) -> io::Result<()> {
    let _lock = lock(path)?;
    let bytes = serialize(record, max_bytes)?;
    crate::file_storage::publish(path, &bytes, crate::file_storage::PublishOptions::REPLACE)
}

pub fn remove_existing(path: &Path) -> io::Result<()> {
    let _lock = lock(path)?;
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

pub fn remove_if_owned<T: DeserializeOwned>(
    path: &Path,
    expected: ProcessStamp,
    max_bytes: u64,
    owner_uid: u32,
) -> io::Result<bool> {
    remove_if_owned_after_read::<T>(path, expected, max_bytes, owner_uid, || {})
}

fn remove_if_owned_after_read<T: DeserializeOwned>(
    path: &Path,
    expected: ProcessStamp,
    max_bytes: u64,
    owner_uid: u32,
    after_read: impl FnOnce(),
) -> io::Result<bool> {
    let _lock = lock(path)?;
    match read::<T>(path, max_bytes, owner_uid) {
        Ok(record) if record.owner == expected => {
            after_read();
            fs::remove_file(path)?;
            Ok(true)
        }
        Ok(_) => Ok(false),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn serialize<T: Serialize>(record: &Record<T>, max_bytes: u64) -> io::Result<Vec<u8>> {
    let bytes = serde_json::to_vec(record)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    if bytes.len() as u64 > max_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "stamped record exceeds write limit",
        ));
    }
    Ok(bytes)
}

fn lock(path: &Path) -> io::Result<File> {
    let path = lock_path(path)?;
    let mut options = OpenOptions::new();
    options.create(true).truncate(false).read(true).write(true);
    use std::os::unix::fs::OpenOptionsExt;
    options
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    let file = options.open(path)?;
    validate_lock(&file)?;
    file.lock()?;
    Ok(file)
}

fn lock_path(path: &Path) -> io::Result<PathBuf> {
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "stamped file has no name"))?;
    let mut lock_name = name.to_os_string();
    lock_name.push(".process-stamped.lock");
    Ok(path.with_file_name(lock_name))
}

fn validate_lock(file: &File) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    let metadata = file.metadata()?;
    if !metadata.is_file()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.mode() & 0o077 != 0
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "invalid stamped-file lock owner or type",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Deserialize, Serialize)]
    struct TestValue {
        text: String,
        bytes: Vec<u8>,
    }

    #[test]
    fn t2238_stamped_record_enforces_bound_owner_and_cleanup_identity() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("record.json");
        let owner = ProcessStamp {
            pid: 7,
            start_ticks: 11,
        };
        let record = Record {
            owner,
            value: TestValue {
                text: "record".into(),
                bytes: vec![1_u8, 2],
            },
        };
        publish(&path, &record, 128).unwrap();
        assert!(publish(&path, &record, 1).is_err());
        assert_eq!(
            read::<TestValue>(&path, 128, unsafe { libc::geteuid() })
                .unwrap()
                .owner,
            owner,
            "oversized publication replaced current state"
        );
        assert!(!remove_if_owned::<TestValue>(
            &path,
            ProcessStamp {
                pid: 8,
                start_ticks: 11
            },
            128,
            unsafe { libc::geteuid() },
        )
        .unwrap());
        assert!(
            remove_if_owned::<TestValue>(&path, owner, 128, unsafe { libc::geteuid() },).unwrap()
        );
        assert!(std::fs::symlink_metadata(path).is_err());
    }

    #[test]
    fn t2238_startup_cleanup_removes_stale_file_and_preserves_absence() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("record.json");
        remove_existing(&path).unwrap();
        publish(
            &path,
            &Record {
                owner: ProcessStamp {
                    pid: 7,
                    start_ticks: 11,
                },
                value: TestValue {
                    text: "stale".into(),
                    bytes: Vec::new(),
                },
            },
            128,
        )
        .unwrap();
        remove_existing(&path).unwrap();
        assert!(std::fs::symlink_metadata(path).is_err());
    }

    #[test]
    fn t2238_lock_rejects_group_or_world_accessible_files() {
        use std::os::unix::fs::PermissionsExt;
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("record.json.process-stamped.lock");
        std::fs::write(&path, []).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        let file = File::open(path).unwrap();
        assert_eq!(
            validate_lock(&file).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
    }

    #[test]
    fn t2238_old_owner_cannot_unlink_a_replacement_published_during_cleanup() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("record.json");
        let uid = unsafe { libc::geteuid() };
        let old_owner = ProcessStamp {
            pid: 7,
            start_ticks: 11,
        };
        let new_owner = ProcessStamp {
            pid: 8,
            start_ticks: 12,
        };
        publish(
            &path,
            &Record {
                owner: old_owner,
                value: TestValue {
                    text: "old".into(),
                    bytes: Vec::new(),
                },
            },
            128,
        )
        .unwrap();
        let (checked_tx, checked_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let removal_path = path.clone();
        let removal = std::thread::spawn(move || {
            remove_if_owned_after_read::<TestValue>(&removal_path, old_owner, 128, uid, || {
                checked_tx.send(()).unwrap();
                release_rx.recv().unwrap();
            })
        });
        checked_rx.recv().unwrap();
        let writer_path = path.clone();
        let writer = std::thread::spawn(move || {
            publish(
                &writer_path,
                &Record {
                    owner: new_owner,
                    value: TestValue {
                        text: "new".into(),
                        bytes: Vec::new(),
                    },
                },
                128,
            )
        });
        release_tx.send(()).unwrap();
        removal.join().unwrap().unwrap();
        writer.join().unwrap().unwrap();
        let final_record = read::<TestValue>(&path, 128, uid).unwrap();
        assert_eq!(final_record.owner, new_owner);
        assert_eq!(final_record.value.text, "new");
    }
}
