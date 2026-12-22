//! Portable media settings and explicit controls.
use crate::{
    media_session::{Medium, Native, Options, Session},
    platform::media,
};
use blent_config::audio::{
    AudioController, AudioOptions, AudioState, AudioStatus, Direction, Processing,
};
use blent_config::{
    connection::media::Transports, media_start::Start, retirement::Fence, tablets::Identity,
    workspace::Activity,
};
use eframe::egui;

pub(super) fn label(direction: Direction) -> &'static str {
    match direction {
        Direction::Microphone => "Microphone",
        Direction::Speakers => "Speakers",
    }
}

pub(super) type Panel = Session<Audio>;

pub(super) struct Audio {
    direction: Direction,
    transports: fn(Direction) -> Transports,
}

impl Medium for Audio {
    type Options = AudioOptions;
    type Backend = dyn AudioController;

    fn context(&self) -> Direction {
        self.direction
    }

    fn transports(&self) -> Transports {
        (self.transports)(self.direction)
    }
}

impl Options for AudioOptions {
    type Context = Direction;
    const TRANSPORT_UNAVAILABLE: &'static str =
        "Selected audio transport is unavailable on this backend.";

    fn validate_request(&self, direction: Direction) -> Result<(), String> {
        self.validate_for(direction)
            .map_err(|error| error.to_string())
    }

    fn target(&self) -> Result<Option<Identity>, String> {
        AudioOptions::target(self).map_err(|error| error.to_string())
    }

    fn set_target(&mut self, selected: &Identity) {
        crate::resource_workspace::set_target(selected, &mut self.serial, &mut self.usb_peer);
    }
}

impl Native<AudioOptions> for dyn AudioController {
    type Status = AudioStatus;

    fn start_session(&self, options: AudioOptions) -> Result<Start, String> {
        self.start(options).map_err(|error| format!("{error:#}"))
    }

    fn close_session(self: Box<Self>) -> Fence {
        self.close()
    }

    fn native_status(&self) -> AudioStatus {
        self.status()
    }

    fn stopped_status() -> AudioStatus {
        AudioStatus::default()
    }

    fn activity(status: &AudioStatus) -> Activity {
        activity(status.state)
    }
}

impl Panel {
    pub(super) fn new(direction: Direction) -> Self {
        Self::with_medium(
            Audio {
                direction,
                transports: media::audio_transports,
            },
            media::audio,
        )
    }

    pub(super) fn show(&mut self, ui: &mut egui::Ui, options: &mut AudioOptions) {
        let direction = self.medium.direction;
        let microphone = direction == Direction::Microphone;
        let label = label(direction);
        let selector = if microphone { "input" } else { "output" };
        ui.heading(format!("{label} sharing"));
        ui.label(format!("Select Blent {label} in your computer’s {selector} selector. Existing defaults stay unchanged."));
        let status = self.status();
        ui.label(&status.detail);
        if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        self.buttons(ui, options, status.state);
        super::settings_grid(
            ui,
            if microphone {
                "audio-microphone"
            } else {
                "audio-speakers"
            },
            |ui| {
                preferences(ui, options);
                connection(ui, options, self.transports());
            },
        );
        ui.label(
            "Start applies these audio settings. Save stores pending preferences from all tabs.",
        );
        ui.label(if microphone { "Open Blent on the tablet for microphone permission and background consent. Raw mode may include acoustic echo." }
            else { "Open Blent on the tablet for speaker controls and background consent. Other apps may pause playback through audio focus." });
    }

    pub(super) fn show_device(
        &mut self,
        ui: &mut egui::Ui,
        identity: &Identity,
        options: &mut AudioOptions,
    ) {
        crate::workspace_style::group(ui, label(self.medium.direction), |ui| {
            self.device_audio_content(ui, identity, options);
        });
    }

    fn device_audio_content(
        &mut self,
        ui: &mut egui::Ui,
        identity: &Identity,
        options: &mut AudioOptions,
    ) {
        use blent_config::workspace::ResourceView;
        let direction = self.medium.direction;
        let view = self.view(identity);
        match view {
            ResourceView::Elsewhere(_) => {
                ui.label("This audio direction is in use by another tablet.");
            }
            ResourceView::Unavailable => {
                ui.label("Audio is unavailable on this connection.");
            }
            _ => {
                let status = if view == ResourceView::NotStarted {
                    AudioStatus::default()
                } else {
                    self.status()
                };
                ui.label(status.detail);
                self.buttons(ui, options, status.state);
                if let Some(error) = self.error_for(identity) {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                }
            }
        }
        super::settings_grid(ui, ("device-audio", direction as usize), |ui| {
            preferences(ui, options)
        });
        ui.push_id(label(direction), |ui| {
            crate::desktop_workspace::media_connection(ui, identity);
        });
        ui.small(
            "Open Blent on this tablet to allow sharing. Preferences apply on the next start.",
        );
    }

