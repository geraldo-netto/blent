//! Adapter contract tests run without /dev/uinput or desktop services (T370).
use super::*;
use std::sync::Mutex;

#[derive(Default)]
struct Recorder(Mutex<Vec<String>>);
impl Recorder {
    fn record(&self, value: String) {
        self.0.lock().unwrap().push(value);
    }
}
impl InputSink for Recorder {
    fn release_all(&self) {
        self.record("release".into());
    }
    fn touch(&self, position: (f64, f64, f64), action: u8, slot: u8) {
        self.record(format!("touch {position:?} {action} {slot}"));
    }
    fn pen(&self, sample: PenSample, enabled: bool) {
        self.record(format!(
            "pen {:?} {} {enabled}",
            sample.position, sample.action
        ));
    }
}
impl SettingsSink for Recorder {
    fn decoders(&self, _: crate::media::DecoderCapabilities) {}
    fn resolution_policy(&self) -> crate::persistence_port::Reply<'_> {
        Box::pin(async {
            tokio::task::yield_now().await;
            Ok(Default::default())
        })
    }
    fn resolution(&self, pixels: (u32, u32), millimetres: (u32, u32), _: bool) {
        self.record(format!("resolution {pixels:?} {millimetres:?}"));
    }
    fn configure(&self, bitrate: Option<u32>, fps: Option<u32>, encoder: Option<String>) {
        self.record(format!("config {bitrate:?} {fps:?} {encoder:?}"));
    }
    fn mode(&self, pen_only: bool) {
        self.record(format!("mode {pen_only}"));
    }
}

