//! A rotary knob with detents, as on an instrument's front panel.
//!
//! It turns by whole detents and says how many it turned this frame; what a detent
//! means (the next volts per division, 1/50 of a division) is the caller's. It turns
//! by a drag up or right (clockwise) and down or left, by the mouse wheel (a notch a
//! detent; a touchpad's small scrolls add up to a detent, never one each), and by the
//! arrow keys once it has the keyboard (a click or Tab gives it). A click on its
//! centre does what pushing the knob does on a bench scope, when it has a push.

use std::hash::Hash;

use eframe::egui::{
    Align2, Color32, Event, EventFilter, FontId, Id, Key, Modifiers, MouseWheelUnit, Pos2, Rect,
    Response, Role, Sense, Stroke, Ui, Vec2, WidgetInfo,
};

use crate::theme;

/// How far a drag goes for one detent, in points.
pub const DRAG_PER_DETENT: f32 = 12.0;

/// How far a wheel that scrolls by points goes for one detent.
pub const POINTS_PER_DETENT: f32 = 50.0;

/// How far the knob's pointer turns for one detent, in degrees.
const DEGREES_PER_DETENT: f32 = 15.0;

/// The ticks round the knob.
const TICKS: usize = 24;

/// What the knob keeps between frames.
#[derive(Debug, Clone, Copy, Default)]
struct Turning {
    /// The detents this drag has turned so far.
    given: i32,
    /// The wheel since the last whole detent, in detents.
    wheel: f32,
    /// Where its pointer is, in degrees clockwise from the top.
    angle: f32,
}

/// A knob to show: its caption, its value, its look.
#[derive(Debug, Clone)]
pub struct Knob<'a> {
    salt: Id,
    caption: &'a str,
    value: &'a str,
    ring: Option<Color32>,
    size: f32,
    push: Option<&'a str>,
    enabled: bool,
    label: Option<&'a str>,
}

/// What the knob did this frame.
#[derive(Debug)]
pub struct Turned {
    /// The knob itself (its circle).
    pub response: Response,
    /// Detents turned: clockwise positive.
    pub detents: i32,
    /// Whether its centre was clicked (only for a knob with a push).
    pub pushed: bool,
}

impl<'a> Knob<'a> {
    /// A knob captioned `caption` (`SCALE`), showing `value` (`1 V/div`) under it.
    /// Knobs with the same caption in one panel need [`Knob::id_salt`].
    pub fn new(caption: &'a str, value: &'a str) -> Self {
        Self {
            salt: Id::unique(caption),
            caption,
            value,
            ring: None,
            size: 44.0,
            push: None,
            enabled: true,
            label: None,
        }
    }

    /// Tells this knob from others with the same caption.
    pub fn id_salt(mut self, salt: impl Hash + std::fmt::Debug) -> Self {
        self.salt = Id::unique(salt);
        self
    }

    /// The colour of its ring (a selected channel's).
    pub fn ring(mut self, color: Color32) -> Self {
        self.ring = Some(color);
        self
    }

    /// Its diameter, in points.
    pub fn size(mut self, size: f32) -> Self {
        self.size = size;
        self
    }

    /// What a click on its centre does, in words (`50 %`): the knob has a push.
    pub fn push(mut self, what: &'a str) -> Self {
        self.push = Some(what);
        self
    }

    /// Whether it can be turned.
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// What it is called for a screen reader and for tests, when its caption does not
    /// tell it from others (`Vertical SCALE`).
    pub fn label(mut self, label: &'a str) -> Self {
        self.label = Some(label);
        self
    }

    /// The room a knob of diameter `size` takes: its caption, the knob, and its value.
    pub fn footprint(size: f32) -> Vec2 {
        let f = size / 44.0;
        Vec2::new(size.max(64.0 * f), 16.0 * f + size + 10.0 * f + 18.0 * f)
    }

