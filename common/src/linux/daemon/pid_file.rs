//! PID files are hints. Callers validate process identity before signalling.
use std::{
    io,
    path::{Path, PathBuf},
};

pub struct PidFile(PathBuf);

impl PidFile {
    pub fn configured() -> anyhow::Result<Self> {
        Ok(Self(crate::paths::data_dir()?.join("blent.pid")))
    }

    pub fn at(path: PathBuf) -> Self {
        Self(path)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    pub fn tracked(&self) -> Option<u32> {
        let bytes = crate::file_storage::read_regular_file(&self.0, 64).ok()?;
        std::str::from_utf8(&bytes).ok()?.trim().parse().ok()
    }

    pub fn publish(&self, pid: u32) -> io::Result<()> {
        crate::file_storage::publish(
            &self.0,
            pid.to_string().as_bytes(),
            crate::file_storage::PublishOptions::REPLACE,
        )
    }

    pub fn remove_if_ours(&self, pid: u32) {
        if self.tracked() == Some(pid) {
            let _ = std::fs::remove_file(&self.0);
        }
    }
}
