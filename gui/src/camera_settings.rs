//! Portable media settings and explicit controls.
use crate::{
    media_session::{Medium, Native, Options, Session},
    platform::media,
};
use blent_config::camera::{CameraBackend, CameraProfile, CameraState, Lens};
use blent_config::{
    connection::media::Transports, media_start::Start, retirement::Fence, tablets::Identity,
    workspace::Activity,
};
use eframe::egui;
use std::sync::Arc;
mod calibration;
mod connection;
mod context;
#[cfg(all(test, target_os = "linux"))]
mod live_tests;
mod statistics;
mod tuning;

pub(super) type Panel = Session<Camera>;

pub(super) struct Camera {
    configured: Option<context::Target>,
    capabilities: Option<blent_config::camera::tuning::Capabilities>,
    preview: crate::camera_preview::Preview,
    transports: Transports,
    calibration: calibration::Cache,
}

impl Default for Panel {
    fn default() -> Self {
        Self::with_medium(
            Camera {
                configured: None,
                capabilities: None,
                preview: Default::default(),
                transports: media::camera_transports(),
                calibration: Default::default(),
            },
            media::camera,
        )
    }
}

impl Medium for Camera {
    type Options = CameraProfile;
    type Backend = dyn CameraBackend;

    fn context(&self) {}

    fn transports(&self) -> Transports {
        self.transports
    }

    fn clear(&mut self) {
        self.preview = Default::default();
        self.capabilities = None;
    }
}

impl Options for CameraProfile {
    type Context = ();
    const TRANSPORT_UNAVAILABLE: &'static str =
        "Selected camera transport is unavailable on this backend.";

    fn validate_request(&self, _: ()) -> Result<(), String> {
        self.validate().map_err(|error| error.to_string())
    }

    fn target(&self) -> Result<Option<Identity>, String> {
        CameraProfile::target(self).map_err(|error| error.to_string())
    }

    fn set_target(&mut self, selected: &Identity) {
        crate::resource_workspace::set_target(selected, &mut self.serial, &mut self.usb_peer);
    }
}

impl Native<CameraProfile> for dyn CameraBackend {
    type Status = CameraState;

    fn start_session(&self, options: CameraProfile) -> Result<Start, String> {
        self.start(options).map_err(|error| format!("{error:#}"))
    }

    fn close_session(self: Box<Self>) -> Fence {
        self.close()
    }

    fn native_status(&self) -> CameraState {
        self.state()
    }

    fn stopped_status() -> CameraState {
        CameraState::Stopped
    }

    fn activity(status: &CameraState) -> Activity {
        activity(status)
    }
}

impl Panel {
    pub(super) fn maintain_preview(&mut self, context: &egui::Context, visible: bool) {
        if let Some(backend) = &self.backend {
            backend.set_preview_wake(visible.then(|| {
                let context = context.clone();
                Arc::new(move || context.request_repaint()) as blent_config::camera::PreviewWake
            }));
        }
        let live = visible
            && self.native_state() == CameraState::Streaming
            && self
                .backend
                .as_ref()
                .and_then(|backend| backend.preview())
                .is_some_and(|frame| frame.fresh());
        self.medium.preview.maintain(context, live);
    }

    pub(super) fn show(&mut self, ui: &mut egui::Ui, options: &mut CameraProfile) {
        ui.vertical(|ui| {
            self.summary(ui, options);
            self.live_adjustments(ui, options);
            let frame = self.backend.as_ref().and_then(|backend| backend.preview());
            self.image_workspace(ui, options, frame);
            statistics::show(ui, self.backend.as_deref());
            egui::CollapsingHeader::new("Advanced camera settings")
                .id_salt("camera-advanced")
                .show(ui, |ui| {
                    super::settings_grid(ui, "camera-advanced-grid", |ui| {
                        advanced_profile(ui, options);
                        self.calibration_controls(ui, options);
                        self.connection_controls(ui, options);
                    });
                });
        });
    }

    pub(super) fn show_device(
        &mut self,
        ui: &mut egui::Ui,
        identity: &blent_config::tablets::Identity,
        options: &mut CameraProfile,
    ) {
        let view = self.view(identity);
        crate::workspace_style::group(ui, "Camera sharing", |ui| {
            self.device_session(ui, identity, view, options);
        });
        ui.add_space(6.0);
        let frame = self.device_preview(ui, identity, options);
        crate::workspace_style::two_columns(ui, |ui, column| {
            if column == 0 {
                crate::workspace_style::group(ui, "Preview", |ui| {
                    if self.target().is_none_or(|owner| owner == identity) {
                        self.medium.preview.show_image(ui, frame.clone());
                    } else {
                        crate::camera_preview::Preview::placeholder(ui);
                    }
                });
                ui.add_space(6.0);
                self.device_image(ui, identity, options);
            } else {
                self.device_capture(ui, options);
                ui.add_space(6.0);
                self.device_advanced(ui, view, options);
            }
        });
        ui.add_space(6.0);
        crate::workspace_style::group(ui, "Connection", |ui| {
            crate::desktop_workspace::media_connection(ui, identity);
        });
    }

