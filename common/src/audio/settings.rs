use super::{AudioProfile, Direction};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AudioOptions {
    pub profile: AudioProfile,
    pub serial: Option<String>,
    /// Explicit direct-USB tablet certificate fingerprint; never selects ADB.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usb_peer: Option<String>,
}
impl AudioOptions {
    pub fn new(direction: Direction) -> Self {
        Self {
            profile: AudioProfile::new(direction),
            serial: None,
            usb_peer: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AudioSettings {
    pub microphone: AudioOptions,
    pub speakers: AudioOptions,
}
impl Default for AudioSettings {
    fn default() -> Self {
        Self {
            microphone: AudioOptions::new(Direction::Microphone),
            speakers: AudioOptions::new(Direction::Speakers),
        }
    }
}

impl AudioSettings {
    pub fn validate(&self) -> Result<()> {
        self.microphone
            .validate_for(Direction::Microphone)
            .context("Microphone settings")?;
        self.speakers
            .validate_for(Direction::Speakers)
            .context("Speaker settings")?;
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioStatus {
    pub state: AudioState,
    pub detail: String,
}
impl Default for AudioStatus {
    fn default() -> Self {
        Self {
            state: AudioState::Stopped,
            detail: "Stopped".into(),
        }
    }
}

/// UI-facing manual controller. Native construction belongs in one platform factory.
pub trait AudioController {
    fn close(self: Box<Self>) -> crate::retirement::Fence;
    fn start(&self, options: AudioOptions) -> Result<crate::media_start::Start>;
    fn stop(&self);
    fn status(&self) -> AudioStatus;
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AudioState {
    #[default]
    Stopped,
    Starting,
    /// Host manual intent retained; no native session is admitted while paused.
    Paused,
    Streaming,
    Stopping,
    Failed,
}

impl AudioState {
    /// Host controls retain Stop until the manual intent actually ends.
    pub fn is_active(self) -> bool {
        !matches!(self, Self::Stopped | Self::Failed)
    }
}
