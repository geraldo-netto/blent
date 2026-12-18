//! One poll-owner cache: bounded current identities and labels, never device handles.
use super::{
    device_label, pci::Products, pci_database, pci_id, Adapter, Backend, Device, Path, PathBuf,
};
use std::{
    ffi::CString,
    io::{self, Read},
    os::unix::ffi::OsStrExt,
};

#[derive(PartialEq, Eq)]
struct Source {
    identity: String,
    node: PathBuf,
    event: String,
}
struct Label {
    source: Source,
    text: String,
}

#[derive(Default)]
pub struct Discovery {
    labels: Vec<Label>,
}

pub fn discover() -> Vec<Device> {
    Discovery::default().refresh()
}

// Permission evidence only; opening/using the device still performs actual admission.
pub(super) fn permissions(node: &Path) -> bool {
    let Ok(path) = CString::new(node.as_os_str().as_bytes()) else {
        return false;
    };
    // Effective credentials and ACLs, without opening the render node.
    unsafe {
        libc::faccessat(
            libc::AT_FDCWD,
            path.as_ptr(),
            libc::R_OK | libc::W_OK,
            libc::AT_EACCESS,
        ) == 0
    }
}

impl Discovery {
    pub fn refresh(&mut self) -> Vec<Device> {
        self.refresh_in(
            Path::new("/dev/dri"),
            Path::new("/sys/class/drm"),
            permissions,
            || {
                pci_database(&[
                    Path::new("/usr/share/misc/pci.ids"),
                    Path::new("/usr/share/hwdata/pci.ids"),
                ])
            },
        )
    }

    pub(super) fn refresh_in(
        &mut self,
        dri: &Path,
        sys: &Path,
        accessible: impl Fn(&Path) -> bool,
        database: impl FnOnce() -> String,
    ) -> Vec<Device> {
        let current = sources(dri, sys);
        if !self
            .labels
            .iter()
            .map(|label| &label.source)
            .eq(current.iter())
        {
            self.rebuild(current, database);
        }
        self.labels
            .iter()
            .map(|label| label.device(&accessible))
            .collect()
    }

    fn rebuild(&mut self, sources: Vec<Source>, database: impl FnOnce() -> String) {
        if sources.is_empty() {
            self.labels.clear();
            return;
        }
        let database = database();
        let products = Products::collect(
            database.lines(),
            sources.iter().map(|source| pci_id(&source.event)),
        );
        self.labels = sources
            .into_iter()
            .map(|source| {
                let text = device_label(&source.identity, &source.event, &products);
                Label { source, text }
            })
            .collect();
    }
}

impl Label {
    fn device(&self, accessible: &impl Fn(&Path) -> bool) -> Device {
        Device {
            adapter: Adapter {
                id: format!("vaapi:{}", self.source.identity),
                label: self.text.clone(),
                backend: Backend::Vaapi,
                accessible: accessible(&self.source.node),
            },
            node: self.source.node.clone(),
        }
    }
}

fn sources(dri: &Path, sys: &Path) -> Vec<Source> {
    sources_in(dri, sys, |path| std::fs::canonicalize(path))
}

