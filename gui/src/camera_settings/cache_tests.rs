use super::*;
use blent_config::camera::CameraPreview;
use std::{cell::RefCell, rc::Rc, sync::Arc};

struct Backend {
    state: Rc<RefCell<CameraState>>,
    visible: Rc<std::cell::Cell<bool>>,
    frame: Rc<RefCell<Option<Arc<CameraPreview>>>>,
}
impl CameraBackend for Backend {
    fn adjust(
        &self,
        _: &blent_config::camera::CameraProfile,
    ) -> blent_config::camera::AdjustmentResult {
        Ok(Default::default())
    }
    fn close(self: Box<Self>) -> blent_config::retirement::Fence {
        self.stop();
        blent_config::retirement::Fence::Complete
    }
    fn start(&self, _: CameraProfile) -> blent_config::camera::BackendResult {
        Ok(blent_config::media_start::Start::acknowledged())
    }
    fn stop(&self) {
        self.frame.borrow_mut().take();
    }
    fn state(&self) -> CameraState {
        self.state.borrow().clone()
    }
    fn set_preview_wake(&self, wake: Option<blent_config::camera::PreviewWake>) {
        self.visible.set(wake.is_some());
    }
    fn statistics(&self) -> Option<blent_config::camera::CameraStatistics> {
        None
    }
    fn preview(&self) -> Option<Arc<CameraPreview>> {
        self.frame.borrow().clone()
    }
}

fn populate(app: &mut crate::App, context: &egui::Context, frame: Arc<CameraPreview>) {
    let _ = context.run(Default::default(), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            app.camera.medium.preview.show(ui, Some(frame.clone()))
        });
    });
}

#[test]
fn t2909_camera_details_explain_missing_metrics_for_the_selected_tablet() {
    let first = Identity::Adb("first".into());
    let second = Identity::Adb("second".into());
    let state = Rc::new(RefCell::new(CameraState::Starting));
    let mut panel = Panel {
        backend: Some(Box::new(Backend {
            state: state.clone(),
            visible: Default::default(),
            frame: Default::default(),
        })),
        ..Default::default()
    };
    panel
        .owner
        .admit(Some(first.clone()), Start::acknowledged());
    let context = egui::Context::default();
    for (current, tablet, expected) in [
        (CameraState::Starting, &first, "Starting camera…"),
        (
            CameraState::PermissionRequired,
            &first,
            "Approve camera on tablet",
        ),
        (CameraState::Waiting, &first, "Waiting for video"),
        (
            CameraState::Streaming,
            &first,
            "Camera measurements unavailable",
        ),
        (
            CameraState::Streaming,
            &second,
            "The camera is in use by another tablet.",
        ),
        (CameraState::Stopped, &first, "No connected camera"),
    ] {
        *state.borrow_mut() = current;
        let output = context.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| panel.device_statistics(ui, tablet));
        });
        let mut labels = Vec::new();
        for shape in output.shapes {
            crate::test_shapes::collect_text_rects(&shape.shape, &mut labels);
        }
        assert_eq!(labels.len(), 1);
        assert_eq!(labels[0].0, expected);
    }
}

#[test]
fn t1458_hidden_tab_releases_cache_on_backend_terminal_states() {
    for state in [
        CameraState::Stopped,
        CameraState::Failed("fixture".into()),
        CameraState::Waiting,
        CameraState::Paused,
    ] {
        let (_root, mut app) = crate::tests::settings_test_app(crate::Tab::About);
        let context = egui::Context::default();
        let frame = Arc::new(CameraPreview::new(Lens::Front, [2, 2], vec![127; 16]).unwrap());
        let weak = Arc::downgrade(&frame);
        populate(&mut app, &context, frame);
        let allocated = context.tex_manager().read().num_allocated();
        app.camera.backend = Some(Box::new(Backend {
            visible: Default::default(),
            state: Rc::new(RefCell::new(state)),
            frame: Rc::new(RefCell::new(None)),
        }));
        crate::tests::window_test_frame(&mut app, &context, Vec::new());
        assert!(weak.upgrade().is_none(), "T1458 hidden tab retained pixels");
        assert_eq!(context.tex_manager().read().num_allocated(), allocated - 1);
    }
}

