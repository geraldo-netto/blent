#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod desktop_workspace;
mod general_settings;
#[cfg(any(windows, test))]
mod monitor_inventory;
mod navigation;
mod overview;
mod project_links;
mod service_control;
mod system_setup;
mod tablet_media_draft;
use navigation::Tab;
use project_links::check_for_update;
use system_setup::display_capacity;

mod about;
mod accessibility;
mod action_feedback;
#[cfg(target_os = "linux")]
mod activation;
mod appearance_contract;
mod audio_settings;
mod camera_preview;
mod camera_settings;
mod capacity_guidance;
mod connection_guidance;
mod connection_settings;
mod conversion_settings;
mod cursor_settings;
#[cfg(any(windows, test))]
mod direct_input_settings;
mod display_layout;
mod display_settings;
mod draft;
mod draft_scope;
mod gpu_settings;
mod layout_panel;
mod media_owner;
mod media_session;
mod media_target_settings;
mod nfc_panel;
mod pipe_settings;
#[cfg(all(test, target_os = "linux"))]
mod placement_tests;
mod platform;
mod platform_diagnostics;
mod resource_workspace;
mod settings;
mod stream_settings;
mod video_settings;
mod window_lifecycle;
#[cfg(target_os = "linux")]
mod window_placement;
mod workspace_style;
use platform::*;
mod config_refresh;
mod status_poll;
mod status_worker;
#[cfg(test)]
mod test_shapes;
#[cfg(all(test, windows))]
mod windows_tests;

use blent_config::audio::Direction as AudioDirection;
use blent_config::storage::ConfigStore;
use eframe::egui;
#[cfg(all(test, target_os = "linux"))]
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Default, Clone, PartialEq)]
struct Status {
    config: Option<config_refresh::Snapshot>,
    gpus: blent_config::gpu::Catalog,
    active_encoders: Vec<blent_config::gpu::ActiveEncoder>,
    daemon_running: bool,
    daemon_binary: bool,
    daemon_pid: u32,
    /// One authoritative collection of observed display-assignment names.
    tablets: Arc<[blent_config::workspace::Device]>,
    display: Option<Arc<blent_config::display_control::Snapshot>>,
    display_error: Option<String>,
    inventory_error: Option<String>,
    /// T2112: display devices observed by the platform adapter.
    evdi: blent_config::display_capacity::Observation,
    position_adapter_available: bool,
    ffmpeg_ok: bool,
    adb_ok: bool,
    autostart: Option<bool>,
    uinput_ok: bool,
    pipe_capacities: Vec<(u32, Option<u32>)>,
    pipe_ceiling: Option<u32>,
    diagnostics: Option<Arc<blent_config::diagnostics::Report>>,
}

#[cfg(all(test, target_os = "linux"))]
fn poll_status() -> Status {
    status_poll::StatusPoller::default().poll(true)
}

fn dispatch_action(
    action: impl FnOnce() -> String + Send + 'static,
) -> std::sync::mpsc::Receiver<String> {
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = sender.send(action());
    });
    receiver
}

fn start_status_worker(
    observed_store: ConfigStore,
    status: Arc<Mutex<Arc<Status>>>,
    repaint: egui::Context,
    mut poll: impl FnMut(bool) -> Status + Send + 'static,
) -> status_worker::StatusWorker {
    status_worker::StatusWorker::start(
        move |force| {
            let mut current = poll(force);
            current.config = config_refresh::Snapshot::read(&observed_store);
            if let Ok(mut guard) = status.lock() {
                let changed = publish_status(&mut guard, current);
                if changed || force {
                    repaint.request_repaint();
                }
            }
        },
        Duration::from_secs(2),
    )
}

fn publish_status(previous: &mut Arc<Status>, mut current: Status) -> bool {
    let same_tablets = share_equal_view(&previous.tablets, &mut current.tablets);
    let same_display = share_equal_view(&previous.display, &mut current.display);
    let changed = !same_tablets || !same_display || **previous != current;
    *previous = Arc::new(current);
    changed
}

fn share_equal_view<T: Eq + Clone>(previous: &T, current: &mut T) -> bool {
    if previous != current {
        return false;
    }
    current.clone_from(previous);
    true
}

