//! T1904: selection, Stop and one-time clipboard delivery for NFC reads.
use super::*;
use blent_config::{
    media_start::Start,
    nfc::{Record, Status, Tag, Tnf, NDEF_TECHNOLOGY},
    retirement::Fence,
};
use std::{cell::RefCell, rc::Rc};

#[derive(Default)]
struct Shared {
    starts: Vec<NfcProfile>,
    status: NfcStatus,
    closed: usize,
    created: usize,
    fail_create: bool,
}

thread_local! {
    static SHARED: RefCell<Rc<RefCell<Shared>>> = RefCell::new(Rc::default());
}

struct Fake(Rc<RefCell<Shared>>);

impl NfcController for Fake {
    fn close(self: Box<Self>) -> Fence {
        self.0.borrow_mut().closed += 1;
        Fence::Complete
    }
    fn start(&self, profile: NfcProfile) -> blent_config::camera::BackendResult {
        let mut shared = self.0.borrow_mut();
        shared.starts.push(profile);
        shared.status.state = NfcState::Waiting;
        shared.status.detail = "Hold an NFC tag to the back of the tablet.".into();
        Ok(Start::acknowledged())
    }
    fn stop(&self) {}
    fn status(&self) -> NfcStatus {
        self.0.borrow().status.clone()
    }
}

fn create() -> Result<Box<dyn NfcController>, String> {
    let shared = SHARED.with(|shared| shared.borrow().clone());
    if shared.borrow().fail_create {
        return Err("controller unavailable".into());
    }
    shared.borrow_mut().created += 1;
    Ok(Box::new(Fake(shared)))
}

fn adb_only() -> Transports {
    Transports {
        adb: true,
        usb: false,
    }
}

fn fixture() -> (Rc<RefCell<Shared>>, Panel) {
    let shared = Rc::new(RefCell::new(Shared::default()));
    SHARED.with(|slot| *slot.borrow_mut() = shared.clone());
    let panel = Panel {
        create,
        transports: adb_only,
        ..Panel::default()
    };
    (shared, panel)
}

fn tablet(name: &str) -> Identity {
    Identity::Adb(name.into())
}

struct Frame {
    text: Vec<(String, egui::Rect)>,
    copied: Vec<String>,
}

impl Frame {
    fn has(&self, text: &str) -> bool {
        self.text.iter().any(|(value, _)| value.contains(text))
    }
}

fn frame(
    panel: &mut Panel,
    ctx: &egui::Context,
    selected: &Identity,
    events: Vec<egui::Event>,
) -> Frame {
    let output = ctx.run(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(700.0, 500.0),
            )),
            events,
            ..Default::default()
        },
        |ctx| {
            panel.maintain(ctx);
            egui::CentralPanel::default().show(ctx, |ui| panel.card(ui, selected));
        },
    );
    let mut text = Vec::new();
    for shape in &output.shapes {
        crate::test_shapes::collect_text_rects(&shape.shape, &mut text);
    }
    let copied = output
        .platform_output
        .commands
        .iter()
        .filter_map(|command| match command {
            egui::OutputCommand::CopyText(text) => Some(text.clone()),
            _ => None,
        })
        .collect();
    Frame { text, copied }
}

fn click(panel: &mut Panel, ctx: &egui::Context, selected: &Identity, label: &str) {
    let shown = frame(panel, ctx, selected, vec![]);
    let pos = shown
        .text
        .iter()
        .find(|(value, _)| value == label)
        .unwrap_or_else(|| panic!("T1904 missing {label}: {:?}", shown.text))
        .1
        .center();
    for pressed in [true, false] {
        let event = egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(
            panel,
            ctx,
            selected,
            vec![egui::Event::PointerMoved(pos), event],
        );
    }
}

fn finish(shared: &Rc<RefCell<Shared>>, outcome: Outcome) {
    let mut shared = shared.borrow_mut();
    shared.status = NfcStatus {
        state: NfcState::Finished,
        detail: blent_config::nfc::control::describe(&outcome),
        outcome: Some(Arc::new(outcome)),
        completion: shared.status.completion + 1,
    };
}

fn read(payload: &[u8]) -> Outcome {
    let record = Record::new(Tnf::WellKnown, b"T".to_vec(), vec![], payload.to_vec()).unwrap();
    Outcome::Read(Tag::new(vec![4], NDEF_TECHNOLOGY | 1, vec![record]).unwrap())
}

#[test]
fn t1904_one_click_reads_the_selected_tablet_and_copies_once() {
    let (shared, mut panel) = fixture();
    let ctx = egui::Context::default();
    let selected = tablet("tablet-a");
    assert!(frame(&mut panel, &ctx, &selected, vec![]).has("Ready to read one tag."));
    click(&mut panel, &ctx, &selected, "Read NFC tag");
    assert_eq!(shared.borrow().starts.len(), 1);
    assert_eq!(
        shared.borrow().starts[0].serial.as_deref(),
        Some("tablet-a")
    );
    let waiting = frame(&mut panel, &ctx, &selected, vec![]);
    assert!(waiting.has("Hold an NFC tag") && waiting.has("Stop NFC read"));
    assert!(panel.is_active());
    finish(&shared, read(b"\x02enHello"));
    let done = frame(&mut panel, &ctx, &selected, vec![]);
    assert_eq!(done.copied, ["Hello"]);
    assert!(done.has("Read 1 record. Copied to the clipboard."));
    assert!(done.has("Technologies: nfc_a, ndef"));
    let again = frame(&mut panel, &ctx, &selected, vec![]);
    assert!(again.copied.is_empty(), "T1904 copied one read twice");
    assert_eq!(panel.target(), Some(&selected));
}

