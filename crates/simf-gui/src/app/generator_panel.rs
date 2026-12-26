//! A signal generator's front panel, laid out and worked as a bench DDS function
//! generator is: a display with the values and one period of the wave, soft keys under
//! it to choose the value, waveform keys, a knob on a lit digit with ◀ ▶, a keypad with
//! unit keys, and OUTPUT. It is drawn at its own size ([`PANEL`]) and scaled to its
//! room, in the drawer's Instruments tab or in a window of its own, in the scope panel's
//! style.

use std::collections::HashMap;

use eframe::egui::{
    self, Align2, Color32, FontId, Pos2, Role, Sense, Stroke, StrokeKind, Ui, Vec2, WidgetInfo,
    text::{LayoutJob, TextFormat},
};
use simf_core::waveform::Shape;
use simf_schematic::ItemId;

use super::SimfApp;
use super::generator::{GeneratorKey, generator_of};
use super::scope_panel::{Layout, Look, MAX_SCALE, MIN_SCALE};
use crate::canvas::GeneratorFace;
use crate::run::generator::{Field, Value, one_period, soft_keys};
use crate::theme::{self, Palette};

/// The panel's own size, in points; it is scaled to the room it has.
pub const PANEL: Vec2 = Vec2::new(760.0, 284.0);

/// How long a note (`max 10 MHz`) stays on the display, in seconds.
pub const NOTE_SECONDS: f64 = 2.0;

/// The periods the display's picture shows.
const PERIODS: usize = 3;

/// The scale of a generator's panel shown in `room`.
pub(super) fn panel_scale(room: Vec2) -> f32 {
    (room.x / PANEL.x)
        .min(room.y / PANEL.y)
        .clamp(MIN_SCALE, MAX_SCALE)
}

/// A value as the face writes it: at its leading digit, without the groups' spaces
/// (`1.000 kHz`).
fn face_text(value: Value) -> String {
    let shown = value.show(value.field.first_digit(value));
    format!("{} {}", shown.text.replace(' ', ""), shown.unit)
}

/// The shape's name as the display's top line writes it.
fn shape_title(shape: Shape) -> &'static str {
    match shape {
        Shape::Sine => "SINE",
        Shape::Square => "SQUARE",
        Shape::Triangle => "TRIANGLE",
    }
}

/// The value text with the lit character (`lit`) marked, as a layout job.
fn lit_job(
    glass: &Palette,
    text: &str,
    lit: Option<usize>,
    font: FontId,
    color: Color32,
) -> LayoutJob {
    let mut job = LayoutJob::default();
    let plain = TextFormat::simple(font.clone(), color);
    let marked = TextFormat {
        background: glass.touch.gamma_multiply(0.35),
        underline: Stroke::new(1.5, glass.touch),
        ..TextFormat::simple(font, glass.touch)
    };
    for (i, c) in text.chars().enumerate() {
        let format = if Some(i) == lit {
            marked.clone()
        } else {
            plain.clone()
        };
        job.append(&c.to_string(), 0.0, format);
    }
    job
}

impl SimfApp {
    /// What each signal generator's display on the sheet shows.
    pub fn generator_faces(&self) -> HashMap<ItemId, GeneratorFace> {
        self.document
            .schematic()
            .parts
            .iter()
            .filter_map(|part| {
                let (def, _) = generator_of(part, &self.catalog)?;
                let view = self.generator_view_of(part.id)?;
                let s = &view.settings;
                Some((
                    part.id,
                    GeneratorFace {
                        picture: one_period(&s.function()),
                        frequency: face_text(s.get(Field::Frequency)),
                        amplitude: face_text(s.get(Field::Amplitude)),
                        on: view.on,
                        display: def.display,
                    },
                ))
            })
            .collect()
    }

