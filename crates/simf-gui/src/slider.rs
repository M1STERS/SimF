//! The slider of a live run's sheet: beside the part with a knob (a potentiometer) that was
//! clicked, where it covers the least of the drawing. The other knobs' values are written
//! beside them the same way.
//!
//! Where one goes is decided from what the sheet draws, so it stays by its part while the
//! view is moved. It keeps a size that can be worked when the sheet is zoomed out: it then
//! covers more of the sheet, and may go to another side.

use std::sync::Arc;

use eframe::egui::{
    Align2, Color32, CornerRadius, EventFilter, FontId, Galley, Id, Key, Modifiers, Painter, Pos2,
    Rect, Response, Sense, Stroke, StrokeKind, Ui, Vec2, WidgetInfo,
};

use crate::canvas::knob_text;
use crate::theme;

/// A slider's size, in grid units (its unit is held within [`UNIT`] on the screen).
pub const SIZE: Vec2 = Vec2::new(8.8, 1.4);

/// The room for the value of a knob whose slider is closed, in the same units.
pub const VALUE_SIZE: Vec2 = Vec2::new(2.2, 1.0);

/// The pixels its grid unit takes on the screen, whatever the zoom: small enough to stay
/// by its part, large enough to be worked.
const UNIT: std::ops::RangeInclusive<f32> = 16.0..=30.0;

/// Where its track starts and ends along it, in its units; the value is after it.
const TRACK: (f32, f32) = (0.8, 5.3);

/// The room right of the value, and the least between it and the handle, in its units.
const MARGIN: f32 = 0.6;

/// The room for a date or a time, in the same units.
pub const TYPED_SIZE: Vec2 = Vec2::new(4.9, 1.0);

/// How much slower the handle goes than the pointer with Shift held.
const FINE: f32 = 10.0;

/// How far from its part it may be, in grid units, nearest first.
const GAPS: [f32; 3] = [0.6, 1.8, 3.0];

/// The pixels a slider's unit takes with the sheet at `scale` pixels a grid unit.
fn unit(scale: f32) -> f32 {
    scale.clamp(*UNIT.start(), *UNIT.end())
}

/// `at`, on the sheet in grid units, on the screen: the sheet's origin at `origin`, `scale`
/// pixels a grid unit.
pub fn on_screen(at: Rect, origin: Pos2, scale: f32) -> Rect {
    let to = |p: Pos2| origin + p.to_vec2() * scale;
    Rect::from_min_max(to(at.min), to(at.max))
}

/// Where a slider (or a value: its `size`) goes by the part whose body is `body`, in grid
/// units, with the sheet at `scale`: the place that covers the least of `taken`, inside `room` if it can. The nearest
/// wins, below before above, right, left.
pub fn place(body: Rect, taken: &[Rect], room: Rect, size: Vec2, scale: f32) -> Rect {
    let size = size * unit(scale) / scale;
    let area = |r: Rect| r.width().max(0.0) * r.height().max(0.0);
    let mut best: Option<(f32, Rect)> = None;
    for gap in GAPS {
        let (across, down) = (Vec2::new(gap, 0.0), Vec2::new(0.0, gap));
        for (align, edge) in [
            (Align2::CENTER_TOP, body.center_bottom() + down),
            (Align2::CENTER_BOTTOM, body.center_top() - down),
            (Align2::LEFT_CENTER, body.right_center() + across),
            (Align2::RIGHT_CENTER, body.left_center() - across),
        ] {
            let at = align.anchor_size(edge, size);
            let covered: f32 = taken.iter().map(|t| area(at.intersect(*t))).sum();
            let outside = area(at) - area(at.intersect(room));
            let cost = covered + outside;
            if best.is_none_or(|(least, _)| cost < least - 1e-3) {
                best = Some((cost, at));
            }
        }
    }
    best.expect("there are places to choose from").1
}

/// A drag of a slider's handle.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Drag {
    /// The value the pointer asks for: past an end, the handle waits there for it.
    value: f64,
    /// Where the pointer was.
    x: f32,
}

/// A slider to work and draw: its frame on the screen and its value.
#[derive(Debug, Clone, Copy)]
pub struct Slider {
    pub frame: Rect,
    pub value: f64,
    pub min: f64,
    pub max: f64,
}

impl Slider {
    fn unit(&self) -> f32 {
        self.frame.height() / SIZE.y
    }

    /// The track's two ends.
    fn track(&self) -> (Pos2, Pos2) {
        let at = |x: f32| Pos2::new(self.frame.left() + x * self.unit(), self.frame.center().y);
        (at(TRACK.0), at(TRACK.1))
    }

    fn handle_radius(&self) -> f32 {
        0.42 * self.unit()
    }

    /// Where the handle is.
    pub fn handle(&self) -> Pos2 {
        let (from, to) = self.track();
        let part = (self.value - self.min) / (self.max - self.min);
        from + (to - from) * part.clamp(0.0, 1.0) as f32
    }

    /// The value for a handle at `x`.
    fn value_at(&self, x: f32) -> f64 {
        let (from, to) = self.track();
        self.min + f64::from((x - from.x) / (to.x - from.x)) * (self.max - self.min)
    }