fn sources_in(
    dri: &Path,
    sys: &Path,
    canonicalize: impl Fn(&Path) -> io::Result<PathBuf>,
) -> Vec<Source> {
    let Ok(canonical_dri) = canonicalize(dri) else {
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir(dri.join("by-path")) else {
        return Vec::new();
    };
    let mut sources: Vec<_> = entries
        .take(256)
        .flatten()
        .filter_map(|entry| source(&entry.path(), &canonical_dri, sys, &canonicalize))
        .collect();
    sources.sort_by(|a, b| a.identity.cmp(&b.identity));
    sources.dedup_by(|a, b| a.identity == b.identity);
    sources
}

fn source(
    alias: &Path,
    canonical_dri: &Path,
    sys: &Path,
    canonicalize: &impl Fn(&Path) -> io::Result<PathBuf>,
) -> Option<Source> {
    let identity = alias.file_name()?.to_str()?;
    if !identity.ends_with("-render") || identity.len() > 200 {
        return None;
    }
    let node = canonicalize(alias).ok()?;
    if node.parent()? != canonical_dri {
        return None;
    }
    let name = node.file_name()?.to_str()?;
    name.strip_prefix("renderD")?.parse::<u32>().ok()?;
    let event = event(&sys.join(name).join("device/uevent"));
    Some(Source {
        identity: identity.into(),
        node,
        event,
    })
}

fn event(path: &Path) -> String {
    let mut text = String::new();
    if let Ok(file) = std::fs::File::open(path) {
        let _ = file.take(4096).read_to_string(&mut text);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, os::unix::fs::symlink};

    #[test]
    fn t2587_canonicalizes_dri_once_for_each_fresh_alias_snapshot() {
        let directory = tempfile::tempdir().unwrap();
        let dri = directory.path().join("dri");
        let aliases = dri.join("by-path");
        let sys = directory.path().join("sys");
        std::fs::create_dir_all(&aliases).unwrap();
        std::fs::write(dri.join("renderD128"), "").unwrap();
        std::fs::write(dri.join("renderD129"), "").unwrap();
        std::fs::write(directory.path().join("renderD130"), "").unwrap();
        symlink("../renderD128", aliases.join("a-render")).unwrap();
        symlink("../renderD129", aliases.join("b-render")).unwrap();
        symlink("../../renderD130", aliases.join("c-render")).unwrap();
        symlink("../renderD128", aliases.join("ignored")).unwrap();

        let resolved = RefCell::new(Vec::new());
        let canonicalize = |path: &Path| {
            resolved.borrow_mut().push(path.to_owned());
            std::fs::canonicalize(path)
        };
        let first = sources_in(&dri, &sys, canonicalize);
        assert_eq!(
            first
                .iter()
                .map(|source| source.identity.as_str())
                .collect::<Vec<_>>(),
            ["a-render", "b-render"]
        );
        assert_eq!(
            resolved
                .borrow()
                .iter()
                .filter(|path| *path == &dri)
                .count(),
            1
        );
        assert_eq!(resolved.borrow().len(), 4);
        resolved.borrow_mut().clear();

        std::fs::remove_file(aliases.join("a-render")).unwrap();
        symlink("../../renderD130", aliases.join("a-render")).unwrap();
        std::fs::remove_file(aliases.join("b-render")).unwrap();
        assert!(sources_in(&dri, &sys, canonicalize).is_empty());
        assert_eq!(
            resolved
                .borrow()
                .iter()
                .filter(|path| *path == &dri)
                .count(),
            1
        );
        assert_eq!(resolved.borrow().len(), 3);
    }

    #[test]
    fn t2587_failed_root_resolution_rejects_all_aliases_before_reading_them() {
        let directory = tempfile::tempdir().unwrap();
        let dri = directory.path().join("dri");
        std::fs::create_dir_all(dri.join("by-path")).unwrap();
        symlink("../renderD128", dri.join("by-path/pci-render")).unwrap();
        let sources = sources_in(&dri, directory.path(), |path| {
            assert_eq!(path, dri);
            Err(io::Error::from(io::ErrorKind::PermissionDenied))
        });
        assert!(sources.is_empty());
    }

    #[test]
    fn t2587_retargeted_root_cannot_admit_an_alias_in_another_directory() {
        let directory = tempfile::tempdir().unwrap();
        let before = directory.path().join("before");
        let after = directory.path().join("after");
        for root in [&before, &after] {
            std::fs::create_dir_all(root.join("by-path")).unwrap();
            std::fs::write(root.join("renderD128"), "").unwrap();
            symlink("../renderD128", root.join("by-path/pci-render")).unwrap();
        }
        let dri = directory.path().join("dri");
        symlink(&before, &dri).unwrap();
        let observed = sources_in(&dri, directory.path(), |path| {
            let result = std::fs::canonicalize(path);
            if path == dri {
                std::fs::remove_file(&dri).unwrap();
                symlink(&after, &dri).unwrap();
            }
            result
        });
        assert!(observed.is_empty());
        let next = sources(&dri, directory.path());
        assert_eq!(next.len(), 1);
        assert_eq!(next[0].node, after.join("renderD128"));
    }

    #[test]
    fn t2714_canonical_root_and_alias_listing_share_the_same_generation() {
        let directory = tempfile::tempdir().unwrap();
        let before = directory.path().join("before");
        let after = directory.path().join("after");
        for (root, alias) in [(&before, "first-render"), (&after, "second-render")] {
            std::fs::create_dir_all(root.join("by-path")).unwrap();
            std::fs::write(root.join("renderD128"), "").unwrap();
            symlink("../renderD128", root.join("by-path").join(alias)).unwrap();
        }
        let dri = directory.path().join("dri");
        symlink(&before, &dri).unwrap();
        let observed = sources_in(&dri, directory.path(), |path| {
            if path == dri {
                std::fs::remove_file(&dri).unwrap();
                symlink(&after, &dri).unwrap();
            }
            std::fs::canonicalize(path)
        });
        assert_eq!(observed.len(), 1);
        assert_eq!(observed[0].identity, "second-render");
        assert_eq!(observed[0].node, after.join("renderD128"));
    }
}
