//! Run the authenticated controller until its socket, generation or attachment retires.
use super::{
    activity,
    dispatch::ControllerDispatch,
    feedback::Feedback,
    inbox,
    ownership::{claim_controller, Controllers},
    settings::SessionSettings,
    socket::{self, send_controller_message, InputSocket, PendingInput},
    wire, InputConfig,
};
use crate::media::EncoderSettings;
use anyhow::Result;
use std::sync::Arc;
use tokio::sync::watch;
use tokio_tungstenite::tungstenite::Message;

struct ControlChannels {
    settings: Option<watch::Sender<EncoderSettings>>,
    mode: watch::Sender<bool>,
    fixed_mode: Option<bool>,
    activity: Option<watch::Receiver<blent_config::host_activity::Publication>>,
}

pub(super) async fn handle_connection(
    incoming: PendingInput,
    config: InputConfig,
    settings_tx: Option<watch::Sender<EncoderSettings>>,
    mode_tx: watch::Sender<bool>,
    feedback: Feedback,
    controllers: Arc<Controllers>,
    relaunch: Arc<tokio::sync::Notify>,
) -> Result<()> {
    let Some((ws_sender, ws_receiver)) = socket::accept(
        incoming.stream,
        incoming.deadline,
        incoming.attachment.as_ref(),
        config.token.as_deref(),
        &relaunch,
    )
    .await?
    else {
        return Ok(());
    };

    let channels = ControlChannels {
        settings: settings_tx,
        mode: mode_tx,
        fixed_mode: incoming.fixed_mode,
        activity: incoming.activity,
    };
    let attachment = incoming.attachment;
    let mut retirement = attachment
        .as_ref()
        .map(crate::attachment::Lease::retirement);
    let controller = serve_controller(
        ws_sender,
        ws_receiver,
        config,
        channels,
        attachment.as_ref(),
        feedback,
        controllers,
    );
    match retirement.as_mut() {
        Some(lease) => {
            // The lease also wraps each dispatch below; cancellation alone
            // would leave a race between readiness and a final old message.
            tokio::select! {
                biased;
                _ = lease.retired() => Ok(()),
                result = controller => result,
            }
        }
        None => controller.await,
    }
}

async fn serve_controller(
    ws_sender: futures_util::stream::SplitSink<InputSocket, Message>,
    ws_receiver: futures_util::stream::SplitStream<InputSocket>,
    config: InputConfig,
    channels: ControlChannels,
    attachment: Option<&crate::attachment::Lease>,
    feedback: Feedback,
    controllers: Arc<Controllers>,
) -> Result<()> {
    let ControlChannels {
        settings: settings_tx,
        mode: mode_tx,
        fixed_mode,
        activity,
    } = channels;
    let settings =
        SessionSettings::new(&settings_tx, &mode_tx, config.devices).with_fixed_mode(fixed_mode);
    let mode = mode_tx.subscribe();
    let mut ownership = controllers.generation.subscribe();
    let Some(lease) = claim_controller(&controllers, attachment, &settings) else {
        return Ok(());
    };
    if *ownership.borrow_and_update() != lease.id {
        return Ok(());
    }
    // The claim's capability reset is already reflected in the greeting.
    let mut stream = ControllerStream {
        sender: ws_sender,
        inbox: inbox::Inbox::new(ws_receiver),
        ownership,
        settings: settings_tx.as_ref().map(watch::Sender::subscribe),
        mode,
        activity: activity::Observer::new(activity).with_manual(attachment),
        tablet_resolution: attachment.and_then(|route| {
            route.tablet_resolution_controller(lease.id, || {
                *controllers.generation.borrow() == lease.id
            })
        }),
    };
    let dispatch = ControllerDispatch {
        controllers: &controllers,
        controller: lease.id,
        settings: &settings,
        feedback: &feedback,
        pen_enabled: config.devices.pen,
        attachment,
    };
    stream
        .run(&config, &settings_tx, &dispatch, &settings)
        .await
}

struct ControllerStream {
    sender: futures_util::stream::SplitSink<InputSocket, Message>,
    inbox: inbox::Inbox,
    ownership: watch::Receiver<u64>,
    settings: Option<watch::Receiver<EncoderSettings>>,
    mode: watch::Receiver<bool>,
    activity: activity::Observer,
    tablet_resolution: Option<crate::attachment::TabletResolutionController>,
}

