//! Resolve the native capture helper for this installation.
use anyhow::{Context, Result};
use std::path::PathBuf;

pub(crate) fn select_helper(
    explicit: Option<&std::path::Path>,
    candidates: &[PathBuf],
) -> Result<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let executable = |path: &std::path::Path| {
        path.metadata()
            .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
    };
    if let Some(path) = explicit {
        anyhow::ensure!(
            executable(path),
            "Explicit --helper {} is not an executable file",
            path.display()
        );
        return path.canonicalize().context("resolve explicit --helper");
    }
    candidates
        .iter()
        .find(|path| executable(path))
        .map(|path| path.canonicalize())
        .transpose()?
        .ok_or_else(|| anyhow::anyhow!("No EVDI helper found; build/install it or set --helper"))
}

/// Explicit overrides are validated without fallback. Otherwise prefer the
/// helper belonging to this executable's installation, then generic installs
/// and development checkout locations.
pub(crate) fn find_helper(explicit: Option<&std::path::Path>) -> Result<PathBuf> {
    let home = std::env::var("HOME").unwrap_or_default();
    let exe = std::env::current_exe().ok();
    let mut candidates = Vec::new();
    if let Some(dir) = exe.as_ref().and_then(|path| path.parent()) {
        candidates.push(dir.join("evdi_helper"));
        if let Some(prefix) = dir.parent() {
            for relative in [
                "lib/blent/evdi_helper",
                "lib64/blent/evdi_helper",
                "libexec/blent/evdi_helper",
            ] {
                candidates.push(prefix.join(relative));
            }
        }
    }
    candidates.push(PathBuf::from(home).join(".local/bin/evdi_helper"));
    for path in [
        "/usr/lib/blent/evdi_helper",
        "/usr/lib64/blent/evdi_helper",
        "/usr/libexec/blent/evdi_helper",
        "/usr/local/lib/blent/evdi_helper",
        "host/evdi/evdi_helper",
    ] {
        candidates.push(PathBuf::from(path));
    }
    if let Some(exe) = exe {
        for dir in exe.ancestors().skip(1).take(5) {
            candidates.push(dir.join("host/evdi/evdi_helper"));
        }
    }
    select_helper(explicit, &candidates)
}
