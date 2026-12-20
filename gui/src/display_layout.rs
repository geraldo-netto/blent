//! T2816. Paint and edit a snapshot. Only an explicit Apply returns a request.
use blent_config::{
    display_layout::{Output, Placement, Rect, Request, Snapshot},
    Position,
};
use eframe::egui::{self, Align2, Key, Pos2, Sense, Ui, Vec2};

#[derive(Default)]
pub(crate) struct Editor {
    scene: Option<Snapshot>,
    draft: Option<Placement>,
    drag: Option<(Rect, Pos2)>,
}

struct Canvas {
    area: egui::Rect,
    origin: (i64, i64),
    scale: f64,
}

impl Canvas {
    // Fit against the fixed screens with one tablet of space for every edge.
    // The draft never affects this transform while dragging.
    fn new(area: egui::Rect, s: &Snapshot, tablet: Option<&Output>) -> Self {
        let first = s.outputs[0].bounds;
        let (mut x, mut y, mut right, mut bottom) = (
            first.x,
            first.y,
            first.x + first.width,
            first.y + first.height,
        );
        for b in s.outputs.iter().map(|o| o.bounds) {
            x = x.min(b.x);
            y = y.min(b.y);
            right = right.max(b.x + b.width);
            bottom = bottom.max(b.y + b.height);
        }
        let (w, h) = tablet.map_or((0, 0), |t| (t.bounds.width, t.bounds.height));
        let width = (right - x + 2 * w) as f64;
        let height = (bottom - y + 2 * h) as f64;
        let scale = (f64::from(area.width().max(1.0)) / width)
            .min(f64::from(area.height().max(1.0)) / height);
        let size = Vec2::new((width * scale) as f32, (height * scale) as f32);
        Self {
            area: egui::Rect::from_center_size(area.center(), size),
            origin: (x - w, y - h),
            scale,
        }
    }

    fn screen(&self, b: Rect) -> egui::Rect {
        let delta = Vec2::new(
            ((b.x - self.origin.0) as f64 * self.scale) as f32,
            ((b.y - self.origin.1) as f64 * self.scale) as f32,
        );
        let size = Vec2::new(
            (b.width as f64 * self.scale) as f32,
            (b.height as f64 * self.scale) as f32,
        );
        egui::Rect::from_min_size(self.area.min + delta, size)
    }

    fn snap(&self, s: &Snapshot, b: Rect, delta: Vec2) -> Option<Placement> {
        let logical = |v: f32| (f64::from(v) / self.scale).round() as i64;
        s.snap(
            b.x.saturating_add(logical(delta.x)),
            b.y.saturating_add(logical(delta.y)),
            logical(6.).min(u32::MAX.into()),
        )
        .ok()
    }
}

fn paint(ui: &Ui, rect: egui::Rect, number: usize, selected: bool) {
    let v = ui.visuals();
    let (fill, ink) = if selected {
        (v.selection.bg_fill, v.selection.stroke.color)
    } else {
        (v.widgets.inactive.bg_fill, v.text_color())
    };
    let painter = ui.painter().with_clip_rect(rect);
    painter.rect_filled(rect.shrink(1.), 3., fill);
    painter.rect_stroke(
        rect.shrink(1.),
        3.,
        egui::Stroke::new(1_f32, ink),
        egui::StrokeKind::Inside,
    );
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        number,
        egui::TextStyle::Button.resolve(ui.style()),
        ink,
    );
}

fn edge_key(ui: &Ui) -> Option<Position> {
    ui.input(|i| {
        [
            (Key::ArrowLeft, Position::Left),
            (Key::ArrowRight, Position::Right),
            (Key::ArrowUp, Position::Above),
            (Key::ArrowDown, Position::Below),
        ]
        .into_iter()
        .find_map(|(key, edge)| i.key_pressed(key).then_some(edge))
    })
}

fn label(index: usize, o: &Output) -> String {
    format!("{} · {}", index + 1, o.label)
}

impl Editor {
    pub(crate) fn reset(&mut self) {
        self.draft = None;
        self.drag = None;
    }

    fn track(&mut self, s: &Snapshot) -> bool {
        if self.scene.as_ref() == Some(s) {
            return false;
        }
        let stale = self.draft.is_some();
        self.reset();
        self.scene = Some(s.clone());
        stale
    }

    pub(crate) fn show(&mut self, ui: &mut Ui, s: &Snapshot) -> Option<Request> {
        ui.strong("Display layout");
        if let Err(message) = s.validate() {
            self.reset();
            ui.label(message);
            return None;
        }
        if self.track(s) {
            ui.label("Displays changed. Review the new layout.");
        }
        let tablet = s.tablet();
        self.draw(ui, s, tablet.ok());
        let tablet = match tablet {
            Ok(t) => t,
            Err(reason) => {
                ui.label(s.unavailable.as_deref().unwrap_or(reason));
                return None;
            }
        };
        let Some(initial) = self
            .draft
            .or_else(|| s.snap(tablet.bounds.x, tablet.bounds.y, 0).ok())
        else {
            ui.label("No other display has a free edge.");
            return None;
        };
        self.controls(ui, s, tablet, initial);
        self.actions(ui, s)
    }

