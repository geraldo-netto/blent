//! T2757. Correlate only an exact Android SEI returned by the decoder.
use super::{Duration, Instant, VecDeque, Window, LIMIT};
const PREFIX: &[u8] = b"\0\0\0\x01\x06\x05\x41BlentCameraFrame";

#[derive(Debug, Clone, Copy)]
struct Arrival {
    stamp: [u8; 49],
    at: Instant,
    lower: Duration,
    uncertainty: Duration,
}

fn number(bytes: &[u8]) -> Option<u64> {
    u64::from_str_radix(std::str::from_utf8(bytes).ok()?, 16).ok()
}

impl Arrival {
    fn parse(packet: &[u8], at: Instant, interval: Duration) -> Option<Self> {
        let marker = packet.strip_prefix(PREFIX)?.get(..50)?;
        let stamp: [u8; 49] = marker[..49].try_into().ok()?;
        if marker[49] != 128
            || !matches!(stamp[0], b'C' | b'S')
            || !stamp[1..].iter().all(u8::is_ascii_hexdigit)
        {
            return None;
        }
        let lower = Duration::from_nanos(number(&stamp[17..33])?);
        let since_ack = Duration::from_nanos(number(&stamp[33..])?);
        // Previous host receipt <= Android ACK <= encoder sample <= current receipt.
        let uncertainty = interval.checked_sub(since_ack)?;
        if lower > Duration::from_secs(10) || uncertainty > Duration::from_secs(5) {
            return None;
        }
        Some(Self {
            stamp,
            at,
            lower,
            uncertainty,
        })
    }
}

#[derive(Default, Debug)]
pub(super) struct Timing {
    previous: Option<Instant>,
    pending: VecDeque<Arrival>,
    frames: VecDeque<(u64, Arrival)>,
    last_sensor: Option<u64>,
    lower: Window,
    upper: Window,
    sensor: bool,
}

impl Timing {
    pub fn packet(&mut self, packet: &[u8], at: Instant) {
        let Some(previous) = self.previous.replace(at) else {
            return;
        };
        let Some(arrival) = Arrival::parse(packet, at, at.saturating_duration_since(previous))
        else {
            return;
        };
        if self.pending.len() == LIMIT {
            self.pending.pop_front();
        }
        self.pending.push_back(arrival);
    }

    pub fn associate(&mut self, frame: u64, stamp: [u8; 49]) {
        let Some(index) = self.pending.iter().position(|a| a.stamp == stamp) else {
            return;
        };
        let arrival = self.pending.remove(index).unwrap();
        if self.frames.len() == LIMIT {
            self.frames.pop_front();
        }
        self.frames.push_back((frame, arrival));
    }

    pub fn written(
        &mut self,
        frame: u64,
        published: Instant,
        now: Instant,
    ) -> Option<[(&'static str, u128); 7]> {
        let index = self.frames.iter().position(|(id, _)| *id == frame)?;
        let (_, a) = self.frames.remove(index)?;
        let id = number(&a.stamp[1..17])?;
        if self.last_sensor.is_some_and(|last| id <= last) {
            return None;
        }
        self.last_sensor = Some(id);
        if self.sensor != (a.stamp[0] == b'S') {
            self.lower = Window::default();
            self.upper = Window::default();
        }
        self.sensor = a.stamp[0] == b'S';
        let age = now.saturating_duration_since(a.at) + a.lower;
        self.lower.record(now, age);
        self.upper.record(now, age + a.uncertainty);
        Some([
            ("sensor_ns", id.into()),
            ("sensor_clock", self.sensor.into()),
            ("encode_us", a.lower.as_micros()),
            (
                "receipt_to_publication_us",
                published.saturating_duration_since(a.at).as_micros(),
            ),
            (
                "publication_to_write_us",
                now.saturating_duration_since(published).as_micros(),
            ),
            ("lower_us", age.as_micros()),
            ("upper_us", (age + a.uncertainty).as_micros()),
        ])
    }

    pub fn snapshot(&self, now: Instant) -> Option<blent_config::camera::CameraAge> {
        Some(blent_config::camera::CameraAge {
            sensor_clock: self.sensor,
            lower: self.lower.ages(now)?,
            upper: self.upper.ages(now)?,
        })
    }
}
