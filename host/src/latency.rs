//! Encoded-packet-to-render-acknowledgement latency on the host clock.
//!
//! The timer starts when a complete access unit is ready for broadcast, after
//! encoding and packetizer buffering. It ends when the tablet's render-callback
//! acknowledgement reaches the host, so it includes the reverse message path
//! and callback scheduling. This is not optical display latency.
//!
//! The helper's separate capture→FIFO timer starts after the EVDI grab. Neither
//! metric covers the compositor wait, grab, encoding, or packetizer assembly;
//! their percentiles cannot be summed into total display latency.

use blent_config::encoding::RENDER_TRIAL_SAMPLE_LIMIT;
use std::cell::LazyCell;
use std::collections::VecDeque;
use std::sync::{
    atomic::{AtomicU32, Ordering},
    Arc, Mutex,
};
use std::time::{Duration, Instant};
use tracing::info;

/// Bound the in-flight frame history when a tablet stops reporting.
const MAX_IN_FLIGHT: usize = 256;

/// Samples kept for the percentile report. One report covers ~5s.
const MAX_SAMPLES: usize = 1024;
const REPORT_INTERVAL: Duration = Duration::from_secs(5);

#[path = "latency_summary.rs"]
mod summary;

#[cfg(test)]
#[path = "latency_pending_tests.rs"]
mod pending_tests;

#[derive(Clone, Debug)]
#[cfg_attr(feature = "inproc-encoder", allow(dead_code))]
pub struct RenderSample {
    pub sequence: u32,
    pub ordinal: u64,
    pub output: u64,
    pub ready_at: tokio::time::Instant,
    pub at: tokio::time::Instant,
    pub micros: u32,
    pub media_pts_us: Option<i64>,
    pub keyframe: bool,
}

pub struct RenderWindow<'a> {
    pub first: &'a RenderSample,
    pub last: &'a RenderSample,
    pub count: usize,
}

struct EncodedOutput {
    encoder: Arc<EncoderEvidence>,
    ordinal: u64,
    ready_at: tokio::time::Instant,
    media_pts_us: Option<i64>,
    keyframe: bool,
}

#[derive(Default)]
struct Inner {
    /// (sequence, queue time, encoder metadata, acknowledgement expected), oldest first.
    sent: VecDeque<(u32, Instant, Option<EncodedOutput>, bool)>,
    encoder: Option<Arc<EncoderEvidence>>,
    encoder_epoch: u64,
    /// Entries preceding the newer side of the last sequence gap, or zero when contiguous.
    prefix_before_gap: usize,
    /// Round-trip latencies in microseconds, for the current report window.
    samples: Vec<u32>,
    /// Complete-frame arrival to render-callback execution on the tablet clock.
    /// Missing tablet durations can produce a different sample population;
    /// independent percentiles cannot be subtracted to measure network latency.
    decode_samples: Vec<u32>,
    spare_samples: Vec<u32>,
    spare_decode_samples: Vec<u32>,
    /// Frames that were sent but whose acknowledgement never arrived before
    /// they aged out — a direct sign of frames being dropped downstream.
    lost: u64,
    last_report: Option<Instant>,
}