    fn device_session(
        &mut self,
        ui: &mut egui::Ui,
        identity: &blent_config::tablets::Identity,
        view: blent_config::workspace::ResourceView,
        options: &CameraProfile,
    ) {
        use blent_config::workspace::ResourceView;
        if matches!(view, ResourceView::Elsewhere(_)) {
            ui.label("The camera is in use by another tablet.");
            return;
        }
        let state = if view == ResourceView::NotStarted {
            CameraState::Stopped
        } else {
            self.state()
        };
        ui.label(state_label(&state));
        if let Some(error) = self.error_for(identity) {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        self.configure_target(identity.clone(), identity.label());
        ui.add_enabled_ui(view != ResourceView::Unavailable, |ui| {
            self.buttons(ui, options, &state);
        });
    }

    fn device_preview(
        &mut self,
        ui: &mut egui::Ui,
        identity: &blent_config::tablets::Identity,
        options: &CameraProfile,
    ) -> Option<Arc<blent_config::camera::CameraPreview>> {
        if self.target() != Some(identity) {
            return None;
        }
        self.live_adjustments(ui, options);
        self.backend.as_ref().and_then(|backend| backend.preview())
    }

    fn device_capture(&mut self, ui: &mut egui::Ui, options: &mut CameraProfile) {
        crate::workspace_style::group(ui, "Capture", |ui| {
            super::settings_grid(ui, "tablet-camera-capture", |ui| {
                lens(ui, options);
                resolution(ui, options);
                frame_rate(ui, options);
                rotation(ui, &mut options.rotation);
                mirror(ui, options);
            });
        });
    }

    fn device_image(
        &mut self,
        ui: &mut egui::Ui,
        identity: &blent_config::tablets::Identity,
        options: &mut CameraProfile,
    ) {
        crate::workspace_style::group(ui, "Image adjustments", |ui| {
            super::settings_grid(ui, "tablet-camera-image", |ui| {
                tuning::mode(ui, &mut options.image_mode);
                let capabilities = self
                    .medium
                    .capabilities
                    .filter(|_| self.target() == Some(identity));
                if options.image_mode == blent_config::camera::ImageMode::Manual {
                    tuning::show(ui, &mut options.sensor, capabilities);
                }
                shadow_settings(ui, options);
            });
        });
    }

    fn device_advanced(
        &mut self,
        ui: &mut egui::Ui,
        view: blent_config::workspace::ResourceView,
        options: &mut CameraProfile,
    ) {
        crate::workspace_style::group(ui, "Advanced camera settings", |ui| {
            super::settings_grid(ui, "device-camera-advanced", |ui| {
                stream_fields(ui, options);
                if view.can_start() {
                    self.calibration_controls(ui, options);
                }
            });
        });
    }

    pub(super) fn device_statistics(&mut self, ui: &mut egui::Ui, identity: &Identity) {
        use blent_config::workspace::ResourceView;
        let message = match self.view(identity) {
            ResourceView::Here(Activity::InUse) => {
                statistics::content(
                    ui,
                    self.backend.as_deref(),
                    "Camera measurements unavailable",
                );
                return;
            }
            ResourceView::Here(Activity::Waiting) => self.device_wait(identity).into(),
            ResourceView::NotStarted | ResourceView::Here(Activity::Off) => {
                "No connected camera".into()
            }
            ResourceView::Elsewhere(_) => "The camera is in use by another tablet.".into(),
            ResourceView::Unavailable => "Camera unavailable on this connection".into(),
            ResourceView::Here(_) => state_label(&self.state()),
        };
        ui.label(message);
    }

    pub(super) fn device_wait(
        &mut self,
        identity: &blent_config::tablets::Identity,
    ) -> &'static str {
        if self.target() == Some(identity) && self.state() == CameraState::PermissionRequired {
            "Approve camera on tablet"
        } else {
            "Waiting for video"
        }
    }

    /// T2857: an explicit calibration start of the next tablet's profile.
    fn calibration_controls(&mut self, ui: &mut egui::Ui, options: &CameraProfile) {
        let mut profile = self.next_profile(options);
        let idle = !self.native_state().is_active() && self.transports().available();
        if calibration::show(ui, &profile, idle, &mut self.medium.calibration) {
            profile.calibrate = true;
            self.request_start(profile);
        }
    }

    fn image_workspace(
        &mut self,
        ui: &mut egui::Ui,
        options: &mut CameraProfile,
        frame: Option<Arc<blent_config::camera::CameraPreview>>,
    ) {
        if frame.is_some() && ui.available_width() >= 980.0 {
            ui.horizontal_top(|ui| {
                ui.allocate_ui(egui::vec2(640.0, 0.0), |ui| {
                    self.medium.preview.show(ui, frame)
                });
                ui.vertical(|ui| self.image_controls(ui, options));
            });
        } else {
            self.medium.preview.show(ui, frame);
            self.image_controls(ui, options);
        }
    }

    fn image_controls(&mut self, ui: &mut egui::Ui, options: &mut CameraProfile) {
        super::settings_grid(ui, "camera-basic-grid", |ui| profile(ui, options));
        if options.image_mode == blent_config::camera::ImageMode::Auto {
            return;
        }
        egui::CollapsingHeader::new("Tablet image adjustments")
            .id_salt("camera-sensor")
            .show(ui, |ui| {
                super::settings_grid(ui, "camera-sensor-grid", |ui| {
                    tuning::show(ui, &mut options.sensor, self.medium.capabilities);
                });
            });
    }