    /// Reads the pointer and the keys, `drag` being the drag going on: a press on the handle
    /// takes it, a press elsewhere brings it there; then it goes with the pointer, ten
    /// times slower with Shift (a press with Alt is a probe's). The arrow keys turn it by `step`, Home and End to its ends.
    /// The value asked for (not held within the range), if any.
    pub fn work(
        &self,
        ui: &Ui,
        response: &Response,
        drag: &mut Option<Drag>,
        step: f64,
    ) -> Option<f64> {
        let (origin, shift, alt, down) = ui.input(|i| {
            (
                i.pointer.press_origin(),
                i.modifiers.shift,
                i.modifiers.alt,
                i.pointer.primary_down(),
            )
        });
        let mut asked = None;
        let held = response.is_pointer_button_down_on() && down;
        // A click may be pressed and released within a frame.
        if (held || response.clicked()) && drag.is_none() && !alt {
            let x = origin
                .or(response.interact_pointer_pos())
                .map_or(self.handle().x, |p| p.x);
            let on_handle = (x - self.handle().x).abs() <= self.handle_radius() + 2.0;
            let value = if on_handle {
                self.value
            } else {
                self.value_at(x).clamp(self.min, self.max)
            };
            *drag = Some(Drag { value, x });
            asked = Some(value);
            response.request_focus();
        }
        if let (Some(d), Some(pos)) = (drag.as_mut(), response.interact_pointer_pos()) {
            let slower = if shift { FINE } else { 1.0 };
            let turn = self.value_at(self.track().0.x + (pos.x - d.x) / slower) - self.min;
            d.x = pos.x;
            if turn != 0.0 {
                d.value += turn;
                asked = Some(d.value);
            }
        }
        if !down {
            *drag = None;
        }
        if response.has_focus() {
            // The arrows are its own: egui would otherwise move the keyboard to the next
            // widget that way.
            ui.memory_mut(|m| {
                m.set_focus_lock_filter(
                    response.id,
                    EventFilter {
                        horizontal_arrows: true,
                        vertical_arrows: true,
                        ..EventFilter::default()
                    },
                );
            });
            ui.input_mut(|i| {
                for (key, turn) in [
                    (Key::ArrowUp, step),
                    (Key::ArrowRight, step),
                    (Key::ArrowDown, -step),
                    (Key::ArrowLeft, -step),
                ] {
                    while i.consume_key(Modifiers::NONE, key) {
                        asked = Some(asked.unwrap_or(self.value) + turn);
                    }
                }
                for (key, end) in [(Key::Home, self.min), (Key::End, self.max)] {
                    if i.consume_key(Modifiers::NONE, key) {
                        asked = Some(end);
                    }
                }
            });
        }
        asked
    }

    /// Its place for the pointer and the keyboard, called `name`, on the canvas `sheet`.
    pub fn sense(&self, ui: &Ui, id: Id, sheet: Rect, name: &str) -> Response {
        let response = ui.interact(self.frame.intersect(sheet), id, Sense::click_and_drag());
        response.widget_info(|| WidgetInfo::slider(true, self.value, name));
        response
    }

    /// Draws it.
    pub fn draw(&self, painter: &Painter, response: &Response) {
        let colors = theme::of(painter.ctx());
        let unit = self.unit();
        let round = CornerRadius::same((0.5 * self.frame.height()) as u8);
        let focused = response.has_focus();
        let edge = if focused { colors.touch } else { colors.line };
        painter.rect(
            self.frame,
            round,
            colors.raised,
            Stroke::new(1.0, edge),
            StrokeKind::Inside,
        );
        let (from, to) = self.track();
        let handle = self.handle();
        let width = 0.22 * unit;
        painter.line_segment([from, to], Stroke::new(width, colors.line));
        painter.line_segment([from, handle], Stroke::new(width, colors.touch));
        let worked = response.hovered() || response.is_pointer_button_down_on();
        let radius = self.handle_radius() + if worked { 1.0 } else { 0.0 };
        painter.circle(
            handle,
            radius,
            colors.touch,
            Stroke::new(2.0, colors.raised),
        );
        let text = self.value_text(painter, colors.touch);
        let end = Pos2::new(self.frame.right() - MARGIN * unit, self.frame.center().y);
        let at = Align2::RIGHT_CENTER.anchor_size(end, text.size());
        painter.galley(at.min, text, colors.touch);
    }

    /// The value, as large as fits right of the handle at the end of its travel.
    fn value_text(&self, painter: &Painter, color: Color32) -> Arc<Galley> {
        let unit = self.unit();
        let lay =
            |size| painter.layout_no_wrap(knob_text(self.value), FontId::monospace(size), color);
        let size = 0.62 * unit + 1.0;
        let text = lay(size);
        let room = self.frame.right()
            - MARGIN * unit
            - (self.track().1.x + self.handle_radius() + 0.2 * unit);
        if text.size().x <= room {
            return text;
        }
        lay(size * 0.98 * room / text.size().x)
    }
}

