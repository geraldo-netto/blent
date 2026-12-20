//! Reusable host resource sharing, independent of display capture.
#[cfg(target_os = "linux")]
pub mod activity;
pub mod activity_follow;
#[cfg(target_os = "linux")]
pub mod adb_server;
#[cfg(target_os = "linux")]
pub mod audio;
pub mod audio_control;
#[cfg(target_os = "linux")]
pub mod camera;
pub mod camera_control;
mod camera_live;
pub mod capture_contract;
mod capture_retirement;
#[cfg(target_os = "linux")]
pub mod command_signals;
pub mod config_jobs;
mod control_outcome;
pub mod control_workers;
#[cfg(target_os = "linux")]
pub mod dpms_probe;
#[cfg(any(test, feature = "inproc-encoder"))]
mod encoder_parameter_sets;
#[cfg(any(test, target_os = "linux"))]
mod graceful_stop;
#[cfg(target_os = "linux")]
pub mod independent_process;
#[cfg(target_os = "linux")]
pub mod nfc;
pub mod nfc_control;
pub mod owned_task;
pub mod persistence_port;
mod session_adapters;
pub mod session_network;
pub mod session_state;
mod session_supervision;

// Shared wire/session state is built for every host target.
pub mod adb_inventory;
pub mod attachment;
pub mod config;
pub mod connection_discovery;
pub mod device_tasks;
pub mod display_connections;
pub mod display_quiescence;
pub mod display_slots;
pub mod ffmpeg_args;
pub mod hash_text;
pub mod latency;
pub mod media;
#[cfg(any(test, all(target_os = "linux", feature = "accessory-transport")))]
pub(crate) mod media_connection;
mod media_control;
pub mod media_registration;
pub mod media_request;
pub mod media_storage;
#[cfg(target_os = "linux")]
mod media_transport;
pub mod pipe_encoder;
pub mod raw_transfer;
pub mod registered_display;
pub mod registered_session;
#[path = "selection_types.rs"]
pub mod selection;
pub mod session_work;
pub mod tray_state;
pub mod usb;
#[cfg(target_os = "linux")]
pub mod usb_reset;
pub mod video_queue;
#[cfg(windows)]
pub mod windows_tray;

#[cfg(test)]
mod test_logging;

pub mod input;
pub mod stream;

// Linux display/input adapters are never linked into other host targets.
#[cfg(test)]
#[allow(dead_code)] // Shared probe also supports the binary packetizer benchmarks.
mod allocation_probe;
#[cfg(target_os = "linux")]
pub mod display_desktop;
#[cfg(target_os = "linux")]
pub mod kscreen;
#[cfg(target_os = "linux")]
pub mod kwin;
#[cfg(target_os = "linux")]
mod native_commands;
#[cfg(target_os = "linux")]
pub mod osk;
#[cfg(target_os = "linux")]
pub mod output_layout;
#[cfg(test)]
mod poll_probe;
#[cfg(target_os = "linux")]
pub mod vdisplay;

#[path = "session_core.rs"]
pub mod session;

mod annex_b;
pub mod annex_scan;
pub mod encoder_probe;
mod framed_annex_b;
#[path = "capture/probe_format.rs"]
pub mod probe_format;
#[cfg(target_os = "linux")]
pub mod throughput_probe;

#[path = "monitor/launch_policy.rs"]
mod launch_policy;
pub mod transport;
pub mod wifi;

pub mod command_output;
pub mod update;

pub mod bounded_line;
pub mod encoded_read;
pub mod encoder_worker_contract;
mod process_retirement;
pub mod runtime_owner;

#[cfg(feature = "accessory-transport")]
pub mod secure_connection;

#[cfg(feature = "accessory-transport")]
pub mod accessory;

#[cfg(feature = "accessory-transport")]
pub mod broker;

#[cfg(test)]
mod display_test_support;

pub mod native_scope;

pub mod work_admission;

pub mod activity_view;
mod watch_notice;

pub mod display_work;

pub mod current_work;

pub mod auxiliary_work;

#[cfg(target_os = "linux")]
pub mod auxiliary_source;

#[cfg(target_os = "linux")]
mod adb_command;
#[cfg(target_os = "linux")]
mod adb_mapping;
#[cfg(target_os = "linux")]
pub mod media_target;

pub mod report_scope;

mod start_request;

#[cfg(all(test, target_os = "linux"))]
mod accept_failure_tests;

mod cleanup_retry;
mod listener_retry;
