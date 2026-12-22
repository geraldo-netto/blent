//! Narrow native camera pipeline entry points for the opt-in measurement tool.
//! Reuse the production owners; do not recompile their modules under a new parent.
pub use super::decoder::connection;
pub use super::decoder::hardware::Vaapi;
/// T2809 paced decoder trials for the opt-in measurement example.
pub use super::decoder::trial::measure as decoder_trials;
pub use super::outputs::{Frame, Frames};
pub use crate::adb_command::broadcast_accepted;
pub use crate::adb_mapping::{Lease, Target};

/// Borrow a decoded YUV420 publication while its original frame lease is held.
pub fn decoded_pixels(frame: &Frame) -> &[u8] {
    &frame.pixels
}