#[test]
fn t1458_hidden_tab_expires_cache_even_if_backend_keeps_frame() {
    let (_root, mut app) = crate::tests::settings_test_app(crate::Tab::About);
    let context = egui::Context::default();
    let frame = Arc::new(CameraPreview::new(Lens::Front, [2, 2], vec![127; 16]).unwrap());
    let weak = Arc::downgrade(&frame);
    let retained = Rc::new(RefCell::new(Some(frame.clone())));
    app.camera.backend = Some(Box::new(Backend {
        visible: Default::default(),
        state: Rc::new(RefCell::new(CameraState::Streaming)),
        frame: retained.clone(),
    }));
    populate(&mut app, &context, frame);
    let allocated = context.tex_manager().read().num_allocated();
    crate::tests::window_test_frame(&mut app, &context, Vec::new());
    assert_eq!(context.tex_manager().read().num_allocated(), allocated - 1);
    std::thread::sleep(blent_config::camera::FRESH_FRAME_AGE);
    crate::tests::window_test_frame(&mut app, &context, Vec::new());
    assert_eq!(
        context.tex_manager().read().num_allocated(),
        allocated - 1,
        "T1458 expired texture retained"
    );
    retained.borrow_mut().take();
    assert!(weak.upgrade().is_none());
}

#[test]
fn t2541_hidden_tab_immediately_releases_fresh_texture() {
    let (_root, mut app) = crate::tests::settings_test_app(crate::Tab::About);
    let context = egui::Context::default();
    let frame = Arc::new(CameraPreview::new(Lens::Front, [2, 2], vec![127; 16]).unwrap());
    let visible = Rc::new(std::cell::Cell::new(true));
    app.camera.backend = Some(Box::new(Backend {
        visible: visible.clone(),
        state: Rc::new(RefCell::new(CameraState::Streaming)),
        frame: Rc::new(RefCell::new(Some(frame.clone()))),
    }));
    populate(&mut app, &context, frame);
    let allocated = context.tex_manager().read().num_allocated();
    crate::tests::window_test_frame(&mut app, &context, Vec::new());
    assert_eq!(context.tex_manager().read().num_allocated(), allocated - 1);
    assert!(!visible.get());
    app.tab = crate::Tab::Camera;
    crate::tests::window_test_frame(&mut app, &context, Vec::new());
    assert!(visible.get());
}

#[test]
fn t2755_frame_arrival_wakes_visible_gui_without_waiting_for_poll() {
    use std::sync::mpsc;
    let (send, receive) = mpsc::channel();
    let controller = blent::camera_control::Controller::new(move |_, mut stop, report| {
        send.send(report).unwrap();
        async move {
            blent::camera_control::cancelled(&mut stop).await;
            Ok(())
        }
    })
    .unwrap();
    let mut panel = Panel {
        backend: Some(Box::new(controller)),
        ..Default::default()
    };
    panel.start(CameraProfile::default()).unwrap();
    let report = receive
        .recv_timeout(std::time::Duration::from_secs(2))
        .unwrap();
    let context = egui::Context::default();
    let (wake, repaint) = mpsc::channel();
    context.set_request_repaint_callback(move |event| {
        wake.send(event.delay).unwrap();
    });
    panel.maintain_preview(&context, true);
    for _ in 0..3 {
        let _ = context.run(Default::default(), |_| {});
    }
    while repaint.try_recv().is_ok() {}
    assert!(report.publish_preview(|| {
        Some(Arc::new(
            CameraPreview::new(Lens::Front, [2, 2], vec![128; 16]).unwrap(),
        ))
    }));
    assert_eq!(repaint.try_recv().unwrap(), std::time::Duration::ZERO);
    panel.maintain_preview(&context, false);
    assert!(!report.publish_preview(|| panic!("hidden preview")));
    panel.stop();
}