#[cfg(test)]
thread_local! {
    static REPORT_LOCKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// An observation of the report boundary at encoded-packet admission.
/// A stale observation may request a recheck, but never closes a window.
pub struct ReportCheck(Option<Instant>);

#[derive(Clone)]
pub struct LatencyTracker {
    inner: Arc<Mutex<Inner>>,
    next_sequence: Arc<AtomicU32>,
    activity: tokio::sync::watch::Sender<()>,
}

impl Default for LatencyTracker {
    fn default() -> Self {
        Self {
            inner: Default::default(),
            next_sequence: Default::default(),
            activity: tokio::sync::watch::channel(()).0,
        }
    }
}

pub struct EncoderActivity {
    encoder: Arc<EncoderEvidence>,
    activity: tokio::sync::watch::Sender<()>,
}
impl Drop for EncoderActivity {
    fn drop(&mut self) {
        self.encoder.active.store(false, Ordering::Release);
        self.activity.send_replace(());
    }
}

/// Acknowledgements stay tied to the encoder that produced the sequence.
/// Delayed acknowledgements from a retired encoder cannot certify its successor.
#[cfg_attr(feature = "inproc-encoder", allow(dead_code))]
pub struct EncoderEvidence {
    /// A retry hint owned by this encoder only. Never authorizes a decoder.
    verified_avc: std::sync::OnceLock<crate::selection::Key>,
    pub workers: u32,
    pub process_id: Option<u32>,
    pub name: String,
    pub format: (u32, u32, u32, u32, u32),
    pub epoch: u64,
    pub decoder: Option<blent_config::negotiation::DecoderChoice>,
    decoder_receipt: Option<String>,
    rendered: std::sync::atomic::AtomicU64,
    encoded: std::sync::atomic::AtomicU64,
    encoded_at_ack: std::sync::atomic::AtomicU64,
    active: std::sync::atomic::AtomicBool,
    samples: Mutex<VecDeque<RenderSample>>,
}
#[cfg_attr(feature = "inproc-encoder", allow(dead_code))]
impl EncoderEvidence {
    pub fn remember_avc(&self, selected: &crate::selection::Selected) {
        if selected.verified
            && self.active()
            && self.rendered() >= 3
            && self.same_candidate(selected)
            && crate::media::Codec::from_encoder(&self.name) == crate::media::Codec::H264
        {
            self.verified_avc.get_or_init(|| selected.key.clone());
        }
    }

    fn same_candidate(&self, selected: &crate::selection::Selected) -> bool {
        self.decoder.is_some()
            && self.decoder == selected.decoder
            && self.name == selected.encoder
            && self.workers == selected.workers
            && self.format == selected.key.format
    }

    /// The returning controller must supply its own scoped inventory. Until
    /// then only the already running baseline transport may remain alive.
    pub fn retry_avc(&self, settings: &crate::media::EncoderSettings) -> bool {
        let Some(old) = self.verified_avc.get() else {
            return false;
        };
        if !self.active()
            || settings.decoder_epoch <= old.epoch
            || !settings.decoder_admission_open()
        {
            return false;
        }
        let mut current = settings.selection_key();
        if self.format != current.format || old.format != current.format {
            return false;
        }
        let Some(caps) = current.decoders.as_mut() else {
            return true;
        };
        if !settings.decoder_supports(crate::media::Codec::H264) {
            return false;
        }
        caps.scope = old.decoders.as_ref().and_then(|d| d.scope.clone());
        current.decoders == old.decoders
    }

    pub fn encoded(&self) -> u64 {
        self.encoded.load(Ordering::Relaxed)
    }
    pub fn unrendered_output(&self) -> u64 {
        self.encoded()
            .saturating_sub(self.encoded_at_ack.load(Ordering::Relaxed))
    }
    pub fn active(&self) -> bool {
        self.active.load(Ordering::Acquire)
    }
    pub fn rendered(&self) -> u64 {
        self.rendered.load(Ordering::Acquire)
    }

    /// Replace the caller's snapshot with the retained ACKs newer than ordinal.
    pub fn samples_after<'a>(
        &self,
        ordinal: u64,
        out: &'a mut Vec<RenderSample>,
    ) -> &'a [RenderSample] {
        out.clear();
        // An ACK counted before insertion either appears below or sends the
        // existing activity event after insertion, scheduling the next read.
        if self.rendered() > ordinal {
            let samples = self.samples.lock().unwrap();
            let begin = samples.partition_point(|sample| sample.ordinal <= ordinal);
            let fresh = samples.range(begin..);
            out.reserve_exact(fresh.len());
            out.extend(fresh.cloned());
        }
        out
    }

    /// Read the startup receipt and ready-window boundaries under the same lock.
    /// The selection decision borrows at most three samples and never escapes.
    pub fn ready_window<T>(
        &self,
        floor: u64,
        warmup: u64,
        select: impl FnOnce(Option<&RenderSample>, Option<RenderWindow<'_>>) -> Option<T>,
    ) -> Option<(T, Vec<RenderSample>)> {
        let samples = self.samples.lock().unwrap();
        let startup = samples.partition_point(|sample| sample.ordinal <= floor);
        let begin = samples.partition_point(|sample| sample.ordinal <= warmup);
        let window = samples.get(begin).map(|first| RenderWindow {
            first,
            last: samples.back().unwrap(),
            count: samples.len() - begin,
        });
        let result = select(samples.get(startup), window)?;
        Some((result, samples.range(begin..).cloned().collect()))
    }

    fn acknowledge(
        &self,
        sequence: u32,
        output: u64,
        ready_at: tokio::time::Instant,
        micros: u32,
        media_pts_us: Option<i64>,
        keyframe: bool,
    ) {
        tracing::trace!(target: "blent::frame_timing",
            encoder_epoch = self.epoch, sequence, packet_ready_to_ack_us = micros,
            "Render ACK received");
        self.encoded_at_ack.fetch_max(output, Ordering::Relaxed);
        let ordinal = self.rendered.fetch_add(1, Ordering::Release) + 1;
        let mut samples = self.samples.lock().unwrap();
        let at = tokio::time::Instant::now();
        if samples.len() == RENDER_TRIAL_SAMPLE_LIMIT {
            samples.pop_front();
        }
        samples.push_back(RenderSample {
            sequence,
            ordinal,
            output,
            ready_at,
            at,
            micros,
            media_pts_us,
            keyframe,
        });
    }
}

