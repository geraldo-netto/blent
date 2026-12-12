//! Portable camera invitation boundary. Transport selection grants neither
//! connection authority nor Android camera permission. Native adapters own both.
use super::{CameraProfile, Lens};
use crate::connection::management::Camera;
use crate::tablets::Identity;
use anyhow::{ensure, Result};

pub use crate::connection::media::{Connection, Invitation, InvitationResult, Transports};

impl CameraProfile {
    pub fn target(&self) -> Result<Option<Identity>> {
        Identity::selection(self.serial.as_deref(), self.usb_peer.as_deref())
    }

    /// The invitation authorizes encoded output dimensions. The tablet selects its capture input.
    pub fn invitation_profile(&self) -> Result<Camera> {
        self.validate()?;
        Ok(Camera {
            width: self.width as u16,
            height: self.height as u16,
            fps: self.fps as u8,
            bitrate: self.bitrate as u16,
            min_bitrate: self.min_bitrate as u16,
            freshness_ms: self.freshness_ms as u16,
            lens: match self.lens {
                Lens::Front => 0,
                Lens::Rear => 1,
            },
            background: self.background,
            adaptive: self.adaptive_bitrate,
        })
    }
}

/// Camera authentication keeps the existing 64-character lowercase hex format.
/// Credentials deliberately remain outside Debug/serialization of profiles.
pub fn validate_credential(value: &str) -> Result<()> {
    ensure!(
        crate::connection::media::valid_credential(value),
        "invalid camera token"
    );
    Ok(())
}
