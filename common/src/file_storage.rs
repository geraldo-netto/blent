//! Shared bounded reads and atomic publication for ordinary files.
use std::{
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    path::Path,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
/// Outcome when the destination already exists.
pub enum ExistingFile {
    Replace,
    Preserve,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
/// Atomic file publication policy. File data is synced before rename; parent
/// sync is optional and happens only after successful publication.
pub struct PublishOptions {
    pub existing: ExistingFile,
    pub sync_parent: bool,
}

/// A synced temporary file awaiting a caller-controlled publication point.
pub struct StagedFile(tempfile::NamedTempFile);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
/// Whether opening a regular file may follow a symbolic link.
pub enum SymlinkPolicy {
    Follow,
    Reject,
}

impl StagedFile {
    pub fn persist(self, path: &Path, existing: ExistingFile) -> io::Result<()> {
        match existing {
            ExistingFile::Replace => self.0.persist(path).map_err(retire_failed_stage)?,
            ExistingFile::Preserve => self
                .0
                .persist_noclobber(path)
                .map_err(retire_failed_stage)?,
        };
        Ok(())
    }
}

fn retire_failed_stage(failure: tempfile::PersistError) -> io::Error {
    let tempfile::PersistError { file, error } = failure;
    #[cfg(unix)]
    let raw_code = error
        .raw_os_error()
        .or_else(|| (error.kind() == io::ErrorKind::FileTooLarge).then_some(libc::EFBIG));
    #[cfg(not(unix))]
    let raw_code = error.raw_os_error();
    drop(file);
    raw_code.map_or(error, io::Error::from_raw_os_error)
}

impl PublishOptions {
    pub const REPLACE: Self = Self {
        existing: ExistingFile::Replace,
        sync_parent: false,
    };

    pub const REPLACE_SYNC_PARENT: Self = Self {
        existing: ExistingFile::Replace,
        sync_parent: true,
    };

    pub const PRESERVE_SYNC_PARENT: Self = Self {
        existing: ExistingFile::Preserve,
        sync_parent: true,
    };
}

/// Atomically publish bytes. Parent directories must exist already.
pub fn publish(path: &Path, bytes: &[u8], options: PublishOptions) -> io::Result<()> {
    let parent = parent(path);
    let temporary = stage_in(parent, "tmp", "", bytes)?;
    temporary.persist(path, options.existing)?;
    if options.sync_parent {
        sync_parent(parent)?;
    }
    Ok(())
}

/// Write and sync bytes in a caller-selected directory, deferring publication.
pub fn stage_in(
    directory: &Path,
    prefix: &str,
    suffix: &str,
    bytes: &[u8],
) -> io::Result<StagedFile> {
    let mut staged = tempfile::Builder::new()
        .prefix(prefix)
        .rand_bytes(12)
        .suffix(suffix)
        .tempfile_in(directory)?;
    staged.as_file_mut().write_all(bytes)?;
    staged.as_file().sync_all()?;
    Ok(StagedFile(staged))
}

/// Read a bounded regular file, following a symbolic link if the path is one.
pub fn read_regular_file(path: &Path, max_bytes: u64) -> io::Result<Vec<u8>> {
    read_regular_file_open(path, max_bytes).map(|(bytes, _)| bytes)
}

/// Read a bounded regular file without following a symbolic link.
pub fn read_regular_file_no_follow(path: &Path, max_bytes: u64) -> io::Result<Vec<u8>> {
    read_regular_file_open_no_follow(path, max_bytes).map(|(bytes, _)| bytes)
}

/// Read bytes and return their open descriptor; path resolution follows links.
pub fn read_regular_file_open(path: &Path, max_bytes: u64) -> io::Result<(Vec<u8>, fs::File)> {
    read_regular_file_open_with(path, max_bytes, SymlinkPolicy::Follow, None)
}

/// Read bytes and return the same descriptor opened without following links.
pub fn read_regular_file_open_no_follow(
    path: &Path,
    max_bytes: u64,
) -> io::Result<(Vec<u8>, fs::File)> {
    read_regular_file_open_with(path, max_bytes, SymlinkPolicy::Reject, None)
}

/// Read a bounded, no-follow regular file owned by the supplied Unix UID.
pub fn read_regular_file_with_owner(
    path: &Path,
    max_bytes: u64,
    owner_uid: u32,
) -> io::Result<Vec<u8>> {
    read_regular_file_open_with_owner(path, max_bytes, owner_uid).map(|(bytes, _)| bytes)
}

/// Read and retain a bounded, no-follow regular file with the supplied owner.
pub fn read_regular_file_open_with_owner(
    path: &Path,
    max_bytes: u64,
    owner_uid: u32,
) -> io::Result<(Vec<u8>, fs::File)> {
    read_regular_file_open_with(path, max_bytes, SymlinkPolicy::Reject, Some(owner_uid))
}

fn read_regular_file_open_with(
    path: &Path,
    max_bytes: u64,
    symlinks: SymlinkPolicy,
    owner_uid: Option<u32>,
) -> io::Result<(Vec<u8>, fs::File)> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let flags = match symlinks {
            SymlinkPolicy::Follow => libc::O_NONBLOCK,
            SymlinkPolicy::Reject => libc::O_NOFOLLOW | libc::O_NONBLOCK,
        };
        options.custom_flags(flags);
    }
    #[cfg(not(unix))]
    let _ = symlinks;
    let file = options.open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(invalid_file("path is not a regular file"));
    }
    if metadata.len() > max_bytes {
        return Err(invalid_file("file exceeds read limit"));
    }
    #[cfg(unix)]
    if let Some(owner_uid) = owner_uid {
        use std::os::unix::fs::MetadataExt;
        if metadata.uid() != owner_uid {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "file owner mismatch",
            ));
        }
    }
    #[cfg(not(unix))]
    if owner_uid.is_some() {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "file owner checks are unavailable on this platform",
        ));
    }
    let bytes = read_bounded(&file, max_bytes)?;
    Ok((bytes, file))
}

