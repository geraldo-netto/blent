//! Durable restore-state storage, independent of KWin commands and policy.
use std::{io, path::Path};

fn invalid_backup() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid keyboard restore state")
}

fn sync_directory(path: &Path) -> io::Result<()> {
    std::fs::File::open(path.parent().ok_or_else(invalid_backup)?)?.sync_all()
}

pub(super) fn read(path: &Path) -> io::Result<Option<String>> {
    let (bytes, file) = match blent_config::file_storage::read_regular_file_open_no_follow(path, 16)
    {
        Ok(contents) => contents,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let raw = std::str::from_utf8(&bytes)
        .map_err(|_| invalid_backup())?
        .to_owned();
    file.sync_all()?;
    sync_directory(path)?;
    Ok(Some(raw))
}

pub(super) fn save(
    path: &Path,
    write: impl FnOnce(&mut Vec<u8>) -> io::Result<()>,
) -> io::Result<()> {
    let parent = path.parent().ok_or_else(invalid_backup)?;
    std::fs::create_dir_all(parent)?;
    let mut contents = Vec::new();
    write(&mut contents)?;
    // No-clobber publication keeps a concurrently created restore value intact.
    blent_config::file_storage::publish(
        path,
        &contents,
        blent_config::file_storage::PublishOptions::PRESERVE_SYNC_PARENT,
    )
}

// A settled preference or a newer live preference may replace the stored state.
pub(super) fn replace(path: &Path, state: &str) -> io::Result<()> {
    blent_config::file_storage::publish(
        path,
        state.as_bytes(),
        blent_config::file_storage::PublishOptions::REPLACE_SYNC_PARENT,
    )
}

pub(super) fn remove(path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => sync_directory(path),
        Err(error) if error.kind() == io::ErrorKind::NotFound => sync_directory(path),
        Err(error) => Err(error),
    }
}