enum ControllerWake {
    Stop,
    Incoming(inbox::Incoming),
    Activity,
    Refresh,
    SettingsClosed,
    TabletResolution(blent_config::tablet_resolution::Request),
}

impl ControllerStream {
    async fn run(
        &mut self,
        config: &InputConfig,
        settings_tx: &Option<watch::Sender<EncoderSettings>>,
        dispatch: &ControllerDispatch<'_>,
        settings: &SessionSettings<'_>,
    ) -> Result<()> {
        // Arm before the greeting snapshot, retaining the notice across writes.
        let mut notice = self.activity.changed();
        if !self.greet(config, settings_tx, dispatch).await? {
            return Ok(());
        }
        while self.publish_activity(dispatch).await? {
            let wake = self.next_wake(&mut notice).await;
            if !self
                .dispatch_wake(wake, &mut notice, config, settings_tx, dispatch, settings)
                .await?
            {
                break;
            }
        }
        Ok(())
    }

    async fn greet(
        &mut self,
        config: &InputConfig,
        settings: &Option<watch::Sender<EncoderSettings>>,
        dispatch: &ControllerDispatch<'_>,
    ) -> Result<bool> {
        let mut response = controller_response(
            config,
            "connected",
            *self.mode.borrow_and_update(),
            settings,
            dispatch.controllers,
        );
        response.transport = dispatch
            .attachment
            .and_then(crate::attachment::Lease::transport);
        response.display_activity = self.observe_activity(dispatch)?;
        self.send_response(response).await
    }

    async fn send_response(&mut self, response: wire::InputResponse) -> Result<bool> {
        let msg = Message::Text(serde_json::to_string(&response)?.into());
        send_controller_message(&mut self.sender, msg, &mut self.ownership).await
    }

    fn observe_activity(
        &mut self,
        dispatch: &ControllerDispatch<'_>,
    ) -> Result<Option<blent_config::display_activity::Signal>> {
        let signal = self.activity.update()?;
        if self.activity.take_input_release() {
            dispatch.release_input();
        }
        Ok(signal)
    }

    async fn publish_activity(&mut self, dispatch: &ControllerDispatch<'_>) -> Result<bool> {
        match self.observe_activity(dispatch)? {
            Some(signal) => {
                send_controller_message(
                    &mut self.sender,
                    activity::message(signal)?,
                    &mut self.ownership,
                )
                .await
            }
            None => Ok(true),
        }
    }

    async fn next_wake(&mut self, notice: &mut crate::activity_view::Change) -> ControllerWake {
        tokio::select! {
            biased;
            _ = self.ownership.changed() => ControllerWake::Stop,
            request = tablet_resolution_change(self.tablet_resolution.as_mut()) => {
                request.map_or(ControllerWake::Stop, ControllerWake::TabletResolution)
            },
            incoming = self.inbox.next() => incoming.map_or(ControllerWake::Stop, ControllerWake::Incoming),
            _ = notice => ControllerWake::Activity,
            result = settings_change(self.settings.as_mut()) => if result.is_ok() { ControllerWake::Refresh } else { ControllerWake::SettingsClosed },
            result = self.mode.changed() => if result.is_ok() { ControllerWake::Refresh } else { ControllerWake::Stop },
        }
    }

    async fn dispatch_wake(
        &mut self,
        wake: ControllerWake,
        notice: &mut crate::activity_view::Change,
        config: &InputConfig,
        settings_tx: &Option<watch::Sender<EncoderSettings>>,
        dispatch: &ControllerDispatch<'_>,
        settings: &SessionSettings<'_>,
    ) -> Result<bool> {
        match wake {
            ControllerWake::Incoming(msg) => {
                handle_controller_message(
                    msg,
                    dispatch,
                    settings,
                    &mut self.sender,
                    &mut self.ownership,
                    &mut self.inbox,
                )
                .await
            }
            ControllerWake::Refresh => {
                let response = controller_response(
                    config,
                    "mode",
                    *self.mode.borrow(),
                    settings_tx,
                    dispatch.controllers,
                );
                // Serialization errors propagate, socket closure ends the session.
                let message = Message::Text(serde_json::to_string(&response)?.into());
                Ok(
                    send_controller_message(&mut self.sender, message, &mut self.ownership)
                        .await
                        .unwrap_or(false),
                )
            }
            ControllerWake::Stop => Ok(false),
            ControllerWake::TabletResolution(request) => {
                self.send_tablet_resolution(request, dispatch).await
            }
            ControllerWake::Activity => {
                *notice = self.activity.changed();
                Ok(true)
            }
            ControllerWake::SettingsClosed => {
                self.settings = None;
                Ok(true)
            }
        }
    }