fn read_bounded(source: impl Read, max_bytes: u64) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    source
        .take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max_bytes {
        return Err(invalid_file("file exceeds read limit"));
    }
    Ok(bytes)
}

fn parent(path: &Path) -> &Path {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

fn sync_parent(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    fs::File::open(path)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

fn invalid_file(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn t2188_relative_file_names_publish_in_current_directory() {
        assert_eq!(parent(Path::new("record")), Path::new("."));
    }

    #[test]
    fn t2188_open_regular_file_keeps_original_descriptor_after_path_replacement() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("record");
        fs::write(&path, b"original").unwrap();
        let (bytes, file) = read_regular_file_open(&path, 8).unwrap();
        fs::rename(&path, directory.path().join("retired")).unwrap();
        fs::write(&path, b"replacement").unwrap();
        assert_eq!(bytes, b"original");
        assert_eq!(file.metadata().unwrap().len(), 8);
    }

    #[test]
    fn t2188_bounded_read_caps_actual_reads_when_file_grows_after_metadata_check() {
        struct Endless {
            consumed: usize,
        }
        impl Read for Endless {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                self.consumed += buffer.len();
                assert!(self.consumed <= 65_537, "T2188 read exceeded byte bound");
                buffer.fill(b' ');
                Ok(buffer.len())
            }
        }
        let mut reader = Endless { consumed: 0 };
        assert!(read_bounded(&mut reader, 65_536).is_err());
        assert_eq!(reader.consumed, 65_537);
    }

    #[test]
    fn t2188_atomic_publish_replaces_or_preserves_existing_file() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("record");
        publish(&path, b"first", PublishOptions::REPLACE).unwrap();
        publish(
            &directory.path().join("durable"),
            b"durable",
            PublishOptions::REPLACE_SYNC_PARENT,
        )
        .unwrap();
        assert_eq!(read_regular_file(&path, 8).unwrap(), b"first");
        publish(&path, b"second", PublishOptions::REPLACE).unwrap();
        assert_eq!(read_regular_file(&path, 8).unwrap(), b"second");
        publish(
            &directory.path().join("created"),
            b"new",
            PublishOptions::PRESERVE_SYNC_PARENT,
        )
        .unwrap();
        assert!(publish(&path, b"third", PublishOptions::PRESERVE_SYNC_PARENT).is_err());
        assert_eq!(read_regular_file(&path, 8).unwrap(), b"second");
    }

    #[test]
    fn t2188_stage_publishes_only_after_sync_and_cleans_failed_stages() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("record");
        let staged = stage_in(directory.path(), ".stage-", ".tmp", b"complete").unwrap();
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
        staged.persist(&path, ExistingFile::Preserve).unwrap();
        assert_eq!(read_regular_file(&path, 8).unwrap(), b"complete");
        let collision = stage_in(directory.path(), ".stage-", ".tmp", b"ignored").unwrap();
        assert!(collision.persist(&path, ExistingFile::Preserve).is_err());
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn t2188_bounded_regular_read_rejects_symlink_special_and_oversized_files() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("record");
        fs::write(&path, b"1234").unwrap();
        assert!(read_regular_file(&path, 3).is_err());
        let symlink = directory.path().join("link");
        std::os::unix::fs::symlink(&path, &symlink).unwrap();
        assert_eq!(read_regular_file(&symlink, 8).unwrap(), b"1234");
        assert!(read_regular_file_no_follow(&symlink, 8).is_err());
        let fifo = directory.path().join("fifo");
        let c_path = std::ffi::CString::new(fifo.as_os_str().as_encoded_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) }, 0);
        assert!(read_regular_file(&fifo, 8).is_err());
        let other_owner = unsafe { libc::geteuid() }.wrapping_add(1);
        assert!(read_regular_file_with_owner(&path, 8, other_owner).is_err());
    }
}
