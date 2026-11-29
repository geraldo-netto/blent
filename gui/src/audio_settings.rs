//! Audio preferences and explicit controls; native construction stays in factory().
use blent_config::audio::{
    AudioController, AudioOptions, AudioState, AudioStatus, Direction, Processing,
};
use eframe::egui;

pub(super) fn label(direction: Direction) -> &'static str {
    match direction {
        Direction::Microphone => "Microphone",
        Direction::Speakers => "Speakers",
    }
}

pub(super) struct Panel {
    owner: crate::media_owner::Owner,
    pending: Option<Pending>,
    pub(super) backend: Option<Box<dyn AudioController>>,
    error: Option<String>,
    create: fn() -> Result<Box<dyn AudioController>, String>,
    transports: fn(Direction) -> blent_config::connection::media::Transports,
}

struct Pending {
    direction: Direction,
    options: AudioOptions,
}
impl Default for Panel {
    fn default() -> Self {
        Self {
            owner: Default::default(),
            pending: None,
            backend: None,
            error: None,
            create: factory,
            transports: transport_capabilities,
        }
    }
}
impl Panel {
    pub(super) fn is_sharing(&mut self) -> bool {
        self.pending.is_some() || self.status().state.is_active()
    }

    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        options: &mut AudioOptions,
        direction: Direction,
    ) {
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
        self.buttons(ui, options, status.state, direction);
        super::settings_grid(
            ui,
            if microphone {
                "audio-microphone"
            } else {
                "audio-speakers"
            },
            |ui| {
                preferences(ui, options);
                connection(ui, options, (self.transports)(direction));
            },
        );
        ui.label("Start applies these settings. Save saves preferences; it never starts audio or restarts display sharing.");
        ui.label(if microphone { "Open Blent on the tablet for microphone permission and background consent. Raw mode may include acoustic echo." }
            else { "Open Blent on the tablet for speaker controls and background consent. Other apps may pause playback through audio focus." });
    }

    fn status(&mut self) -> AudioStatus {
        self.resume();
        let mut status = AudioStatus::default();
        let backend = &self.backend;
        match self.owner.activity(|| {
            status = backend
                .as_ref()
                .map_or_else(AudioStatus::default, |b| b.status());
            activity(status.state)
        }) {
            blent_config::workspace::Activity::Starting => {
                status.state = AudioState::Starting;
                status.detail = "Starting audio…".into();
            }
            blent_config::workspace::Activity::Stopping => {
                status.state = AudioState::Stopping;
                status.detail = "Stopping · waiting for native cleanup".into();
            }
            _ => {}
        }
        status
    }
    fn buttons(
        &mut self,
        ui: &mut egui::Ui,
        options: &AudioOptions,
        state: AudioState,
        direction: Direction,
    ) {
        let active = state.is_active();
        let label = if direction == Direction::Microphone {
            "microphone"
        } else {
            "speakers"
        };
        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    !active && (self.transports)(direction).available(),
                    egui::Button::new(format!("Start {label}")),
                )
                .clicked()
            {
                self.error = self.start(options.clone(), direction).err();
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
        if !(self.transports)(direction).available() {
            ui.label("Audio backend unavailable on this operating system.");
        }
    }
    fn validate_start(
        &self,
        options: &AudioOptions,
        direction: Direction,
    ) -> Result<Option<blent_config::tablets::Identity>, String> {
        if self.pending.is_some() {
            return Err("A replacement start is already waiting for cleanup.".into());
        }
        options.validate_for(direction).map_err(|e| e.to_string())?;
        let target = options.target().map_err(|e| e.to_string())?;
        if !(self.transports)(direction).supports(&target) {
            return Err("Selected audio transport is unavailable on this backend.".into());
        }
        Ok(crate::media_owner::identity(target))
    }

    fn start(&mut self, options: AudioOptions, direction: Direction) -> Result<(), String> {
        let target = self.validate_start(&options, direction)?;
        let backend = &self.backend;
        if self
            .owner
            .needs_release(&target, || observed_activity(backend))
        {
            self.stop();
            self.pending = Some(Pending { options, direction });
            return Ok(());
        }
        self.owner.prepare(&target)?;
        if self.backend.is_none() {
            self.backend = Some((self.create)()?);
        }
        let start = self
            .backend
            .as_ref()
            .unwrap()
            .start(options)
            .map_err(|e| format!("{e:#}"))?;
        self.owner.admit(target, start);
        Ok(())
    }

    pub(super) fn stop(&mut self) {
        self.pending = None;
        if let Some(backend) = self.backend.take() {
            self.owner.release(backend.close());
        }
    }

    fn resume(&mut self) {
        if let Some(pending) = self.owner.take_ready(&mut self.pending) {
            self.error = self.start(pending.options, pending.direction).err();
        }
    }

    pub(super) fn maintain_start(&mut self, context: &egui::Context) {
        self.resume();
        if self.pending.is_some() {
            context.request_repaint_after(std::time::Duration::from_millis(50));
        }
    }

    pub(super) fn start_for(
        &mut self,
        selected: &blent_config::tablets::Identity,
        options: &AudioOptions,
        direction: Direction,
    ) {
        let mut options = options.clone();
        crate::resource_workspace::set_target(selected, &mut options.serial, &mut options.usb_peer);
        self.error = self.start(options, direction).err();
    }

    pub(super) fn view(
        &mut self,
        selected: &blent_config::tablets::Identity,
        direction: Direction,
    ) -> blent_config::workspace::ResourceView {
        use blent_config::workspace::{project, Activity, Observation};
        let backend = &self.backend;
        let activity = self.owner.activity(|| observed_activity(backend));
        let owner =
            (self.backend.is_some() || activity == Activity::Stopping).then_some(Observation {
                target: self.owner.target(),
                activity,
            });
        project(
            selected,
            crate::resource_workspace::supports((self.transports)(direction), selected),
            owner,
        )
    }

    pub(super) fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }
    pub(super) fn target(&self) -> Option<&blent_config::tablets::Identity> {
        self.owner.target()
    }
}