    fn draw(&mut self, ui: &mut Ui, s: &Snapshot, tablet: Option<&Output>) {
        let (area, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 165.), Sense::hover());
        ui.painter()
            .rect_filled(area, 4., ui.visuals().extreme_bg_color);
        let canvas = Canvas::new(area.shrink(6.), s, tablet);
        for (i, o) in s.outputs.iter().enumerate() {
            if Some(o) == tablet || s.outputs[..i].iter().any(|other| other.bounds == o.bounds) {
                continue;
            }
            let screen = canvas.screen(o.bounds);
            paint(ui, screen, i + 1, false);
            ui.interact(screen, ui.id().with(("screen", o.key)), Sense::hover())
                .on_hover_text(label(i, o));
        }
        if let Some(t) = tablet {
            self.interact(ui, s, t, &canvas);
        }
    }

    fn interact(&mut self, ui: &mut Ui, s: &Snapshot, t: &Output, canvas: &Canvas) {
        let b = self
            .draft
            .and_then(|p| s.request(p).ok())
            .and_then(|r| s.plan(&r).ok())
            .map_or(t.bounds, |p| p.bounds);
        let screen = canvas.screen(b);
        let number = s.outputs.iter().position(|o| o.key == t.key).unwrap() + 1;
        paint(ui, screen, number, true);
        let response = ui
            .interact(screen, ui.id().with("tablet"), Sense::click_and_drag())
            .on_hover_cursor(egui::CursorIcon::Grab)
            .on_hover_text(&t.label);
        self.drag_with_pointer(s, canvas, b, &response);
        self.keyboard(ui, s, canvas, b, &response);
    }

    fn drag_with_pointer(
        &mut self,
        s: &Snapshot,
        canvas: &Canvas,
        b: Rect,
        response: &egui::Response,
    ) {
        if response.drag_started() {
            self.drag = response
                .ctx
                .input(|i| i.pointer.press_origin())
                .map(|pos| (b, pos));
        }
        if let (Some((origin, start)), Some(pos)) = (self.drag, response.interact_pointer_pos()) {
            self.draft = canvas.snap(s, origin, pos - start);
            response.ctx.request_repaint();
        }
        if !response.dragged() {
            self.drag = None;
        }
    }
    fn keyboard(
        &mut self,
        ui: &Ui,
        s: &Snapshot,
        canvas: &Canvas,
        b: Rect,
        response: &egui::Response,
    ) {
        if response.clicked() {
            response.request_focus();
        }
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                response.id,
                egui::EventFilter {
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    ..Default::default()
                },
            )
        });
        if response.has_focus() {
            if let Some(edge) = edge_key(ui) {
                self.draft = self
                    .draft
                    .or_else(|| canvas.snap(s, b, Vec2::ZERO))
                    .map(|p| Placement {
                        edge,
                        offset: 0,
                        ..p
                    });
            }
        }
    }

    fn controls(&mut self, ui: &mut Ui, s: &Snapshot, tablet: &Output, mut choice: Placement) {
        ui.label(format!(
            "Drag {} or select an edge and offset.",
            tablet.label
        ));
        let original = choice;
        ui.horizontal_wrapped(|ui| {
            let title = ui.label("Anchor").id;
            let name = s
                .outputs
                .iter()
                .enumerate()
                .find(|(_, o)| o.key == choice.anchor)
                .map(|(i, o)| label(i, o))
                .unwrap_or_default();
            crate::accessibility::choice(ui, title, "layout-anchor", &name, |ui| {
                for (i, o) in s
                    .outputs
                    .iter()
                    .enumerate()
                    .filter(|(_, o)| o.key != tablet.key)
                {
                    ui.selectable_value(&mut choice.anchor, o.key, label(i, o));
                }
            });
            for (edge, text) in [
                (Position::Left, "Left"),
                (Position::Right, "Right"),
                (Position::Above, "Above"),
                (Position::Below, "Below"),
            ] {
                ui.selectable_value(&mut choice.edge, edge, text);
            }
            let title = ui.label("Offset").id;
            ui.add(egui::DragValue::new(&mut choice.offset))
                .labelled_by(title);
        });
        if original != choice {
            self.draft = Some(choice);
        }
    }

    fn actions(&mut self, ui: &mut Ui, s: &Snapshot) -> Option<Request> {
        let request = self.draft.and_then(|p| match s.request(p) {
            Ok(request) => Some(request),
            Err(reason) => {
                ui.label(reason);
                None
            }
        });
        let changed = request
            .as_ref()
            .is_some_and(|r| s.plan(r).is_ok_and(|plan| !plan.unchanged));
        ui.horizontal(|ui| {
            if ui
                .add_enabled(changed, egui::Button::new("Apply layout"))
                .clicked()
            {
                self.reset();
                return request;
            }
            if ui
                .add_enabled(self.draft.is_some(), egui::Button::new("Cancel"))
                .clicked()
            {
                self.reset();
            }
            None
        })
        .inner
    }
}

#[cfg(test)]
mod tests;