    fn status(&mut self) -> AudioStatus {
        self.resume();
        let (activity, mut status) = self.observe();
        match activity {
            Activity::Starting => {
                status.state = AudioState::Starting;
                status.detail = "Starting audio…".into();
            }
            Activity::Stopping => {
                status.state = AudioState::Stopping;
                status.detail = "Stopping · waiting for native cleanup".into();
            }
            _ => {}
        }
        status
    }
    fn buttons(&mut self, ui: &mut egui::Ui, options: &AudioOptions, state: AudioState) {
        let direction = self.medium.direction;
        let active = state.is_active();
        let label = if direction == Direction::Microphone {
            "microphone"
        } else {
            "speakers"
        };
        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    !active && self.transports().available(),
                    egui::Button::new(format!("Start {label}")),
                )
                .clicked()
            {
                self.request_start(options.clone());
            }
            if crate::workspace_style::resource_stop(ui, format!("Stop {label}"), active).clicked()
            {
                self.stop();
            }
        });
        if active {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(100));
        }
        if !self.transports().available() {
            ui.label("Audio backend unavailable on this operating system.");
        }
    }
}

fn activity(state: AudioState) -> blent_config::workspace::Activity {
    use blent_config::workspace::Activity;
    match state {
        AudioState::Stopped => Activity::Off,
        AudioState::Starting => Activity::Starting,
        AudioState::Paused => Activity::Paused,
        AudioState::Streaming => Activity::InUse,
        AudioState::Stopping => Activity::Stopping,
        AudioState::Failed => Activity::Failed,
    }
}
fn connection(
    ui: &mut egui::Ui,
    options: &mut AudioOptions,
    transports: blent_config::connection::media::Transports,
) {
    use crate::media_target_settings::{self, Description, Selection};
    media_target_settings::show(ui, Selection {serial: &mut options.serial, usb_peer: &mut options.usb_peer}, transports,
        Description {label:"USB audio status", unavailable:"Direct USB audio is unavailable on this backend.", qualification:"Experimental: audio tested on RugKing Pad 2 Pro with USB debugging off (October 2026). Other devices and newer builds still need validation.",
            consent:"Pair and select this tablet in Connections. Start this audio direction locally on the tablet; pairing grants no audio access."});
}

