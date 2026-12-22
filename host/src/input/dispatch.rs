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
impl<'a> ControllerDispatch<'a> {
    pub(super) fn release_input(&self) {
        apply_if_current(self.attachment, || {
            let generation = self.controllers.generation.borrow();
            if *generation == self.controller {
                self.controllers.devices.release_all();
            }
        });
    }

    pub(super) fn text(&self, text: &str) -> Dispatch<'a> {
        apply_if_current(self.attachment, || {
            dispatch_controller_text(
                text,
                self.controllers,
                self.controller,
                self.settings,
                self.feedback,
                self.pen_enabled,
                self.attachment,
            )
        })
        .unwrap_or(Dispatch::Immediate(false))
    }
}

pub(super) fn dispatch_controller_text<'a>(
    text: &str,
    controllers: &'a Controllers,
    lease: u64,
    settings: &'a dyn SettingsSink,
    feedback: &Feedback,
    pen_enabled: bool,
    attachment: Option<&'a crate::attachment::Lease>,
) -> Dispatch<'a> {
    match serde_json::from_str::<InputEvent>(text) {
        Ok(event) => {
            let generation = controllers.generation.borrow();
            if *generation != lease {
                return Dispatch::Immediate(false);
            }
            match event {
                InputEvent::Resolution {
                    width,
                    height,
                    width_mm,
                    height_mm,
                } => Dispatch::Resolution {
                    controllers,
                    lease,
                    attachment,
                    settings,
                    pixels: (width, height),
                    millimetres: (width_mm, height_mm),
                },
                InputEvent::TabletResolutionState(report) => {
                    if let Some(attachment) = attachment {
                        attachment.tablet_resolution_report(lease, report);
                    }
                    Dispatch::Immediate(true)
                }
                InputEvent::Touch { .. } | InputEvent::Pen { .. } | InputEvent::Direct { .. }
                    if attachment.is_some_and(crate::attachment::Lease::manual_paused) =>
                {
                    Dispatch::Immediate(true)
                }
                event => {
                    dispatch_event(event, &controllers.devices, settings, feedback, pen_enabled)
                }
            }
        }
        Err(e) => {
            controllers.invalid.report(&e, text);
            Dispatch::Immediate(true)
        }
    }
}

pub(super) enum Dispatch<'a> {
    Resolution {
        controllers: &'a Controllers,
        lease: u64,
        attachment: Option<&'a crate::attachment::Lease>,
        settings: &'a dyn SettingsSink,
        pixels: (u32, u32),
        millimetres: (u32, u32),
    },
    Immediate(bool),
    Direct {
        completion: Result<backend::DirectReply>,
        status_requested: bool,
    },
}
impl Dispatch<'_> {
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
            Self::Resolution {
                controllers,
                lease,
                attachment,
                settings,
                pixels,
                millimetres,
            } => {
                let Ok(policy) = settings.resolution_policy().await else {
                    warn!("Resolution preference unavailable");
                    return false;
                };
                return apply_if_current(attachment, || {
                    let generation = controllers.generation.borrow();
                    if *generation != lease {
                        return false;
                    }
                    settings.resolution(pixels, millimetres, policy.auto_resolution);
                    true
                })
                .unwrap_or(false);
            }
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
) -> Dispatch<'static> {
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
        // Consumed by authentication or the deferred dispatch paths.
        InputEvent::Auth { .. }
        | InputEvent::Direct { .. }
        | InputEvent::Resolution { .. }
        | InputEvent::TabletResolutionState(_) => {}
        InputEvent::Mode { pen_only } => settings.mode(pen_only),
    }
}
