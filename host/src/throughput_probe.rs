//! Packet collection and steady-state timing for isolated encoder probes.
use crate::media::VideoPacket;
use anyhow::{ensure, Result};
use std::{future::Future, time::Instant};

pub const FRAME_LIMIT: usize = 65;
const WARMUP_FRAMES: usize = 8;

pub struct Summary {
    pub first_us: u64,
    pub p95_us: u64,
    pub fps: f64,
}

/// A read count of zero marks end of input. Its batch may still contain
/// buffered frames. The caller retains its parser and owns native shutdown.
pub async fn drain<State, Read>(
    started: Instant,
    mut state: State,
    mut read_batch: impl FnMut(State) -> Read,
) -> Result<(Vec<u64>, Option<VideoPacket>)>
where
    Read: Future<Output = Result<(State, usize, Vec<VideoPacket>)>>,
{
    let mut times = Vec::with_capacity(FRAME_LIMIT);
    let mut sample = None;
    loop {
        let (next_state, read, frames) = read_batch(state).await?;
        state = next_state;
        ensure!(
            times.len() + frames.len() <= FRAME_LIMIT,
            "Unexpected probe frame count"
        );
        times.extend(frames.iter().map(|_| started.elapsed().as_micros() as u64));
        if sample.is_none() {
            sample = frames.into_iter().find(|frame| frame.is_idr);
        }
        if read == 0 {
            return Ok((times, sample));
        }
    }
}

pub fn summarize(times: &[u64], minimum_frames: usize) -> Result<Summary> {
    ensure!(
        times.len() >= minimum_frames.max(WARMUP_FRAMES + 2),
        "Encoder probe lost frames"
    );
    ensure!(times.len() <= FRAME_LIMIT, "Unexpected probe frame count");
    ensure!(
        times.windows(2).all(|pair| pair[0] <= pair[1]),
        "Invalid packet timestamps"
    );
    let measured = &times[WARMUP_FRAMES..];
    let elapsed = (measured.last().unwrap() - measured[0]).max(1);
    let mut intervals: Vec<_> = measured.windows(2).map(|pair| pair[1] - pair[0]).collect();
    intervals.sort_unstable();
    Ok(Summary {
        first_us: times[0],
        p95_us: intervals[(intervals.len() * 95 / 100).min(intervals.len() - 1)],
        fps: (measured.len() - 1) as f64 * 1_000_000.0 / elapsed as f64,
    })
}
