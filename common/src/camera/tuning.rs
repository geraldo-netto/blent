//! Portable camera controls and capability schema. Camera2 objects stay in Android.
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
pub mod balance;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "platform", derive(clap::ValueEnum))]
#[serde(rename_all = "lowercase")]
#[repr(u8)]
pub enum Metering {
    #[default]
    Device,
    Center,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "platform", derive(clap::ValueEnum))]
#[serde(rename_all = "lowercase")]
#[repr(u8)]
pub enum Noise {
    #[default]
    Device,
    Off,
    Fast,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "platform", derive(clap::ValueEnum))]
#[serde(rename_all = "lowercase")]
#[repr(u8)]
pub enum Flicker {
    #[default]
    Device,
    Auto,
    Hz50,
    Hz60,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "platform", derive(clap::Args))]
#[serde(default, deny_unknown_fields)]
pub struct Sensor {
    /// Exposure compensation in hundredths of an EV; rounded to camera steps.
    #[cfg_attr(feature = "platform", arg(long, default_value_t = 0))]
    pub exposure: i16,
    #[cfg_attr(feature = "platform", arg(long, value_enum, default_value = "device"))]
    pub metering: Metering,
    #[cfg_attr(feature = "platform", arg(long, value_enum, default_value = "device"))]
    pub noise: Noise,
    #[cfg_attr(feature = "platform", arg(long, value_enum, default_value = "device"))]
    pub flicker: Flicker,
}
impl Sensor {
    pub fn validate(self) -> Result<()> {
        ensure!(
            (-300..=300).contains(&self.exposure),
            "Exposure must be -3 to +3 EV"
        );
        Ok(())
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Encoding {
    pub ceiling: u16,
    pub floor: u16,
    pub adaptive: bool,
}
impl Encoding {
    pub fn from_profile(profile: &super::CameraProfile) -> Self {
        Self {
            ceiling: profile.bitrate as u16,
            floor: profile.min_bitrate as u16,
            adaptive: profile.adaptive_bitrate,
        }
    }
    pub fn write_profile(self, profile: &mut super::CameraProfile) {
        profile.bitrate = self.ceiling.into();
        profile.min_bitrate = self.floor.into();
        profile.adaptive_bitrate = self.adaptive;
    }
}
/// A live edge-processing request. Device leaves the recording template intact.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum Detail {
    #[default]
    Device,
    Fast,
    Off,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Command {
    pub revision: u64,
    pub sensor: Sensor,
    pub face_priority: bool,
    pub detail: Detail,
    pub encoding: Encoding,
}
impl Command {
    /// One camera packet acknowledgement, including its pending control command.
    pub fn feedback(self, sequence: u64) -> [u8; 26] {
        let mut out = [0; 26];
        out[..8].copy_from_slice(&sequence.to_be_bytes());
        out[8..16].copy_from_slice(&self.revision.to_be_bytes());
        out[16..18].copy_from_slice(&self.sensor.exposure.to_be_bytes());
        out[18] = self.sensor.metering as u8;
        out[19] = self.sensor.noise as u8;
        out[20] = self.sensor.flicker as u8;
        out[21..23].copy_from_slice(&self.encoding.ceiling.to_be_bytes());
        out[23..25].copy_from_slice(&self.encoding.floor.to_be_bytes());
        out[25] = u8::from(self.encoding.adaptive)
            | (u8::from(self.face_priority) << 1)
            | ((self.detail as u8) << 2);
        out
    }
}

/// The camera step is `cents_numerator / denominator` hundredths of an EV.
#[derive(Clone, Copy)]
struct ExposureSteps {
    cents_numerator: i64,
    denominator: i64,
    minimum: i64,
    maximum: i64,
}

impl ExposureSteps {
    fn wire_bounds(self) -> std::ops::RangeInclusive<i16> {
        let inward = |index| (index * self.cents_numerator / self.denominator) as i16;
        inward(self.minimum)..=inward(self.maximum)
    }

    fn nearest_index(self, cents: i16) -> i64 {
        round_ratio(i64::from(cents) * self.denominator, self.cents_numerator)
    }

    fn wire_value(self, index: i64) -> i16 {
        let bounded = index.clamp(self.minimum, self.maximum);
        let cents = round_ratio(bounded * self.cents_numerator, self.denominator) as i16;
        let bounds = self.wire_bounds();
        cents.clamp(*bounds.start(), *bounds.end())
    }
}

fn round_ratio(value: i64, divisor: i64) -> i64 {
    (value.abs() + divisor / 2) / divisor * value.signum()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capabilities {
    pub minimum: i32,
    pub maximum: i32,
    pub numerator: u32,
    pub denominator: u32,
    pub center: bool,
    pub face_priority: bool,
    pub detail: bool,
    pub noise_mask: u8,
    pub flicker_mask: u8,
}
impl Capabilities {
    pub fn decode(bytes: [u8; 20]) -> Result<Self> {
        ensure!(
            bytes[16] <= 1 && bytes[19] <= 3,
            "Invalid camera capability flags"
        );
        let value = Self {
            minimum: i32::from_be_bytes(bytes[..4].try_into()?),
            maximum: i32::from_be_bytes(bytes[4..8].try_into()?),
            numerator: u32::from_be_bytes(bytes[8..12].try_into()?),
            denominator: u32::from_be_bytes(bytes[12..16].try_into()?),
            center: bytes[16] != 0,
            face_priority: bytes[19] & 1 != 0,
            detail: bytes[19] & 2 != 0,
            noise_mask: bytes[17],
            flicker_mask: bytes[18],
        };
        value.validate()?;
        Ok(value)
    }
    fn validate(self) -> Result<()> {
        ensure!(
            (-1000..=0).contains(&self.minimum) && (0..=1000).contains(&self.maximum),
            "Invalid camera exposure range"
        );
        ensure!(
            self.numerator <= 1_000_000 && (1..=1_000_000).contains(&self.denominator),
            "Invalid camera exposure step"
        );
        ensure!(
            self.noise_mask & 1 == 1 && self.noise_mask <= 7,
            "Invalid noise capabilities"
        );
        ensure!(
            self.flicker_mask & 1 == 1 && self.flicker_mask <= 15,
            "Invalid flicker capabilities"
        );
        Ok(())
    }
    pub fn exposure_bounds(self) -> (f64, f64, f64) {
        let Some(steps) = self.exposure_steps(3) else {
            return (0.0, 0.0, 0.0);
        };
        let step = f64::from(self.numerator) / f64::from(self.denominator);
        (
            steps.minimum as f64 * step,
            steps.maximum as f64 * step,
            step,
        )
    }
    /// Closest admitted manual compensation to a request in hundredths of an EV.
    pub fn manual_exposure(self, hundredths: i16) -> i16 {
        let Some(steps) = self.exposure_steps(3) else {
            return 0;
        };
        let bounds = steps.wire_bounds();
        let bounded = hundredths.clamp(*bounds.start(), *bounds.end());
        steps.wire_value(steps.nearest_index(bounded))
    }

    fn exposure_steps(self, limit_ev: i64) -> Option<ExposureSteps> {
        if self.numerator == 0 || self.denominator == 0 {
            return None;
        }
        let numerator = i64::from(self.numerator);
        let denominator = i64::from(self.denominator);
        let limit = limit_ev * denominator / numerator;
        Some(ExposureSteps {
            cents_numerator: 100 * numerator,
            denominator,
            minimum: i64::from(self.minimum).clamp(-limit, 0),
            maximum: i64::from(self.maximum).clamp(0, limit),
        })
    }

    pub fn accepts(self, sensor: Sensor) -> Result<()> {
        sensor.validate()?;
        let bounds = self
            .exposure_steps(3)
            .map_or(0..=0, ExposureSteps::wire_bounds);
        ensure!(
            bounds.contains(&sensor.exposure),
            "Exposure outside camera range"
        );
        ensure!(
            sensor.metering != Metering::Center || self.center,
            "Center metering unavailable"
        );
        ensure!(
            self.noise_mask & (1 << sensor.noise as u8) != 0,
            "Noise mode unavailable"
        );
        ensure!(
            self.flicker_mask & (1 << sensor.flicker as u8) != 0,
            "Flicker mode unavailable"
        );
        Ok(())
    }
}
#[cfg(test)]
mod tests;
