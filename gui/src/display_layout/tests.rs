//! T2816. A simulated consumer receives only explicit valid requests.
use super::*;
use blent_config::{display_layout::Assignment, input_mapping::Rotation, tablets::Identity};
use egui::{Event, Modifiers};

fn fake() -> Snapshot {
    let output = |key, x, y, w, h| Output {
        key,
        stable: None,
        label: format!("Screen {key}"),
        bounds: Rect {
            x,
            y,
            width: w,
            height: h,
        },
        pixels: (w as u32, h as u32),
        scale: (1, 1),
        rotation: Rotation::Identity,
        primary: key == 1,
        mirror: None,
    };
    Snapshot {
        revision: 1,
        outputs: vec![
            output(1, 0, 0, 3840, 2160),
            output(2, -1280, 1360, 1280, 800),
        ],
        unavailable: None,
        assignment: Some(Assignment {
            tablet: Identity::Adb("fixture".into()),
            generation: 4,
            output: 2,
        }),
    }
}

#[derive(Default)]
struct Fixture {
    editor: Editor,
    ctx: egui::Context,
    text: Vec<(String, egui::Rect)>,
    applied: Vec<Request>,
}

impl Fixture {
    fn frame(&mut self, s: &Snapshot, events: Vec<Event>) {
        let input = egui::RawInput {
            events,
            screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, Vec2::new(720., 500.))),
            ..Default::default()
        };
        let out = self.ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                if let Some(request) = self.editor.show(ui, s) {
                    self.applied.push(request);
                }
            });
        });
        self.text.clear();
        for shape in out.shapes {
            crate::test_shapes::collect_text_rects(&shape.shape, &mut self.text);
        }
    }
    fn at(&self, text: &str) -> Pos2 {
        self.text
            .iter()
            .find(|(t, _)| t == text)
            .unwrap_or_else(|| panic!("{text} missing {:?}", self.text))
            .1
            .center()
    }
    fn button(&mut self, s: &Snapshot, pos: Pos2, pressed: bool) {
        self.frame(
            s,
            vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    pressed,
                    button: egui::PointerButton::Primary,
                    modifiers: Modifiers::NONE,
                },
            ],
        );
    }
    fn click(&mut self, s: &Snapshot, text: &str) {
        self.frame(s, vec![]);
        let pos = self.at(text);
        self.button(s, pos, true);
        self.button(s, pos, false);
    }
}

#[test]
fn t2816_drag_cancel_and_apply() {
    let s = fake();
    let mut f = Fixture::default();
    f.frame(&s, vec![]);
    let tablet = f.at("2");
    let primary = f.at("1");
    assert!(tablet.x < primary.x && tablet.y > primary.y);
    let goal = Pos2::new(primary.x * 2. - tablet.x, tablet.y);
    f.button(&s, tablet, true);
    f.frame(&s, vec![Event::PointerMoved(goal)]);
    f.button(&s, goal, false);
    assert_eq!(f.editor.draft.unwrap().edge, Position::Right);
    f.click(&s, "Cancel");
    assert!(f.editor.draft.is_none());
    f.click(&s, "Above");
    assert!(f.applied.is_empty());
    f.editor.draft.as_mut().unwrap().offset = 0;
    f.click(&s, "Apply layout");
    assert_eq!(f.applied.len(), 1);
    assert_eq!(s.plan(&f.applied[0]).unwrap().bounds.y, -800);
}

#[test]
fn t2816_keyboard_and_disappearing_outputs() {
    let mut f = Fixture::default();
    let mut s = fake();
    f.click(&s, "2");
    f.frame(
        &s,
        vec![Event::Key {
            key: Key::ArrowUp,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }],
    );
    assert_eq!(f.editor.draft.unwrap().edge, Position::Above);
    s.revision += 1;
    s.outputs.pop();
    s.assignment = None;
    f.frame(&s, vec![]);
    assert!(f.editor.draft.is_none());
    s.outputs.clear();
    f.frame(&s, vec![]);
    assert!(f.applied.is_empty());
}

#[test]
fn t2816_read_only_and_invalid_draft() {
    let mut s = fake();
    let mut f = Fixture::default();
    s.unavailable = Some("Read only".into());
    f.frame(&s, vec![]);
    f.at("Read only");
    s.unavailable = None;
    f.frame(&s, vec![]);
    f.editor.draft = Some(Placement {
        anchor: 1,
        edge: Position::Below,
        offset: i64::MAX,
    });
    f.click(&s, "Apply layout");
    assert!(f.applied.is_empty());
    s.outputs.remove(0);
    f.frame(&s, vec![]);
    f.at("No other display has a free edge.");
}

#[test]
fn t2816_choose_secondary_anchor_without_moving_other_screens() {
    let mut s = fake();
    let mut secondary = s.outputs[0].clone();
    secondary.key = 3;
    secondary.primary = false;
    secondary.bounds.x = 3840;
    secondary.label = "External".into();
    s.outputs.push(secondary);
    let mut f = Fixture::default();
    f.click(&s, "1 · Screen 1");
    f.click(&s, "3 · External");
    assert_eq!(f.editor.draft.unwrap().anchor, 3);
    f.click(&s, "Right");
    assert!(f.applied.is_empty());
    f.click(&s, "Apply layout");
    let bounds = s.plan(&f.applied[0]).unwrap().bounds;
    assert_eq!((bounds.x, bounds.y), (7680, 1360));
}