    /// What the pointer over generator `id` says: what it makes, and OUTPUT.
    pub(super) fn generator_hover(&self, id: ItemId) -> Option<String> {
        let part = self.document.schematic().part(id)?;
        let view = self.generator_view_of(id)?;
        let output = if view.on { "on" } else { "off" };
        let mut text = format!(
            "Signal generator {}: {}, OUTPUT {output}. Double-click it for its panel",
            part.name,
            view.settings.function()
        );
        for problem in &view.problems {
            text.push_str(&format!("\n{problem}"));
        }
        Some(text)
    }

    /// What the property pane shows for the selected generator, when one alone is
    /// selected: the key to its panel.
    pub(super) fn generator_property_view(&self) -> Option<crate::properties::ScopeView> {
        let mut selection = self.document.selection().iter();
        let (Some(&id), None) = (selection.next(), selection.next()) else {
            return None;
        };
        self.is_generator(id).then(|| crate::properties::ScopeView {
            part: id,
            channels: Vec::new(),
            popped: self.generators.get(&id).is_some_and(|g| g.popped),
        })
    }

    /// Opens generator `id`'s panel: in the drawer, or its window brought to the front.
    pub(super) fn show_generator_panel(&mut self, id: ItemId) {
        if self.generators.get(&id).is_some_and(|g| g.popped) {
            self.focus_viewport = Some(window_id(id));
        } else {
            self.show_drawer(super::Drawer::Instruments);
        }
    }

    /// Opens the panel of instrument `id`, a scope or a generator.
    pub(super) fn show_instrument_panel(&mut self, id: ItemId) {
        if self.is_generator(id) {
            self.show_generator_panel(id);
        } else {
            self.show_scope_panel(id);
        }
    }