impl LatencyTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Shared by every encoder generation in this daemon instance.
    pub fn next_sequence(&self) -> u32 {
        self.next_sequence.fetch_add(1, Ordering::Relaxed)
    }

    pub fn encoder_started(
        &self,
        name: &str,
        format: (u32, u32, u32, u32, u32),
    ) -> Arc<EncoderEvidence> {
        self.encoder_started_with_decoder(name, format, None)
    }

    pub fn encoder_started_with_decoder(
        &self,
        name: &str,
        format: (u32, u32, u32, u32, u32),
        decoder: Option<blent_config::negotiation::DecoderChoice>,
    ) -> Arc<EncoderEvidence> {
        self.encoder_started_with_budget(name, format, decoder, 0, None)
    }

    pub fn encoder_started_with_budget(
        &self,
        name: &str,
        format: (u32, u32, u32, u32, u32),
        decoder: Option<blent_config::negotiation::DecoderChoice>,
        workers: u32,
        process_id: Option<u32>,
    ) -> Arc<EncoderEvidence> {
        let mut state = self.inner.lock().unwrap();
        state.encoder_epoch = state.encoder_epoch.wrapping_add(1);
        let evidence = Arc::new(EncoderEvidence {
            verified_avc: Default::default(),
            workers,
            process_id,
            name: name.into(),
            format,
            epoch: state.encoder_epoch,
            decoder_receipt: decoder.as_ref().map(|d| d.receipt()),
            decoder,
            rendered: Default::default(),
            encoded: Default::default(),
            encoded_at_ack: Default::default(),
            active: std::sync::atomic::AtomicBool::new(true),
            samples: Default::default(),
        });
        state.encoder = Some(evidence.clone());
        drop(state);
        self.activity.send_replace(());
        evidence
    }
    #[cfg(not(feature = "inproc-encoder"))]
    pub fn encoder_evidence(&self) -> Option<Arc<EncoderEvidence>> {
        self.inner.lock().ok()?.encoder.clone()
    }

    pub fn encoder_activity(&self, encoder: Arc<EncoderEvidence>) -> EncoderActivity {
        EncoderActivity {
            encoder,
            activity: self.activity.clone(),
        }
    }
    #[cfg(not(feature = "inproc-encoder"))]
    pub fn activity_updates(&self) -> tokio::sync::watch::Receiver<()> {
        self.activity.subscribe()
    }

    /// A complete encoded access unit is ready for broadcast.
    pub fn on_encoded(&self, seq: u32) {
        self.record_encoded(seq, None, true);
    }
    pub fn on_encoded_for(&self, seq: u32, encoder: &Arc<EncoderEvidence>) {
        self.on_encoded_packet_for(seq, encoder, None, false, true);
    }
    pub fn on_encoded_packet_for(
        &self,
        seq: u32,
        encoder: &Arc<EncoderEvidence>,
        media_pts_us: Option<i64>,
        keyframe: bool,
        expect_ack: bool,
    ) -> ReportCheck {
        let output = encoder.encoded.fetch_add(1, Ordering::Relaxed) + 1;
        let report = self.record_encoded(
            seq,
            Some(EncodedOutput {
                encoder: encoder.clone(),
                ordinal: output,
                ready_at: tokio::time::Instant::now(),
                media_pts_us,
                keyframe,
            }),
            expect_ack,
        );
        self.activity.send_replace(());
        report
    }
    fn record_encoded(
        &self,
        seq: u32,
        encoder: Option<EncodedOutput>,
        expect_ack: bool,
    ) -> ReportCheck {
        let Ok(mut g) = self.inner.lock() else {
            return ReportCheck(None);
        };
        if g.last_report.is_none() {
            g.last_report = Some(Instant::now());
        }
        if g.sent
            .back()
            .is_some_and(|(previous, _, _, _)| previous.wrapping_add(1) != seq)
        {
            g.prefix_before_gap = g.sent.len();
        }
        let admitted_at = Instant::now();
        if g.sent.len() == MAX_IN_FLIGHT {
            g.prefix_before_gap = g.prefix_before_gap.saturating_sub(1);
            if g.sent.pop_front().is_some_and(|sample| sample.3) {
                g.lost += 1;
            }
        }
        g.sent.push_back((seq, admitted_at, encoder, expect_ack));
        ReportCheck(g.last_report)
    }

    /// The host received the tablet's render-callback acknowledgement.
    pub fn on_rendered(&self, seq: u32, decode_us: i64) {
        self.on_rendered_from(seq, decode_us, None);
    }

    pub fn on_rendered_from(&self, seq: u32, decode_us: i64, decoder: Option<&str>) {
        let Ok(mut g) = self.inner.lock() else { return };
        let Some(micros) = g.acknowledge(seq, decoder) else {
            return;
        };
        if g.samples.len() < MAX_SAMPLES {
            g.samples.push(micros);
            if decode_us > 0 {
                g.decode_samples
                    .push((decode_us as u128).min(u32::MAX as u128) as u32);
            }
        }
        drop(g);
        self.activity.send_replace(());
    }

    /// At the original post-publication check, a newer report boundary can
    /// only be later than this snapshot. Recheck under the lock when due.
    pub fn maybe_report_after(&self, report: ReportCheck) {
        if report
            .0
            .is_some_and(|last| last.elapsed() >= REPORT_INTERVAL)
        {
            self.maybe_report();
        }
    }

    /// Log percentiles if the report window has elapsed. Cheap to call often.
    pub fn maybe_report(&self) {
        #[cfg(test)]
        REPORT_LOCKS.set(REPORT_LOCKS.get() + 1);
        let Ok(mut g) = self.inner.lock() else { return };
        let Some(last) = g.last_report else { return };
        if last.elapsed() < REPORT_INTERVAL {
            return;
        }
        g.last_report = Some(Instant::now());

        let mut report = g.take_report();
        drop(g);
        report.log();
        self.recycle(report);
    }

    fn recycle(&self, mut report: Report) {
        report.samples.clear();
        report.decode_samples.clear();
        let Ok(mut state) = self.inner.lock() else {
            return;
        };
        keep_capacity(&mut state.spare_samples, report.samples);
        keep_capacity(&mut state.spare_decode_samples, report.decode_samples);
    }
}

