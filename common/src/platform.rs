//! Shared service entry points. Capabilities mean implemented backends, not
//! successful permission, device or driver detection on the current machine.
#[cfg(target_os = "linux")]
pub use crate::linux::runtime;
#[cfg(windows)]
pub use crate::windows::runtime;

#[cfg(any(target_os = "linux", windows))]
pub mod programs;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capabilities {
    pub camera: bool,
    pub audio: bool,
    pub daemon: bool,
    pub display: bool,
    pub input: bool,
    pub direct_input: bool,
    pub system_setup: bool,
    pub autostart: bool,
    pub pipe_capacity: bool,
    pub conversion_pool: bool,
}

pub const fn capabilities() -> Capabilities {
    let linux = cfg!(target_os = "linux");
    Capabilities {
        camera: linux,
        audio: linux,
        daemon: linux || cfg!(windows),
        display: linux,
        input: linux,
        direct_input: cfg!(windows),
        system_setup: linux,
        autostart: linux || cfg!(windows),
        pipe_capacity: linux,
        conversion_pool: linux,
    }
}

pub fn executable_name(stem: &str) -> String {
    if cfg!(windows) {
        format!("{stem}.exe")
    } else {
        stem.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn t493_capabilities_never_imply_an_unimplemented_backend() {
        let caps = capabilities();
        assert_eq!(caps.camera, cfg!(target_os = "linux"));
        assert_eq!(caps.audio, cfg!(target_os = "linux"));
        assert_eq!(caps.daemon, cfg!(any(target_os = "linux", windows)));
        assert_eq!(caps.display, cfg!(target_os = "linux"));
        assert_eq!(caps.input, cfg!(target_os = "linux"));
        assert_eq!(caps.direct_input, cfg!(windows));
        assert_eq!(caps.system_setup, cfg!(target_os = "linux"));
        assert_eq!(caps.autostart, cfg!(any(target_os = "linux", windows)));
        assert_eq!(caps.pipe_capacity, cfg!(target_os = "linux"));
        assert_eq!(caps.conversion_pool, cfg!(target_os = "linux"));
        assert_eq!(
            executable_name("blent"),
            if cfg!(windows) { "blent.exe" } else { "blent" }
        );
        assert!(crate::paths::data_dir().unwrap().is_absolute());
    }
}
