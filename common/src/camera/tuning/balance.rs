//! Session-local exposure feedback from the decoded, limited-range Y plane.
//! Each observation borrows one complete frame. Only timing and scene class survive the call.
use super::{Capabilities, Flicker, Metering, Noise, Sensor};
use crate::camera::CameraProfile;
use anyhow::{ensure, Result};
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scene {
    Dim,
    Backlit,
    Balanced,
    Bright,
}

fn observe_scene(frame: &[u8], width: usize, height: usize) -> Scene {
    let mut center = 0u32;
    let mut center_shadows = 0u32;
    let mut highlights = 0u32;
    // Fixed 16×16 grid, with 64 metering samples in the central half.
    for row in 0..16 {
        let y = (2 * row + 1) * height / 32;
        for column in 0..16 {
            let x = (2 * column + 1) * width / 32;
            let sample = frame[y * width + x];
            highlights += u32::from(sample >= 228);
            if (4..12).contains(&row) && (4..12).contains(&column) {
                center += u32::from(sample);
                center_shadows += u32::from(sample <= 77);
            }
        }
    }
    classify(center / 64, center_shadows, highlights)
}

fn classify(center_mean: u32, center_shadows: u32, highlights: u32) -> Scene {
    match (center_mean, center_shadows, highlights) {
        // In a split-lit center, a quarter of its samples still represents
        // a substantial subject. Bright surroundings must not lower exposure.
        (0..=77, _, 16..) | (_, 16.., 16..) => Scene::Backlit,
        (0..=77, _, _) => Scene::Dim,
        (170.., _, _) | (_, _, 32..) => Scene::Bright,
        _ => Scene::Balanced,
    }
}

fn exposure(current: i16, direction: i8, caps: Capabilities) -> i16 {
    let (_, _, step) = caps.exposure_bounds();
    if direction == 0 || step == 0.0 {
        return current;
    }
    let hundredths = step * 100.0;
    // Respect both the native step and the centi-EV wire precision.
    let stride = (1.0 / hundredths).round().max(1.0);
    let index = (f64::from(current) / hundredths).round() + f64::from(direction) * stride;
    let (low, high) = caps.wire_bounds(2);
    (index * hundredths).round().clamp(low, high) as i16
}

fn metering(scene: Scene, caps: Capabilities) -> Metering {
    if scene == Scene::Backlit && caps.center && !caps.face_priority {
        Metering::Center
    } else {
        Metering::Device
    }
}

fn adjusted(scene: Scene, current: Sensor, caps: Capabilities) -> Sensor {
    let direction = match scene {
        Scene::Dim => 1,
        Scene::Bright => -1,
        _ => 0,
    };
    Sensor {
        exposure: if caps.face_priority {
            0
        } else {
            exposure(current.exposure, direction, caps)
        },
        metering: metering(scene, caps),
        noise: if matches!(scene, Scene::Dim | Scene::Backlit) && caps.noise_mask & 4 != 0 {
            Noise::Fast
        } else {
            Noise::Device
        },
        flicker: if caps.flicker_mask & 2 != 0 {
            Flicker::Auto
        } else {
            Flicker::Device
        },
    }
}

#[derive(Default)]
pub struct Feedback {
    next: Duration,
    previous: Option<Scene>,
}

impl Feedback {
    /// Time is elapsed since the owning session began. A change needs two consecutive
    /// observations 750 ms apart. The caller waits for acknowledgement before feeding back.
    pub fn observe(
        &mut self,
        now: Duration,
        frame: &[u8],
        profile: &CameraProfile,
        caps: Capabilities,
        current: Sensor,
    ) -> Result<Sensor> {
        if now < self.next {
            return Ok(current);
        }
        ensure!(
            frame.len() == profile.frame_bytes()?,
            "Incomplete camera feedback frame"
        );
        caps.validate()?;
        caps.accepts(current)?;
        let scene = observe_scene(frame, profile.width as usize, profile.height as usize);
        self.next = now.saturating_add(Duration::from_millis(750));
        if self.previous.replace(scene) != Some(scene) {
            return Ok(current);
        }
        self.previous = None;
        Ok(adjusted(scene, current, caps))
    }
}

#[cfg(test)]
mod tests;
