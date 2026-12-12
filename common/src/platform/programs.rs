//! Shared program lookup with platform-specific executable checks.
#[cfg(target_os = "linux")]
pub use crate::linux::programs::*;
#[cfg(windows)]
pub use crate::windows::programs::*;

use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
};

/// Look beside the running program before searching PATH. The caller supplies
/// its existing sibling admission rule. PATH entries must always be executable.
pub fn find_sibling_or_in(
    current_exe: Option<&Path>,
    name: &str,
    search_path: &OsStr,
    accepts_sibling: fn(&Path) -> bool,
) -> Option<PathBuf> {
    current_exe
        .and_then(Path::parent)
        .map(|directory| directory.join(super::executable_name(name)))
        .filter(|sibling| accepts_sibling(sibling))
        .or_else(|| find_in(name, search_path))
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn t2189_sibling_rule_precedes_executable_path_search() {
        let directory = tempfile::tempdir().unwrap();
        let fallback = tempfile::tempdir().unwrap();
        let sibling = directory.path().join("tool");
        let from_path = fallback.path().join("tool");
        std::fs::write(&sibling, "").unwrap();
        std::fs::write(&from_path, "").unwrap();
        std::fs::set_permissions(&from_path, std::fs::Permissions::from_mode(0o700)).unwrap();
        let current = directory.path().join("current");
        let path = fallback.path().as_os_str();
        assert_eq!(
            find_sibling_or_in(Some(&current), "tool", path, Path::is_file),
            Some(sibling)
        );
        assert_eq!(
            find_sibling_or_in(Some(&current), "tool", path, is_executable),
            Some(from_path)
        );
        assert_eq!(
            find_sibling_or_in(None, "missing", path, Path::exists),
            None
        );
    }
}