    fn live_adjustments(&mut self, ui: &mut egui::Ui, options: &CameraProfile) {
        match self.adjust(options) {
            Ok(status) => {
                if let Some(geometry) = status.geometry {
                    let (w, h) = geometry.capture;
                    let (out_w, out_h) = geometry.output;
                    ui.label(format!(
                        "Tablet capture {w} × {h}, output {out_w} × {out_h}"
                    ));
                }
                if status.restart_required {
                    ui.label("Restart required for camera session changes");
                }
                adjustment_progress(ui, self.native_state().is_active(), status.pending);
                if let Some(error) = status.error {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                }
            }
            Err(error) => {
                ui.colored_label(ui.visuals().error_fg_color, error.to_string());
            }
        }
    }

    fn adjust(&mut self, options: &CameraProfile) -> blent_config::camera::AdjustmentResult {
        if !self.native_state().is_active() {
            self.medium.capabilities = None;
            return Ok(Default::default());
        }
        let Some(backend) = self.backend.as_ref() else {
            return Ok(Default::default());
        };
        let status = backend.adjust(&self.admitted_profile(options))?;
        self.medium.capabilities = status.capabilities;
        Ok(status)
    }

    pub(super) fn restore_adjustments(&mut self, saved: &CameraProfile) -> Option<String> {
        match self.adjust(saved) {
            Ok(status) => status.error,
            Err(error) => Some(error.to_string()),
        }
    }

    /// Live edits and restart belong to the admitted tablet, independently of
    /// the saved draft and the currently selected Overview row.
    fn admitted_profile(&self, options: &CameraProfile) -> CameraProfile {
        let mut profile = options.clone();
        if let Some(target) = self.owner.target() {
            profile.set_target(target);
        }
        profile
    }

    fn summary(&mut self, ui: &mut egui::Ui, options: &CameraProfile) {
        ui.label(egui::RichText::new("Camera sharing").strong());
        let state = self.state();
        ui.label(state_label(&state));
        self.show_context(ui, options, state.is_active());
        if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        self.buttons(ui, options, &state);
        ui.label(egui::RichText::new("Image adjustments apply live. Save remembers preferences. Other changes show Restart required. Display sharing is unaffected.").weak().size(11.0));
        ui.label(egui::RichText::new("Closing this window while sharing minimizes it. Use Stop camera to end sharing. Select Blent Front or Blent Rear in your video call; only the selected lens is live.").weak().size(11.0));
        ui.add_space(10.0);
    }

    fn native_state(&self) -> CameraState {
        self.backend
            .as_ref()
            .map_or(CameraState::Stopped, |backend| backend.state())
    }

    fn state(&mut self) -> CameraState {
        self.resume();
        let (activity, state) = self.observe();
        match activity {
            Activity::Starting => CameraState::Starting,
            Activity::Stopping => CameraState::Stopping,
            _ => state,
        }
    }

    fn buttons(&mut self, ui: &mut egui::Ui, options: &CameraProfile, state: &CameraState) {
        let active = state.is_active();
        let awaiting_approval = *state == CameraState::PermissionRequired;
        ui.horizontal_wrapped(|ui| {
            let label = if active {
                "Restart camera"
            } else {
                "Start camera"
            };
            if ui
                .add_enabled(
                    !awaiting_approval && self.transports().available(),
                    egui::Button::new(label),
                )
                .clicked()
            {
                let profile = if active {
                    self.admitted_profile(options)
                } else {
                    self.next_profile(options)
                };
                self.request_start(profile);
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(100));
            }
            let stop = stop_camera_label(awaiting_approval);
            if crate::workspace_style::resource_stop(ui, stop, active).clicked() {
                self.stop();
            }
        });
        if active {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(200));
        }
        if !self.transports().available() {
            ui.label("Camera backend is not implemented on this operating system.");
        }
    }
}

fn stop_camera_label(awaiting_approval: bool) -> &'static str {
    if awaiting_approval {
        "Cancel request"
    } else {
        "Stop camera"
    }
}

#[cfg(test)]
#[test]
fn t2897_approval_has_an_explicit_cancel_action() {
    assert_eq!(stop_camera_label(true), "Cancel request");
    assert_eq!(stop_camera_label(false), "Stop camera");
}

/// T2885: automatic tuning sets `pending` for a round trip. The line keeps its
/// space while the camera is active, so the preview below it never moves.
fn adjustment_progress(ui: &mut egui::Ui, active: bool, pending: bool) {
    if !active {
        return;
    }
    ui.add_visible(pending, egui::Label::new("Applying camera adjustments…"));
    if pending {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(50));
    }
}

fn activity(state: &CameraState) -> blent_config::workspace::Activity {
    use blent_config::workspace::Activity;
    match state {
        CameraState::Stopped => Activity::Off,
        CameraState::Starting => Activity::Starting,
        CameraState::Paused => Activity::Paused,
        CameraState::Waiting | CameraState::PermissionRequired => Activity::Waiting,
        CameraState::Streaming => Activity::InUse,
        CameraState::Stopping => Activity::Stopping,
        CameraState::Failed(_) => Activity::Failed,
    }
}

