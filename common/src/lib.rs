//! Shared policy with independently selectable storage and platform adapters.
pub mod adb;
pub mod adb_offline;
pub mod adb_reverse;
pub mod android;
pub mod audio;
pub mod auxiliary_activity;
pub mod backoff;
pub mod camera;
pub mod capture_activity;
pub mod capture_capacity;
pub mod cursor;
pub mod desktop;
pub mod direct_input;
pub mod display;
pub mod display_activity;
pub mod display_capacity;
pub mod display_control;
pub mod display_layout;
pub mod edid;
pub mod encoder_workers;
pub mod encoding;
#[cfg(feature = "storage")]
pub mod file_storage;
pub mod gpu;
pub mod host_activity;
pub mod idle;
mod idle_wait;
pub mod input_mapping;
pub mod model;
pub mod negotiation;
pub mod nfc;
pub mod persistence_contract;
#[cfg(all(target_os = "linux", feature = "platform"))]
pub mod process_stamped_file;
pub mod raw_frame;
pub mod release;
pub mod retirement;
pub mod retirement_limits;
pub mod retirement_work;
pub mod scheduling;
pub mod tablet_resolution;
pub mod tablets;
pub mod version;
pub mod video;
pub mod workspace;
pub use model::*;

pub mod connection;
pub mod credentials;

#[cfg(feature = "platform")]
pub mod diagnostics;

#[cfg(all(windows, feature = "storage"))]
pub mod windows;

#[cfg(feature = "storage")]
#[cfg_attr(windows, path = "windows/paths.rs")]
#[cfg_attr(not(windows), path = "linux/paths.rs")]
pub mod paths;
#[cfg(feature = "storage")]
pub mod storage;
#[cfg(feature = "storage")]
pub mod tablet_media;
#[cfg(feature = "storage")]
pub use storage::config_path;

#[cfg(feature = "commands")]
pub mod commands;
#[cfg(feature = "commands")]
pub use commands::spawn_reaped;

#[cfg(feature = "platform")]
pub mod lifecycle;

#[cfg(feature = "platform")]
pub mod cli;
#[cfg(feature = "platform")]
pub mod platform;

#[cfg(all(target_os = "linux", feature = "platform"))]
pub mod linux;
#[cfg(all(target_os = "linux", feature = "platform"))]
pub use linux::{daemon_is_running, runtime};

pub mod media_start;