fn observed_activity(
    backend: &Option<Box<dyn AudioController>>,
) -> blent_config::workspace::Activity {
    activity(
        backend
            .as_ref()
            .map_or(AudioState::Stopped, |b| b.status().state),
    )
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
fn transport_capabilities(direction: Direction) -> blent_config::connection::media::Transports {
    #[cfg(target_os = "linux")]
    return blent::audio::transport_capabilities(direction);
    #[cfg(not(target_os = "linux"))]
    {
        let _ = direction;
        blent_config::connection::media::Transports::default()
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

fn factory() -> Result<Box<dyn AudioController>, String> {
    #[cfg(target_os = "linux")]
    return blent::audio_control::Controller::new(blent::audio::run)
        .map(|c| Box::new(c) as Box<dyn AudioController>)
        .map_err(|e| e.to_string());
    #[cfg(not(target_os = "linux"))]
    Err("Audio backend unavailable".into())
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
    ui.label("Application buffering");
    ui.add(egui::Slider::new(&mut options.profile.buffer_ms, 20..=200).step_by(10.0).suffix(" ms"))
        .on_hover_text("Lower means less lag; higher tolerates more jitter. Native device buffers add their own delay.");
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
                        Panel::default().buttons(
                            ui,
                            &AudioOptions::new(direction),
                            state,
                            direction,
                        );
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
        let mut panel = Panel::default();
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
    fn t718_audio_controls_preserve_passive_preferences_and_validate_start() {
        let starts = Rc::new(RefCell::new(Vec::new()));
        let mut panel = Panel {
            backend: Some(Box::new(Backend(starts.clone(), RefCell::new(None), None))),
            error: Some("fixture failure".into()),
            ..Default::default()
        };
        let mut options = AudioOptions::new(Direction::Microphone);
        let context = egui::Context::default();
        let _ = context.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                panel.show(ui, &mut options, Direction::Microphone)
            });
        });
        assert!(starts.borrow().is_empty());
        panel.start(options.clone(), Direction::Microphone).unwrap();
        assert_eq!(starts.borrow()[0], options);
        options.profile.buffer_ms = 1;
        assert!(panel.start(options, Direction::Microphone).is_err());
        drop(factory().unwrap());
    }
    #[test]
    fn t979_invalid_full_audio_targets_never_reach_even_a_permissive_backend() {
        let starts = Rc::new(RefCell::new(Vec::new()));
        let mut panel = Panel {
            backend: Some(Box::new(Backend(starts.clone(), RefCell::new(None), None))),
            ..Default::default()
        };
        for direction in [Direction::Microphone, Direction::Speakers] {
            for length in 0..=128 {
                if length == 64 {
                    continue;
                }
                let mut options = AudioOptions::new(direction);
                options.usb_peer = Some("a".repeat(length));
                assert!(
                    panel.start(options, direction).is_err(),
                    "T979 malformed full USB target reached backend"
                );
            }
            let mut options = AudioOptions::new(direction);
            options.usb_peer = Some("ab".repeat(32));
            options.serial = Some("other-tablet".into());
            assert!(
                panel.start(options, direction).is_err(),
                "T979 ambiguous serial/peer reached backend"
            );
        }
        assert!(starts.borrow().is_empty());
    }
    #[test]
    fn t979_unavailable_direction_and_factory_failure_never_create_or_retain_backend() {
        let mut panel = Panel {
            create: || panic!("T979 unavailable target reached native factory"),
            transports: |_| Default::default(),
            ..Default::default()
        };
        for direction in [Direction::Microphone, Direction::Speakers] {
            for usb in [false, true] {
                let mut options = AudioOptions::new(direction);
                options.usb_peer = usb.then(|| "ab".repeat(32));
                assert_eq!(
                    panel.start(options, direction).unwrap_err(),
                    "Selected audio transport is unavailable on this backend."
                );
            }
        }
        assert!(panel.backend.is_none());
        panel.transports = transport_capabilities;
        panel.create = || Err("T979 private constructor failed".into());
        assert_eq!(
            panel
                .start(AudioOptions::new(Direction::Speakers), Direction::Speakers)
                .unwrap_err(),
            "T979 private constructor failed"
        );
        assert!(panel.backend.is_none());
        let mut microphone = AudioOptions::new(Direction::Microphone);
        microphone.usb_peer = Some("ab".repeat(32));
        panel.transports = |_| Default::default();
        assert_eq!(
            panel.start(microphone, Direction::Microphone).unwrap_err(),
            "Selected audio transport is unavailable on this backend."
        );
        assert!(transport_capabilities(Direction::Speakers).usb);
        assert!(transport_capabilities(Direction::Microphone).usb);
    }
    #[test]
    fn t979_exact_speaker_usb_and_microphone_adb_options_reach_only_selected_backend() {
        let starts = Rc::new(RefCell::new(Vec::new()));
        let mut panel = Panel {
            backend: Some(Box::new(Backend(starts.clone(), RefCell::new(None), None))),
            ..Default::default()
        };
        let mut speaker = AudioOptions::new(Direction::Speakers);
        speaker.usb_peer = Some("ab".repeat(32));
        speaker.profile.buffer_ms = 80;
        speaker.profile.background = true;
        speaker.profile.processing = Processing::Raw;
        panel.start(speaker.clone(), Direction::Speakers).unwrap();
        let mut microphone = AudioOptions::new(Direction::Microphone);
        microphone.serial = Some("exact adb serial".into());
        assert!(panel
            .start(microphone.clone(), Direction::Microphone)
            .is_err());
        let mut microphone_panel = Panel {
            backend: Some(Box::new(Backend(starts.clone(), RefCell::new(None), None))),
            ..Default::default()
        };
        microphone_panel
            .start(microphone.clone(), Direction::Microphone)
            .unwrap();
        let mut usb_microphone = AudioOptions::new(Direction::Microphone);
        usb_microphone.usb_peer = Some("cd".repeat(32));
        usb_microphone.profile.buffer_ms = 80;
        usb_microphone.profile.background = true;
        usb_microphone.profile.processing = Processing::Raw;
        assert!(microphone_panel
            .start(usb_microphone.clone(), Direction::Microphone)
            .is_err());
        let mut usb_panel = Panel {
            backend: Some(Box::new(Backend(starts.clone(), RefCell::new(None), None))),
            ..Default::default()
        };
        usb_panel
            .start(usb_microphone.clone(), Direction::Microphone)
            .unwrap();
        assert_eq!(*starts.borrow(), vec![speaker, microphone, usb_microphone]);
    }
    #[test]
    fn t979_bounded_profile_and_nonhex_target_inputs_never_reach_backend() {
        let starts = Rc::new(RefCell::new(Vec::new()));
        let mut panel = Panel {
            backend: Some(Box::new(Backend(starts.clone(), RefCell::new(None), None))),
            ..Default::default()
        };
        for direction in [Direction::Microphone, Direction::Speakers] {
            for buffer_ms in 0..=240 {
                if (20..=200).contains(&buffer_ms) && buffer_ms % 10 == 0 {
                    continue;
                }
                let mut options = AudioOptions::new(direction);
                options.profile.buffer_ms = buffer_ms;
                assert!(panel.start(options, direction).is_err());
            }
        }
        for byte in 0..=255u8 {
            if byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte) {
                continue;
            }
            let mut value = vec![b'a'; 64];
            value[31] = byte;
            let mut options = AudioOptions::new(Direction::Speakers);
            options.usb_peer = Some(String::from_utf8_lossy(&value).into());
            assert!(panel.start(options, Direction::Speakers).is_err());
        }
        assert!(starts.borrow().is_empty());
    }
    #[test]
    fn t979_unavailable_saved_audio_targets_remain_visible_and_rendering_stays_passive() {
        let mut panel = Panel {
            transports: |_| Default::default(),
            ..Default::default()
        };
        let ctx = egui::Context::default();
        for direction in [Direction::Microphone, Direction::Speakers] {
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
                        egui::CentralPanel::default()
                            .show(ctx, |ui| panel.show(ui, &mut options, direction));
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
                transports: |_| blent_config::connection::media::Transports {
                    adb: true,
                    usb: true,
                },
                ..Default::default()
            };
            for serial in [
                String::new(),
                "bad\0serial".into(),
                "a".repeat(1025),
                "é".repeat(513),
            ] {
                let mut options = AudioOptions::new(direction);
                options.serial = Some(serial);
                assert!(panel.start(options, direction).is_err());
                assert!(panel.target().is_none());
            }
            assert!(starts.borrow().is_empty());
            let mut options = AudioOptions::new(direction);
            options.serial = Some("é".repeat(512));
            panel.start(options, direction).unwrap();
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
            ..Default::default()
        };
        for direction in [Direction::Microphone, Direction::Speakers] {
            panel
                .start(AudioOptions::new(direction), direction)
                .unwrap();
            completed.recv().unwrap();
            while panel.backend.as_ref().unwrap().status().state != AudioState::Stopped {
                std::thread::yield_now();
            }
            assert_eq!(
                panel.status().state,
                AudioState::Stopped,
                "T1455 missed terminal acknowledgement"
            );
        }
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
            pending: Some(Pending {
                direction: Direction::Microphone,
                options: AudioOptions::new(Direction::Microphone),
            }),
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