#[test]
fn t484_old_decoder_receipt_cannot_acknowledge_new_encoder_packets() {
    let choice: blent_config::negotiation::DecoderChoice = serde_json::from_str(
        r#"{"name":"vendor.avc","stream":{"codec":"h264","profile":"baseline","level":41,"depth":8},"low_latency":false,"operating_rate":120}"#).unwrap();
    let tracker = crate::input::feedback::Feedback::default();
    let encoder = tracker.rendered.encoder_started_with_decoder(
        "libx264",
        (640, 480, 60, 20000, 18),
        Some(choice),
    );
    tracker.rendered.on_encoded_for(1, &encoder);
    let event = serde_json::from_str(
        r#"{"type":"rendered","seq":1,"decode_us":100,"decoder":"retired-decoder"}"#,
    )
    .unwrap();
    let sink = Recorder::default();
    handle_event(event, &sink, &sink, &tracker, true);
    assert_eq!(
        encoder.rendered(),
        0,
        "T484: producer identity cannot prove which decoder rendered"
    );
    let omitted = serde_json::from_str(r#"{"type":"rendered","seq":1,"decode_us":100}"#).unwrap();
    handle_event(omitted, &sink, &sink, &tracker, true);
    assert_eq!(
        encoder.rendered(),
        0,
        "T484: missing rich receipt became proof"
    );
    let matching = serde_json::from_str(r#"{"type":"rendered","seq":1,"decode_us":100,"decoder":"10:vendor.avc:h264:baseline:41:8:0:120"}"#).unwrap();
    handle_event(matching, &sink, &sink, &tracker, true);
    assert_eq!(encoder.rendered(), 1);
}

#[tokio::test]
async fn t370_dispatch_preserves_order_and_controller_ownership_with_adapters() {
    let sink = Arc::new(Recorder::default());
    let settings = Recorder::default();
    let controllers = Arc::new(Controllers::new(sink.clone()));
    let first = controllers.claim();
    let feedback = crate::input::feedback::Feedback::default();
    for text in [
        r#"{"type":"touch","x":0.2,"y":0.3,"pressure":0.4,"action":0,"slot":2}"#,
        r#"{"type":"resolution","width":1280,"height":800,"width_mm":240,"height_mm":150}"#,
        r#"{"type":"config","fps":45}"#,
        r#"{"type":"mode","pen_only":true}"#,
    ] {
        assert!(
            dispatch_controller_text(
                text,
                &controllers,
                first.id,
                &settings,
                &feedback,
                true,
                None
            )
            .finish()
            .await
        );
    }
    let second = controllers.claim();
    assert!(
        !dispatch_controller_text(
            r#"{"type":"mode","pen_only":false}"#,
            &controllers,
            first.id,
            &settings,
            &feedback,
            true,
            None,
        )
        .finish()
        .await
    );
    drop(first);
    assert_eq!(
        *sink.0.lock().unwrap(),
        ["release", "touch (0.2, 0.3, 0.4) 0 2", "release"]
    );
    assert_eq!(
        *settings.0.lock().unwrap(),
        [
            "resolution (1280, 800) (240, 150)",
            "config None Some(45) None",
            "mode true",
        ]
    );
    drop(second);
    assert_eq!(sink.0.lock().unwrap().last().unwrap(), "release");
}

struct FakeBackend {
    sink: Arc<Recorder>,
    started: Arc<tokio::sync::Notify>,
    stopped: Arc<tokio::sync::Notify>,
    finish: Arc<tokio::sync::Notify>,
}
struct OnDrop(Arc<tokio::sync::Notify>);
impl Drop for OnDrop {
    fn drop(&mut self) {
        self.0.notify_one();
    }
}
impl InputBackend for FakeBackend {
    fn sink(&self) -> Arc<dyn InputSink> {
        self.sink.clone()
    }
    fn follow(
        &self,
        _tablet: watch::Receiver<bool>,
        _mode: watch::Receiver<bool>,
        _config: InputConfig,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> {
        let (started, stopped) = (self.started.clone(), self.stopped.clone());
        let finish = self.finish.clone();
        Box::pin(async move {
            let _cleanup = OnDrop(stopped);
            started.notify_one();
            finish.notified().await;
        })
    }
}

fn injected_server(backend: FakeBackend) -> InputServer {
    InputServer::with_backend(
        InputConfig {
            port: 0,
            ..InputConfig::default()
        },
        None,
        watch::channel(false).0,
        crate::input::feedback::Feedback::default(),
        Arc::new(tokio::sync::Notify::new()),
        watch::channel(false).1,
        Arc::new(backend),
    )
}

#[tokio::test]
async fn t370_server_cancels_injected_backend_when_owner_ends() {
    let started = Arc::new(tokio::sync::Notify::new());
    let stopped = Arc::new(tokio::sync::Notify::new());
    let server = injected_server(FakeBackend {
        sink: Arc::new(Recorder::default()),
        started: started.clone(),
        stopped: stopped.clone(),
        finish: Default::default(),
    });
    let listener = server.bind().await.unwrap();
    assert!(server.native_completion().is_none());
    let task = tokio::spawn(async move { server.run_with_listener(listener).await });
    tokio::time::timeout(std::time::Duration::from_secs(1), started.notified())
        .await
        .unwrap();
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    tokio::time::timeout(std::time::Duration::from_secs(1), stopped.notified())
        .await
        .unwrap();
}

#[tokio::test]
async fn t2191_input_worker_exit_retires_admitted_client() {
    use std::time::Duration;
    use tokio::time::timeout;

    let finish = Arc::new(tokio::sync::Notify::new());
    let server = injected_server(FakeBackend {
        sink: Arc::new(Recorder::default()),
        started: Default::default(),
        stopped: Default::default(),
        finish: finish.clone(),
    });
    let listener = server.bind().await.unwrap();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(async move { server.run_with_listener(listener).await });
    let (mut client, _) = timeout(
        Duration::from_secs(2),
        tokio_tungstenite::connect_async(format!("ws://{addr}")),
    )
    .await
    .unwrap()
    .unwrap();
    finish.notify_one();
    let error = timeout(Duration::from_secs(2), task)
        .await
        .unwrap()
        .unwrap()
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "Native input worker completed unexpectedly"
    );
    timeout(Duration::from_secs(2), async {
        while let Some(Ok(_)) = client.next().await {}
    })
    .await
    .expect("T2191 native worker exit retained the admitted input connection");
}

fn t281_attachment() -> crate::attachment::Attachment {
    crate::attachment::Attachment::with_token(
        watch::channel(EncoderSettings {
            encoder: "libx264".into(),
            geometry: crate::media::CaptureGeometry {
                fps: 30,
                width: 640,
                height: 480,
                width_mm: 310,
                height_mm: 194,
                stream_scale: 1,
            },
            bitrate: 20000,
            quality: 18,
            geometry_ready: false,
            decoders: None,
            decoder_epoch: 0,
            selection: None,
        })
        .0,
        Some("initial-t281-token".into()),
    )
}

#[tokio::test]
async fn t281_retired_socket_cannot_claim_or_dispatch_into_current_controller() {
    let tablet = t281_attachment();
    tablet.begin(Some("a".into()));
    let old = tablet.lease();
    tablet.begin(Some("b".into()));
    let current = tablet.lease();
    let recorder = Arc::new(Recorder::default());
    let controllers = Arc::new(Controllers::new(recorder.clone()));
    let (claim_mode, _) = watch::channel(false);
    let claim_settings = SessionSettings::new(&None, &claim_mode, blent_config::InputDevices::NONE);
    let controller = claim_controller(&controllers, Some(&current), &claim_settings).unwrap();
    assert!(claim_controller(&controllers, Some(&old), &claim_settings).is_none());
    assert_eq!(*controllers.generation.borrow(), controller.id);
    let settings = Recorder::default();
    let feedback = crate::input::feedback::Feedback::default();
    let mut dispatch = ControllerDispatch {
        controllers: &controllers,
        controller: controller.id,
        settings: &settings,
        feedback: &feedback,
        pen_enabled: true,
        attachment: Some(&old),
    };
    let resolution =
        r#"{"type":"resolution","width":1280,"height":800,"width_mm":240,"height_mm":150}"#;
    assert!(!dispatch.text(resolution).finish().await);
    assert!(settings.0.lock().unwrap().is_empty());
    dispatch.attachment = Some(&current);
    assert!(dispatch.text(resolution).finish().await);
    assert_eq!(
        *settings.0.lock().unwrap(),
        ["resolution (1280, 800) (240, 150)"]
    );
}

#[tokio::test]
async fn t281_socket_accepted_before_replacement_cannot_authenticate_after_it() {
    let tablet = t281_attachment();
    tablet.begin(Some("a".into()));
    let token = tablet.token().unwrap().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let socket = tokio::net::TcpStream::connect(listener.local_addr().unwrap())
        .await
        .unwrap();
    let (accepted, _) = listener.accept().await.unwrap();
    let mut incoming = PendingInput::new(accepted);
    incoming.attachment = Some(tablet.lease());
    let recorder = Arc::new(Recorder::default());
    let controllers = Arc::new(Controllers::new(recorder.clone()));
    let task = tokio::spawn(handle_connection(
        incoming,
        InputConfig {
            token: Some(token.clone()),
            ..InputConfig::default()
        },
        None,
        watch::channel(false).0,
        crate::input::feedback::Feedback::default(),
        controllers,
        Arc::new(tokio::sync::Notify::new()),
    ));
    let (mut ws, _) = tokio_tungstenite::client_async("ws://localhost", socket)
        .await
        .unwrap();
    tablet.begin(Some("b".into()));
    ws.send(Message::Text(
        serde_json::json!({"type":"auth", "token":token})
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    let reply = tokio::time::timeout(std::time::Duration::from_secs(1), ws.next())
        .await
        .unwrap();
    assert!(
        !matches!(reply, Some(Ok(Message::Text(_)))),
        "T281: retired socket got greeting"
    );
    task.await.unwrap().unwrap();
    assert!(
        recorder.0.lock().unwrap().is_empty(),
        "T281: retired socket claimed devices"
    );
}

#[test]
fn t673_versioned_direct_input_wire_is_independent_of_pen() {
    for command in [
        serde_json::json!({"type":"negotiate","version":1}),
        serde_json::json!({"type":"select","mode":"direct_mouse"}),
        serde_json::json!({"type":"event","event":{"type":"mouse","x":0.5,"y":0.25,"button":null,"phase":"move"}}),
    ] {
        let wire = serde_json::json!({"type":"direct_input","command":command});
        assert!(
            serde_json::from_value::<InputEvent>(wire).is_ok(),
            "T673: independent input protocol missing"
        );
    }
}

#[test]
fn t673_legacy_backend_declines_direct_events_explicitly() {
    let recorder = Arc::new(Recorder::default());
    assert!(recorder
        .direct(direct::Command::Negotiate { version: 1 })
        .is_err());
    assert!(recorder.direct_status().is_none());
}

fn t1176_claim(controllers: &Arc<Controllers>) -> Option<ControllerLease> {
    let (mode, _) = watch::channel(false);
    claim_controller(
        controllers,
        None,
        &SessionSettings::new(&None, &mode, blent_config::InputDevices::NONE),
    )
}

#[tokio::test]
async fn t1176_exhausted_claim_keeps_original_authority_and_cleanup() {
    let sink = Arc::new(Recorder::default());
    let controllers = Arc::new(Controllers::new(sink.clone()));
    let old = t1176_claim(&controllers).unwrap();
    controllers.generation.send_replace(u64::MAX - 1);
    let original = t1176_claim(&controllers).unwrap();
    assert_eq!(original.id, u64::MAX);
    let observer = controllers.generation.subscribe();
    for _ in 0..3 {
        assert!(
            t1176_claim(&controllers).is_none(),
            "T1176: exhausted admission"
        );
        assert_eq!(*controllers.generation.borrow(), u64::MAX);
        assert!(!observer.has_changed().unwrap());
    }
    let effects = sink.0.lock().unwrap().len();
    drop(old);
    assert_eq!(
        sink.0.lock().unwrap().len(),
        effects,
        "T1176: stale drop released current input"
    );
    assert!(
        dispatch_controller_text(
            r#"{"type":"touch","x":0.2,"y":0.3,"pressure":0.4,"action":0,"slot":2}"#,
            &controllers,
            original.id,
            &Recorder::default(),
            &crate::input::feedback::Feedback::default(),
            true,
            None,
        )
        .finish()
        .await
    );
    drop(original);
    assert_eq!(sink.0.lock().unwrap().len(), effects + 2);
    assert_eq!(sink.0.lock().unwrap().last().unwrap(), "release");
    assert_eq!(Arc::strong_count(&controllers), 1);
}

#[test]
fn t1176_denied_claim_has_no_initialization_or_device_effects() {
    let sink = Arc::new(Recorder::default());
    let controllers = Arc::new(Controllers::new(sink.clone()));
    controllers.generation.send_replace(u64::MAX);
    let mut initialized = false;
    let denied = controllers.claim_with(|| initialized = true);
    assert!(!initialized, "T1176: denial ran replacement initialization");
    assert!(sink.0.lock().unwrap().is_empty());
    drop(denied);
    assert!(sink.0.lock().unwrap().is_empty());
    assert_eq!(Arc::strong_count(&controllers), 1);
}

#[test]
fn t1176_concurrent_last_claim_has_one_winner_and_original_drop() {
    let sink = Arc::new(Recorder::default());
    let controllers = Arc::new(Controllers::new(sink.clone()));
    controllers.generation.send_replace(u64::MAX - 1);
    let gate = Arc::new(std::sync::Barrier::new(8));
    let jobs: Vec<_> = (0..8)
        .map(|_| {
            let (controllers, gate) = (controllers.clone(), gate.clone());
            std::thread::spawn(move || {
                gate.wait();
                t1176_claim(&controllers)
            })
        })
        .collect();
    let admitted: Vec<_> = jobs
        .into_iter()
        .filter_map(|job| job.join().unwrap())
        .collect();
    assert_eq!(
        admitted.len(),
        1,
        "T1176: terminal claim admitted multiple owners"
    );
    assert_eq!(admitted[0].id, u64::MAX);
    assert_eq!(*sink.0.lock().unwrap(), ["release"]);
    drop(admitted);
    assert_eq!(*sink.0.lock().unwrap(), ["release", "release"]);
    assert_eq!(Arc::strong_count(&controllers), 1);
}

#[test]
fn t1176_bounded_wide_oracle_preserves_lease_and_effect_counts() {
    for seed in (0..=16).chain(u64::MAX - 16..=u64::MAX) {
        t1176_check_seed(seed);
    }
}

fn t1176_check_seed(seed: u64) {
    let sink = Arc::new(Recorder::default());
    let controllers = Arc::new(Controllers::new(sink.clone()));
    controllers.generation.send_replace(seed);
    let mut expected = u128::from(seed);
    let mut original = None;
    let mut admissions = 0;
    for _ in 0..20 {
        let next = t1176_claim(&controllers);
        if expected < u128::from(u64::MAX) {
            expected += 1;
            admissions += 1;
            assert_eq!(u128::from(next.as_ref().unwrap().id), expected);
            original = next;
        } else {
            assert!(next.is_none(), "T1176: wide oracle rejects exhausted epoch");
        }
        assert_eq!(u128::from(*controllers.generation.borrow()), expected);
        assert_eq!(sink.0.lock().unwrap().len(), admissions);
    }
    let retained = usize::from(original.is_some());
    drop(original);
    assert_eq!(sink.0.lock().unwrap().len(), admissions + retained);
    assert_eq!(Arc::strong_count(&controllers), 1);
}

#[test]
fn t1647_pen_wire_requires_explicit_boolean_button_state() {
    for action in 0..=6 {
        let mut wire = serde_json::json!({"type":"pen", "x":0.5, "y":0.5,
            "pressure":0.5, "tilt_x":0, "tilt_y":0, "eraser":false, "action":action});
        assert!(
            serde_json::from_value::<InputEvent>(wire.clone()).is_err(),
            "T1647 missing button accepted"
        );
        for invalid in [
            serde_json::Value::Null,
            serde_json::json!(0),
            serde_json::json!("false"),
        ] {
            wire["button"] = invalid;
            assert!(serde_json::from_value::<InputEvent>(wire.clone()).is_err());
        }
        for button in [false, true] {
            wire["button"] = button.into();
            let event: InputEvent = serde_json::from_value(wire.clone()).unwrap();
            assert_eq!(serde_json::to_value(event).unwrap()["button"], button);
        }
    }
}

mod invalid_log;

#[tokio::test]
async fn t2334_pending_resolution_is_discarded_after_either_owner_changes() {
    for replace_controller in [true, false] {
        let tablet = t281_attachment();
        tablet.begin(Some("first".into()));
        let current = tablet.lease();
        let controllers = Arc::new(Controllers::new(Arc::new(Recorder::default())));
        let lease = controllers.claim();
        let settings = Recorder::default();
        let feedback = crate::input::feedback::Feedback::default();
        let dispatch = ControllerDispatch {
            controllers: &controllers,
            controller: lease.id,
            settings: &settings,
            feedback: &feedback,
            pen_enabled: false,
            attachment: Some(&current),
        };
        let pending = dispatch.text(
            r#"{"type":"resolution","width":1280,"height":800,"width_mm":240,"height_mm":150}"#,
        );
        let pending = pending.finish();
        tokio::pin!(pending);
        assert!(futures_util::poll!(&mut pending).is_pending());
        if replace_controller {
            let _replacement = controllers.claim();
        } else {
            tablet.begin(Some("second".into()));
        }
        assert!(!pending.await);
        assert!(settings.0.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn t2847_authenticated_controller_round_trips_tablet_display_modes() {
    use std::time::Duration;
    use tokio::time::timeout;

    let attachment = crate::attachment::Attachment::with_token(
        watch::channel(crate::display_test_support::settings()).0,
        Some("a".repeat(64)),
    );
    let server = injected_server(FakeBackend {
        sink: Arc::new(Recorder::default()),
        started: Default::default(),
        stopped: Default::default(),
        finish: Default::default(),
    })
    .with_attachment(attachment.clone());
    let listener = server.bind().await.unwrap();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(async move { server.run_with_listener(listener).await });
    timeout(Duration::from_secs(3), async {
        let (mut client, _) = tokio_tungstenite::connect_async(format!("ws://{addr}"))
            .await
            .unwrap();
        client
            .send(Message::Text(
                serde_json::json!({"type":"auth", "token":"a".repeat(64)})
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
        assert_eq!(
            tablet_mode_message(client.next().await)["status"],
            "connected"
        );
        let mut state = serde_json::json!({
            "type":"tablet_resolution_state", "revision":1, "available":true,
            "current":{"width":1280,"height":800},
            "choices":[{"width":960,"height":600},{"width":1280,"height":800}], "selected":null
        });
        client
            .send(Message::Text(state.to_string().into()))
            .await
            .unwrap();
        let original = wait_for_mode_view(&attachment, |view| view.report.id.is_none()).await;
        let pixels = blent_config::tablet_resolution::Pixels {
            width: 960,
            height: 600,
        };
        let request = attachment
            .request_tablet_resolution(original.controller, 1, Some(pixels))
            .unwrap();
        let wire = tablet_mode_message(client.next().await);
        assert_eq!(wire["status"], "tablet_resolution_request");
        assert_eq!(wire["id"], request.id);
        assert_eq!(wire["resolution"]["width"], 960);
        state["id"] = request.id.into();
        state["result"] = "applied".into();
        state["selected"] = wire["resolution"].clone();
        state["current"] = wire["resolution"].clone();
        client
            .send(Message::Text(state.to_string().into()))
            .await
            .unwrap();
        let resolved =
            wait_for_mode_view(&attachment, |view| view.report.id == Some(request.id)).await;
        assert!(resolved.pending.is_none());
        assert_eq!(resolved.report.current, pixels);
        client.close(None).await.unwrap();
    })
    .await
    .unwrap();
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
}

fn tablet_mode_message(
    frame: Option<Result<Message, tokio_tungstenite::tungstenite::Error>>,
) -> serde_json::Value {
    serde_json::from_str(frame.unwrap().unwrap().to_text().unwrap()).unwrap()
}

async fn wait_for_mode_view(
    attachment: &crate::attachment::Attachment,
    predicate: impl Fn(&blent_config::tablet_resolution::View) -> bool,
) -> blent_config::tablet_resolution::View {
    loop {
        if let Some(view) = attachment.tablet_resolution_view().filter(&predicate) {
            return view;
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
}