fn state_label(state: &CameraState) -> String {
    match state {
        CameraState::Stopped => "Stopped".into(),
        CameraState::Starting => "Starting camera…".into(),
        CameraState::Paused => {
            "Waiting for host availability. Stop camera cancels pending start or resume.".into()
        }
        CameraState::Waiting => {
            "Waiting for video. Open Blent on the tablet and allow camera access.".into()
        }
        CameraState::PermissionRequired => "Approve camera on tablet".into(),
        CameraState::Streaming => "Camera video is reaching the host".into(),
        CameraState::Stopping => "Stopping camera…".into(),
        CameraState::Failed(error) => format!("Camera unavailable: {error}"),
    }
}

fn profile(ui: &mut egui::Ui, options: &mut CameraProfile) {
    lens(ui, options);
    resolution(ui, options);
    tuning::mode(ui, &mut options.image_mode);
    shadow_settings(ui, options);
}

fn lens(ui: &mut egui::Ui, options: &mut CameraProfile) {
    ui.label("Lens");
    ui.horizontal(|ui| {
        ui.selectable_value(&mut options.lens, Lens::Front, "Front");
        ui.selectable_value(&mut options.lens, Lens::Rear, "Rear");
    });
    ui.end_row();
}

fn shadow_settings(ui: &mut egui::Ui, options: &mut CameraProfile) {
    use blent_config::camera::ShadowMode;
    ui.label("Shadow correction");
    ui.horizontal(|ui| {
        for (mode, label) in [(ShadowMode::Off, "Off"), (ShadowMode::Auto, "Auto"), (ShadowMode::Manual, "Manual")] {
            ui.selectable_value(&mut options.shadow_mode, mode, label);
        }
    }).response.on_hover_text("Lift dark tones while protecting bright areas. Auto meters the image center; Manual uses fixed strength. May reveal noise.");
    ui.end_row();
    crate::accessibility::integer_field(
        ui,
        "Shadow strength",
        "Choose Auto or Manual shadow correction to adjust strength.",
        options.shadow_mode != ShadowMode::Off,
        &mut options.shadow_strength,
        0..=100,
        ("%", None),
    );
    ui.end_row();
}

fn advanced_profile(ui: &mut egui::Ui, options: &mut CameraProfile) {
    rotation(ui, &mut options.rotation);
    frame_rate(ui, options);
    mirror(ui, options);
    stream_fields(ui, options);
}

fn frame_rate(ui: &mut egui::Ui, options: &mut CameraProfile) {
    crate::accessibility::integer_field(
        ui,
        "Frame rate",
        "Camera frame rate",
        true,
        &mut options.fps,
        5..=60,
        (" FPS", None),
    );
    ui.end_row();
}

fn mirror(ui: &mut egui::Ui, options: &mut CameraProfile) {
    ui.label("Mirror");
    ui.checkbox(&mut options.mirror, "Flip video horizontally");
    ui.end_row();
}

fn stream_fields(ui: &mut egui::Ui, options: &mut CameraProfile) {
    crate::accessibility::integer_field(ui, "Image processing threads", "Requires Restart camera.", true,
        &mut options.filter_threads, 1..=4, ("", None))
        .on_hover_text("Default: 2. More threads can process frames faster but use more CPU and memory. Choose 1 to minimize worker resources. Requires Restart camera.");
    ui.end_row();
    decoder(ui, &mut options.decoder);
    crate::accessibility::integer_field(
        ui,
        "Camera bitrate ceiling",
        "Maximum camera bitrate",
        true,
        &mut options.bitrate,
        256..=20000,
        (" kbit/s", None),
    );
    ui.end_row();
    ui.label("Adaptive camera bitrate");
    ui.checkbox(
        &mut options.adaptive_bitrate,
        "Reduce bitrate when the route falls behind",
    );
    ui.end_row();
    crate::accessibility::integer_field(ui, "Camera bitrate floor", "Enable adaptive camera bitrate to adjust its floor.",
        options.adaptive_bitrate, &mut options.min_bitrate, 256..=20000, (" kbit/s", None))
        .on_hover_text("Effective floor is capped by the requested ceiling. Lower rates may reduce picture quality.");
    ui.end_row();
    crate::accessibility::integer_field(
        ui,
        "Freshness budget",
        "Discard frames exceeding this age; this is not total camera latency.",
        true,
        &mut options.freshness_ms,
        50..=2000,
        (" ms", None),
    )
    .on_hover_text(
        "Lower budgets discard backlog sooner, but may freeze more often on a slow route.",
    );
    ui.end_row();
    ui.label("Tablet background");
    ui.vertical(|ui| {
        ui.checkbox(&mut options.background, "Continue while hidden or locked");
        ui.label(egui::RichText::new("Start with Blent visible on the tablet. Background sharing keeps its camera service and CPU awake; higher resolution/FPS uses more power.").weak().size(11.0));
    });
    ui.end_row();
}