    /// The panel of generator `id` in the Instruments tab, or a line to dock it back.
    pub(super) fn generator_in_drawer(&mut self, ui: &mut Ui, id: ItemId, name: &str, k: f32) {
        let colors = theme::of(ui.ctx());
        if self.generators.get(&id).is_some_and(|g| g.popped) {
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(format!(
                        "The panel of signal generator {name} is in its own window."
                    ))
                    .color(colors.weak),
                );
                if ui.button("Dock").clicked() {
                    self.generators.entry(id).or_default().popped = false;
                }
            });
        } else {
            self.generator_panel(ui, id, false, k);
        }
    }

    /// The windows of the generators whose panels are popped out. A window closed by
    /// its own ✕ docks its panel back.
    pub(super) fn generator_windows(&mut self, ctx: &egui::Context) {
        let colors = theme::of(ctx);
        let popped: Vec<(ItemId, String)> = self
            .document
            .schematic()
            .parts
            .iter()
            .filter(|p| self.generators.get(&p.id).is_some_and(|g| g.popped))
            .map(|p| (p.id, p.name.clone()))
            .collect();
        for (id, name) in popped {
            let viewport = window_id(id);
            if self.focus_viewport == Some(viewport) {
                self.focus_viewport = None;
                ctx.send_viewport_cmd_to(viewport, egui::ViewportCommand::Focus);
            }
            let builder = egui::ViewportBuilder::default()
                .with_title(format!("Signal generator {name}"))
                .with_inner_size(PANEL + Vec2::splat(16.0))
                .with_min_inner_size(PANEL * MIN_SCALE);
            ctx.show_viewport_immediate(viewport, builder, |ui, class| {
                if ui.input(|i| i.viewport().close_requested()) {
                    self.generators.entry(id).or_default().popped = false;
                    return;
                }
                // Without windows of their own (a test's harness) it is drawn in a window
                // inside the main one, at full size.
                if class == egui::ViewportClass::EmbeddedWindow {
                    self.generator_panel(ui, id, true, 1.0);
                    return;
                }
                egui::CentralPanel::default()
                    .frame(egui::Frame::new().fill(colors.chrome).inner_margin(8.0))
                    .show(ui, |ui| {
                        let k = panel_scale(ui.available_size());
                        egui::ScrollArea::both()
                            .auto_shrink([false, false])
                            .show(ui, |ui| self.generator_panel(ui, id, true, k));
                    });
            });
        }
    }

    /// The generator whose panel has the computer's keys: the one last clicked, if its
    /// panel was drawn in the last frame. A panel not drawn (another tab in front, its
    /// part deleted) loses them, so they go back to the sheet. Called once a frame,
    /// before the panels are drawn.
    pub(super) fn generator_with_keys(&mut self) -> Option<ItemId> {
        let mut owner = None;
        for (&id, g) in &mut self.generators {
            if !g.drawn {
                g.keyboard = false;
            }
            g.drawn = false;
            if g.keyboard {
                owner = Some(id);
            }
        }
        owner
    }

    /// The computer's keys on the generator panel `owner` (see
    /// [`generator_with_keys`](Self::generator_with_keys)): digits, `.`, `-`, Backspace,
    /// Enter, and Esc while something is typed. Before the window's own keys, so that
    /// Esc drops an entry before it stops a run.
    pub(super) fn generator_keyboard(&mut self, ctx: &egui::Context, owner: Option<ItemId>) {
        if ctx.text_edit_focused() {
            return;
        }
        let Some(id) = owner else {
            return;
        };
        let Some(ui) = self.generators.get(&id) else {
            return;
        };
        let typing = !ui.entry.is_empty();
        let mut keys = Vec::new();
        ctx.input_mut(|i| {
            i.events.retain(|event| match event {
                egui::Event::Text(text) => {
                    let all = text
                        .chars()
                        .all(|c| c.is_ascii_digit() || c == '.' || c == '-');
                    if all {
                        keys.extend(text.chars().map(GeneratorKey::Press));
                    }
                    !all
                }
                _ => true,
            });
            if i.consume_key(egui::Modifiers::NONE, egui::Key::Backspace) {
                keys.push(GeneratorKey::Back);
            }
            if i.consume_key(egui::Modifiers::NONE, egui::Key::Enter) {
                keys.push(GeneratorKey::Enter);
            }
            if typing && i.consume_key(egui::Modifiers::NONE, egui::Key::Escape) {
                keys.push(GeneratorKey::Escape);
            }
        });
        for key in keys {
            self.press_generator_key(id, key);
        }
    }

    /// The front panel of generator `id`, at scale `k`, in its window (`popped`) or in
    /// the drawer.
    fn generator_panel(&mut self, ui: &mut Ui, id: ItemId, popped: bool, k: f32) {
        let colors = theme::of(ui.ctx());
        let Some(name) = self.document.schematic().part(id).map(|p| p.name.clone()) else {
            return;
        };
        let (Some(view), Some((field, digit, entry))) =
            (self.generator_view_of(id), self.generator_cursor_of(id))
        else {
            return;
        };
        let s = &view.settings;
        let mut keys: Vec<GeneratorKey> = Vec::new();
        let mut pop = None;

        let (rect, _) = ui.allocate_exact_size(PANEL * k, Sense::hover());
        // A click on the panel gives it the computer's keys; one elsewhere takes them.
        let pressed = ui.input(|i| {
            i.pointer
                .primary_pressed()
                .then(|| i.pointer.interact_pos())
                .flatten()
        });
        let l = Layout {
            origin: rect.min,
            k,
            salt: (id, popped),
        };
        let painter = ui.painter().clone();
        painter.rect(
            rect,
            6.0 * k,
            colors.chrome,
            Stroke::new(1.0, colors.line),
            StrokeKind::Inside,
        );
        painter.text(
            l.origin + Vec2::new(10.0, 6.0) * k,
            Align2::LEFT_TOP,
            format!("Signal generator {name}"),
            FontId::new(14.0 * k, theme::bold()),
            colors.text,
        );
        let (label, text) = if popped {
            ("Dock", "Dock")
        } else {
            ("Pop out", "Pop out")
        };
        if l.key(
            ui,
            l.at(664.0, 4.0, 88.0, 22.0),
            label,
            None,
            text,
            Look::plain(&colors),
        )
        .on_hover_text(if popped {
            "Put the panel back in the drawer"
        } else {
            "Show the panel in a window of its own"
        })
        .clicked()
        {
            pop = Some(!popped);
        }

        // The display.
        let glass = theme::screen(ui.ctx());
        let display = l.at(8.0, 34.0, 440.0, 200.0);
        painter.rect(
            display,
            4.0 * k,
            glass.sheet,
            Stroke::new(1.0, glass.line),
            StrokeKind::Inside,
        );
        let screen = ui.interact(display, l.id("display"), Sense::hover());
        screen.widget_info(|| WidgetInfo::labeled(Role::Image, true, "Generator display"));
        if !view.problems.is_empty() {
            screen.on_hover_text(view.problems.join("\n"));
        }
        let top = l.at(16.0, 38.0, 424.0, 20.0);
        painter.text(
            top.left_center(),
            Align2::LEFT_CENTER,
            shape_title(s.shape),
            FontId::new(13.0 * k, theme::bold()),
            glass.told,
        );
        let (output, color) = if view.on {
            ("OUTPUT ON", glass.running)
        } else {
            ("OUTPUT OFF", glass.weak)
        };
        painter.text(
            top.right_center(),
            Align2::RIGHT_CENTER,
            output,
            FontId::new(13.0 * k, theme::bold()),
            color,
        );
        let note = self.generator_note_now(ui, id);
        let middle = match (&note, view.problems.first()) {
            (Some(note), _) => Some(note.clone()),
            (None, Some(_)) => Some("a value is a formula: see its hover".to_string()),
            _ => None,
        };
        if let Some(text) = middle {
            painter.text(
                top.center(),
                Align2::CENTER_CENTER,
                text,
                l.font(12.0),
                glass.warn,
            );
        }
        // Each value of the shape, the chosen one highlighted with its digit lit.
        let mut y = 62.0;
        for f in soft_keys(s.shape).into_iter().flatten() {
            let row = l.at(12.0, y, 432.0, 24.0);
            let chosen = f == field;
            if chosen {
                painter.rect(
                    row,
                    3.0 * k,
                    glass.raised,
                    Stroke::new(1.0, glass.touch.gamma_multiply(0.6)),
                    StrokeKind::Inside,
                );
            }
            let color = if chosen { glass.text } else { glass.weak };
            painter.text(
                row.left_center() + Vec2::new(8.0 * k, 0.0),
                Align2::LEFT_CENTER,
                f.label(),
                l.font(13.0),
                color,
            );
            let value_end = row.left_center() + Vec2::new(330.0 * k, 0.0);
            let mono = l.mono(15.0);
            if chosen && !entry.is_empty() {
                painter.text(
                    value_end,
                    Align2::RIGHT_CENTER,
                    format!("{entry}_"),
                    mono,
                    glass.touch,
                );
            } else {
                let shown = s.get(f).show(if chosen {
                    digit
                } else {
                    f.first_digit(s.get(f))
                });
                let lit = if chosen { shown.lit } else { None };
                let galley = ui.fonts_mut(|fonts| {
                    fonts.layout_job(lit_job(&glass, &shown.text, lit, mono, color))
                });
                let at = Align2::RIGHT_CENTER.anchor_size(value_end, galley.size());
                painter.galley(at.min, galley, color);
                painter.text(
                    value_end + Vec2::new(8.0 * k, 0.0),
                    Align2::LEFT_CENTER,
                    shown.unit,
                    l.font(13.0),
                    color,
                );
            }
            y += 26.0;
        }
        // The wave as set: a few periods, drawn by the code that makes it.
        let picture = l.at(20.0, 170.0, 416.0, 56.0);
        let period = one_period(&s.function());
        let wave_color = if view.on { glass.told } else { glass.weak };
        let mut points = Vec::with_capacity(period.len() * PERIODS);
        for n in 0..PERIODS {
            for p in &period {
                let u = (n as f64 + p[0]) / PERIODS as f64;
                points.push(Pos2::new(
                    picture.left() + u as f32 * picture.width(),
                    picture.center().y - p[1] as f32 * picture.height() * 0.45,
                ));
            }
        }
        painter.line_segment(
            [picture.left_center(), picture.right_center()],
            Stroke::new(1.0, glass.grid),
        );
        painter.add(egui::Shape::line(points, Stroke::new(1.5, wave_color)));

        // The soft keys under the display.
        for (i, key) in soft_keys(s.shape).into_iter().enumerate() {
            let r = l.at(8.0 + 113.0 * i as f32, 242.0, 105.0, 30.0);
            match key {
                Some(f) => {
                    let look = if f == field {
                        Look::lit(&colors, colors.touch)
                    } else {
                        Look::plain(&colors)
                    };
                    if l.key(ui, r, f.label(), None, f.label(), look).clicked() {
                        keys.push(GeneratorKey::Field(f));
                    }
                }
                None => {
                    l.key(ui, r, "Blank soft key", None, "", Look::blank(&colors));
                }
            }
        }

        // The waveform keys.
        l.title(ui, 464.0, 34.0, "WAVEFORM");
        for (i, (shape, text)) in [
            (Shape::Sine, "Sine"),
            (Shape::Square, "Square"),
            (Shape::Triangle, "Triangle"),
        ]
        .into_iter()
        .enumerate()
        {
            let look = if shape == s.shape {
                Look::lit(&colors, colors.told)
            } else {
                Look::plain(&colors)
            };
            let r = l.at(464.0 + 98.0 * i as f32, 50.0, 90.0, 28.0);
            if l.key(ui, r, text, None, text, look).clicked() {
                keys.push(GeneratorKey::Shape(shape));
            }
        }

        // The knob on the lit digit, and the keys that move it.
        let step = Value {
            field,
            count: 10i64.pow((digit - field.resolution()).max(0) as u32),
        };
        let step_text = format!("±{}", step.plain());
        let caption = field.label().to_uppercase();
        let turned = l.knob(
            ui,
            478.0,
            96.0,
            &caption,
            "Generator knob",
            &step_text,
            colors.touch,
            None,
        );
        if turned.detents != 0 {
            keys.push(GeneratorKey::Turn(i64::from(turned.detents)));
        }
        // The arrows are drawn: the panel's font has no ◀ ▶.
        for (x, label, hover, key, way) in [
            (
                466.0,
                "Digit left",
                "Light the next digit up",
                GeneratorKey::Left,
                -1.0,
            ),
            (
                508.0,
                "Digit right",
                "Light the next digit down",
                GeneratorKey::Right,
                1.0,
            ),
        ] {
            let r = l.at(x, 200.0, 36.0, 28.0);
            let response = l.key(ui, r, label, None, "", Look::plain(&colors));
            let (c, s) = (r.center(), 6.0 * k);
            painter.add(egui::Shape::convex_polygon(
                vec![
                    c + Vec2::new(way * s, 0.0),
                    c + Vec2::new(-way * s, -s),
                    c + Vec2::new(-way * s, s),
                ],
                colors.text,
                Stroke::NONE,
            ));
            if response.on_hover_text(hover).clicked() {
                keys.push(key);
            }
        }

        // The keypad, with the chosen value's units beside it.
        let pad = [
            ['7', '8', '9'],
            ['4', '5', '6'],
            ['1', '2', '3'],
            ['0', '.', '-'],
        ];
        for (row, chars) in pad.iter().enumerate() {
            for (col, &c) in chars.iter().enumerate() {
                let r = l.at(
                    560.0 + 38.0 * col as f32,
                    92.0 + 36.0 * row as f32,
                    34.0,
                    32.0,
                );
                let text = if c == '-' {
                    "±".to_string()
                } else {
                    c.to_string()
                };
                if l.key(
                    ui,
                    r,
                    &format!("Keypad {text}"),
                    None,
                    &text,
                    Look::plain(&colors),
                )
                .clicked()
                {
                    keys.push(GeneratorKey::Press(c));
                }
            }
        }
        let units = field.units();
        for row in 0..4 {
            let r = l.at(676.0, 92.0 + 36.0 * row as f32, 76.0, 32.0);
            match units.get(row) {
                Some(&unit) => {
                    let look = if entry.is_empty() {
                        Look::plain(&colors)
                    } else {
                        Look::lit(&colors, colors.touch)
                    };
                    if l.key(ui, r, &format!("Unit {}", unit.name), None, unit.name, look)
                        .clicked()
                    {
                        keys.push(GeneratorKey::Unit(unit));
                    }
                }
                None => {
                    l.key(
                        ui,
                        r,
                        &format!("Blank unit key {row}"),
                        None,
                        "",
                        Look::blank(&colors),
                    );
                }
            }
        }
        if l.key(
            ui,
            l.at(560.0, 242.0, 72.0, 30.0),
            "Backspace",
            None,
            "Back",
            Look::plain(&colors),
        )
        .clicked()
        {
            keys.push(GeneratorKey::Back);
        }
        if l.key(
            ui,
            l.at(638.0, 242.0, 114.0, 30.0),
            "Enter",
            None,
            "Enter",
            Look::plain(&colors),
        )
        .on_hover_text("End the number in the value's own unit (Hz, Vpp, V, %)")
        .clicked()
        {
            keys.push(GeneratorKey::Enter);
        }
        let look = if view.on {
            Look::lit(&colors, colors.running)
        } else {
            Look::plain(&colors)
        };
        if l.key(
            ui,
            l.at(464.0, 242.0, 90.0, 30.0),
            "OUTPUT",
            None,
            "OUTPUT",
            look,
        )
        .on_hover_text("Turn the output on or off: off opens it, as a bench generator's relay does")
        .clicked()
        {
            keys.push(GeneratorKey::Output);
        }

        // Only what is in view of the panel counts: scrolled under the sheet, it is not.
        let shown = rect.intersect(ui.clip_rect());
        let took = pressed.is_some_and(|pos| shown.contains(pos));
        if took {
            // One panel has the keys: a click on this one takes them from any other.
            for g in self.generators.values_mut() {
                g.keyboard = false;
            }
        }
        let state = self.generators.entry(id).or_default();
        state.drawn = true;
        if pressed.is_some() {
            state.keyboard = took;
        }
        if let Some(pop) = pop {
            state.popped = pop;
        }
        for key in keys {
            self.press_generator_key(id, key);
        }
    }

    /// The note generator `id`'s display shows this frame: a note stays
    /// [`NOTE_SECONDS`] from when it is first drawn.
    fn generator_note_now(&mut self, ui: &Ui, id: ItemId) -> Option<String> {
        let now = ui.input(|i| i.time);
        let state = self.generators.get_mut(&id)?;
        let note = state.note.as_mut()?;
        let since = *note.shown.get_or_insert(now);
        if now - since > NOTE_SECONDS {
            state.note = None;
            return None;
        }
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_secs_f64(NOTE_SECONDS));
        Some(note.text.clone())
    }
}

/// The window of generator `id`'s panel.
fn window_id(id: ItemId) -> egui::ViewportId {
    egui::ViewportId::from_hash_of(("generator window", id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_face_writes_each_value_at_its_leading_digit() {
        let v = |field, x| Value::new(field, x).0;
        assert_eq!(face_text(v(Field::Frequency, 1e3)), "1.000 kHz");
        assert_eq!(face_text(v(Field::Frequency, 1234.5)), "1.2345 kHz");
        assert_eq!(face_text(v(Field::Amplitude, 2.0)), "2.000 Vpp");
        assert_eq!(face_text(v(Field::Amplitude, 0.25)), "250 mVpp");
    }

    #[test]
    fn the_lit_digit_is_marked_alone() {
        let colors = theme::SIMF;
        let job = lit_job(
            &colors,
            "1.000",
            Some(2),
            FontId::monospace(12.0),
            colors.text,
        );
        let marked: Vec<_> = job
            .sections
            .iter()
            .filter(|s| s.format.color == colors.touch)
            .map(|s| &job.text[s.byte_range.start.0..s.byte_range.end.0])
            .collect();
        assert_eq!(marked, ["0"]);
        assert_eq!(job.text, "1.000");
    }
}
