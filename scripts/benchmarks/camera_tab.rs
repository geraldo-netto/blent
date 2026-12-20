//! T2820. Transport is supplied by the USB benchmark. No daemon or settings worker.
use super::*;
use blent_config::camera::{self, CameraBackend, CameraPreview, CameraProfile, CameraState, Lens};
use std::{io::Read, time::Instant};

type Slot = Arc<Mutex<Option<(u64, Arc<CameraPreview>)>>>;
struct Backend(Slot);
impl CameraBackend for Backend {
    fn start(&self, _: CameraProfile) -> camera::BackendResult {
        unreachable!()
    }
    fn stop(&self) {}
    fn close(self: Box<Self>) -> blent_config::retirement::Fence {
        blent_config::retirement::Fence::Complete
    }
    fn state(&self) -> CameraState {
        CameraState::Streaming
    }
    fn adjust(&self, _: &CameraProfile) -> camera::AdjustmentResult {
        Ok(Default::default())
    }
    fn statistics(&self) -> Option<camera::CameraStatistics> {
        None
    }
    fn set_preview_wake(&self, _: Option<camera::PreviewWake>) {}
    fn preview(&self) -> Option<Arc<CameraPreview>> {
        self.0.lock().unwrap().as_ref().map(|(_, f)| f.clone())
    }
}

fn receive(ctx: egui::Context, incoming: Slot, visible: bool) {
    let mut input = std::io::stdin().lock();
    let mut bytes = vec![0; 1280 * 720 * 3 / 2];
    let mut id = 0;
    while input.read_exact(&mut bytes).is_ok() {
        let frame =
            CameraPreview::from_yuv420(Lens::Front, 1280, 720, &bytes, Instant::now()).unwrap();
        id += 1;
        *incoming.lock().unwrap() = Some((id, Arc::new(frame)));
        println!("published {id}");
        if visible {
            ctx.request_repaint();
        }
    }
    std::thread::sleep(Duration::from_millis(250));
    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    ctx.request_repaint();
}

fn window(tab: Tab, slot: Slot) -> App {
    let cfg = blent_config::model::FileConfig::default();
    let mut camera = camera_settings::Panel::default();
    camera.backend = Some(Box::new(Backend(slot)));
    App {
        placement: Default::default(),
        workspace: None,
        selected: None,
        scheduling_status: String::new(),
        camera,
        layout_panel: Default::default(),
        connection: Default::default(),
        microphone: audio_settings::Panel::new(AudioDirection::Microphone),
        speakers: audio_settings::Panel::new(AudioDirection::Speakers),
        nfc: Default::default(),
        _status_worker: None,
        store: ConfigStore::new(std::env::temp_dir().join("trial.toml")),
        close_intent: Default::default(),
        draft: draft::Draft::new(cfg.clone(), cfg),
        tab,
        message: String::new(),
        feedback_area: FeedbackArea::default(),
        action: None,
        status: Default::default(),
        update: Default::default(),
    }
}

struct Trial {
    app: App,
    incoming: Slot,
    displayed: Slot,
    last: u64,
}

fn stamp(id: u64) {
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    assert_eq!(
        unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut time) },
        0
    );
    println!(
        "paint {id} {}",
        time.tv_sec * 1_000_000 + time.tv_nsec / 1000
    );
}

impl eframe::App for Trial {
    fn raw_input_hook(&mut self, _: &egui::Context, input: &mut egui::RawInput) {
        input.events.clear();
    }
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        if ctx.input(|i| i.viewport().close_requested()) {
            self.app.camera.backend.take();
            return;
        }
        let frame = self.incoming.lock().unwrap().clone();
        *self.displayed.lock().unwrap() = frame.clone();
        self.app.show_window(ctx);
        let Some((id, _)) = frame else { return };
        if id == self.last || self.app.tab != Tab::Camera {
            return;
        }
        self.last = id;
        ctx.layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::new("clock"),
        ))
        .add(egui::PaintCallback {
            rect: ctx.screen_rect(),
            callback: Arc::new(eframe::egui_glow::CallbackFn::new(move |_, _| stamp(id))),
        });
    }
}

pub(super) fn run() -> eframe::Result {
    let visible = std::env::args().nth(1).as_deref() == Some("visible");
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([1100.0, 880.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Blent camera trial",
        options,
        Box::new(move |cc| {
            let incoming = Slot::default();
            let displayed = Slot::default();
            let app = window(
                if visible { Tab::Camera } else { Tab::Video },
                displayed.clone(),
            );
            let (ctx, frames) = (cc.egui_ctx.clone(), incoming.clone());
            std::thread::spawn(move || receive(ctx, frames, visible));
            println!("ready");
            Ok(Box::new(Trial {
                app,
                incoming,
                displayed,
                last: 0,
            }))
        }),
    )
}
