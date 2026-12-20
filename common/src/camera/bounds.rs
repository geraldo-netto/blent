//! Inclusive camera profile limits for domain settings and wire invitations.
use std::ops::RangeInclusive;

pub(crate) const FILTER_THREADS: RangeInclusive<u8> = 1..=4;
pub(crate) const WIDTH: RangeInclusive<u32> = 160..=1920;
pub(crate) const HEIGHT: RangeInclusive<u32> = 120..=1080;
pub(crate) const REQUEST_FPS: RangeInclusive<u32> = 5..=60;
pub(crate) const FPS: RangeInclusive<u32> = 5..=30;
pub(crate) const BITRATE_KBPS: RangeInclusive<u32> = 256..=20000;
pub(crate) const FRESHNESS_MS: RangeInclusive<u32> = 50..=2000;

pub(crate) fn even_dimension(value: u32) -> bool {
    value.is_multiple_of(2)
}