fn preferences(ui: &mut egui::Ui, options: &mut AudioOptions) {
    ui.label("Processing");
    ui.horizontal(|ui| {
        ui.selectable_value(
            &mut options.profile.processing,
            Processing::Speech,
            "Speech",
        );
        ui.selectable_value(&mut options.profile.processing, Processing::Raw, "Raw");
    });
    ui.end_row();
    let description = "Lower means less lag; higher tolerates more jitter. Native device buffers add their own delay.";
    crate::accessibility::integer_field(
        ui,
        "Application buffering",
        description,
        true,
        &mut options.profile.buffer_ms,
        20..=200,
        (" ms", Some(10.0)),
    )
    .on_hover_text(description);
    ui.end_row();
    ui.label("Tablet background");
    ui.checkbox(
        &mut options.profile.background,
        "Continue while hidden (requires tablet consent)",
    );
    ui.end_row();
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    mod identity;
    mod replacement;

    #[test]
    fn t1963_audio_stop_uses_red_only_while_available() {
        for theme in [egui::Theme::Light, egui::Theme::Dark] {
            assert_audio_stop_colors(theme);
        }
    }

    fn assert_audio_stop_colors(theme: egui::Theme) {
        let red = egui::Color32::from_rgb(145, 61, 61);
        for (state, expected) in [
            (AudioState::Streaming, 2),
            (AudioState::Starting, 2),
            (AudioState::Stopping, 2),
            (AudioState::Stopped, 0),
        ] {
            let context = egui::Context::default();
            context.set_theme(theme);
            let output = context.run(Default::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    for direction in [Direction::Microphone, Direction::Speakers] {
                        Panel::new(direction).buttons(ui, &AudioOptions::new(direction), state);
                    }
                });
            });
            assert_eq!(
                output
                    .shapes
                    .iter()
                    .filter(
                        |shape| matches!(&shape.shape, egui::Shape::Rect(rect) if rect.fill == red)
                    )
                    .count(),
                expected,
                "{theme:?} {state:?}"
            );
        }
    }

    #[test]
    fn t1273_audio_states_preserve_pending_and_retiring_ownership() {
        use blent_config::workspace::Activity;
        for (native, expected) in [
            (AudioState::Stopped, Activity::Off),
            (AudioState::Starting, Activity::Starting),
            (AudioState::Paused, Activity::Paused),
            (AudioState::Streaming, Activity::InUse),
            (AudioState::Stopping, Activity::Stopping),
            (AudioState::Failed, Activity::Failed),
        ] {
            assert_eq!(activity(native), expected);
        }
        let mut panel = Panel::new(Direction::Microphone);
        let (start, _acknowledger) = blent_config::media_start::Start::pending();
        panel.owner.admit(
            Some(blent_config::tablets::Identity::Adb("first".into())),
            start,
        );
        assert_eq!(panel.status().state, AudioState::Starting);
        let pool = blent_config::retirement::Pool::new(1).unwrap();
        let admission = pool.reserve().unwrap();
        panel
            .owner
            .release(blent_config::retirement::Fence::Pending(
                admission.completion(),
            ));
        assert_eq!(panel.status().state, AudioState::Stopping);
        drop(admission);
        assert_eq!(panel.status().state, AudioState::Stopped);
    }
    use blent_config::audio::Direction;
    use std::{cell::RefCell, rc::Rc};
    struct Backend(
        Rc<RefCell<Vec<AudioOptions>>>,
        RefCell<Option<blent_config::media_start::Acknowledger>>,
        Option<blent_config::retirement::Fence>,
    );
    impl AudioController for Backend {
        fn close(self: Box<Self>) -> blent_config::retirement::Fence {
            self.stop();
            self.2.unwrap_or(blent_config::retirement::Fence::Complete)
        }
        fn start(&self, options: AudioOptions) -> blent_config::camera::BackendResult {
            self.0.borrow_mut().push(options);
            let (start, acknowledger) = blent_config::media_start::Start::pending();
            *self.1.borrow_mut() = Some(acknowledger);
            Ok(start)
        }
        fn stop(&self) {
            self.0.borrow_mut().clear();
            self.1.borrow_mut().take();
        }
        fn status(&self) -> AudioStatus {
            AudioStatus::default()
        }
    }
    #[test]
    fn t2910_rejected_audio_start_reports_only_to_requesting_tablet() {
        let first = Identity::Adb("first".into());
        let second = Identity::Adb("second".into());
        for direction in [Direction::Microphone, Direction::Speakers] {
            let mut panel = Panel::new(direction);
            panel.create = || Err("audio unavailable".into());
            panel.start_for(&first, &AudioOptions::new(direction));
            assert_eq!(panel.error_for(&first), Some("audio unavailable"));
            assert_eq!(panel.error_for(&second), None);
        }
    }

    #[test]
    fn t718_audio_controls_preserve_passive_preferences_and_validate_start() {
        let starts = Rc::new(RefCell::new(Vec::new()));
        let mut panel = Panel {
            backend: Some(Box::new(Backend(starts.clone(), RefCell::new(None), None))),
            error: Some("fixture failure".into()),
            ..Panel::new(Direction::Microphone)
        };
        let mut options = AudioOptions::new(Direction::Microphone);
        let context = egui::Context::default();
        let _ = context.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| panel.show(ui, &mut options));
        });
        assert!(starts.borrow().is_empty());
        panel.start(options.clone()).unwrap();
        assert_eq!(starts.borrow()[0], options);
        options.profile.buffer_ms = 1;
        assert!(panel.start(options).is_err());
        drop(media::audio().unwrap());
    }
    #[test]
    fn t979_invalid_full_audio_targets_never_reach_even_a_permissive_backend() {
        let starts = Rc::new(RefCell::new(Vec::new()));
        for direction in [Direction::Microphone, Direction::Speakers] {
            let mut panel = Panel {
                backend: Some(Box::new(Backend(starts.clone(), RefCell::new(None), None))),
                ..Panel::new(direction)
            };
            for length in 0..=128 {
                if length == 64 {
                    continue;
                }
                let mut options = AudioOptions::new(direction);
                options.usb_peer = Some("a".repeat(length));
                assert!(
                    panel.start(options).is_err(),
                    "T979 malformed full USB target reached backend"
                );
            }
            let mut options = AudioOptions::new(direction);
            options.usb_peer = Some("ab".repeat(32));
            options.serial = Some("other-tablet".into());
            assert!(
                panel.start(options).is_err(),
                "T979 ambiguous serial/peer reached backend"
            );
        }
        assert!(starts.borrow().is_empty());
    }
    #[test]
    fn t979_unavailable_direction_and_factory_failure_never_create_or_retain_backend() {
        for direction in [Direction::Microphone, Direction::Speakers] {
            let mut panel = Panel::new(direction);
            panel.create = || panic!("T979 unavailable target reached native factory");
            panel.medium.transports = |_| Default::default();
            for usb in [false, true] {
                let mut options = AudioOptions::new(direction);
                options.usb_peer = usb.then(|| "ab".repeat(32));
                assert_eq!(
                    panel.start(options).unwrap_err(),
                    "Selected audio transport is unavailable on this backend."
                );
            }
            assert!(panel.backend.is_none());
        }
        let mut speakers = Panel::new(Direction::Speakers);
        speakers.create = || Err("T979 private constructor failed".into());
        assert_eq!(
            speakers
                .start(AudioOptions::new(Direction::Speakers))
                .unwrap_err(),
            "T979 private constructor failed"
        );
        assert!(speakers.backend.is_none());
        let mut options = AudioOptions::new(Direction::Microphone);
        options.usb_peer = Some("ab".repeat(32));
        let mut microphone = Panel::new(Direction::Microphone);
        microphone.medium.transports = |_| Default::default();
        assert_eq!(
            microphone.start(options).unwrap_err(),
            "Selected audio transport is unavailable on this backend."
        );
        assert!(media::audio_transports(Direction::Speakers).usb);
        assert!(media::audio_transports(Direction::Microphone).usb);
    }
    #[test]
    fn t979_exact_speaker_usb_and_microphone_adb_options_reach_only_selected_backend() {
        let starts = Rc::new(RefCell::new(Vec::new()));
        let mut panel = Panel {
            backend: Some(Box::new(Backend(starts.clone(), RefCell::new(None), None))),
            ..Panel::new(Direction::Speakers)
        };
        let mut speaker = AudioOptions::new(Direction::Speakers);
        speaker.usb_peer = Some("ab".repeat(32));
        speaker.profile.buffer_ms = 80;
        speaker.profile.background = true;
        speaker.profile.processing = Processing::Raw;
        panel.start(speaker.clone()).unwrap();
        let mut microphone = AudioOptions::new(Direction::Microphone);
        microphone.serial = Some("exact adb serial".into());
        assert!(panel.start(microphone.clone()).is_err());
        let another_tablet = AudioOptions {
            serial: microphone.serial.clone(),
            usb_peer: None,
            ..speaker.clone()
        };
        assert!(panel.start(another_tablet).is_err());
        let mut microphone_panel = Panel {
            backend: Some(Box::new(Backend(starts.clone(), RefCell::new(None), None))),
            ..Panel::new(Direction::Microphone)
        };
        microphone_panel.start(microphone.clone()).unwrap();
        let mut usb_microphone = AudioOptions::new(Direction::Microphone);
        usb_microphone.usb_peer = Some("cd".repeat(32));
        usb_microphone.profile.buffer_ms = 80;
        usb_microphone.profile.background = true;
        usb_microphone.profile.processing = Processing::Raw;
        assert!(microphone_panel.start(usb_microphone.clone()).is_err());
        let mut usb_panel = Panel {
            backend: Some(Box::new(Backend(starts.clone(), RefCell::new(None), None))),
            ..Panel::new(Direction::Microphone)
        };
        usb_panel.start(usb_microphone.clone()).unwrap();
        assert_eq!(*starts.borrow(), vec![speaker, microphone, usb_microphone]);
    }
    #[test]
    fn t979_bounded_profile_and_nonhex_target_inputs_never_reach_backend() {
        let starts = Rc::new(RefCell::new(Vec::new()));
        for direction in [Direction::Microphone, Direction::Speakers] {
            let mut panel = Panel {
                backend: Some(Box::new(Backend(starts.clone(), RefCell::new(None), None))),
                ..Panel::new(direction)
            };
            for buffer_ms in 0..=240 {
                if (20..=200).contains(&buffer_ms) && buffer_ms % 10 == 0 {
                    continue;
                }
                let mut options = AudioOptions::new(direction);
                options.profile.buffer_ms = buffer_ms;
                assert!(panel.start(options).is_err());
            }
        }
        let mut panel = Panel {
            backend: Some(Box::new(Backend(starts.clone(), RefCell::new(None), None))),
            ..Panel::new(Direction::Speakers)
        };
        for byte in 0..=255u8 {
            if byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte) {
                continue;
            }
            let mut value = vec![b'a'; 64];
            value[31] = byte;
            let mut options = AudioOptions::new(Direction::Speakers);
            options.usb_peer = Some(String::from_utf8_lossy(&value).into());
            assert!(panel.start(options).is_err());
        }
        assert!(starts.borrow().is_empty());
    }
    #[test]
    fn t979_unavailable_saved_audio_targets_remain_visible_and_rendering_stays_passive() {
        let ctx = egui::Context::default();
        for direction in [Direction::Microphone, Direction::Speakers] {
            let mut panel = Panel::new(direction);
            panel.medium.transports = |_| Default::default();
            for usb in [false, true] {
                let mut options = AudioOptions::new(direction);
                options.usb_peer = usb.then(|| "ab".repeat(32));
                let original = options.clone();
                let _ = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(900.0, 1800.0),
                        )),
                        ..Default::default()
                    },
                    |ctx| {
                        egui::CentralPanel::default().show(ctx, |ui| panel.show(ui, &mut options));
                    },
                );
                assert_eq!(options, original);
                assert!(panel.backend.is_none());
            }
        }
    }

    #[test]
    fn t1295_invalid_serials_never_reach_audio_backend() {
        for direction in [Direction::Microphone, Direction::Speakers] {
            let starts = Rc::new(RefCell::new(Vec::new()));
            let mut panel = Panel {
                backend: Some(Box::new(Backend(starts.clone(), RefCell::new(None), None))),
                ..Panel::new(direction)
            };
            panel.medium.transports = |_| Transports {
                adb: true,
                usb: true,
            };
            for serial in [
                String::new(),
                "bad\0serial".into(),
                "a".repeat(1025),
                "é".repeat(513),
            ] {
                let mut options = AudioOptions::new(direction);
                options.serial = Some(serial);
                assert!(panel.start(options).is_err());
                assert!(panel.target().is_none());
            }
            assert!(starts.borrow().is_empty());
            let mut options = AudioOptions::new(direction);
            options.serial = Some("é".repeat(512));
            panel.start(options).unwrap();
            assert_eq!(starts.borrow().len(), 1);
            panel.stop();
            assert!(panel.target().is_none());
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod completion_tests {
    use super::*;
    #[test]
    fn t1455_fast_audio_completion_does_not_stick_starting() {
        for direction in [Direction::Microphone, Direction::Speakers] {
            check_completion(direction);
        }
    }

    fn check_completion(direction: Direction) {
        let (done, completed) = std::sync::mpsc::channel();
        let controller = blent::audio_control::Controller::with_pool(
            blent::control_workers::WorkerPool::new(1).unwrap(),
            move |_, _, _| {
                done.send(()).unwrap();
                std::future::ready(Ok(()))
            },
        )
        .unwrap();
        let mut panel = Panel {
            backend: Some(Box::new(controller)),
            ..Panel::new(direction)
        };
        panel.start(AudioOptions::new(direction)).unwrap();
        completed.recv().unwrap();
        while panel.backend.as_ref().unwrap().status().state != AudioState::Stopped {
            std::thread::yield_now();
        }
        assert_eq!(
            panel.status().state,
            AudioState::Stopped,
            "T1455 missed terminal acknowledgement"
        );
        panel.stop();
        while panel.status().state == AudioState::Stopping {
            std::thread::yield_now();
        }
    }
}

#[cfg(test)]
mod close_tests {
    use super::*;

    #[test]
    fn t1669_audio_close_retains_pending_start_and_original_retirement() {
        let mut panel = Panel {
            pending: Some(AudioOptions::new(Direction::Microphone)),
            ..Panel::new(Direction::Microphone)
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