/// Writes `value` in `frame`, for a knob whose slider is closed, a date or a time.
pub fn draw_value(painter: &Painter, frame: Rect, value: String) {
    let colors = theme::of(painter.ctx());
    let font = FontId::monospace(0.62 * frame.height() / VALUE_SIZE.y + 1.0);
    let text = painter.layout_no_wrap(value, font, colors.touch);
    let at = Align2::CENTER_CENTER.anchor_size(frame.center(), text.size());
    painter.rect_filled(at.expand(1.5), 2.0, colors.sheet.gamma_multiply(0.85));
    painter.galley(at.min, text, colors.touch);
}

/// What the pointer over a slider says: the part's `name` and the parameter it sets.
pub fn hint(name: &str) -> String {
    format!(
        "{name}: drag it, or click where it should go. Shift: ten times finer. The wheel or \
         the arrow keys: 1 % at a time."
    )
}

#[cfg(test)]
mod tests {
    use eframe::egui;

    use super::*;

    const ROOM: Rect = Rect {
        min: egui::pos2(-50.0, -50.0),
        max: egui::pos2(50.0, 50.0),
    };

    fn assert_near(at: Pos2, expected: Pos2, what: &str) {
        assert!((at - expected).length() < 1e-4, "{what}: {at:?}");
    }

    fn body() -> Rect {
        Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(2.0, 4.0))
    }

    #[test]
    fn it_goes_below_its_part_when_nothing_is_there() {
        let at = place(body(), &[], ROOM, SIZE, 20.0);
        assert_near(at.center_top(), egui::pos2(1.0, 4.6), "below");
        assert!((at.size() - SIZE).length() < 1e-4);
    }

    #[test]
    fn it_keeps_off_what_is_drawn_and_in_the_room() {
        let below = Rect::from_min_max(egui::pos2(-9.0, 4.2), egui::pos2(9.0, 12.0));
        let at = place(body(), &[below], ROOM, SIZE, 20.0);
        assert_near(at.center_bottom(), egui::pos2(1.0, -0.6), "above");
        // A ground under the part: past it, not on it.
        let ground = Rect::from_min_max(egui::pos2(-0.7, 4.0), egui::pos2(0.7, 5.2));
        let above = Rect::from_min_max(egui::pos2(-9.0, -12.0), egui::pos2(9.0, -0.2));
        let right = Rect::from_min_max(egui::pos2(2.0, 0.0), egui::pos2(20.0, 4.0));
        let left = Rect::from_min_max(egui::pos2(-20.0, 0.0), egui::pos2(0.0, 4.0));
        let at = place(body(), &[ground, above, right, left], ROOM, SIZE, 20.0);
        assert_near(at.center_top(), egui::pos2(1.0, 5.8), "below the ground");
        // The sheet ends just under the part.
        let room = Rect::from_min_max(egui::pos2(-50.0, -50.0), egui::pos2(50.0, 4.5));
        let at = place(body(), &[], room, SIZE, 20.0);
        assert_near(at.center_bottom(), egui::pos2(1.0, -0.6), "inside");
    }

    #[test]
    fn on_the_screen_it_stays_by_its_part_and_large_enough_to_work() {
        for (scale, unit) in [(4.0, 16.0), (20.0, 20.0), (64.0, 30.0)] {
            let at = place(body(), &[], ROOM, SIZE, scale);
            let at = on_screen(at, egui::pos2(100.0, 50.0), scale);
            assert!((at.size() - SIZE * unit).length() < 1e-2, "at {scale}");
            let edge = egui::pos2(100.0 + scale, 50.0 + 4.6 * scale);
            assert!((at.center_top() - edge).length() < 1e-2, "at {scale}");
        }
    }

    #[test]
    fn the_handle_is_where_the_value_is() {
        let mut s = Slider {
            frame: Rect::from_min_size(egui::pos2(10.0, 10.0), SIZE * 20.0),
            value: 1.0,
            min: 1.0,
            max: 5.0,
        };
        let (from, to) = s.track();
        assert_eq!(s.handle(), from);
        s.value = 4.0;
        assert!((s.handle().x - (from.x + 0.75 * (to.x - from.x))).abs() < 1e-3);
        assert!((s.value_at(s.handle().x) - 4.0).abs() < 1e-5);
        s.value = 9.0;
        assert_eq!(s.handle(), to, "held at its end");
    }

    #[test]
    fn the_value_is_clear_of_the_handle_at_the_end_of_its_travel() {
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            for unit in [16.0, 20.0, 30.0] {
                for value in [1.0, 10.0, 1000.0, -1000.0] {
                    let s = Slider {
                        frame: Rect::from_min_size(egui::pos2(10.0, 10.0), SIZE * unit),
                        value,
                        min: value - 1.0,
                        max: value,
                    };
                    let text = s.value_text(ui.painter(), theme::of(ui.ctx()).touch);
                    let left = s.frame.right() - MARGIN * unit - text.size().x;
                    let handle = s.handle().x + s.handle_radius() + 1.0;
                    assert!(left > handle, "{value} at {unit}: {left} {handle}");
                }
            }
        });
        out.textures_delta.clear();
    }
}