fn decoder(ui: &mut egui::Ui, decoder: &mut blent_config::camera::decoding::DecoderPreference) {
    use blent_config::camera::decoding::DecoderPreference;
    ui.label("Video decoding");
    // T2854: wrap the choices so narrow windows keep the grid column in bounds.
    ui.horizontal_wrapped(|ui| {
        for preference in [DecoderPreference::Software, DecoderPreference::Hardware, DecoderPreference::Auto] {
            ui.selectable_value(decoder, preference, preference.label());
        }
    })
    .response
    .on_hover_text("Default: Software. Hardware uses a GPU decoder only after its output matches software on a short test stream. Auto measures both at camera start and keeps the faster, lower-latency or lower-CPU one; ties keep Software. A failing GPU decoder falls back to Software. Camera statistics show the result. Requires Restart camera.");
    ui.end_row();
}

fn rotation(ui: &mut egui::Ui, rotation: &mut u16) {
    let label = ui.label("Rotate clockwise").id;
    let value = format!("{rotation}°");
    crate::accessibility::choice(ui, label, "camera-rotation", &value, |ui| {
        for degrees in [0, 90, 180, 270] {
            ui.selectable_value(rotation, degrees, format!("{degrees}°"));
        }
    });
    ui.end_row();
}

fn resolution_label(width: u32, height: u32) -> String {
    format!("{height}p ({width} × {height})")
}