    /// Draws it and reads what was done to it.
    pub fn show(self, ui: &mut Ui) -> Turned {
        let colors = theme::of(ui.ctx());
        // Everything but the circle grows with it from its 44-point size.
        let f = self.size / 44.0;
        let caption_font = FontId::proportional(12.0 * f);
        let value_font = FontId::monospace(12.0 * f);
        let (outer, _) = ui.allocate_exact_size(Knob::footprint(self.size), Sense::hover());
        let circle = Rect::from_center_size(
            Pos2::new(outer.center().x, outer.top() + 21.0 * f + 0.5 * self.size),
            Vec2::splat(self.size),
        );
        let id = ui.scope_id().with(self.salt);
        let sense = if self.enabled {
            Sense::click_and_drag()
        } else {
            Sense::hover()
        };
        let response = ui.interact(circle, id, sense);
        let caption = self.label.unwrap_or(self.caption).to_string();
        let enabled = self.enabled;
        response.widget_info(|| WidgetInfo::labeled(Role::Slider, enabled, &caption));
        let mut state: Turning = ui.data(|d| d.get_temp(id)).unwrap_or_default();
        let mut detents = 0;
        let mut pushed = false;
        if self.enabled {
            if response.clicked() || response.drag_started() {
                response.request_focus();
            }
            // A drag: up or right turns clockwise. It is measured from where the
            // button went down, so the few points before egui calls it a drag count.
            if response.drag_started() {
                state.given = 0;
            }
            if response.dragged()
                && let (Some(origin), Some(pos)) = (
                    ui.input(|i| i.pointer.press_origin()),
                    response.interact_pointer_pos(),
                )
            {
                let along = (pos.x - origin.x) - (pos.y - origin.y);
                let whole = (along / DRAG_PER_DETENT).trunc() as i32;
                detents += whole - state.given;
                state.given = whole;
            }
            // The wheel, while the pointer is on it.
            if response.hovered() {
                let turn: f32 = ui.input(|i| {
                    i.raw
                        .events
                        .iter()
                        .map(|e| match e {
                            Event::MouseWheel { unit, delta, .. } => {
                                let along = delta.y + delta.x;
                                match unit {
                                    MouseWheelUnit::Line | MouseWheelUnit::Page => along,
                                    MouseWheelUnit::Point => along / POINTS_PER_DETENT,
                                }
                            }
                            _ => 0.0,
                        })
                        .sum()
                });
                if turn != 0.0 {
                    state.wheel += turn;
                    let whole = state.wheel.trunc();
                    state.wheel -= whole;
                    detents += whole as i32;
                    // The wheel turns the knob, not what is round it.
                    ui.input_mut(|i| i.smooth_scroll_delta = Vec2::ZERO);
                }
            } else {
                state.wheel = 0.0;
            }
            // The arrow keys, once it has the keyboard.
            if response.has_focus() {
                // The arrows are its own: egui would otherwise move the keyboard to the
                // next widget that way.
                ui.memory_mut(|m| {
                    m.set_focus_lock_filter(
                        id,
                        EventFilter {
                            horizontal_arrows: true,
                            vertical_arrows: true,
                            ..EventFilter::default()
                        },
                    );
                });
                ui.input_mut(|i| {
                    for (key, step) in [
                        (Key::ArrowUp, 1),
                        (Key::ArrowRight, 1),
                        (Key::ArrowDown, -1),
                        (Key::ArrowLeft, -1),
                    ] {
                        while i.consume_key(Modifiers::NONE, key) {
                            detents += step;
                        }
                    }
                });
            }
            // A click on its centre pushes it.
            if self.push.is_some()
                && response.clicked()
                && response
                    .interact_pointer_pos()
                    .is_some_and(|p| p.distance(circle.center()) <= cap_radius(self.size))
            {
                pushed = true;
            }
        }
        state.angle = (state.angle + detents as f32 * DEGREES_PER_DETENT).rem_euclid(360.0);
        ui.data_mut(|d| d.insert_temp(id, state));
        if ui.is_rect_visible(outer) {
            let painter = ui.painter();
            painter.text(
                Pos2::new(outer.center().x, outer.top()),
                Align2::CENTER_TOP,
                self.caption,
                caption_font,
                colors.weak,
            );
            let centre = circle.center();
            let r = 0.5 * self.size;
            for k in 0..TICKS {
                let a = (k as f32 / TICKS as f32) * std::f32::consts::TAU;
                let dir = Vec2::new(a.sin(), -a.cos());
                painter.line_segment(
                    [centre + dir * (r + 2.0), centre + dir * (r + 5.0)],
                    Stroke::new(1.0, colors.line),
                );
            }
            let focused = response.has_focus();
            let fill = if !self.enabled {
                colors.raised
            } else if response.is_pointer_button_down_on() {
                colors.raised_active
            } else if response.hovered() {
                colors.raised_hover
            } else {
                colors.raised_active
            };
            painter.circle_filled(centre, r, fill);
            let (ring_width, ring) = if focused {
                (2.5, colors.touch)
            } else {
                (2.0, self.ring.unwrap_or(colors.line))
            };
            painter.circle_stroke(centre, r - 1.0, Stroke::new(ring_width, ring));
            let a = state.angle.to_radians();
            let dir = Vec2::new(a.sin(), -a.cos());
            let ink = if self.enabled {
                colors.text
            } else {
                colors.weak
            };
            painter.line_segment(
                [
                    centre + dir * (cap_radius(self.size) + 1.0),
                    centre + dir * (r - 5.0),
                ],
                Stroke::new(2.5, ink),
            );
            // The centre cap: orange when the pointer is on a knob that pushes.
            let on_cap = self.push.is_some()
                && self.enabled
                && response
                    .hover_pos()
                    .is_some_and(|p| p.distance(centre) <= cap_radius(self.size));
            painter.circle(
                centre,
                cap_radius(self.size),
                colors.raised,
                Stroke::new(1.0, if on_cap { colors.touch } else { colors.line }),
            );
            painter.text(
                Pos2::new(outer.center().x, circle.bottom() + 6.0 * f),
                Align2::CENTER_TOP,
                self.value,
                value_font,
                ink,
            );
        }
        let push = self
            .push
            .map(|what| format!(" Click its centre: {what}."))
            .unwrap_or_default();
        let response = response.on_hover_text(format!(
            "{}: {}. Turn it: drag up or down, the mouse wheel, or the arrow keys once \
             clicked.{push}",
            self.caption, self.value
        ));
        Turned {
            response,
            detents,
            pushed,
        }
    }
}

/// The radius of a knob's centre cap, the part a click pushes.
fn cap_radius(size: f32) -> f32 {
    0.2 * size
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_cap_is_well_inside_the_knob() {
        assert!(super::cap_radius(44.0) < 0.5 * 44.0 - 8.0);
    }
}
