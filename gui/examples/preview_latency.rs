//! T2754 synthetic benchmark under Xvfb. Only timestamps leave the process.
#[path = "../src/camera_preview.rs"]
mod camera_preview;

use blent_config::camera::{CameraPreview, Lens};
use eframe::egui;
use std::{
    io::Read,
    sync::{Arc, Mutex},
    time::Instant,
};

type Slot = Arc<Mutex<Option<(u64, Instant, Arc<CameraPreview>)>>>;

fn publish(ctx: egui::Context, slot: Slot) {
    let mut input = std::io::stdin().lock();
    let mut bytes = vec![0; 1280 * 720 * 3 / 2];
    let mut id = 0;
    while input.read_exact(&mut bytes).is_ok() {
        let start = Instant::now();
        let image = CameraPreview::from_yuv420(Lens::Front, 1280, 720, &bytes, start).unwrap();
        id += 1;
        *slot.lock().unwrap() = Some((id, start, Arc::new(image)));
        println!("published {id}");
        ctx.request_repaint();
    }
    std::thread::sleep(std::time::Duration::from_millis(250));
    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
}

#[derive(Default)]
struct Trial {
    preview: camera_preview::Preview,
    slot: Slot,
    started: bool,
    last: u64,
}

fn report(ctx: &egui::Context) {
    ctx.input(|i| {
        for event in &i.events {
            if let egui::Event::Screenshot { user_data, .. } = event {
                let (id, start) = user_data
                    .data
                    .as_ref()
                    .unwrap()
                    .downcast_ref::<(u64, Instant)>()
                    .unwrap();
                println!("rendered {id} {}", start.elapsed().as_micros());
            }
        }
    });
}

impl eframe::App for Trial {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        if !self.started {
            self.started = true;
            let (ctx, slot) = (ctx.clone(), self.slot.clone());
            std::thread::spawn(move || publish(ctx, slot));
            println!("ready");
        }
        report(ctx);
        let frame = self.slot.lock().unwrap().clone();
        self.preview.maintain(ctx, true);
        egui::CentralPanel::default().show(ctx, |ui| {
            self.preview.show(ui, frame.as_ref().map(|f| f.2.clone()))
        });
        if let Some((id, start, _)) = frame {
            if id != self.last {
                self.last = id;
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::new((
                    id, start,
                ))));
            }
        }
    }
}

fn main() -> eframe::Result {
    eframe::run_native(
        "Synthetic preview",
        eframe::NativeOptions::default(),
        Box::new(|_| Ok(Box::<Trial>::default())),
    )
}