struct App {
    #[cfg(target_os = "linux")]
    placement: platform::placement::Initial,
    workspace: Option<resource_workspace::Projection>,
    desktop: desktop_workspace::Windows,
    selected: Option<blent_config::tablets::Identity>,
    scheduling_status: String,
    camera: camera_settings::Panel,
    layout_panel: layout_panel::Panel,
    connection: connection_settings::Panel,
    microphone: audio_settings::Panel,
    speakers: audio_settings::Panel,
    nfc: nfc_panel::Panel,
    _status_worker: Option<status_worker::StatusWorker>,
    #[cfg(windows)]
    monitors: monitor_inventory::Published,
    #[cfg(windows)]
    _monitor_worker: Option<monitor_inventory::Worker>,
    store: ConfigStore,
    draft: draft::Draft,
    close_intent: window_lifecycle::CloseIntent,
    status: Arc<Mutex<Arc<Status>>>,
    message: String,
    feedback_area: FeedbackArea,
    /// T2383: compatibility details shown before the GitHub form is opened.
    compatibility: Option<project_links::CompatibilityReport>,
    /// Newer release, if the check made when the window opened found one.
    update: Arc<Mutex<Option<String>>>,
    tab: Tab,
    action: Option<action_feedback::Job>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
enum FeedbackArea {
    Display,
    Setup,
    #[default]
    Settings,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>, scheduling_status: String) -> Self {
        workspace_style::configure_desktop(&cc.egui_ctx);
        let store = ConfigStore::default();
        let cfg = store.load();
        let status = Arc::new(Mutex::new(Arc::new(Status::default())));

        let update = Arc::new(Mutex::new(None));
        if cfg.check_updates {
            let slot = update.clone();
            let repaint = cc.egui_ctx.clone();
            std::thread::spawn(move || {
                if let Some(v) = check_for_update() {
                    if let Ok(mut g) = slot.lock() {
                        *g = Some(v);
                        repaint.request_repaint();
                    }
                }
            });
        }

        let mut sampler = status_poll::StatusPoller::default();
        let worker = start_status_worker(
            store.clone(),
            status.clone(),
            cc.egui_ctx.clone(),
            move |force| sampler.poll(force),
        );

        #[cfg(windows)]
        let (monitors, monitor_worker) = {
            let repaint = cc.egui_ctx.clone();
            monitor_inventory::discover(
                blent_config::windows::monitors::NativeInventory,
                move || repaint.request_repaint(),
            )
        };
        Self {
            #[cfg(target_os = "linux")]
            placement: platform::placement::Initial::new(cc),
            workspace: None,
            desktop: Default::default(),
            selected: None,
            #[cfg(windows)]
            monitors,
            #[cfg(windows)]
            _monitor_worker: monitor_worker,
            scheduling_status,
            camera: camera_settings::Panel::default(),
            layout_panel: Default::default(),
            connection: connection_settings::Panel::default(),
            microphone: audio_settings::Panel::new(AudioDirection::Microphone),
            speakers: audio_settings::Panel::new(AudioDirection::Speakers),
            nfc: nfc_panel::Panel::default(),
            _status_worker: Some(worker),
            store,

            close_intent: Default::default(),
            draft: draft::Draft::new(cfg.clone(), cfg),
            status,
            message: String::new(),
            feedback_area: FeedbackArea::default(),
            compatibility: None,
            update,
            tab: Tab::default(),
            action: None,
        }
    }

    fn run_action(
        &mut self,
        area: FeedbackArea,
        operation: &str,
        action: impl FnOnce() -> String + Send + 'static,
    ) {
        if !self.busy() {
            if area == FeedbackArea::Display {
                self.desktop.display_feedback.clone_from(&self.selected);
            }
            self.feedback_area = area;
            self.message = format!("{operation}…");
            self.action = Some(action_feedback::Job::new(
                area,
                operation,
                dispatch_action(action),
            ));
        }
    }

    fn busy(&self) -> bool {
        self.action.is_some() || self.draft.pending.is_some()
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if cfg!(target_os = "linux") && !ctx.embed_viewports() {
            self.show_desktop(ctx);
        } else {
            self.show_window(ctx);
        }
    }
}

impl App {
    fn maintain_media(&mut self, ctx: &egui::Context) {
        self.camera.maintain_start(ctx);
        self.microphone.maintain_start(ctx);
        self.speakers.maintain_start(ctx);
        self.nfc.maintain(ctx);
    }

    fn show_window(&mut self, ctx: &egui::Context) {
        self.maintain_media(ctx);
        self.handle_close(ctx);
        #[cfg(target_os = "linux")]
        self.placement.apply(ctx);
        self.poll_action();
        let status = self.status.lock().map(|s| s.clone()).unwrap_or_default();
        self.draft.refresh(status.config.as_ref());
        if self.footer_visible() {
            self.show_footer(ctx, &status);
        }
        let devices = self.workspace_devices(&status);
        self.reconcile_selection(&devices);
        self.show_workspace_navigation(ctx, &devices);
        self.camera.maintain_preview(ctx, self.tab == Tab::Camera);
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
            egui::ScrollArea::vertical()
                .id_salt(("page", self.tab))
                .auto_shrink([false; 2])
                .show(ui, |ui| {
                    let maximum = self.tab.maximum_width(ui.available_width());
                    workspace_style::content(ui, maximum, |ui| self.show_page(ui, &status));
                });
        });
        self.show_close_dialog(ctx);
        // Include work started by a button during this frame.
        if self.busy() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }

    fn poll_action(&mut self) {
        let was_busy = self.busy();
        self.poll_save();
        if let Some(job) = &self.action {
            match job.receiver.try_recv() {
                Ok(message) => {
                    self.message = job.completed(&message);
                    self.feedback_area = job.area;
                    self.action = None;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.message = job.lost_result();
                    self.feedback_area = job.area;
                    self.action = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        if was_busy && !self.busy() {
            if let Some(worker) = &self._status_worker {
                worker.refresh();
            }
        }
    }

    fn show_feedback(&self, ui: &mut egui::Ui, area: FeedbackArea) {
        if self.feedback_area != area || self.message.is_empty() {
            return;
        }
        egui::ScrollArea::vertical()
            .id_salt(("feedback", area))
            .max_height(72.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    if self.busy() {
                        ui.spinner();
                    }
                    ui.label(&self.message);
                });
            });
    }

    fn show_overview(&mut self, ui: &mut egui::Ui, status: &Status) {
        self.show_resources(ui, status);
    }

    fn show_connections(&mut self, ui: &mut egui::Ui, status: &Status) {
        if self.show_connection_panel(ui, status, "Open Tablets") {
            self.tab = Tab::Overview;
        }
    }

    fn show_connection_panel(
        &mut self,
        ui: &mut egui::Ui,
        status: &Status,
        list_action: &str,
    ) -> bool {
        let back = connection_guidance::routes(ui, status.adb_ok, &status.tablets, list_action);
        self.connection.show(ui);
        back
    }

    fn show_audio_settings(&mut self, ui: &mut egui::Ui, direction: AudioDirection) {
        match direction {
            AudioDirection::Microphone => self
                .microphone
                .show(ui, &mut self.draft.edited.audio.microphone),
            AudioDirection::Speakers => self
                .speakers
                .show(ui, &mut self.draft.edited.audio.speakers),
        }
    }
}

