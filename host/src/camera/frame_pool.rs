//! Bounded immutable frame leases. A retained reader can never be overwritten.
use anyhow::{ensure, Result};
use std::sync::Arc;
use tokio::io::{AsyncRead, AsyncReadExt};
const MAX_BYTES: usize = 1920 * 1080 * 3 / 2;

pub(super) struct Pool {
    sensor_rotation: u8,
    slots: Vec<Arc<Vec<u8>>>,
    discard: Vec<u8>,
    processing: Option<Processing>,
}

struct Processing {
    transform: blent_config::camera::transform::Transform,
    live: Arc<crate::camera_live::Session>,
    brightness: blent_config::camera::brightness::AutoBrightness,
}

impl Processing {
    fn prepare(&mut self, rotation: u8, bytes: &mut Vec<u8>, spare: &mut Vec<u8>) -> Result<()> {
        let (revision, image) = self.live.observe_frame(bytes)?;
        let oriented = image.oriented(rotation)?;
        // Meter the full active picture before a quarter turn adds black bars.
        self.brightness.update(image.shadows, image.strength)?;
        let curve = self.brightness.meter(bytes)?;
        self.transform
            .apply(oriented, curve.as_ref(), bytes, spare)?;
        self.live.applied(revision);
        Ok(())
    }
}

impl Pool {
    pub(super) fn for_session(live: Arc<crate::camera_live::Session>) -> Result<Self> {
        let profile = &live.profile;
        let mut pool = Self::configured(profile.frame_bytes()?)?;
        pool.processing = Some(Processing {
            brightness: blent_config::camera::brightness::AutoBrightness::new(profile)?,
            transform: blent_config::camera::transform::Transform::new(profile)?,
            live,
        });
        Ok(pool)
    }

    pub(super) fn orient(&mut self, rotation: u8) -> Result<()> {
        ensure!(rotation <= 3, "Invalid camera sensor orientation");
        self.sensor_rotation = rotation;
        Ok(())
    }
    pub(super) fn configured(bytes: usize) -> Result<Self> {
        let slots = blent_config::retirement_limits::configured("BLENT_CAMERA_FRAME_SLOTS", 3, 16)?;
        Self::new(bytes, slots)
    }
    pub(super) fn new(bytes: usize, slots: usize) -> Result<Self> {
        ensure!(
            (1..=MAX_BYTES).contains(&bytes),
            "Invalid camera frame length"
        );
        ensure!(
            (2..=16).contains(&slots),
            "Camera frame slots must be 2..16"
        );
        Ok(Self {
            sensor_rotation: 0,
            slots: (0..slots).map(|_| Arc::new(vec![0; bytes])).collect(),
            discard: vec![0; bytes],
            processing: None,
        })
    }
    pub(super) async fn read(
        &mut self,
        input: &mut (impl AsyncRead + Unpin),
    ) -> Result<Option<Arc<Vec<u8>>>> {
        for slot in &mut self.slots {
            if let Some(bytes) = Arc::get_mut(slot) {
                input.read_exact(bytes).await?;
                if let Some(processing) = &mut self.processing {
                    processing.prepare(self.sensor_rotation, bytes, &mut self.discard)?;
                }
                return Ok(Some(slot.clone()));
            }
        }
        // Drain one whole frame to preserve framing/freshness without an
        // unbounded allocation or waiting for a stuck preview/output reader.
        input.read_exact(&mut self.discard).await?;
        Ok(None)
    }
}

#[cfg(test)]
#[path = "frame_pool/tests.rs"]
mod tests;