fn resolution(ui: &mut egui::Ui, options: &mut CameraProfile) {
    let label = ui.label("Camera resolution").id;
    let value = resolution_label(options.width, options.height);
    crate::accessibility::choice(ui, label, "camera-resolution", &value, |ui| {
        for (width, height) in [
            (320, 180),
            (640, 360),
            (800, 450),
            (640, 480),
            (960, 540),
            (1280, 720),
            (1920, 1080),
        ] {
            if ui
                .selectable_label(
                    (options.width, options.height) == (width, height),
                    resolution_label(width, height),
                )
                .clicked()
            {
                options.width = width;
                options.height = height;
            }
        }
    });
    ui.end_row();
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    mod replacement;

    #[test]
    fn t1671_advanced_camera_settings_expose_filter_capacity() {
        let context = egui::Context::default();
        let mut profile = CameraProfile::default();
        let output = context.run(Default::default(), |context| {
            egui::CentralPanel::default().show(context, |ui| {
                egui::Grid::new("filter-capacity-test")
                    .show(ui, |ui| advanced_profile(ui, &mut profile));
            });
        });
        let mut text = Vec::new();
        for shape in output.shapes {
            crate::test_shapes::collect_text_rects(&shape.shape, &mut text);
        }
        assert!(text
            .iter()
            .any(|(label, _)| label == "Image processing threads"));
        assert_eq!(profile, CameraProfile::default());
    }

    fn decoder_frame(
        context: &egui::Context,
        options: &mut CameraProfile,
        events: Vec<egui::Event>,
    ) -> Vec<(String, egui::Rect)> {
        let output = context.run(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |context| {
                egui::CentralPanel::default().show(context, |ui| {
                    egui::Grid::new("decoder-test").show(ui, |ui| advanced_profile(ui, options));
                });
            },
        );
        let mut text = Vec::new();
        for shape in output.shapes {
            crate::test_shapes::collect_text_rects(&shape.shape, &mut text);
        }
        text
    }

    #[test]
    fn t2809_advanced_settings_select_each_decoder_preference() {
        use blent_config::camera::decoding::DecoderPreference;
        let context = egui::Context::default();
        let mut options = CameraProfile::default();
        // T2854: the wrapped choices settle after egui's first grid frame.
        decoder_frame(&context, &mut options, Vec::new());
        let text = decoder_frame(&context, &mut options, Vec::new());
        assert!(text.iter().any(|(label, _)| label == "Video decoding"));
        for (label, expected) in [
            ("Auto", DecoderPreference::Auto),
            ("Hardware", DecoderPreference::Hardware),
            ("Software", DecoderPreference::Software),
        ] {
            let pos = text
                .iter()
                .find(|(text, _)| text == label)
                .unwrap()
                .1
                .center();
            for pressed in [true, false] {
                decoder_frame(
                    &context,
                    &mut options,
                    vec![
                        egui::Event::PointerMoved(pos),
                        egui::Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: Default::default(),
                        },
                    ],
                );
            }
            assert_eq!(
                options,
                CameraProfile {
                    decoder: expected,
                    ..Default::default()
                }
            );
        }
    }

    #[test]
    fn t1450_brightness_checkbox_changes_only_camera_preference() {
        let context = egui::Context::default();
        let mut options = CameraProfile::default();
        let text = brightness_frame(&context, &mut options, Vec::new());
        let pos = text
            .iter()
            .find(|(label, _)| label == "Manual")
            .unwrap()
            .1
            .center();
        for pressed in [true, false] {
            brightness_frame(
                &context,
                &mut options,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Default::default(),
                    },
                ],
            );
        }
        assert_eq!(
            options,
            CameraProfile {
                shadow_mode: blent_config::camera::ShadowMode::Manual,
                ..Default::default()
            }
        );
    }

    fn brightness_frame(
        context: &egui::Context,
        options: &mut CameraProfile,
        events: Vec<egui::Event>,
    ) -> Vec<(String, egui::Rect)> {
        let output = context.run(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |context| {
                egui::CentralPanel::default().show(context, |ui| {
                    egui::Grid::new("brightness-test").show(ui, |ui| profile(ui, options));
                });
            },
        );
        let mut text = Vec::new();
        for shape in output.shapes {
            crate::test_shapes::collect_text_rects(&shape.shape, &mut text);
        }
        text
    }

    #[test]
    fn t1451_stop_releases_hidden_preview_pixels_and_texture() {
        let context = egui::Context::default();
        let frame = std::sync::Arc::new(
            blent_config::camera::CameraPreview::new(Lens::Front, [2, 2], vec![127; 16]).unwrap(),
        );
        let weak = std::sync::Arc::downgrade(&frame);
        let mut panel = Panel::default();
        let _ = context.run(Default::default(), |context| {
            egui::CentralPanel::default().show(context, |ui| {
                panel.medium.preview.show(ui, Some(frame.clone()));
            });
        });
        drop(frame);
        let allocated = context.tex_manager().read().num_allocated();
        panel.stop(); // Overview Stop does not render the camera tab.
        assert!(
            weak.upgrade().is_none(),
            "T1451 stopped camera retained preview pixels"
        );
        assert_eq!(context.tex_manager().read().num_allocated(), allocated - 1);
        panel.stop(); // Idempotent, including after the backend has gone.
        assert_eq!(context.tex_manager().read().num_allocated(), allocated - 1);
    }

    #[test]
    fn t1273_camera_states_preserve_pending_and_retiring_ownership() {
        use blent_config::workspace::Activity;
        let state = std::rc::Rc::new(std::cell::RefCell::new(CameraState::Stopped));
        let mut panel = Panel {
            backend: Some(Box::new(Fixture {
                fence: None,
                state: state.clone(),
                profiles: Default::default(),
            })),
            ..Default::default()
        };
        for (native, expected) in [
            (CameraState::Stopped, Activity::Off),
            (CameraState::Starting, Activity::Starting),
            (CameraState::Paused, Activity::Paused),
            (CameraState::Waiting, Activity::Waiting),
            (CameraState::Streaming, Activity::InUse),
            (CameraState::Stopping, Activity::Stopping),
            (CameraState::Failed("fixture".into()), Activity::Failed),
        ] {
            *state.borrow_mut() = native.clone();
            assert_eq!(activity(&native), expected);
            assert_eq!(panel.state(), native);
        }
        *state.borrow_mut() = CameraState::Stopped;
        // T1470: pending means an original request owner is still alive.
        let (pending, acknowledgement) = blent_config::media_start::Start::pending();
        panel.owner.admit(
            Some(blent_config::tablets::Identity::Adb("first".into())),
            pending,
        );
        assert_eq!(panel.state(), CameraState::Starting);
        drop(acknowledgement);
        assert_eq!(panel.state(), CameraState::Stopped);
        let pool = blent_config::retirement::Pool::new(1).unwrap();
        let admission = pool.reserve().unwrap();
        panel
            .owner
            .release(blent_config::retirement::Fence::Pending(
                admission.completion(),
            ));
        assert_eq!(panel.state(), CameraState::Stopping);
        drop(admission);
        assert_eq!(panel.state(), CameraState::Stopped);
    }

    #[test]
    fn t1273_queued_camera_start_cannot_be_retargeted() {
        let profiles = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let mut panel = Panel {
            backend: Some(Box::new(Fixture {
                fence: None,
                state: std::rc::Rc::new(std::cell::RefCell::new(CameraState::Stopped)),
                profiles: profiles.clone(),
            })),
            medium: Camera {
                transports: blent_config::camera::connection::Transports {
                    adb: true,
                    usb: true,
                },
                ..Panel::default().medium
            },
            ..Default::default()
        };
        panel
            .start(CameraProfile {
                serial: Some("first".into()),
                ..Default::default()
            })
            .unwrap();
        assert!(panel
            .start(CameraProfile {
                serial: Some("second".into()),
                ..Default::default()
            })
            .is_err());
        assert_eq!(profiles.borrow().len(), 1);
    }
    use std::{cell::RefCell, rc::Rc};

    struct Fixture {
        fence: Option<blent_config::retirement::Fence>,
        state: Rc<RefCell<CameraState>>,
        profiles: Rc<RefCell<Vec<CameraProfile>>>,
    }
    impl CameraBackend for Fixture {
        fn adjust(
            &self,
            _: &blent_config::camera::CameraProfile,
        ) -> blent_config::camera::AdjustmentResult {
            Ok(Default::default())
        }
        fn close(self: Box<Self>) -> blent_config::retirement::Fence {
            self.stop();
            self.fence
                .unwrap_or(blent_config::retirement::Fence::Complete)
        }
        fn start(&self, options: CameraProfile) -> blent_config::camera::BackendResult {
            self.profiles.borrow_mut().push(options);
            *self.state.borrow_mut() = CameraState::Streaming;
            Ok(blent_config::media_start::Start::acknowledged())
        }
        fn stop(&self) {
            *self.state.borrow_mut() = CameraState::Stopped;
        }
        fn state(&self) -> CameraState {
            self.state.borrow().clone()
        }
        fn set_preview_wake(&self, _: Option<blent_config::camera::PreviewWake>) {}
        fn statistics(&self) -> Option<blent_config::camera::CameraStatistics> {
            None
        }
        fn preview(&self) -> Option<std::sync::Arc<blent_config::camera::CameraPreview>> {
            None
        }
    }

    #[test]
    fn t974_unsupported_invalid_and_ambiguous_camera_targets_never_create_backend() {
        use blent_config::camera::connection::Transports;
        let mut panel = Panel {
            medium: Camera {
                transports: Transports::default(),
                ..Panel::default().medium
            },
            create: || panic!("T974 unavailable target reached native factory"),
            ..Default::default()
        };
        assert_eq!(
            panel.start(CameraProfile::default()).unwrap_err(),
            "Selected camera transport is unavailable on this backend."
        );
        let valid = CameraProfile {
            usb_peer: Some("ab".repeat(32)),
            ..Default::default()
        };
        assert_eq!(
            panel.start(valid.clone()).unwrap_err(),
            "Selected camera transport is unavailable on this backend."
        );
        panel.medium.transports = Transports {
            adb: true,
            usb: true,
        };
        for length in 0..=128 {
            if length == 64 {
                continue;
            }
            assert!(panel
                .start(CameraProfile {
                    usb_peer: Some("a".repeat(length)),
                    ..Default::default()
                })
                .is_err());
        }
        for value in [
            "A".repeat(64),
            "☃".repeat(64),
            format!("{}\n", "a".repeat(63)),
        ] {
            assert!(panel
                .start(CameraProfile {
                    usb_peer: Some(value),
                    ..Default::default()
                })
                .is_err());
        }
        assert!(panel
            .start(CameraProfile {
                serial: Some("other-tablet".into()),
                ..valid
            })
            .is_err());
        assert!(panel.backend.is_none());
    }

    #[test]
    fn t2857_calibrate_button_starts_an_explicit_calibration_of_the_next_profile() {
        let profiles = Rc::new(RefCell::new(Vec::new()));
        let mut panel = Panel {
            backend: Some(Box::new(Fixture {
                fence: None,
                state: Rc::new(RefCell::new(CameraState::Stopped)),
                profiles: profiles.clone(),
            })),
            medium: Camera {
                transports: blent_config::camera::connection::Transports {
                    adb: true,
                    usb: true,
                },
                ..Panel::default().medium
            },
            ..Default::default()
        };
        let options = CameraProfile {
            serial: Some("FIXTURE01".into()),
            fps: 60,
            ..Default::default()
        };
        let context = egui::Context::default();
        let frame = |panel: &mut Panel, events: Vec<egui::Event>| {
            let output = context.run(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |context| {
                    egui::CentralPanel::default().show(context, |ui| {
                        egui::Grid::new("calibration-panel")
                            .show(ui, |ui| panel.calibration_controls(ui, &options));
                    });
                },
            );
            let mut text = Vec::new();
            for shape in output.shapes {
                crate::test_shapes::collect_text_rects(&shape.shape, &mut text);
            }
            text
        };
        let text = frame(&mut panel, Vec::new());
        let pos = text
            .iter()
            .find(|(label, _)| label == "Calibrate 60 FPS")
            .unwrap()
            .1
            .center();
        for pressed in [true, false] {
            frame(
                &mut panel,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Default::default(),
                    },
                ],
            );
        }
        assert_eq!(
            *profiles.borrow(),
            vec![CameraProfile {
                calibrate: true,
                ..options.clone()
            }]
        );
        assert!(panel.error.is_none());
    }

    #[test]
    fn t974_exact_usb_profile_reaches_only_camera_backend() {
        let profiles = Rc::new(RefCell::new(Vec::new()));
        let mut panel = Panel {
            backend: Some(Box::new(Fixture {
                fence: None,
                state: Rc::new(RefCell::new(CameraState::Stopped)),
                profiles: profiles.clone(),
            })),
            ..Default::default()
        };
        let profile = CameraProfile {
            usb_peer: Some("ab".repeat(32)),
            lens: Lens::Rear,
            background: true,
            ..Default::default()
        };
        panel.start(profile.clone()).unwrap();
        assert_eq!(*profiles.borrow(), vec![profile]);
    }

    #[test]
    fn t974_unavailable_saved_target_remains_visible_and_rendering_never_rewrites_it() {
        use blent_config::camera::connection::Transports;
        let mut panel = Panel {
            medium: Camera {
                transports: Transports::default(),
                ..Panel::default().medium
            },
            ..Default::default()
        };
        let ctx = egui::Context::default();
        for usb in [false, true] {
            let original = CameraProfile {
                usb_peer: usb.then(|| "ab".repeat(32)),
                ..Default::default()
            };
            let mut profile = original.clone();
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(900.0, 1800.0),
                    )),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        panel.show(ui, &mut profile);
                        egui::Grid::new("t974-target").show(ui, |ui| {
                            connection::show(ui, &mut profile, panel.transports())
                        });
                    });
                },
            );
            let mut text = Vec::new();
            for shape in output.shapes {
                crate::test_shapes::collect_text_rects(&shape.shape, &mut text);
            }
            assert!(text
                .iter()
                .any(|(label, _)| label
                    == "Camera backend is not implemented on this operating system."));
            if usb {
                assert!(
                    text.iter()
                        .any(|(label, _)| label
                            == "Direct USB camera is unavailable on this backend.")
                );
                assert!(text
                    .iter()
                    .any(|(label, _)| label.starts_with("Experimental:")));
            }
            assert_eq!(profile, original);
            assert!(panel.backend.is_none());
        }
    }

    #[test]
    fn t543_portable_backend_contract_and_status_are_separate_from_preferences() {
        let state = Rc::new(RefCell::new(CameraState::Stopped));
        let profiles = Rc::new(RefCell::new(Vec::new()));
        let mut panel = Panel {
            backend: Some(Box::new(Fixture {
                fence: None,
                state: state.clone(),
                profiles: profiles.clone(),
            })),
            error: None,
            ..Default::default()
        };
        assert_eq!(panel.state(), CameraState::Stopped);
        assert!(profiles.borrow().is_empty());
        assert!(panel
            .start(CameraProfile {
                fps: 0,
                ..Default::default()
            })
            .is_err());
        panel
            .start(CameraProfile {
                lens: Lens::Rear,
                background: true,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(profiles.borrow()[0].lens, Lens::Rear);
        assert_eq!(panel.state(), CameraState::Streaming);
        panel.backend.as_ref().unwrap().stop();
        assert_eq!(panel.state(), CameraState::Stopped);
        for state in [
            CameraState::Stopped,
            CameraState::Starting,
            CameraState::Waiting,
            CameraState::Streaming,
            CameraState::Stopping,
            CameraState::Failed("missing device".into()),
        ] {
            assert!(!state_label(&state).is_empty());
        }
        let mut failing = Panel {
            create: || Err("native runtime unavailable".into()),
            ..Default::default()
        };
        assert_eq!(
            failing.start(CameraProfile::default()).unwrap_err(),
            "native runtime unavailable"
        );
        drop(media::camera().unwrap()); // Creating the adapter starts no native camera work.
    }

    #[test]
    fn t1295_invalid_serials_never_reach_camera_backend() {
        let profiles = Rc::new(RefCell::new(Vec::new()));
        let mut panel = Panel {
            backend: Some(Box::new(Fixture {
                fence: None,
                state: Rc::new(RefCell::new(CameraState::Stopped)),
                profiles: profiles.clone(),
            })),
            medium: Camera {
                transports: blent_config::camera::connection::Transports {
                    adb: true,
                    usb: true,
                },
                ..Panel::default().medium
            },
            ..Default::default()
        };
        for serial in [
            String::new(),
            "bad\nserial".into(),
            "a".repeat(1025),
            "é".repeat(513),
        ] {
            assert!(panel
                .start(CameraProfile {
                    serial: Some(serial),
                    ..Default::default()
                })
                .is_err());
            assert!(panel.target().is_none());
        }
        assert!(profiles.borrow().is_empty());
        panel
            .start(CameraProfile {
                serial: Some("a".repeat(1024)),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(profiles.borrow().len(), 1);
        panel.stop();
        assert!(panel.target().is_none());
    }
}

#[cfg(all(test, target_os = "linux"))]
mod completion_tests {
    use super::*;
    #[test]
    fn t1455_fast_camera_completion_does_not_stick_starting() {
        let (done, completed) = std::sync::mpsc::channel();
        let controller = blent::camera_control::Controller::with_pool(
            blent::control_workers::WorkerPool::new(1).unwrap(),
            move |_, _, _| {
                done.send(()).unwrap();
                std::future::ready(Ok(()))
            },
        )
        .unwrap();
        let mut panel = Panel {
            backend: Some(Box::new(controller)),
            ..Default::default()
        };
        for _ in 0..3 {
            panel.start(CameraProfile::default()).unwrap();
            completed.recv().unwrap();
            while panel.native_state() != CameraState::Stopped {
                std::thread::yield_now();
            }
            assert_eq!(
                panel.state(),
                CameraState::Stopped,
                "T1455 missed terminal acknowledgement"
            );
        }
        panel.stop();
        while panel.state() == CameraState::Stopping {
            std::thread::yield_now();
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod cache_tests;

#[cfg(test)]
mod close_tests {
    use super::*;

    #[test]
    fn t1669_camera_close_retains_pending_start_and_original_retirement() {
        let mut panel = Panel {
            pending: Some(CameraProfile::default()),
            ..Default::default()
        };
        assert!(panel.is_sharing());
        panel.pending = None;
        let (start, acknowledgement) = blent_config::media_start::Start::pending();
        panel.owner.admit(None, start);
        assert!(panel.is_sharing());
        acknowledgement.acknowledge();
        assert!(!panel.is_sharing());
        let pool = blent_config::retirement::Pool::new(1).unwrap();
        let admission = pool.reserve().unwrap();
        panel
            .owner
            .release(blent_config::retirement::Fence::Pending(
                admission.completion(),
            ));
        assert!(panel.is_sharing());
        drop(admission);
        assert!(!panel.is_sharing());
    }
}
