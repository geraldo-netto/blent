//! Shared stock-FFmpeg recipe. Paths and child lifecycle belong to adapters.
use anyhow::Result;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputKind {
    Tee,
    Ivf,
}

pub struct Settings {
    pub encoder: String,
    pub vaapi_device: String,
    pub fps: u32,
    pub bitrate: u32,
    pub quality: u32,
    pub workers: u32,
    pub adaptive_idle: bool,
}

impl Settings {
    pub fn profile(&self) -> Result<blent_config::encoding::Profile> {
        blent_config::encoding::Profile::new(&self.encoder, self.fps, self.bitrate, self.quality)?
            .with_workers(self.workers)
    }
    pub fn arguments(
        &self,
        input: &std::ffi::OsStr,
        output: OutputKind,
        ten_bit: bool,
        async_depth_supported: bool,
        w: u32,
        h: u32,
    ) -> Result<Vec<std::ffi::OsString>> {
        let encoder = blent_config::ffmpeg_encoder_name(&self.encoder);
        let fps = self.fps;
        let mut encoder_args: Vec<std::ffi::OsString> = vec!["-hide_banner".into()];

        if encoder.ends_with("_vaapi") {
            encoder_args
                .extend_from_slice(&["-vaapi_device".into(), self.vaapi_device.clone().into()]);
        }

        // T447: the raw format is fully specified. Probe at most one picture
        // and retain it; `nobuffer` discards that picture instead of reducing
        // the encoder's steady-state queue.
        encoder_args.extend(
            ["-probesize", "32", "-analyzeduration", "0"]
                .into_iter()
                .map(std::ffi::OsString::from),
        );
        encoder_args.extend_from_slice(&[
            "-flags".into(),
            "low_delay".into(),
            // The helper emits BT.709 limited-range NV12. Say so on the
            // INPUT side, before -i. Given as output options (where they used
            // to be), ffmpeg 7+ treats them as a request to *convert* an
            // untagged input to BT.709, auto-inserts a scale filter and runs
            // every frame through swscale via an RGB intermediate on the CPU:
            // measured ~4 cores at 60 fps, 2960x1848, against 0.4 without,
            // plus a full-frame conversion's worth of latency and a colour
            // shift from treating 709 data as 601. Tagged on the input, the
            // stream still carries bt709/tv in the SPS and nothing is
            // converted. Full range was tried and reverted — see the note in
            // evdi_helper.c.
            "-color_primaries".into(),
            "bt709".into(),
            "-color_trc".into(),
            "bt709".into(),
            "-colorspace".into(),
            "bt709".into(),
            "-color_range".into(),
            "tv".into(),
            "-f".into(),
            "rawvideo".into(),
            "-pix_fmt".into(),
            // The helper converts the BGRA framebuffer to NV12 before the
            // FIFO: 1.5 bytes/px instead of 4, so the raw-frame copies that
            // bottleneck the pipeline shrink 2.7x and NVENC takes it directly.
            "nv12".into(),
            "-s".into(),
            format!("{}x{}", w, h).into(),
            "-framerate".into(),
            fps.to_string().into(),
            "-use_wallclock_as_timestamps".into(),
            "1".into(),
            "-i".into(),
            input.to_owned(),
        ]);

        let interval_us = if self.adaptive_idle {
            "900000"
        } else {
            "1000000"
        };
        encoder_args.extend_from_slice(&[
            "-vf".into(),
            video_filter(encoder.ends_with("_vaapi"), ten_bit).into(),
            "-enc_time_base".into(),
            "1:1000000".into(),
            "-c:v".into(),
            encoder.into(),
            "-fps_mode".into(),
            "passthrough".into(),
            "-force_key_frames".into(),
            include_str!("keyframe-deadline.ffexpr")
                .trim_end()
                .replace("INTERVAL_US", interval_us)
                .into(),
        ]);

        let quality_args = self.profile()?.cli_options(ten_bit);
        encoder_args.extend(
            quality_args
                .into_iter()
                .filter(|(key, _)| async_depth_supported || key != "-async_depth")
                .flat_map(|(key, value)| [key, value])
                .map(std::ffi::OsString::from),
        );
        match output {
            OutputKind::Ivf => {
                encoder_args.extend(
                    ["-flush_packets", "1", "-f", "ivf", "pipe:1"]
                        .into_iter()
                        .map(std::ffi::OsString::from),
                );
            }
            OutputKind::Tee => {
                // T448: tee visits the metadata slave first and flushes it before
                // the data slave writes this SAME pipe. Keep use_fifo disabled.
                // `data` preserves AVPacket bytes without an implicit bitstream filter.
                encoder_args.extend(
                    [
                        "-map",
                        "0:v:0",
                        "-f",
                        "tee",
                        blent_config::encoding::TEE_OUTPUT,
                    ]
                    .into_iter()
                    .map(std::ffi::OsString::from),
                );
            }
        }
        Ok(encoder_args)
    }
}

// The stock encoder and the USB replay benchmark use the same filter graph.
// One setpts instance owns register 0 (the input-to-output offset) until EOF.
// Keep duplicates and backward samples at the last logical time. On forward
// progress, rebase only if the existing offset would still stall the clock.
// A second setpts orders ties without accumulating microseconds in that offset.
pub const CAPTURE_TIMING: &str = include_str!("capture-timing.ffgraph").trim_ascii_end();

fn video_filter(vaapi: bool, ten_bit: bool) -> String {
    let timing = CAPTURE_TIMING;
    // Conversion/upload retains the single 8-bit NV12 FIFO contract.
    let conversion = match (vaapi, ten_bit) {
        (true, true) => ",format=p010le,hwupload",
        (true, false) => ",format=nv12,hwupload",
        (false, true) => ",format=p010le",
        (false, false) => "",
    };
    format!("{timing}{conversion}")
}