impl Inner {
    fn acknowledge(&mut self, seq: u32, decoder: Option<&str>) -> Option<u32> {
        // Everything queued before this frame is now known to be behind it;
        // drop it so the deque tracks only genuinely in-flight frames.
        let pos = self.position(seq)?;
        let (_, at, encoder, expect_ack) = &self.sent[pos];
        if !expect_ack {
            return None;
        }
        if encoder
            .as_ref()
            .is_some_and(|output| output.encoder.decoder_receipt.as_deref() != decoder)
        {
            return None;
        }
        let micros = at.elapsed().as_micros().min(u32::MAX as u128) as u32;
        if let Some(output) = encoder {
            output.encoder.acknowledge(
                seq,
                output.ordinal,
                output.ready_at,
                micros,
                output.media_pts_us,
                output.keyframe,
            );
        }
        self.sent.drain(..=pos);
        self.prefix_before_gap = self.prefix_before_gap.saturating_sub(pos + 1);
        Some(micros)
    }

    fn position(&self, sequence: u32) -> Option<usize> {
        if self.prefix_before_gap != 0 {
            return self
                .sent
                .iter()
                .position(|(candidate, _, _, _)| *candidate == sequence);
        }
        // Contiguous sequences map directly from the deque's front, including
        // u32 wrap. Search in arrival order while a gap remains in the deque.
        let offset = sequence.wrapping_sub(self.sent.front()?.0) as usize;
        (offset < self.sent.len()).then_some(offset)
    }

    fn take_report(&mut self) -> Report {
        let samples = std::mem::replace(&mut self.samples, std::mem::take(&mut self.spare_samples));
        let decode_samples = std::mem::replace(
            &mut self.decode_samples,
            std::mem::take(&mut self.spare_decode_samples),
        );
        Report {
            samples,
            decode_samples,
            lost: std::mem::take(&mut self.lost),
            inflight: self.sent.iter().filter(|sample| sample.3).count(),
        }
    }
}

fn keep_capacity(spare: &mut Vec<u32>, mut returned: Vec<u32>) {
    if returned.capacity() > spare.capacity() {
        std::mem::swap(spare, &mut returned);
    }
}

