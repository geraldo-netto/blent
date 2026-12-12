use crate::media::{HelperKey, StreamKey};
use std::path::PathBuf;

#[derive(Clone)]
pub struct CaptureConfig {
    pub helper_path: PathBuf,
    /// Explicit EDID override; None = generate one for the configured mode
    pub edid_path: Option<PathBuf>,
    pub encoder: String,
    pub gpu_policy: blent_config::gpu::Policy,
    #[cfg_attr(feature = "inproc-encoder", allow(dead_code))]
    pub calibration_generation: u32,
    /// Opt-in, current-session sparse cadence; native backend must validate it.
    pub adaptive_idle: bool,
    pub raw_transport: blent_config::raw_frame::RawTransport,
    pub raw_slots: u32,
    /// Control-side decoder request whose ACKs may certify this encoder generation.
    pub decoder: Option<blent_config::negotiation::DecoderChoice>,
    // The experimental in-process encoder does not create VAAPI contexts.
    #[cfg_attr(feature = "inproc-encoder", allow(dead_code))]
    pub vaapi_device: String,
    pub fps: u32,
    pub bitrate: u32,
    pub width: u32,
    pub height: u32,
    pub quality: u32,
    pub width_mm: u32,
    pub height_mm: u32,
    pub stream_scale: u32,
    /// Maximum Linux conversion participants including the caller; 0 = Auto.
    pub conversion_threads: u32,
    pub encoder_workers: u32,
    pub selected_workers: u32,
    /// Which edge of the existing desktop the virtual screen sits against.
    /// Not an encoder setting: changing it moves a window, it does not
    /// restart a stream.
    pub position: crate::config::Position,
    /// Who draws the pointer where the host has an overlay; fixed per daemon run.
    pub cursor_scope: blent_config::cursor::Scope,
    pub ten_bit: bool,
    /// Which tablet this pipeline serves (0 = the first): picks the FIFO
    /// name. Exclusive helper leases keep active pipelines on different cards.
    pub instance: u32,
    /// An explicit strict card pin. Automatic sessions leave this unset and
    /// acquire a free-card lease, preferring their previous card on restart.
    pub card: Option<u32>,
}

impl CaptureConfig {
    pub(crate) fn for_daemon(
        effective: &blent_config::FileConfig,
        helper_path: std::path::PathBuf,
        edid_path: Option<std::path::PathBuf>,
    ) -> Self {
        Self {
            helper_path,
            calibration_generation: effective.calibration_generation,
            adaptive_idle: effective.adaptive_idle,
            raw_transport: effective.raw_transport,
            raw_slots: effective.raw_slots,
            edid_path,
            encoder: effective.encoder.clone(),
            gpu_policy: Default::default(),
            decoder: None,
            vaapi_device: effective.vaapi_device.clone(),
            fps: effective.fps,
            bitrate: effective.bitrate,
            width: effective.width,
            height: effective.height,
            quality: effective.quality,
            // Replaced as soon as the tablet reports its real panel size.
            width_mm: crate::edid::DEFAULT_WIDTH_MM,
            height_mm: crate::edid::DEFAULT_HEIGHT_MM,
            stream_scale: effective.stream_scale,
            conversion_threads: effective.conversion_threads,
            encoder_workers: effective.encoder_workers,
            selected_workers: 0,
            position: blent_config::Position::parse_or_default(&effective.position),
            cursor_scope: effective.cursor_scope,
            ten_bit: effective.ten_bit,
            instance: 0,
            // The helper atomically leases a free card; card order is not ownership.
            card: None,
        }
    }

    pub(crate) fn helper_key(&self) -> HelperKey {
        HelperKey {
            width: self.width,
            height: self.height,
            width_mm: self.width_mm,
            height_mm: self.height_mm,
            fps: self.fps,
            stream_scale: self.stream_scale,
        }
    }

