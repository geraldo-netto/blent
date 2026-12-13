//! T2499 Linux adapter: reset the USB device that reports an ADB serial, as
//! if its cable were replugged. The kernel re-enumerates it afterwards.
use anyhow::{ensure, Context, Result};
use std::path::{Path, PathBuf};

pub fn reset(serial: &str) -> Result<()> {
    reset_in(
        Path::new("/sys/bus/usb/devices"),
        Path::new("/dev/bus/usb"),
        serial,
    )
}

fn reset_in(sysfs: &Path, dev: &Path, serial: &str) -> Result<()> {
    reset_node(&device_node(sysfs, dev, serial)?)
}

/// Exactly one USB device must report the serial; interfaces have none.
fn device_node(sysfs: &Path, dev: &Path, serial: &str) -> Result<PathBuf> {
    let mut found = None;
    for entry in std::fs::read_dir(sysfs).context("USB device list unavailable")? {
        let dir = entry?.path();
        let reported = std::fs::read_to_string(dir.join("serial")).ok();
        if reported.as_deref().and_then(|text| text.strip_suffix('\n')) == Some(serial) {
            ensure!(
                found.replace(dir).is_none(),
                "More than one USB device reports serial {serial}"
            );
        }
    }
    let dir = found.with_context(|| format!("No USB device reports serial {serial}"))?;
    Ok(dev
        .join(format!("{:03}", number(&dir, "busnum", u16::MAX)?))
        .join(format!("{:03}", number(&dir, "devnum", 999)?)))
}

fn number(dir: &Path, name: &str, max: u16) -> Result<u16> {
    let text = std::fs::read_to_string(dir.join(name))
        .with_context(|| format!("USB {name} unavailable"))?;
    let value: u16 = text
        .trim_end_matches('\n')
        .parse()
        .context("Malformed USB number")?;
    ensure!(
        (1..=max).contains(&value),
        "USB {name} {value} out of range"
    );
    Ok(value)
}

fn reset_node(node: &Path) -> Result<()> {
    use std::os::fd::AsRawFd;
    let file = std::fs::OpenOptions::new()
        .write(true)
        .open(node)
        .with_context(|| format!("Cannot open {}", node.display()))?;
    // SAFETY: `file` owns a valid descriptor; USBDEVFS_RESET takes no argument.
    let result =
        unsafe { libc::ioctl(file.as_raw_fd(), linux_raw_sys::ioctl::USBDEVFS_RESET as _) };
    ensure!(
        result == 0,
        "USB reset of {} failed: {}",
        node.display(),
        std::io::Error::last_os_error()
    );
    Ok(())
}

#[cfg(test)]
mod tests;
