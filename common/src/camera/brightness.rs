//! Optional center-metered shadow lift for bounded, limited-range YUV420 frames.
//! One decoder owns this scalar state. Each call exclusively borrows a complete
//! unpublished frame. It retains one correction table, with no frame borrow
//! or native resource held between calls.
use super::{CameraProfile, ShadowMode};
use anyhow::{ensure, Result};

pub struct AutoBrightness {
    width: usize,
    height: usize,
    bytes: usize,
    gamma: f32,
    blend: f32,
    mode: ShadowMode,
    strength: u8,
    cached: Option<CachedCorrection>,
}

struct CachedCorrection {
    key: (u32, u8),
    table: Option<[u8; 256]>,
}

impl AutoBrightness {
    pub fn new(profile: &CameraProfile) -> Result<Self> {
        let bytes = profile.frame_bytes()?;
        ensure!(
            profile.shadow_strength <= 100,
            "shadow strength must be 0–100"
        );
        ensure!(
            super::bounds::REQUEST_FPS.contains(&profile.fps),
            "camera FPS must be 5–60"
        );
        Ok(Self {
            width: profile.width as usize,
            height: profile.height as usize,
            bytes,
            gamma: 1.0,
            mode: profile.shadow_mode,
            strength: profile.shadow_strength,
            cached: None,
            // Approximately 0.3 seconds to settle 63% of an exposure change.
            blend: 1.0 - (-1.0 / (super::rates::offer(profile.fps) as f32 * 0.3)).exp(),
        })
    }

    pub fn update(&mut self, mode: ShadowMode, strength: u8) -> Result<()> {
        ensure!(strength <= 100, "shadow strength must be 0–100");
        self.mode = mode;
        self.strength = strength;
        Ok(())
    }

    pub fn apply(&mut self, frame: &mut [u8]) -> Result<()> {
        if let Some(table) = self.meter(frame)? {
            correct(&mut frame[..self.width * self.height], &table);
        }
        Ok(())
    }

    /// Advance smoothing once on the complete unrotated input. None means identity.
    pub fn meter(&mut self, frame: &[u8]) -> Result<Option<[u8; 256]>> {
        ensure!(
            frame.len() == self.bytes,
            "camera brightness frame length mismatch"
        );
        if self.mode == ShadowMode::Off {
            self.gamma = 1.0;
            return Ok(None);
        }
        self.update_exposure(&frame[..self.width * self.height]);
        Ok(self.correction())
    }

    // Meter before deciding whether this frame needs any pixel writes.
    fn update_exposure(&mut self, luma: &[u8]) {
        let target = match self.mode {
            ShadowMode::Manual => 0.45,
            _ => {
                let level = self.center_luma(luma).clamp(1.0 / 219.0, 0.5);
                (0.5f32.ln() / level.ln()).clamp(0.45, 1.0)
            }
        };
        self.gamma += (target - self.gamma) * self.blend;
    }

    fn correction(&mut self) -> Option<[u8; 256]> {
        if self.strength == 0 || self.gamma == 1.0 {
            return None;
        }
        let key = (self.gamma.to_bits(), self.strength);
        if let Some(cached) = &self.cached {
            if cached.key == key {
                return cached.table;
            }
        }
        let table = curve(self.gamma, self.strength);
        // Rounding can also leave the entire mapping unchanged near unity.
        let table = table.iter().copied().ne(0..=u8::MAX).then_some(table);
        self.cached = Some(CachedCorrection { key, table });
        table
    }

    fn center_luma(&self, luma: &[u8]) -> f32 {
        let mut total = 0u32;
        let mut count = 0u32;
        let mut dark_total = 0u32;
        let mut dark_count = 0u32;
        // Central half of each axis; at most 64 x 64 samples, no face detection.
        for y in (self.height / 4..self.height * 3 / 4).step_by(self.height.div_ceil(128)) {
            for x in (self.width / 4..self.width * 3 / 4).step_by(self.width.div_ceil(128)) {
                let value = u32::from(luma[y * self.width + x].clamp(16, 235) - 16);
                total += value;
                if value <= 61 {
                    dark_total += value;
                    dark_count += 1;
                }
                count += 1;
            }
        }
        // Ignore sparse shadows. A dark area covering at least a quarter of
        // the center can drive the existing highlight-protected curve.
        if dark_count * 4 >= count {
            return dark_total as f32 / (dark_count as f32 * 219.0);
        }
        total as f32 / (count as f32 * 219.0)
    }
}

pub(super) fn correct(luma: &mut [u8], table: &[u8; 256]) {
    for value in luma {
        *value = table[*value as usize];
    }
}

fn curve(gamma: f32, strength: u8) -> [u8; 256] {
    #[cfg(test)]
    tests::CURVES.set(tests::CURVES.get() + 1);
    let mut table = std::array::from_fn(|value| value as u8);
    for (value, entry) in table.iter_mut().enumerate().take(236).skip(16) {
        let normalized = (value - 16) as f32 / 219.0;
        let lift = (normalized.powf(gamma) - normalized)
            * (1.0 - normalized).powi(2)
            * f32::from(strength)
            / 100.0;
        *entry = (16.0 + 219.0 * (normalized + lift)).round() as u8;
    }
    table
}

#[cfg(test)]
mod tests;