    pub(crate) fn stream_key(&self) -> StreamKey<'_> {
        StreamKey {
            helper: self.helper_key(),
            encoder: &self.encoder,
            selected_workers: self.selected_workers,
            decoder: self.decoder.as_ref(),
            bitrate: self.bitrate,
            quality: self.quality,
            geometry_ready: true,
        }
    }

    pub(crate) fn apply_stream_key(&mut self, stream: &StreamKey<'_>) {
        stream.encoder.clone_into(&mut self.encoder);
        self.selected_workers = stream.selected_workers;
        self.decoder = stream.decoder.cloned();
        self.fps = stream.helper.fps;
        self.bitrate = stream.bitrate;
        self.width = stream.helper.width;
        self.height = stream.helper.height;
        self.quality = stream.quality;
        self.width_mm = stream.helper.width_mm;
        self.height_mm = stream.helper.height_mm;
        self.stream_scale = stream.helper.stream_scale;
    }

    pub(crate) fn worker_count(&self) -> u32 {
        if self.encoder_workers > 0 {
            self.encoder_workers
        } else {
            self.selected_workers.max(1)
        }
    }

    #[cfg(not(feature = "inproc-encoder"))]
    pub(crate) fn requested_workers(&self) -> u32 {
        if self.encoder == "libx264" {
            self.worker_count()
        } else {
            0
        }
    }

    /// Auto admits only the native adapter/codec combination measured in T418.
    pub(super) fn shared_raw(&self) -> bool {
        self.shared_raw_for(&self.encoder)
    }

    pub(super) fn shared_raw_for(&self, encoder: &str) -> bool {
        use blent_config::raw_frame::RawTransport;
        match self.raw_transport {
            RawTransport::Fifo => false,
            RawTransport::SharedMemory => true,
            RawTransport::Auto => encoder == "libx264" && automatic_shared_available(),
        }
    }
}

fn automatic_shared_available() -> bool {
    #[cfg(feature = "inproc-encoder")]
    return crate::raw_memory::validate_native_layout().is_ok();
    #[cfg(not(feature = "inproc-encoder"))]
    false
}

impl Default for CaptureConfig {
    fn default() -> Self {
        Self {
            helper_path: PathBuf::from("host/evdi/evdi_helper"),
            edid_path: None,
            encoder: String::from("h264_nvenc"),
            gpu_policy: Default::default(),
            calibration_generation: 0,
            adaptive_idle: false,
            raw_transport: Default::default(),
            raw_slots: 4,
            decoder: None,
            vaapi_device: "/dev/dri/renderD128".into(),
            fps: 60,
            bitrate: 20000,
            width: 2960,
            height: 1848,
            quality: crate::config::DEFAULT_QUALITY,
            width_mm: crate::edid::DEFAULT_WIDTH_MM,
            height_mm: crate::edid::DEFAULT_HEIGHT_MM,
            stream_scale: 1,
            conversion_threads: 0,
            encoder_workers: 0,
            selected_workers: 0,
            position: crate::config::Position::Right,
            cursor_scope: Default::default(),
            ten_bit: false,
            instance: 0,
            card: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn t418_auto_selects_only_measured_capability_and_preserves_fifo_override() {
        use blent_config::raw_frame::RawTransport;
        for encoder in ["libx264", "h264_nvenc", "h264_vaapi_baseline"] {
            let mut config = CaptureConfig {
                encoder: encoder.into(),
                ..Default::default()
            };
            assert_eq!(
                config.shared_raw(),
                cfg!(feature = "inproc-encoder") && encoder == "libx264"
            );
            config.raw_transport = RawTransport::Fifo;
            assert!(!config.shared_raw());
            config.raw_transport = RawTransport::SharedMemory;
            assert!(config.shared_raw()); // Unsupported builds reject it before resource creation.
        }
    }

    #[cfg(not(feature = "inproc-encoder"))]
    #[test]
    fn t2176_cli_worker_requests_apply_only_to_libx264() {
        for (encoder, expected) in [
            ("libx264", 3),
            ("h264_nvenc", 0),
            ("h264_vaapi_baseline", 0),
        ] {
            let config = CaptureConfig {
                encoder: encoder.into(),
                encoder_workers: 3,
                ..Default::default()
            };
            assert_eq!(config.requested_workers(), expected);
        }
    }
}