// Shared native layout keeps wrapping and column budgets consistent across tabs.
fn settings_grid(ui: &mut egui::Ui, id: impl std::hash::Hash, render: impl FnOnce(&mut egui::Ui)) {
    let width = (ui.available_width() - 16.0) / 2.0;
    egui::Grid::new(id)
        .num_columns(2)
        .spacing([16.0, 10.0])
        .max_col_width(width)
        .show(ui, |ui| {
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
            ui.spacing_mut().slider_width = (width - 100.0).clamp(40.0, 100.0);
            render(ui);
        });
}

#[cfg(target_os = "linux")]
fn camera_journal() -> std::io::Result<impl tracing_subscriber::util::SubscriberInitExt> {
    use tracing_subscriber::{filter::LevelFilter, layer::SubscriberExt};
    let targets = tracing_subscriber::filter::Targets::new()
        .with_target("blent_config::storage", LevelFilter::INFO)
        .with_target("blent::camera_live", LevelFilter::INFO);
    let journal = tracing_journald::layer()?.with_syslog_identifier("blent".into());
    Ok(tracing_subscriber::registry().with(targets).with(journal))
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn t2134_gui_journal_selects_camera_sessions_and_setting_writes() {
    use tracing_subscriber::util::SubscriberInitExt;
    let Ok(subscriber) = camera_journal() else {
        assert!(tracing_journald::layer().is_err());
        return;
    };
    let _guard = subscriber.set_default();
    assert!(tracing::enabled!(target: "blent_config::storage", tracing::Level::INFO));
    assert!(tracing::enabled!(target: "blent::camera_live", tracing::Level::INFO));
    assert!(!tracing::enabled!(target: "blent::camera_live", tracing::Level::DEBUG));
    assert!(!tracing::enabled!(target: "blent_gui::render", tracing::Level::INFO));
}

fn main() -> eframe::Result {
    #[cfg(target_os = "linux")]
    return platform::activation::run(|instance| {
        use tracing_subscriber::util::SubscriberInitExt;
        if let Ok(subscriber) = camera_journal() {
            let _ = subscriber.try_init();
        }
        platform::run_gui(|| {
            let scheduling_status = blent_config::scheduling::apply_configured();
            eframe::run_native(
                "Blent",
                native_options(),
                Box::new(move |cc| {
                    Ok(Box::new(activation::Window::new(
                        App::new(cc, scheduling_status),
                        &instance,
                        &cc.egui_ctx,
                    )?))
                }),
            )
        })
    });
    #[cfg(not(target_os = "linux"))]
    platform::run_gui(|| {
        let scheduling_status = blent_config::scheduling::apply_configured();
        eframe::run_native(
            "Blent",
            native_options(),
            Box::new(move |cc| Ok(Box::new(App::new(cc, scheduling_status)))),
        )
    })
}

fn native_options() -> eframe::NativeOptions {
    eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            // Tall enough for the longest settings tab; anything shorter
            // scrolls rather than hiding rows off the bottom.
            .with_inner_size(if cfg!(target_os = "linux") {
                [420.0, 550.0]
            } else {
                [1040.0, 740.0]
            })
            .with_min_inner_size([360.0, 330.0])
            .with_app_id("blent")
            // Window icon from the same picture as the launcher and tray, so
            // the task bar shows it even where the theme icon is not installed.
            .with_icon(egui::IconData {
                rgba: include_bytes!("../../packaging/icons/blent-64.rgba").to_vec(),
                width: 64,
                height: 64,
            }),
        // Linux uses current primary-monitor bounds, including their origin.
        // Wayland leaves placement to the compositor.
        centered: !cfg!(target_os = "linux"),
        ..Default::default()
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests;
