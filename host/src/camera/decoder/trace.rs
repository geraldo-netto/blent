//! Optional FFmpeg showinfo diagnostic. Never retain arbitrary stderr records.
use crate::camera_live::metrics::Metrics;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, BufReader};

#[derive(Default)]
struct Parser {
    frame: u64,
    matching: bool,
    disabled: bool,
}

impl Parser {
    fn line(&mut self, line: &str, metrics: &Metrics) {
        if self.disabled || !line.starts_with("[Parsed_showinfo_") {
            return;
        }
        let Some((_, text)) = line.split_once("] ") else {
            return;
        };
        let text = text.trim();
        if let Some(fields) = text.strip_prefix("n:") {
            let index = fields
                .split_whitespace()
                .next()
                .and_then(|v| v.parse().ok());
            self.disabled = index != Some(self.frame);
            self.frame += 1;
            self.matching = false;
        } else if self.matching {
            self.matching = false;
            if let Some(stamp) = text.strip_prefix("User Data=").and_then(decode) {
                metrics.associate(self.frame, stamp);
            }
        } else {
            self.matching = text.ends_with("UUID=426c656e-7443-616d-6572-614672616d65");
        }
    }
}

fn decode(text: &str) -> Option<[u8; 49]> {
    if text.len() != 98 || !text.is_ascii() {
        return None;
    }
    let mut stamp = [0; 49];
    for (i, dst) in stamp.iter_mut().enumerate() {
        *dst = u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(stamp)
}

pub(super) async fn drain(input: impl AsyncRead + Unpin, metrics: &Metrics) -> std::io::Result<()> {
    let mut reader = BufReader::new(input);
    let mut parser = Parser::default();
    let mut line = Vec::new();
    let mut truncated = false;
    loop {
        line.clear();
        let count = (&mut reader)
            .take(4096)
            .read_until(b'\n', &mut line)
            .await?;
        if count == 0 {
            return Ok(());
        }
        let more = line.last() != Some(&b'\n');
        if !more && !truncated {
            if let Ok(text) = std::str::from_utf8(&line) {
                parser.line(text, metrics);
            }
        }
        truncated = more;
    }
}

pub(super) async fn advise(live: &crate::camera_live::Session, metrics: &Metrics) {
    let mut policy = blent_config::camera::advice::Controller::default();
    loop {
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        let limits = live.advice_limits();
        let stats = metrics.snapshot(tokio::time::Instant::now(), &limits);
        if let Some((mode, kbps)) = policy.proposal(&limits, &stats) {
            tracing::debug!(?mode, kbps, "experimental camera proposal only");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::time::{Duration, Instant};

    fn frame(id: u64) -> Vec<u8> {
        let mut bytes = b"\0\0\0\x01\x06\x05\x41BlentCameraFrame".to_vec();
        bytes.extend(format!("S{id:016x}{:016x}{:016x}", 4_000_000, 30_000_000).bytes());
        bytes.push(128);
        bytes
    }

    fn trace(index: u64, packet: &[u8]) -> String {
        let hex: String = packet[23..72].iter().map(|b| format!("{b:02x}")).collect();
        let tag = "[Parsed_showinfo_1 @ 0x1234]";
        format!("{tag} n: {index} pts: 20\n{tag} UUID=426c656e-7443-616d-6572-614672616d65\n{tag} User Data={hex}\n")
    }

    #[tokio::test]
    async fn t2757_exact_picture_identity_brackets_latency_under_stall_and_duplicates() {
        let metrics = Metrics::default();
        let start = Instant::now();
        metrics.capture(0, start, &[]);
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::DEBUG)
            .with_test_writer()
            .finish();
        let _logs = tracing::subscriber::set_default(subscriber);
        let mut records = "x".repeat(9000) + "\n";
        for i in 1..=30 {
            let at = start + Duration::from_millis(i * 33);
            let packet = frame(i);
            metrics.capture(60, at, &packet);
            records += &trace(i - 1, &packet);
        }
        drain(records.as_bytes(), &metrics).await.unwrap();
        for i in 1..=30 {
            let at = start + Duration::from_millis(i * 33);
            let id = metrics.decoded(at, false);
            let end = at + Duration::from_millis(if i >= 28 { 100 } else { 6 });
            metrics.written(id, at, end);
            metrics.written(id, at, end);
        }
        let snapshot = metrics.snapshot(start + Duration::from_millis(1200), &Default::default());
        assert_eq!(snapshot.repeats, 30);
        let age = snapshot.camera_age.unwrap();
        assert!(age.sensor_clock);
        assert_eq!(age.lower, [10, 104].map(Duration::from_millis));
        assert_eq!(age.upper, [13, 107].map(Duration::from_millis));
        assert!(metrics
            .snapshot(start + Duration::from_secs(5), &Default::default())
            .camera_age
            .is_none());
    }

    #[tokio::test]
    async fn t2757_missing_metadata_and_bad_clock_never_slide_onto_another_picture() {
        let m = Metrics::default();
        let start = Instant::now();
        let packet = frame(3);
        for n in 0..=packet.len() {
            m.capture(30, start, &packet[..n]);
        }
        m.capture(30, start + Duration::from_millis(33), &packet);
        let records = trace(0, &frame(2)) + &trace(2, &packet);
        drain(records.as_bytes(), &m).await.unwrap();
        for id in 1..=3 {
            m.written(id, start, start + Duration::from_millis(40));
        }
        assert!(m
            .snapshot(start + Duration::from_secs(1), &Default::default())
            .camera_age
            .is_none());
        for malformed in ["ff", &"xx".repeat(49), &"é".repeat(49)] {
            assert!(decode(malformed).is_none());
        }
    }

    #[tokio::test]
    async fn t2757_ffmpeg_returns_exact_callback_marker() {
        use blent_config::commands::AsyncCommandExt;
        let path = crate::camera::executable("ffmpeg").unwrap();
        let mut packet = frame(5);
        packet[23] = b'C';
        packet.extend(super::super::latency_tests::encoded_frame(&path).await);
        let result = tokio::process::Command::new(path)
            .args([
                "-nostdin",
                "-loglevel",
                "info",
                "-f",
                "h264",
                "-i",
                "pipe:0",
                "-vf",
                "showinfo=checksum=0",
                "-frames:v",
                "1",
                "-f",
                "null",
                "-",
            ])
            .output_input_timeout(Some(&packet), Duration::from_secs(5))
            .await
            .unwrap();
        assert!(result.status.success());
        let metrics = Metrics::default();
        let start = Instant::now();
        let at = start + Duration::from_millis(33);
        metrics.capture(60, start, &[]);
        metrics.capture(60, at, &packet);
        drain(result.stderr.as_slice(), &metrics).await.unwrap();
        metrics.written(1, at, at);
        assert!(
            !metrics
                .snapshot(at, &Default::default())
                .camera_age
                .unwrap()
                .sensor_clock
        );
    }

    #[tokio::test(start_paused = true)]
    async fn t2763_trace_never_applies_a_proposal() {
        use blent_config::camera::{CameraProfile, ImageMode};
        let profile = CameraProfile {
            image_mode: ImageMode::Auto,
            adaptive_bitrate: true,
            ..Default::default()
        };
        let live = crate::camera_live::Session::new(profile.clone());
        let metrics = Metrics::default();
        let at = Instant::now();
        metrics.written(1, at, at + Duration::from_millis(100));
        assert!(
            tokio::time::timeout(Duration::from_millis(1500), advise(&live, &metrics))
                .await
                .is_err()
        );
        assert_eq!(live.advice_limits(), profile);
    }
}
