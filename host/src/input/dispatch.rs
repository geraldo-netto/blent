//! Dispatch input and control events under the current controller lease.
use super::{
    backend::{self, InputSink, PenSample},
    direct,
    feedback::Feedback,
    ownership::{apply_if_current, Controllers},
    settings::SettingsSink,
    InputEvent,
};
use anyhow::Result;
use tracing::warn;

pub(super) struct ControllerDispatch<'a> {
    pub(super) controllers: &'a Controllers,
    pub(super) controller: u64,
    pub(super) settings: &'a dyn SettingsSink,
    pub(super) feedback: &'a Feedback,
    pub(super) pen_enabled: bool,
    pub(super) attachment: Option<&'a crate::attachment::Lease>,
}
impl ControllerDispatch<'_> {
    pub(super) fn text(&self, text: &str) -> Dispatch {
        apply_if_current(self.attachment, || {
            dispatch_controller_text(
                text,
                self.controllers,
                self.controller,
                self.settings,
                self.feedback,
                self.pen_enabled,
            )
        })
        .unwrap_or(Dispatch::Immediate(false))
    }
}

pub(super) fn dispatch_controller_text(
    text: &str,
    controllers: &Controllers,
    lease: u64,
    settings: &dyn SettingsSink,
    feedback: &Feedback,
    pen_enabled: bool,
) -> Dispatch {
    match serde_json::from_str::<InputEvent>(text) {
        Ok(event) => {
            let generation = controllers.generation.borrow();
            if *generation != lease {
                return Dispatch::Immediate(false);
            }
            return dispatch_event(event, &controllers.devices, settings, feedback, pen_enabled);
        }
        Err(e) => controllers.invalid.report(&e, text),
    }
    Dispatch::Immediate(true)
}

pub(super) enum Dispatch {
    Immediate(bool),
    Direct {
        completion: Result<backend::DirectReply>,
        status_requested: bool,
    },
}
impl Dispatch {
    pub(super) fn status_requested(&self) -> bool {
        matches!(
            self,
            Self::Direct {
                status_requested: true,
                ..
            }
        )
    }

    pub(super) async fn finish(self) -> bool {
        let result = match self {
            Self::Immediate(accepted) => return accepted,
            Self::Direct {
                completion: Ok(reply),
                ..
            } => reply.await,
            Self::Direct {
                completion: Err(error),
                ..
            } => Err(error),
        };
        if let Err(error) = result {
            warn!("Direct input rejected: {error}");
            return false;
        }
        true
    }
}

pub(super) fn dispatch_event(
    event: InputEvent,
    devices: &dyn InputSink,
    settings: &dyn SettingsSink,
    feedback: &Feedback,
    pen_enabled: bool,
) -> Dispatch {
    match event {
        InputEvent::Touch {
            x, y, action, slot, ..
        } if devices.uses_direct_input() => {
            feedback.interactions.record();
            Dispatch::Direct {
                completion: direct::touch_command(x, y, action, slot)
                    .and_then(|command| devices.direct(command)),
                status_requested: false,
            }
        }
        InputEvent::Direct { command } => {
            feedback.interactions.record();
            let status_requested = matches!(
                command,
                direct::Command::Negotiate { .. } | direct::Command::Select { .. }
            );
            Dispatch::Direct {
                completion: devices.direct(command),
                status_requested,
            }
        }
        InputEvent::Pen { .. } if devices.uses_direct_input() => Dispatch::Immediate(false),
        event => {
            handle_event(event, devices, settings, feedback, pen_enabled);
            Dispatch::Immediate(true)
        }
    }
}

pub(super) fn handle_event(
    event: InputEvent,
    uinput: &dyn InputSink,
    settings: &dyn SettingsSink,
    feedback: &Feedback,
    pen_enabled: bool,
) {
    match event {
        InputEvent::Touch {
            x,
            y,
            pressure,
            action,
            slot,
        } => {
            feedback.interactions.record();
            uinput.touch((x, y, pressure), action, slot);
        }
        InputEvent::Pen {
            x,
            y,
            pressure,
            tilt_x,
            tilt_y,
            eraser,
            button,
            action,
        } => {
            feedback.interactions.record();
            uinput.pen(
                PenSample {
                    position: (x, y, pressure),
                    tilt: (tilt_x, tilt_y),
                    eraser,
                    action,
                    button,
                },
                pen_enabled,
            );
        }
        InputEvent::Resolution {
            width,
            height,
            width_mm,
            height_mm,
        } => {
            settings.resolution((width, height), (width_mm, height_mm));
        }
        InputEvent::Decoders { capabilities } => settings.decoders(capabilities),
        InputEvent::Rendered {
            seq,
            decode_us,
            decoder,
        } => feedback
            .rendered
            .on_rendered_from(seq, decode_us, decoder.as_deref()),
        InputEvent::Config {
            bitrate,
            fps,
            encoder,
        } => {
            settings.configure(bitrate, fps, encoder);
        }
        // Already consumed by handle_connection; a second one is harmless.
        InputEvent::Auth { .. } | InputEvent::Direct { .. } => {}
        InputEvent::Mode { pen_only } => settings.mode(pen_only),
    }
}
