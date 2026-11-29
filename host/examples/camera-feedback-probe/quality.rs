//! Per-second scene statistics. Sampled pixels never leave this process.
use super::ownership::Owner;
use anyhow::{ensure, Result};
use blent_config::camera::{CameraProfile, ImageMode};
use serde::Serialize;
use std::time::Duration;

#[derive(Default, Serialize)]
pub(super) struct Bucket {
    second: u64,
    mode: ImageMode,
    frames: u64,
    pending_frames: u64,
    acknowledged_frames: u64,
    capture_size: Option<(u16, u16)>,
    output_size: Option<(u16, u16)>,
    samples: u64,
    luma_sum: u64,
    center_luma_sum: u64,
    center_samples: u64,
    black_samples: u64,
    white_samples: u64,
    horizontal_detail_sum: u64,
    between_frame_difference_sum: u64,
    motion_samples: u64,
}

pub(super) struct Comparison {
    initial: ImageMode,
    profile: CameraProfile,
    seconds: u64,
    previous: Option<[u8; 1024]>,
    pub(super) buckets: Vec<Bucket>,
}

impl Comparison {
    pub(super) fn new(profile: &CameraProfile, seconds: u64) -> Self {
        Self {
            initial: profile.image_mode,
            profile: profile.clone(),
            seconds,
            previous: None,
            buckets: Vec::with_capacity(seconds as usize + 1),
        }
    }
    fn mode(&self, second: u64) -> ImageMode {
        if second * 3 / self.seconds != 1 {
            return self.initial;
        }
        match self.initial {
            ImageMode::Auto => ImageMode::Manual,
            ImageMode::Manual => ImageMode::Auto,
        }
    }
    pub(super) fn verify(&self) -> Result<()> {
        for phase in 0..3 {
            let end = ((phase + 1) * self.seconds).div_ceil(3);
            ensure!(
                self.buckets
                    .iter()
                    .any(|b| b.second < end && b.second >= end - 2 && b.acknowledged_frames > 0),
                "no confirmed live settings at end of phase {}",
                phase + 1
            );
        }
        Ok(())
    }

    pub(super) fn record(&mut self, owner: &Owner, elapsed: Duration, pixels: &[u8]) -> Result<()> {
        let second = elapsed.as_secs().min(self.seconds);
        self.profile.image_mode = self.mode(second);
        let status = owner.adjust(&self.profile)?;
        ensure!(
            status.error.is_none(),
            "Camera rejected tuning request: {:?}",
            status.error
        );
        if self.buckets.last().map(|b| b.second) != Some(second) {
            self.buckets.push(Bucket {
                second,
                mode: self.profile.image_mode,
                ..Default::default()
            });
        }
        let grid = grid(
            pixels,
            self.profile.width as usize,
            self.profile.height as usize,
        );
        let bucket = self.buckets.last_mut().unwrap();
        if let Some(geometry) = status.geometry {
            bucket.capture_size = Some(geometry.capture);
            bucket.output_size = Some(geometry.output);
        }
        bucket.frames += 1;
        bucket.pending_frames += u64::from(status.pending);
        bucket.acknowledged_frames +=
            u64::from(status.capabilities.is_some() && !status.pending && !status.restart_required);
        bucket.measure(&grid);
        if let Some(previous) = self.previous.replace(grid) {
            bucket.motion_samples += 1024;
            bucket.between_frame_difference_sum += previous
                .iter()
                .zip(grid)
                .map(|(&a, b)| u64::from(a.abs_diff(b)))
                .sum::<u64>();
        }
        Ok(())
    }
}

fn grid(pixels: &[u8], width: usize, height: usize) -> [u8; 1024] {
    std::array::from_fn(|i| {
        let x = (2 * (i % 32) + 1) * width / 64;
        let y = (2 * (i / 32) + 1) * height / 64;
        pixels[y * width + x]
    })
}

impl Bucket {
    fn measure(&mut self, grid: &[u8; 1024]) {
        for (i, &y) in grid.iter().enumerate() {
            self.samples += 1;
            self.luma_sum += u64::from(y);
            self.black_samples += u64::from(y <= 18);
            self.white_samples += u64::from(y >= 233);
            if (8..24).contains(&(i / 32)) && (8..24).contains(&(i % 32)) {
                self.center_luma_sum += u64::from(y);
                self.center_samples += 1;
            }
            if i % 32 != 0 {
                self.horizontal_detail_sum += u64::from(y.abs_diff(grid[i - 1]));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn t1827_scene_statistics_preserve_center_clipping_and_direction() {
        let mut frame = vec![240; 64 * 64];
        for y in 16..48 {
            frame[y * 64 + 16..y * 64 + 48].fill(16);
        }
        let mut bucket = Bucket::default();
        bucket.measure(&grid(&frame, 64, 64));
        assert_eq!(bucket.samples, 1024);
        assert_eq!((bucket.black_samples, bucket.white_samples), (256, 768));
        assert_eq!(bucket.center_luma_sum, 16 * 256);
        assert_eq!(bucket.horizontal_detail_sum, 32 * (240 - 16));
    }

    #[test]
    fn t1827_all_three_phases_need_recent_acknowledged_settings() {
        let mut comparison = Comparison::new(&CameraProfile::default(), 7);
        for second in 0..7 {
            assert_eq!(
                comparison.mode(second) == ImageMode::Auto,
                (3..5).contains(&second)
            );
        }
        for second in [1, 3, 6] {
            assert!(comparison.verify().is_err());
            comparison.buckets.push(Bucket {
                second,
                acknowledged_frames: 1,
                ..Default::default()
            });
        }
        assert!(comparison.verify().is_ok());
        comparison.buckets[1].acknowledged_frames = 0;
        assert!(comparison.verify().is_err());
    }
}
