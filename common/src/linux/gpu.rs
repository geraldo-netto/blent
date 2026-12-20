//! Linux VAAPI discovery. Stable by-path identities never become user-supplied paths.
use crate::{
    encoding::Backend,
    gpu::{ActiveEncoder, Adapter, Catalog},
};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct Device {
    pub adapter: Adapter,
    pub node: PathBuf,
}

mod discovery;
mod pci;
#[cfg(test)]
use discovery::permissions;
pub use discovery::{discover, Discovery};

pub fn catalog(devices: &[Device]) -> Catalog {
    Catalog {
        supported: true,
        adapters: devices
            .iter()
            .map(|device| device.adapter.clone())
            .collect(),
    }
}

fn pci_id(event: &str) -> &str {
    event
        .lines()
        .find_map(|line| line.strip_prefix("PCI_ID="))
        .unwrap_or("unknown")
}

fn device_label(identity: &str, event: &str, products: &pci::Products<'_>) -> String {
    let pci = pci_id(event);
    let vendor = match pci.split(':').next().unwrap_or("") {
        "1002" => "AMD",
        "8086" => "Intel",
        "10DE" => "NVIDIA",
        _ => "GPU",
    };
    let driver = event
        .lines()
        .find_map(|line| line.strip_prefix("DRIVER="))
        .unwrap_or("unknown driver");
    let product = products.find(pci).unwrap_or(pci);
    let product: String = product.chars().take(256).collect();
    let driver: String = driver.chars().take(128).collect();
    format!("{vendor} {product} · {driver} · {identity}")
}

fn pci_database(paths: &[&Path]) -> String {
    use std::io::Read;
    let mut text = String::new();
    if let Some(file) = paths.iter().find_map(|path| std::fs::File::open(path).ok()) {
        let _ = file.take(4 * 1024 * 1024).read_to_string(&mut text);
    }
    text
}

/// Observations are current owned FFmpeg arguments plus opened render descriptors.
/// No presentation/throughput claim is derived from a process being alive.
pub fn active(daemon: u32, fifos: &[PathBuf], devices: &[Device]) -> Vec<ActiveEncoder> {
    active_in(Path::new("/proc"), daemon, fifos, devices, || {
        super::processes::same_user_processes_named("ffmpeg").unwrap_or_default()
    })
}

fn active_in(
    proc: &Path,
    daemon: u32,
    fifos: &[PathBuf],
    devices: &[Device],
    processes: impl FnOnce() -> Vec<super::processes::Process>,
) -> Vec<ActiveEncoder> {
    if daemon == 0 || fifos.is_empty() {
        return Vec::new();
    }
    processes()
        .iter()
        .filter_map(|process| observe(proc, process, daemon, fifos, devices))
        .collect()
}

fn observe(
    proc: &Path,
    process: &super::processes::Process,
    daemon: u32,
    fifos: &[PathBuf],
    devices: &[Device],
) -> Option<ActiveEncoder> {
    let root = proc.join(process.pid.to_string());
    let parent = super::processes::Stat::read_from(&root)?.parent?;
    if parent != daemon
        || !fifos
            .iter()
            .any(|fifo| process.has_path_argument("-i", fifo))
    {
        return None;
    }
    let encoder = process
        .arguments
        .windows(2)
        .find(|pair| pair[0] == "-c:v")?[1]
        .to_str()?;
    let encoder = crate::encoding::find(encoder)?;
    let detail = effective_device(&root, encoder.backend, devices);
    Some(ActiveEncoder {
        name: encoder.name,
        description: format!(
            "Active encoder: {} · {detail} (presentation not measured here)",
            encoder.name
        ),
    })
}

fn effective_device(process: &Path, backend: Backend, devices: &[Device]) -> String {
    effective_device_from(backend, devices, || {
        std::fs::read_dir(process.join("fd"))
            .into_iter()
            .flatten()
            .take(256)
            .flatten()
            .filter_map(|entry| std::fs::read_link(entry.path()).ok())
    })
}

fn effective_device_from<I: IntoIterator<Item = PathBuf>>(
    backend: Backend,
    devices: &[Device],
    opened: impl FnOnce() -> I,
) -> String {
    if matches!(backend, Backend::X264 | Backend::Vpx | Backend::Aom) {
        return "CPU / software".into();
    }
    if backend == Backend::Vaapi && !devices.is_empty() {
        if let Some(device) = preferred_open_device(devices, opened()) {
            return format!("opened GPU: {}", device.adapter.label);
        }
    }
    "effective GPU unreported / awaiting device evidence".into()
}

fn preferred_open_device(
    devices: &[Device],
    opened: impl IntoIterator<Item = PathBuf>,
) -> Option<&Device> {
    let mut catalog = std::collections::HashMap::with_capacity(devices.len());
    for (index, device) in devices.iter().enumerate() {
        catalog.entry(device.node.as_path()).or_insert(index);
    }
    let mut best = devices.len();
    for path in opened {
        if let Some(index) = catalog.get(path.as_path()) {
            best = best.min(*index);
            if best == 0 {
                break;
            }
        }
    }
    devices.get(best)
}

#[cfg(test)]
mod tests;

/// Automatic discovery also works on systems without udev by-path aliases.
pub fn render_nodes() -> Vec<PathBuf> {
    render_nodes_at(Path::new("/dev/dri"), discovery::permissions)
}

fn render_nodes_at(root: &Path, accessible: impl Fn(&Path) -> bool) -> Vec<PathBuf> {
    (128..=255)
        .map(|minor| root.join(format!("renderD{minor}")))
        .filter(|path| accessible(path))
        .collect()
}

#[test]
fn t2766_ordered_accessible_nodes_without_aliases() {
    let paths = render_nodes_at(Path::new("/fixture"), |p| {
        matches!(
            p.to_str(),
            Some("/fixture/renderD130" | "/fixture/renderD128")
        )
    });
    assert_eq!(
        paths,
        [
            Path::new("/fixture/renderD128"),
            Path::new("/fixture/renderD130")
        ]
    );
    assert!(render_nodes_at(Path::new("/fixture"), |_| false).is_empty());
}