#[test]
fn t1904_selection_change_hides_reads_and_cannot_retarget_an_active_read() {
    let (shared, mut panel) = fixture();
    let ctx = egui::Context::default();
    let (first, second) = (tablet("tablet-a"), tablet("tablet-b"));
    click(&mut panel, &ctx, &first, "Read NFC tag");
    let other = frame(&mut panel, &ctx, &second, vec![]);
    assert!(other.has("Reading for another tablet."));
    assert!(
        !other.has("Stop NFC read"),
        "T1904 Stop offered for another tablet"
    );
    panel.start_for(&second);
    assert!(panel.error.is_some(), "T1904 active read was retargeted");
    assert_eq!(shared.borrow().starts.len(), 1);
    finish(&shared, read(b"\x02enA"));
    assert_eq!(frame(&mut panel, &ctx, &second, vec![]).copied, ["A"]);
    assert!(!frame(&mut panel, &ctx, &second, vec![]).has("Copied"));
    assert!(frame(&mut panel, &ctx, &first, vec![]).has("Copied"));
    click(&mut panel, &ctx, &second, "Read NFC tag");
    assert_eq!(
        shared.borrow().closed,
        1,
        "T1904 original controller was not retired"
    );
    frame(&mut panel, &ctx, &second, vec![]);
    assert_eq!(shared.borrow().created, 2);
    assert_eq!(
        shared.borrow().starts[1].serial.as_deref(),
        Some("tablet-b")
    );
}

#[test]
fn t1904_stop_retires_the_attempt_without_copying() {
    let (shared, mut panel) = fixture();
    let ctx = egui::Context::default();
    let selected = tablet("tablet-a");
    click(&mut panel, &ctx, &selected, "Read NFC tag");
    click(&mut panel, &ctx, &selected, "Stop NFC read");
    assert_eq!(shared.borrow().closed, 1);
    assert!(panel.backend.is_none());
    let shown = frame(&mut panel, &ctx, &selected, vec![]);
    assert!(shown.copied.is_empty() && shown.has("Ready to read one tag."));
}

#[test]
fn t1904_refusals_and_textless_reads_are_shown_but_not_copied() {
    let (shared, mut panel) = fixture();
    let ctx = egui::Context::default();
    let selected = tablet("tablet-a");
    click(&mut panel, &ctx, &selected, "Read NFC tag");
    finish(&shared, Outcome::refused(Status::Disabled).unwrap());
    let refused = frame(&mut panel, &ctx, &selected, vec![]);
    assert!(refused.copied.is_empty());
    assert!(refused.has("NFC is off on the tablet"));
    click(&mut panel, &ctx, &selected, "Read NFC tag");
    let empty = Record::new(Tnf::Empty, vec![], vec![], vec![]).unwrap();
    finish(
        &shared,
        Outcome::Read(Tag::new(vec![], NDEF_TECHNOLOGY, vec![empty]).unwrap()),
    );
    let textless = frame(&mut panel, &ctx, &selected, vec![]);
    assert!(textless.copied.is_empty());
    assert!(textless.has("contain no text to copy"));
    shared.borrow_mut().status = NfcStatus {
        state: NfcState::Failed,
        detail: "adb unavailable".into(),
        ..NfcStatus::default()
    };
    assert!(frame(&mut panel, &ctx, &selected, vec![]).has("adb unavailable"));
}

#[test]
fn t1904_unsupported_connection_and_failed_backend_never_start() {
    let (shared, mut panel) = fixture();
    let ctx = egui::Context::default();
    let usb = Identity::UsbPeer(
        blent_config::connection::pairing::PeerId::parse("a".repeat(64)).unwrap(),
    );
    let shown = frame(&mut panel, &ctx, &usb, vec![]);
    assert!(shown.has("NFC reading is unavailable for this connection."));
    panel.start_for(&usb);
    assert!(panel.error.is_some());
    shared.borrow_mut().fail_create = true;
    panel.start_for(&tablet("tablet-a"));
    assert_eq!(panel.error.as_deref(), Some("controller unavailable"));
    assert!(frame(&mut panel, &ctx, &tablet("tablet-a"), vec![]).has("controller unavailable"));
    assert!(shared.borrow().starts.is_empty());
    let default = Panel::default();
    assert_eq!((default.transports)(), transport_capabilities());
}

#[test]
fn t1904_every_controller_state_maps_to_one_workspace_activity() {
    let cases = [
        (NfcState::Idle, Activity::Off),
        (NfcState::Finished, Activity::Off),
        (NfcState::Starting, Activity::Starting),
        (NfcState::Waiting, Activity::Waiting),
        (NfcState::Stopping, Activity::Stopping),
        (NfcState::Failed, Activity::Failed),
    ];
    for (state, expected) in cases {
        assert_eq!(activity(state), expected, "T1904 {state:?}");
    }
}

#[cfg(target_os = "linux")]
#[test]
fn t1904_production_factory_creates_an_idle_closable_controller() {
    let controller = factory().expect("T1904 production NFC controller");
    assert_eq!(controller.status().state, NfcState::Idle);
    assert!(matches!(
        controller.close(),
        Fence::Complete | Fence::Pending(_)
    ));
}
