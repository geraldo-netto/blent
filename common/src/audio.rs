//! T717 portable audio policy. Native adapters remain unavailable until validated.
//! No default-device changes, native calls, IO or automatic session restoration here.
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};

mod buffer;
mod clock;
pub mod connection;
pub use clock::{ClockSample, DriftMeasurement, CLOCK_BYTES};
mod settings;
pub use settings::{AudioController, AudioOptions, AudioSettings, AudioState, AudioStatus};
mod wire;
pub use buffer::{PcmQueue, QueueError, RenderResult};
pub use wire::{
    AudioGrant, FrameReader, FrameWriter, MonoPcmBlock, PcmBlock, PcmView, PipeStaging, Request,
    FRAME_HEADER_BYTES, HELLO_BYTES, REQUEST_MAGIC,
};

pub const SAMPLE_RATE: u32 = 48_000;
pub const BLOCK_FRAMES: usize = 480;
pub const MAX_SAMPLES: usize = BLOCK_FRAMES * 2;
pub const MAX_DRIFT_PPM: i32 = 1_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "platform", derive(clap::ValueEnum))]
#[repr(u8)]
pub enum Direction {
    Microphone = 1,
    Speakers = 2,
}

impl Direction {
    pub const fn channels(self) -> usize {
        self as usize
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "platform", derive(clap::ValueEnum))]
#[repr(u8)]
pub enum Processing {
    #[default]
    Speech = 1,
    Raw = 2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "platform", derive(clap::Args))]
pub struct AudioProfile {
    #[cfg_attr(feature = "platform", arg(long, value_enum, default_value_t = Direction::Microphone))]
    pub direction: Direction,
    #[cfg_attr(feature = "platform", arg(long, value_enum, default_value_t = Processing::default()))]
    pub processing: Processing,
    // Target queued PCM in 10 ms steps; the queue admits one extra jitter block at maximum prefill.
    #[cfg_attr(feature = "platform", arg(long, default_value_t = Self::DEFAULT_BUFFER_MS))]
    pub buffer_ms: u16,
    #[cfg_attr(feature = "platform", arg(long))]
    pub background: bool,
}

impl AudioProfile {
    const DEFAULT_BUFFER_MS: u16 = 40;

    pub fn new(direction: Direction) -> Self {
        Self {
            direction,
            processing: Processing::default(),
            buffer_ms: Self::DEFAULT_BUFFER_MS,
            background: false,
        }
    }

    pub fn validate(self) -> Result<()> {
        validate_buffer(self.buffer_ms)
    }
}

pub(crate) fn validate_buffer(buffer_ms: u16) -> Result<()> {
    ensure!(
        (20..=200).contains(&buffer_ms),
        "audio buffer must be 20–200 ms"
    );
    ensure!(
        buffer_ms.is_multiple_of(10),
        "audio buffer must use 10 ms steps"
    );
    Ok(())
}

/// Advertise only native, validated capabilities for the current endpoint/route.
/// Speech means that processing can be requested, not that AEC is effective.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AudioCapabilities {
    pub microphone: bool,
    pub speakers: bool,
    pub speech: bool,
    pub raw: bool,
    pub background: bool,
}

impl AudioCapabilities {
    pub fn validate(self, profile: AudioProfile) -> Result<()> {
        profile.validate()?;
        let direction = match profile.direction {
            Direction::Microphone => self.microphone,
            Direction::Speakers => self.speakers,
        };
        ensure!(direction, "audio direction/48 kHz s16le format unsupported");
        let processing = match profile.processing {
            Processing::Speech => self.speech,
            Processing::Raw => self.raw,
        };
        ensure!(processing, "audio processing unsupported");
        ensure!(
            !profile.background || self.background,
            "background audio unsupported"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod staging_tests;