struct Report {
    samples: Vec<u32>,
    decode_samples: Vec<u32>,
    lost: u64,
    inflight: usize,
}
impl Report {
    fn log(&mut self) {
        let count = self.samples.len();
        if count == 0 {
            if self.lost > 0 {
                info!(
                    "Latency: no frames acknowledged by the tablet ({} aged out)",
                    self.lost
                );
            }
            return;
        }
        {
            // The real event callsite decides whether to evaluate its arguments.
            let ranks = LazyCell::new(|| summary::percentiles(&mut self.samples).unwrap());
            info!(
                "Latency packet-ready→render-ACK (host clock): p50 {:.1}ms  p95 {:.1}ms  max {:.1}ms  ({} samples, {} in flight, {} aged out)",
                ranks[0], ranks[1], ranks[2], count, self.inflight, self.lost
            );
        }
        self.log_decode();
    }
    fn log_decode(&mut self) {
        let count = self.decode_samples.len();
        if count == 0 {
            return;
        }
        let ranks = LazyCell::new(|| summary::percentiles(&mut self.decode_samples).unwrap());
        info!(
            "Latency tablet arrival→render-callback (tablet clock): p50 {:.1}ms  p95 {:.1}ms  ({} samples)",
            ranks[0], ranks[1], count
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn t497_pre_subscriber_logs_keep_decode_units_and_retired_storage_peak() {
        if std::env::var_os("BLENT_T497_LOG_FACADE").is_none() {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "latency::tests::t497_pre_subscriber_logs_keep_decode_units_and_retired_storage_peak", "--nocapture"])
                .env("BLENT_T497_LOG_FACADE", "1").output().unwrap();
            assert!(
                output.status.success(),
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        }
        crate::test_logging::enable();
        let mut report = Report {
            samples: vec![],
            decode_samples: vec![3_000, 1_000, 2_000],
            lost: 0,
            inflight: 0,
        };
        report.log_decode();
        assert_eq!(report.decode_samples, [1_000, 2_000, 3_000]);
        let bytes = crate::media_storage::MediaBytes::from(vec![1, 2, 3]);
        let budget = crate::media_storage::Budget::new(3);
        assert!(bytes.charge(&budget));
        drop(bytes);
        drop(budget);
        let log = crate::test_logging::text();
        assert!(
            log.contains("p50 2.0ms  p95 3.0ms  (3 samples)"),
            "T497: {log}"
        );
        assert!(log.contains("Encoded storage budget retired"));
        assert!(log.contains("peak_bytes=3"), "T497: {log}");
    }

    #[test]
    fn t590_pre_subscriber_latency_keeps_loss_and_clock_units() {
        if crate::test_logging::isolated(
            "latency::tests::t590_pre_subscriber_latency_keeps_loss_and_clock_units",
        ) {
            return;
        }
        let mut report = Report {
            samples: vec![],
            decode_samples: vec![],
            lost: 2,
            inflight: 1,
        };
        report.log();
        report.samples = vec![90_000, 10_000, 20_000];
        report.log();
        let log = crate::test_logging::text();
        assert!(log.contains("no frames acknowledged by the tablet (2 aged out)"));
        assert!(log
            .contains("packet-ready→render-ACK (host clock): p50 20.0ms  p95 90.0ms  max 90.0ms"));
        assert!(log.contains("3 samples, 1 in flight, 2 aged out"));
    }

    #[test]
    fn t2661_disabled_reporting_skips_both_percentile_calculations() {
        let host = [90_000, 10_000, 20_000];
        let tablet = [30_000, 5_000, 20_000];
        let mut report = Report {
            samples: host.to_vec(),
            decode_samples: tablet.to_vec(),
            lost: 2,
            inflight: 1,
        };
        tracing::subscriber::with_default(tracing::subscriber::NoSubscriber::default(), || {
            report.log();
        });
        assert_eq!(report.samples, host);
        assert_eq!(report.decode_samples, tablet);
        assert_eq!(report.lost, 2);
    }

    #[test]
    fn t479_observation_windows_are_bounded_and_never_mix_generations() {
        let tracker = LatencyTracker::new();
        let old = tracker.encoder_started("libx264", (640, 480, 60, 20000, 18));
        tracker.on_encoded_for(0, &old);
        let current = tracker.encoder_started("libx264", old.format);
        tracker.on_rendered(0, 100);
        assert!(current.samples_after(0, &mut Vec::new()).is_empty());
        for seq in 1..=300 {
            tracker.on_encoded_for(seq, &current);
            tracker.on_rendered(seq, 100);
            tracker.on_rendered(seq, 100); // A duplicate must not become a sample.
        }
        let mut snapshot = Vec::new();
        let samples = current.samples_after(0, &mut snapshot);
        assert_eq!(samples.len(), RENDER_TRIAL_SAMPLE_LIMIT);
        assert_eq!(samples.last().unwrap().ordinal, 300);
        assert_eq!(current.samples_after(297, &mut Vec::new()).len(), 3);
        assert_eq!(old.samples_after(0, &mut Vec::new()).len(), 1);
    }

    #[derive(Clone)]
    struct LogBuffer(Arc<Mutex<Vec<u8>>>);

    impl std::io::Write for LogBuffer {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn t457_reports_separate_clock_intervals_without_subtracting_percentiles() {
        let buffer = LogBuffer(Arc::new(Mutex::new(Vec::new())));
        let writer = buffer.clone();
        let subscriber = tracing_subscriber::fmt()
            .without_time()
            .with_ansi(false)
            .with_writer(move || writer.clone())
            .finish();
        let mut report = Report {
            samples: vec![90_000, 10_000, 20_000],
            decode_samples: vec![30_000, 5_000],
            lost: 2,
            inflight: 1,
        };
        tracing::subscriber::with_default(subscriber, || report.log());
        let output = String::from_utf8(buffer.0.lock().unwrap().clone()).unwrap();
        assert!(output.contains("Latency packet-ready→render-ACK (host clock): p50 20.0ms  p95 90.0ms  max 90.0ms  (3 samples, 1 in flight, 2 aged out)"), "T457: {output}");
        assert!(output.contains("Latency tablet arrival→render-callback (tablet clock): p50 30.0ms  p95 30.0ms  (2 samples)"), "T457: {output}");
        assert!(!output.contains("wire"), "T457: no inferred network metric");
        assert!(
            !output.contains("encode→display"),
            "T457: exclude unmeasured stages"
        );
    }

    #[test]
    fn t497_empty_latency_reports_do_not_invent_acknowledged_frames() {
        for lost in [0, 1, u64::MAX] {
            let buffer = LogBuffer(Arc::new(Mutex::new(Vec::new())));
            let writer = buffer.clone();
            let subscriber = tracing_subscriber::fmt()
                .without_time()
                .with_ansi(false)
                .with_writer(move || writer.clone())
                .finish();
            let mut report = Report {
                samples: vec![],
                decode_samples: vec![],
                lost,
                inflight: 0,
            };
            tracing::subscriber::with_default(subscriber, || {
                report.log();
                report.log_decode();
            });
            let output = String::from_utf8(buffer.0.lock().unwrap().clone()).unwrap();
            assert_eq!(output.contains("no frames acknowledged"), lost > 0);
            assert!(!output.contains("p50"));
        }
    }

    #[test]
    fn t228_retired_ack_cannot_consume_new_generation() {
        let tracker = LatencyTracker::new();
        let old = tracker.next_sequence();
        tracker.on_encoded(old);
        tracker.inner.lock().unwrap().sent[0].1 -= std::time::Duration::from_secs(2);
        let restarted = tracker.clone();
        let fresh = restarted.next_sequence();
        restarted.on_encoded(fresh);
        tracker.on_rendered(old, 0);
        assert_eq!(tracker.inner.lock().unwrap().sent[0].0, fresh);
        tracker.on_rendered(fresh, 0);
        tracker.on_rendered(old, 0);
        let state = tracker.inner.lock().unwrap();
        assert!(state.sent.is_empty());
        assert_eq!(state.samples.len(), 2);
        assert!(state.samples[0] >= 2_000_000);
        assert!(state.samples[1] < 1_000_000);
    }

    #[test]
    fn t2576_idle_report_check_does_not_lock_again_after_recording() {
        let tracker = LatencyTracker::new();
        let evidence = tracker.encoder_started("test", (640, 480, 60, 20000, 18));
        REPORT_LOCKS.set(0);
        let report = tracker.on_encoded_packet_for(1, &evidence, None, false, false);
        tracker.maybe_report_after(report);
        assert_eq!(evidence.encoded(), 1);
        assert_eq!(REPORT_LOCKS.get(), 0);
        assert!(!tracker.inner.lock().unwrap().sent[0].3);
    }

    #[test]
    fn t2576_due_snapshot_includes_ack_before_publication_check_and_rechecks_later_boundary() {
        let tracker = LatencyTracker::new();
        let evidence = tracker.encoder_started("test", (640, 480, 60, 20000, 18));
        tracker.inner.lock().unwrap().last_report = Some(Instant::now() - REPORT_INTERVAL);
        let first = tracker.on_encoded_packet_for(1, &evidence, None, false, true);
        let stale = tracker.on_encoded_packet_for(2, &evidence, None, false, true);
        tracker.on_rendered(1, 21);
        tracker.maybe_report_after(first);
        let boundary = {
            let state = tracker.inner.lock().unwrap();
            assert!(state.samples.is_empty() && state.decode_samples.is_empty());
            assert!(state.spare_decode_samples.capacity() >= 1);
            state.last_report
        };
        tracker.on_rendered(2, 34);
        tracker.maybe_report_after(stale);
        let state = tracker.inner.lock().unwrap();
        assert_eq!(state.last_report, boundary);
        assert_eq!(state.samples.len(), 1);
        assert_eq!(state.decode_samples, [34]);
    }

    #[test]
    fn t404_report_keeps_sample_storage_for_reuse() {
        let tracker = LatencyTracker::new();
        for sequence in 0..32 {
            tracker.on_encoded(sequence);
            tracker.on_rendered(sequence, 10);
        }
        let capacity = {
            let mut state = tracker.inner.lock().unwrap();
            state.last_report = Some(Instant::now() - std::time::Duration::from_secs(6));
            state.samples.capacity() + state.decode_samples.capacity()
        };
        tracker.maybe_report();
        let state = tracker.inner.lock().unwrap();
        assert!(state.samples.is_empty() && state.decode_samples.is_empty());
        assert!(
            state.spare_samples.capacity() + state.spare_decode_samples.capacity() >= capacity,
            "T404: report discarded reusable sample backing"
        );
    }

    #[test]
    fn t404_sparse_duplicate_and_wrapped_sequences_keep_ack_eviction_order() {
        for sequences in [vec![5, 7, 7, 8], vec![8, 7, 9, 7], vec![u32::MAX, 0, 1, 2]] {
            let tracker = LatencyTracker::new();
            for &sequence in &sequences {
                tracker.on_encoded(sequence);
            }
            tracker.on_rendered(sequences[1], 10);
            let state = tracker.inner.lock().unwrap();
            assert_eq!(
                state
                    .sent
                    .iter()
                    .map(|&(sequence, _, _, _)| sequence)
                    .collect::<Vec<_>>(),
                sequences[2..]
            );
            assert_eq!(state.samples.len(), 1);
            drop(state);
            tracker.on_rendered(1_234_567, 10);
            let state = tracker.inner.lock().unwrap();
            assert_eq!(state.samples.len(), 1);
            assert_eq!(state.lost, 0);
        }
    }

    fn t404_acknowledge_range(tracker: &LatencyTracker, first: u32, count: u32) {
        for sequence in first..first + count {
            tracker.on_encoded(sequence);
            tracker.on_rendered(sequence, i64::from(sequence + 1));
        }
    }
    #[test]
    fn t404_report_recycling_preserves_new_and_overlapping_samples() {
        let tracker = LatencyTracker::new();
        t404_acknowledge_range(&tracker, 0, 16);
        let first = tracker.inner.lock().unwrap().take_report();
        t404_acknowledge_range(&tracker, 16, 16);
        let second = tracker.inner.lock().unwrap().take_report();
        t404_acknowledge_range(&tracker, 32, 16);
        assert_eq!(first.decode_samples, (1..=16).collect::<Vec<_>>());
        assert_eq!(second.decode_samples, (17..=32).collect::<Vec<_>>());
        tracker.recycle(first);
        tracker.recycle(second);
        let state = tracker.inner.lock().unwrap();
        assert_eq!(state.decode_samples, (33..=48).collect::<Vec<_>>());
        assert_eq!(state.samples.len(), 16);
        assert!(state.spare_samples.is_empty());
        assert!(state.spare_samples.capacity() >= 16);
        assert!(state.spare_decode_samples.capacity() >= 16);
    }
    #[test]
    fn t404_capacity_loss_and_duplicate_acknowledgements_keep_prior_meaning() {
        let tracker = LatencyTracker::new();
        for index in 0..260 {
            tracker.on_encoded(u32::MAX.wrapping_sub(100).wrapping_add(index));
        }
        let last = tracker.inner.lock().unwrap().sent.back().unwrap().0;
        tracker.on_rendered(last, i64::MAX);
        tracker.on_rendered(last, 10);
        let state = tracker.inner.lock().unwrap();
        assert_eq!(state.lost, 4);
        assert!(state.sent.is_empty());
        assert_eq!(state.samples.len(), 1);
        assert_eq!(state.decode_samples, [u32::MAX]);
        assert_eq!(state.prefix_before_gap, 0);
        assert_eq!(summary::percentiles(&mut [1, 7, 9, 17]).unwrap()[0], 0.009);
        assert_eq!(summary::percentiles(&mut [1, 7, 9, 17]).unwrap()[1], 0.017);
    }

    #[test]
    fn t2574_full_render_window_keeps_its_admitted_backing() {
        let tracker = LatencyTracker::new();
        let encoder = tracker.encoder_started("libx264", (640, 480, 60, 20000, 18));
        let start = u32::MAX - 15;
        let limit = RENDER_TRIAL_SAMPLE_LIMIT as u32;
        for offset in 0..limit {
            let sequence = start.wrapping_add(offset);
            tracker.on_encoded_for(sequence, &encoder);
            tracker.on_rendered(sequence, 10);
        }
        let before = encoder.samples.lock().unwrap().capacity();
        let mut snapshot = Vec::new();
        let slow_reader = encoder.samples_after(0, &mut snapshot);
        for offset in limit..limit + 32 {
            let sequence = start.wrapping_add(offset);
            tracker.on_encoded_for(sequence, &encoder);
            tracker.on_rendered(sequence, 10);
            tracker.on_rendered(sequence, 10);
        }
        let latest = encoder.samples.lock().unwrap();
        assert_eq!(latest.len(), RENDER_TRIAL_SAMPLE_LIMIT);
        assert_eq!(latest.front().unwrap().ordinal, 33);
        assert_eq!(latest.back().unwrap().ordinal, u64::from(limit + 32));
        assert_eq!(slow_reader[0].sequence, start);
        assert_eq!(latest.capacity(), before);
    }

    #[test]
    fn t2574_full_inflight_window_retires_only_the_original_record() {
        let tracker = LatencyTracker::new();
        let retired = tracker.encoder_started("libx264", (640, 480, 60, 20000, 18));
        let old_owner = Arc::downgrade(&retired);
        let current = tracker.encoder_started("libx264", retired.format);
        let start = u32::MAX - 15;
        let limit = MAX_IN_FLIGHT as u32;
        tracker.on_encoded_packet_for(start, &retired, None, false, false);
        tracker.on_encoded_for(start.wrapping_add(1), &retired);
        drop(retired);
        for offset in 2..limit {
            tracker.on_encoded_for(start.wrapping_add(offset), &current);
        }
        let before = tracker.inner.lock().unwrap().sent.capacity();
        tracker.on_encoded_for(start.wrapping_add(limit), &current);
        assert_eq!(tracker.inner.lock().unwrap().lost, 0);
        assert!(old_owner.upgrade().is_some());
        tracker.on_encoded_for(start.wrapping_add(limit + 1), &current);
        assert!(old_owner.upgrade().is_none());
        let state = tracker.inner.lock().unwrap();
        assert_eq!(state.lost, 1);
        assert_eq!(state.sent.front().unwrap().0, start.wrapping_add(2));
        assert_eq!(state.sent.len(), MAX_IN_FLIGHT);
        assert_eq!(state.sent.capacity(), before);
    }

    #[test]
    fn t2575_lookup_preserves_duplicate_and_wrapping_order_across_multiple_gaps() {
        let tracker = LatencyTracker::new();
        for sequence in [u32::MAX - 3, u32::MAX - 1, u32::MAX, 0, 0, 1, 2, 3] {
            tracker.on_encoded(sequence);
        }
        tracker.on_rendered(u32::MAX - 1, 10);
        assert_eq!(tracker.inner.lock().unwrap().position(0), Some(1));
        tracker.on_rendered(0, 10);
        assert_eq!(tracker.inner.lock().unwrap().sent.front().unwrap().0, 0);
        for sequence in 4..(MAX_IN_FLIGHT as u32) {
            tracker.on_encoded(sequence);
        }
        let state = tracker.inner.lock().unwrap();
        assert_eq!(state.sent.len(), MAX_IN_FLIGHT);
        for sequence in 0..MAX_IN_FLIGHT {
            assert_eq!(state.position(sequence as u32), Some(sequence));
        }
        assert_eq!(state.position(u32::MAX), None);
        assert_eq!(state.position(MAX_IN_FLIGHT as u32), None);
    }

    #[test]
    fn t2575_saturated_eviction_clears_the_last_gap_without_hiding_new_gaps() {
        let tracker = LatencyTracker::new();
        tracker.on_encoded(0);
        for sequence in 2..=(MAX_IN_FLIGHT as u32 + 1) {
            tracker.on_encoded(sequence);
        }
        let state = tracker.inner.lock().unwrap();
        assert_eq!(state.position(0), None);
        assert_eq!(
            state.position(MAX_IN_FLIGHT as u32 + 1),
            Some(MAX_IN_FLIGHT - 1)
        );
        drop(state);
        tracker.on_encoded(1);
        assert_eq!(
            tracker.inner.lock().unwrap().position(1),
            Some(MAX_IN_FLIGHT - 1)
        );
        tracker.on_rendered(1, 10);
        assert!(tracker.inner.lock().unwrap().sent.is_empty());
    }
}