    async fn send_tablet_resolution(
        &mut self,
        request: blent_config::tablet_resolution::Request,
        dispatch: &ControllerDispatch<'_>,
    ) -> Result<bool> {
        let Some(route) = dispatch.attachment else {
            return Ok(false);
        };
        let wire = serde_json::json!({
            "status": "tablet_resolution_request",
            "id": request.id,
            "revision": request.revision,
            "resolution": request.resolution,
        });
        let send = send_controller_message(
            &mut self.sender,
            Message::Text(wire.to_string().into()),
            &mut self.ownership,
        );
        let mut send = std::pin::pin!(send);
        let outcome = std::future::poll_fn(|cx| {
            let mut result = std::task::Poll::Ready(Ok(false));
            route.apply(|| {
                result = std::future::Future::poll(send.as_mut(), cx);
            });
            result
        });
        tokio::time::timeout(std::time::Duration::from_secs(2), outcome)
            .await
            .unwrap_or(Ok(false))
    }
}

async fn tablet_resolution_change(
    controller: Option<&mut crate::attachment::TabletResolutionController>,
) -> Option<blent_config::tablet_resolution::Request> {
    match controller {
        Some(controller) => controller.next().await,
        None => std::future::pending().await,
    }
}

async fn settings_change(
    receiver: Option<&mut watch::Receiver<EncoderSettings>>,
) -> std::result::Result<(), watch::error::RecvError> {
    match receiver {
        Some(rx) => rx.changed().await,
        None => std::future::pending().await,
    }
}

fn controller_response(
    config: &InputConfig,
    status: &str,
    pen_only: bool,
    settings: &Option<watch::Sender<EncoderSettings>>,
    controllers: &Controllers,
) -> wire::InputResponse {
    let mut response = config.response(status, pen_only, settings);
    response.direct_input = controllers.devices.direct_status();
    response
}

async fn handle_controller_message(
    message: std::result::Result<Message, tokio_tungstenite::tungstenite::Error>,
    dispatch: &ControllerDispatch<'_>,
    settings: &SessionSettings<'_>,
    sender: &mut futures_util::stream::SplitSink<InputSocket, Message>,
    ownership: &mut watch::Receiver<u64>,
    inbox: &mut inbox::Inbox,
) -> Result<bool> {
    match message {
        Ok(Message::Text(text)) => {
            let command = dispatch.text(&text);
            let reply_needed = command.status_requested();
            let accepted = inbox.complete(command, ownership).await;
            if !accepted {
                return Ok(false);
            }
            if reply_needed {
                let reply = serde_json::json!({"status":"input", "direct_input":dispatch.controllers.devices.direct_status()});
                return send_controller_message(
                    sender,
                    Message::Text(reply.to_string().into()),
                    ownership,
                )
                .await;
            }
            send_settings_rejection(settings, sender, ownership).await
        }
        Ok(Message::Close(_)) | Err(_) => Ok(false),
        Ok(Message::Ping(data)) => {
            Ok(
                send_controller_message(sender, Message::Pong(data), ownership)
                    .await
                    .unwrap_or(false),
            )
        }
        _ => Ok(true),
    }
}

async fn send_settings_rejection(
    settings: &SessionSettings<'_>,
    sender: &mut futures_util::stream::SplitSink<InputSocket, Message>,
    ownership: &mut watch::Receiver<u64>,
) -> Result<bool> {
    match settings.rejection_reply() {
        Some(reply) => {
            send_controller_message(sender, Message::Text(reply.into()), ownership).await
        }
        None => Ok(true),
    }
}
