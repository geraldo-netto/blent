//! PID files are hints. Callers validate process identity before signalling.
use std::{
    io::{self, Write},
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
        std::fs::read_to_string(&self.0).ok()?.trim().parse().ok()
    }

    pub fn publish(&self, pid: u32) -> io::Result<()> {
        let parent = self
            .0
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty());
        let mut pending = tempfile::NamedTempFile::new_in(parent.unwrap_or(Path::new(".")))?;
        pending.as_file_mut().write_all(pid.to_string().as_bytes())?;
        pending.persist(&self.0).map_err(|error| error.error)?;
        Ok(())
    }

    pub fn remove_if_ours(&self, pid: u32) {
        if self.tracked() == Some(pid) {
            let _ = std::fs::remove_file(&self.0);
        }
    }
}
