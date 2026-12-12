//! Linux process and runtime adapters.
pub mod appimage;
pub mod autostart;
pub mod daemon;
pub mod display_capacity;
pub mod display_control;
pub mod gpu;
pub mod pipe;
pub mod processes;
pub mod programs;
pub mod runtime;
pub mod user_service;

pub fn daemon_is_running(pid: u32) -> bool {
    processes::Stat::read(pid).is_some_and(|stat| stat.running_daemon())
}

pub mod capture_control;
pub mod packet;
