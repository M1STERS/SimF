//! The schematic drawn on the screen: symbols, wires, junctions, labels and
//! grounds, with pan and zoom, and what the editor is doing over it.

use std::collections::{BTreeSet, HashMap, HashSet};

use eframe::egui::{
    self, Align2, Color32, FontId, Painter, PointerButton, Pos2, Rect, Sense, Stroke, Vec2,
};
use simf_components::{Control, LightShape, Move, Shaft};
use simf_core::Screen;
use simf_schematic::{
    Align, Catalog, Connectivity, Document, ItemId, LABEL_LEAD, LABEL_MARK, LabelPlace, LabelText,
    Part, PartKind, Point, ProbeKind, Rotation, Schematic, Shape, Symbol, SymbolPoint, TagBoxes,
    TextPlace, TextSize, bounds, caption_boxes, captions_beside, hit_drawn, label_places, place_f,
    probe_fallback, probe_place,
};

use crate::editor::{Editor, Overlay};
use crate::run::{LabelKind, OpLabel};
use crate::settings::Grid;
use crate::slider::{self, Drag, Slider};
use crate::theme::{self, channel_color};

/// Pixels per grid unit at zoom 1.
const BASE_SCALE: f32 = 16.0;

/// The room left round a sheet fitted in the canvas, in grid units.
const FIT_MARGIN: f32 = 3.0;

/// How the sheet is shown: where its origin is and how large a grid unit is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct View {
    /// Where the sheet's origin is, from the canvas's top left corner, in pixels.
    pub offset: Vec2,
    /// Pixels per grid unit.
    pub scale: f32,
    /// Whether the next frame fits the sheet in the canvas.
    pub fit_pending: bool,
    /// Where the canvas was last drawn on the screen.
    pub rect: Option<Rect>,
    /// How the last frame showed the sheet: the canvas, `offset` and `scale`.
    last: Option<(Rect, Vec2, f32)>,
    /// A panel hid the whole circuit, and is still growing: the sheet is fitted until it stops.
    refitting: bool,
}

impl Default for View {
    fn default() -> Self {
        Self {
            offset: Vec2::new(40.0, 40.0),
            scale: BASE_SCALE,
            fit_pending: true,
            rect: None,
            last: None,
            refitting: false,
        }
    }
}

impl View {
    /// Where the grid point `p` is on the screen, once the canvas has been drawn.
    pub fn screen(&self, p: Point) -> Option<Pos2> {
        self.rect.map(|rect| self.to_screen(rect, p))
    }

    fn to_screen(self, rect: Rect, p: Point) -> Pos2 {
        rect.min + self.offset + Vec2::new(p.x as f32, p.y as f32) * self.scale
    }

    fn to_sheet(self, rect: Rect, pos: Pos2) -> (f32, f32) {
        let v = (pos - rect.min - self.offset) / self.scale;
        (v.x, v.y)
    }

    /// Moves the view so that the middle of `bounds` (two corners on the sheet) is in
    /// the middle of the canvas, zooming out if they do not fit.
    pub fn center_on(&mut self, bounds: (Point, Point)) {
        let Some(rect) = self.rect else {
            return;
        };
        let (low, high) = bounds;
        let size = Vec2::new(
            (high.x - low.x).max(1) as f32,
            (high.y - low.y).max(1) as f32,
        );
        let fits = (rect.width() / (size.x + 6.0)).min(rect.height() / (size.y + 6.0));
        self.scale = self.scale.min(fits).clamp(2.0, 64.0);
        let center = Vec2::new((low.x + high.x) as f32 / 2.0, (low.y + high.y) as f32 / 2.0);
        self.offset = rect.size() / 2.0 - center * self.scale;
    }

    /// Makes the drawing `factor` times as large, about the middle of the canvas.
    pub fn zoom(&mut self, factor: f32) {
        if let Some(rect) = self.rect {
            self.zoom_about(rect, rect.center(), factor);
        }
    }

    /// Makes the drawing `factor` times as large; what is at `pos` stays there.
    fn zoom_about(&mut self, rect: Rect, pos: Pos2, factor: f32) {
        let before = self.to_sheet(rect, pos);
        self.scale = (self.scale * factor).clamp(2.0, 64.0);
        let after = self.to_sheet(rect, pos);
        self.offset += Vec2::new(after.0 - before.0, after.1 - before.1) * self.scale;
    }

    /// Has the sheet fitted when the canvas, now at `rect`, no longer shows any of `drawn` and
    /// did in the last frame: a panel took its place. One in sight stays as it is, and so does
    /// one that was moved out of sight by hand.
    fn keep_in_sight(&mut self, rect: Rect, drawn: impl FnOnce() -> Vec<Rect>) {
        let Some((before, offset, scale)) = self.last.filter(|l| l.0 != rect) else {
            self.refitting = false;
            return;
        };
        if !self.refitting {
            let drawn = drawn();
            // More than an edge of it.
            let seen = |sheet: Rect, offset: Vec2, scale: f32| {
                let window = Rect::from_min_size((-offset / scale).to_pos2(), sheet.size() / scale);
                drawn.iter().any(|d| {
                    let part = d.intersect(window);
                    part.width() > 0.5 && part.height() > 0.5
                })
            };
            self.refitting = seen(before, offset, scale) && !seen(rect, self.offset, self.scale);
        }
        self.fit_pending |= self.refitting;
    }

    /// Fits `bounds` (two corners on the sheet) in `rect`, with a margin.
    fn fit(&mut self, rect: Rect, bounds: Option<(Point, Point)>) {
        let Some((low, high)) = bounds else {
            *self = View {
                fit_pending: false,
                rect: self.rect,
                ..View::default()
            };
            return;
        };
        let size = Vec2::new(
            (high.x - low.x).max(1) as f32,
            (high.y - low.y).max(1) as f32,
        );
        let scale = ((rect.width() / (size.x + 2.0 * FIT_MARGIN))
            .min(rect.height() / (size.y + 2.0 * FIT_MARGIN)))
        .clamp(2.0, 64.0);
        let center = Vec2::new((low.x + high.x) as f32 / 2.0, (low.y + high.y) as f32 / 2.0);
        self.scale = scale;
        self.offset = rect.size() / 2.0 - center * scale;
        self.fit_pending = false;
    }
}

/// How much of a knob's range one notch of the wheel, or an arrow key on its slider, turns it.
pub const KNOB_NOTCH: f64 = 0.01;

/// How long a switch's lever takes, in seconds.
const MOVE_SECONDS: f32 = 0.08;

/// A part worked during a live run: its live parameter, and the value last set.
#[derive(Debug, Clone, PartialEq)]
pub struct ControlState {
    /// The part.
    pub part: ItemId,
    /// How it is worked.
    pub control: Control,
    /// The parameter's name, as shown (`position`).
    pub name: String,
    /// Its value now, and its range.
    pub value: f64,
    pub min: f64,
    pub max: f64,
    /// Whether the sheet shows it and the pointer works it there: an instrument's
    /// controls are on its panel and its face instead.
    pub on_sheet: bool,
}

/// A part that glows during a live run, and how brightly.
#[derive(Debug, Clone, PartialEq)]
pub struct GlowState {
    /// The part.
    pub part: ItemId,
    /// From 0 (dark) to 1 (fully lit).
    pub brightness: f32,
    /// The colour of its light.
    pub color: [u8; 3],
}

/// What the canvas shows and lets one work while a live run goes on.
#[derive(Debug, Clone, Copy)]
pub struct LiveScene<'a> {
    /// The parts that can be worked.
    pub controls: &'a [ControlState],
    /// The parts that glow.
    pub glows: &'a [GlowState],
}

/// What the pointer did to a live run's parts.
#[derive(Debug, Clone, PartialEq)]
pub enum LiveAction {
    /// Control `index` (of [`LiveScene::controls`]) is to be `value`.
    Set {
        /// Which control.
        index: usize,
        /// Its new value.
        value: f64,
    },
    /// Probe what is at this point of the sheet (an Alt+click).
    Probe([f32; 2]),
    /// Select this item, or nothing.
    Select(Option<ItemId>),
}

/// A date or a time being typed during a live run.
#[derive(Debug, Clone, PartialEq)]
struct Entry {
    /// Its control.
    index: usize,
    text: String,
    /// It takes the keyboard, with all its text selected, in the next frame.
    fresh: bool,
    /// When the button held down on one of its steps steps again, in egui's time.
    held: Option<f64>,
    /// It was to be set and is no date or time: the box says so until it is changed. (Not while
    /// it is typed: what is half written is no date yet, and is no mistake.)
    refused: bool,
}

/// A gesture on a live run's part that lasts several frames.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Gesture {
    /// The push button held down: its control.
    pressed: Option<usize>,
    /// The knob whose slider is being dragged: its control, and the drag.
    knob: Option<(usize, Drag)>,
    /// The stick that is held: its two controls, from left to right and upwards.
    stick: Option<[usize; 2]>,
    /// The knob whose slider is open: the one last clicked, until a click elsewhere.
    open: Option<usize>,
    /// The date or the time that is typed.
    entry: Option<Entry>,
    /// The date or the time on which the button went down.
    entry_press: Option<usize>,
    /// The knob under the pointer, and the part of a notch the wheel has turned it by
    /// since the last whole one.
    wheel: (Option<usize>, f32),
}

impl Gesture {
    /// Whether a date or a time is being typed: its box has the Escape key.
    pub fn is_typing(&self) -> bool {
        self.entry.is_some()
    }

    /// The sheet is not shown any more: closes the box, as a click elsewhere does. Gives back the
    /// control and its value, if it was changed.
    pub fn leave_entry(&mut self, controls: &[ControlState]) -> Option<(usize, f64)> {
        let entry = self.entry.take()?;
        let value = typed_value(&entry, controls.get(entry.index)?)?;
        Some((entry.index, value))
    }

    /// Takes the wheel's `turn` (in notches, [`wheel_turn`]) with the pointer over the
    /// knob `over` (`None`: over none), and gives the whole notches to turn it by: a
    /// touchpad's small scrolls add up to a notch, and what is left over is kept for
    /// the next. Leaving the knob forgets it.
    fn wheel(&mut self, over: Option<usize>, turn: f32) -> f32 {
        if over != self.wheel.0 {
            self.wheel = (over, 0.0);
        }
        if over.is_none() {
            return 0.0;
        }
        self.wheel.1 += turn;
        let whole = self.wheel.1.trunc();
        self.wheel.1 -= whole;
        whole
    }
}

/// Everything the canvas needs besides the document.
pub struct Scene<'a> {
    /// Finds component pins.
    pub catalog: &'a Catalog,
    /// The nets, when the netlist could be written (for the dots).
    pub connectivity: Option<&'a Connectivity>,
    /// Items with mistakes, drawn in the error color.
    pub faulty: &'a HashSet<ItemId>,
    /// The values of the last operating point, written beside wires and parts.
    pub values: &'a [OpLabel],
    /// Whether the schematic changed since they were computed (drawn faint).
    pub stale: bool,
    /// What each probe's tag says (a probe not here shows `V` or `I`).
    pub tags: &'a HashMap<ItemId, ProbeTag>,
    /// What each meter's face shows (a meter not here shows nothing on its display).
    pub meters: &'a HashMap<ItemId, MeterFace>,
    /// What each oscilloscope's small screen shows.
    pub scopes: &'a HashMap<ItemId, ScopeFace>,
    /// What each signal generator's display shows.
    pub generators: &'a HashMap<ItemId, GeneratorFace>,
    /// The colour each lit lamp shows, by part and lamp name (a lamp not here is dark).
    pub lamps: &'a HashMap<(ItemId, String), [u8; 3]>,
    /// The shapes of the parts' components lit now (a display's segments), by part and
    /// name: how brightly, and in which colour.
    pub lights: &'a HashMap<(ItemId, String), (f32, [u8; 3])>,
    /// How each turning part of a symbol (a motor's shaft) stands, by part (one not here
    /// stands at 0 and says nothing).
    pub shafts: &'a HashMap<ItemId, ShaftFace>,
    /// What is written beside each part that sounds now, by part.
    pub sounds: &'a HashMap<ItemId, String>,
    /// What each part's screen shows, by part (one not here shows nothing).
    pub screens: &'a HashMap<ItemId, ScreenFace>,
    /// How the grid is drawn.
    pub grid: Grid,
}

/// How the turning part of a symbol is drawn.
#[derive(Debug, Clone, PartialEq)]
pub struct ShaftFace {
    /// How far it has turned, in degrees, the way its component file says.
    pub degrees: f32,
    /// What is written beside it: its speed (`246 rpm`) or its angle (`90.0°`).
    pub text: String,
}

/// What the screen of a part's symbol shows.
#[derive(Debug, Clone, PartialEq)]
pub struct ScreenFace {
    /// Its characters, its dots or its lights.
    pub screen: simf_core::Screen,
    /// The colour of its dots.
    pub color: [u8; 3],
}

/// What an oscilloscope's small screen on the sheet shows: the traces of its panel.
#[derive(Debug, Clone, PartialEq)]
pub struct ScopeFace {
    /// Each trace shown: its channel (0 is A), and its points from the screen's left
    /// and top, each from 0 to 1.
    pub traces: Vec<(usize, Vec<[f32; 2]>)>,
    /// Whether the screen is dark (no run in time to show).
    pub dark: bool,
    /// The screen's box on the symbol, `[[left, top], [right, bottom]]`.
    pub display: [SymbolPoint; 2],
}

/// The oscilloscopes' small screens: a dark box on the symbol with a faint graticule
/// and the traces of their panels, upright whatever the symbol's turn.
fn draw_scopes(
    painter: &Painter,
    view: View,
    rect: Rect,
    schematic: &Schematic,
    faces: &HashMap<ItemId, ScopeFace>,
) {
    let colors = theme::screen(painter.ctx());
    if faces.is_empty() {
        return;
    }
    let to = |p: [f32; 2]| rect.min + view.offset + Vec2::new(p[0], p[1]) * view.scale;
    for part in &schematic.parts {
        let Some(face) = faces.get(&part.id) else {
            continue;
        };
        let [a, b] = face.display;
        let corner = |p: SymbolPoint| to(place_f(p, part.at, part.rotation, part.mirror));
        let display = Rect::from_two_pos(corner(a), corner(b));
        let round = (view.scale * 0.15).clamp(1.0, 4.0);
        let edge = if face.dark {
            colors.line
        } else {
            colors.told.gamma_multiply(0.45)
        };
        painter.rect(
            display,
            round,
            colors.sheet,
            Stroke::new(1.0, edge),
            egui::StrokeKind::Inside,
        );
        let inner = display.shrink((display.height() * 0.06).max(1.0));
        let painter = painter.with_clip_rect(inner.intersect(painter.clip_rect()));
        // The graticule, when there is room for it.
        if inner.width() > 60.0 {
            let grid = Stroke::new(1.0, colors.grid);
            for i in 1..10 {
                let x = inner.left() + inner.width() * i as f32 / 10.0;
                painter.line_segment(
                    [Pos2::new(x, inner.top()), Pos2::new(x, inner.bottom())],
                    grid,
                );
            }
            for j in 1..8 {
                let y = inner.top() + inner.height() * j as f32 / 8.0;
                painter.line_segment(
                    [Pos2::new(inner.left(), y), Pos2::new(inner.right(), y)],
                    grid,
                );
            }
        }
        let width = (view.scale / 14.0).clamp(1.0, 1.5);
        for (channel, points) in &face.traces {
            let points: Vec<Pos2> = points
                .iter()
                .map(|p| {
                    Pos2::new(
                        inner.left() + p[0] * inner.width(),
                        inner.top() + p[1] * inner.height(),
                    )
                })
                .collect();
            if points.len() >= 2 {
                painter.add(egui::Shape::line(
                    points,
                    Stroke::new(width, channel_color(&colors, *channel)),
                ));
            }
        }
    }
}

/// What a signal generator's display on the sheet shows: one period of its wave as the
/// shape's sign, its frequency and amplitude, and its OUTPUT lamp.
#[derive(Debug, Clone, PartialEq)]
pub struct GeneratorFace {
    /// One period of the wave: each point's place in the cycle (0 to 1) and value
    /// (−1, the bottom, to 1, the top).
    pub picture: Vec<[f64; 2]>,
    /// `1.000 kHz`.
    pub frequency: String,
    /// `2.000 Vpp`.
    pub amplitude: String,
    /// Whether OUTPUT is on.
    pub on: bool,
    /// The display's box on the symbol, `[[left, top], [right, bottom]]`.
    pub display: [SymbolPoint; 2],
}

/// The signal generators' displays: a dark box on the symbol with the shape's sign (a
/// period of its wave), the frequency over the amplitude, and the OUTPUT lamp, upright
/// whatever the symbol's turn.
fn draw_generators(
    painter: &Painter,
    view: View,
    rect: Rect,
    schematic: &Schematic,
    faces: &HashMap<ItemId, GeneratorFace>,
) {
    let colors = theme::screen(painter.ctx());
    let to = |p: [f32; 2]| rect.min + view.offset + Vec2::new(p[0], p[1]) * view.scale;
    for part in &schematic.parts {
        let Some(face) = faces.get(&part.id) else {
            continue;
        };
        let [a, b] = face.display;
        let corner = |p: SymbolPoint| to(place_f(p, part.at, part.rotation, part.mirror));
        let display = Rect::from_two_pos(corner(a), corner(b));
        let round = (view.scale * 0.15).clamp(1.0, 4.0);
        let lit = if face.on { colors.told } else { colors.weak };
        painter.rect(
            display,
            round,
            colors.sheet,
            Stroke::new(1.0, lit.gamma_multiply(0.45)),
            egui::StrokeKind::Inside,
        );
        let inner = display.shrink((display.size().min_elem() * 0.08).max(1.0));
        let painter = painter.with_clip_rect(inner.intersect(painter.clip_rect()));
        // Everything is as large as this: smaller on a part on its side, whose display is
        // narrow.
        let h = inner.height().min(inner.width() / 2.1);
        // The sign: a period of the wave, in a square on the left.
        let sign = Rect::from_min_size(
            inner.left_top() + Vec2::new(0.0, h * 0.2),
            Vec2::splat(h * 0.45),
        );
        let points: Vec<Pos2> = face
            .picture
            .iter()
            .map(|p| {
                Pos2::new(
                    sign.left() + p[0] as f32 * sign.width(),
                    sign.center().y - p[1] as f32 * sign.height() * 0.5,
                )
            })
            .collect();
        let width = (view.scale / 14.0).clamp(1.0, 1.5);
        painter.add(egui::Shape::line(points, Stroke::new(width, lit)));
        // The frequency over the amplitude.
        let x = sign.right() + h * 0.2;
        let big = (h * 0.3).clamp(5.0, 22.0);
        let small = (h * 0.22).clamp(4.0, 16.0);
        for (text, size, top) in [(&face.frequency, big, 0.08), (&face.amplitude, small, 0.48)] {
            let lay = |size| painter.layout_no_wrap(text.clone(), FontId::monospace(size), lit);
            let mut galley = lay(size);
            // The whole reading, smaller if it must be.
            let room = (inner.right() - x).max(1.0);
            if galley.size().x > room {
                galley = lay((size * room / galley.size().x).max(1.0));
            }
            painter.galley(Pos2::new(x, inner.top() + h * top), galley, lit);
        }
        // The OUTPUT lamp, bottom right.
        let lamp = Pos2::new(inner.right() - h * 0.1, inner.bottom() - h * 0.12);
        let (fill, text) = if face.on {
            (colors.running, colors.text)
        } else {
            (colors.raised, colors.weak)
        };
        painter.circle(lamp, h * 0.08, fill, Stroke::new(1.0, colors.line));
        painter.text(
            lamp - Vec2::new(h * 0.16, 0.0),
            Align2::RIGHT_CENTER,
            "OUT",
            FontId::monospace(small),
            text,
        );
    }
}

/// What [`show`] gives back.
pub struct Shown {
    /// The canvas's response.
    pub response: egui::Response,
    /// Where the pointer is on the sheet.
    pub hover: Option<[f32; 2]>,
    /// What the pointer did to a live run's parts.
    pub actions: Vec<LiveAction>,
}

/// Draws the document, with what the editor is doing over it, and handles pan, zoom,
/// and the pointer for the editor. During a live run (`live`), the pointer works the
/// run's parts instead of editing.
pub fn show(
    ui: &mut egui::Ui,
    document: &mut Document,
    view: &mut View,
    editor: &mut Editor,
    scene: &Scene<'_>,
    mut live: Option<(LiveScene<'_>, &mut Gesture)>,
) -> Shown {
    let colors = theme::of(ui.ctx());
    let (response, painter) = ui.allocate_painter(ui.available_size(), Sense::click_and_drag());
    let rect = response.rect;
    view.rect = Some(rect);
    view.keep_in_sight(rect, || drawn(document.schematic(), scene.catalog));
    if view.fit_pending {
        view.fit(rect, sheet_bounds(document.schematic(), scene.catalog));
    }
    let to_sheet = |view: &View, pos: Pos2| {
        let (x, y) = view.to_sheet(rect, pos);
        [x, y]
    };
    // The control under the pointer in a live run.
    let hovered = live.as_ref().and_then(|(live, _)| {
        let at = to_sheet(view, response.hover_pos()?);
        control_at(
            document.schematic(),
            scene.catalog,
            live,
            at,
            view.scale,
            editor.tag_boxes(),
        )
    });
    // The sliders are above the canvas: over one, the canvas is not hovered.
    let (sliders, values) = match &live {
        Some((live, gesture)) => sense_sliders(
            ui,
            rect,
            *view,
            document.schematic(),
            scene.catalog,
            live,
            gesture.open,
        ),
        None => Default::default(),
    };
    let hovered = hovered.or_else(|| {
        let over = sliders.iter().find(|s| s.response.hovered())?;
        Some(over.index)
    });
    let over_knob = hovered.is_some_and(|k| {
        live.as_ref()
            .is_some_and(|(l, _)| l.controls[k].control == Control::Knob)
    });

    // Pan with a middle or right drag, or Space and a left drag; zoom with the wheel
    // about the pointer (over a live run's knob, the wheel turns the knob).
    let panning = match &live {
        Some(_) => {
            response.dragged_by(PointerButton::Middle)
                || response.dragged_by(PointerButton::Secondary)
        }
        None => editor.pans(&response, ui),
    };
    if panning {
        view.offset += response.drag_delta();
    }
    if let Some(pointer) = response.hover_pos()
        && !over_knob
    {
        let (scroll, zoom) = ui.input(|i| (i.smooth_scroll_delta.y, i.zoom_delta()));
        let factor = zoom * (scroll / 400.0).exp();
        if (factor - 1.0).abs() > 1e-4 {
            view.zoom_about(rect, pointer, factor);
        }
    }

    let fixed = *view;
    let mut actions = Vec::new();
    let live_scene = live.as_ref().map(|(l, _)| *l);
    let typing = live.as_mut().and_then(|(_, gesture)| gesture.entry.take());
    let overlay = match &mut live {
        Some((live, gesture)) => {
            actions = live_pointer(
                ui,
                &response,
                |pos| to_sheet(&fixed, pos),
                hovered,
                &sliders,
                document,
                scene.catalog,
                *live,
                gesture,
                fixed.scale,
                editor.tag_boxes(),
            );
            Overlay::default()
        }
        None => editor.pointer(
            ui,
            &response,
            |pos| to_sheet(&fixed, pos),
            view.scale,
            document,
            scene.catalog,
        ),
    };

    painter.rect_filled(rect, 0.0, colors.sheet);
    // The grid, when it is wide enough to help.
    if view.scale >= 8.0 && scene.grid != Grid::None {
        let (x0, y0) = view.to_sheet(rect, rect.min);
        let (x1, y1) = view.to_sheet(rect, rect.max);
        let step = if view.scale >= 16.0 { 1 } else { 2 };
        if scene.grid == Grid::Lines {
            let line = Stroke::new(1.0, colors.grid);
            let first = |from: f32| (from.floor() as i32).div_euclid(step) * step;
            for x in (first(x0)..=x1.ceil() as i32).step_by(step as usize) {
                let at = view.to_screen(rect, Point::new(x, 0)).x;
                painter.vline(at, rect.y_range(), line);
            }
            for y in (first(y0)..=y1.ceil() as i32).step_by(step as usize) {
                let at = view.to_screen(rect, Point::new(0, y)).y;
                painter.hline(rect.x_range(), at, line);
            }
        }
        let mut y = (y0.floor() as i32).div_euclid(step) * step;
        while scene.grid == Grid::Dots && y as f32 <= y1 {
            let mut x = (x0.floor() as i32).div_euclid(step) * step;
            while x as f32 <= x1 {
                painter.circle_filled(view.to_screen(rect, Point::new(x, y)), 1.0, colors.grid);
                x += step;
            }
            y += step;
        }
    }

    // The light of what glows, under the drawing: its symbol and its name stay clear.
    if let Some(live) = &live_scene {
        draw_glows(
            &painter,
            *view,
            rect,
            document.schematic(),
            scene.catalog,
            live.glows,
        );
    }

    let sheet = Sheet {
        painter: &painter,
        view: *view,
        rect,
        texts: true,
        controls: live.as_ref().map_or(&[], |(l, _)| l.controls),
    };
    let schematic = overlay.moved.as_ref().unwrap_or(document.schematic());
    // While items move, the nets are those of the sheet before: no dots.
    let connectivity = scene.connectivity.filter(|_| overlay.moved.is_none());
    sheet.draw(
        schematic,
        document.selection(),
        scene.faulty,
        connectivity,
        scene.catalog,
        None,
    );

    // What the editor is doing.
    let preview = colors.touch.gamma_multiply(0.7);
    if let Some(ghost) = &overlay.ghost {
        let mut one = Schematic::new();
        one.directives = document.schematic().directives.clone();
        one.add_part(ghost.clone());
        sheet.draw(
            &one,
            &Default::default(),
            &HashSet::new(),
            None,
            scene.catalog,
            Some(preview),
        );
    }
    let width = (view.scale / 10.0).clamp(1.0, 3.0);
    let wire = if overlay.blocked {
        colors.error
    } else {
        preview
    };
    for &(a, b) in &overlay.wire {
        if a != b {
            painter.line_segment(
                [view.to_screen(rect, a), view.to_screen(rect, b)],
                Stroke::new(width, wire),
            );
        }
    }
    if let Some((place, name)) = &overlay.label {
        sheet.draw_label(place, name, preview);
    }
    if let Some((at, text)) = &overlay.text {
        sheet.draw_text(*at, text, TextSize::Normal, preview);
    }
    if let Some(at) = overlay.spot {
        painter.circle_stroke(
            view.to_screen(rect, at),
            width * 2.5,
            Stroke::new(1.0, preview),
        );
    }
    if let Some((a, b)) = overlay.area {
        let to = |p: [f32; 2]| rect.min + view.offset + Vec2::new(p[0], p[1]) * view.scale;
        let area = Rect::from_two_pos(to(a), to(b));
        painter.rect_filled(area, 0.0, preview.gamma_multiply(0.15));
        painter.rect_stroke(
            area,
            0.0,
            Stroke::new(1.0, preview),
            egui::StrokeKind::Inside,
        );
    }
    draw_meters(&painter, *view, rect, schematic, scene.meters);
    draw_scopes(&painter, *view, rect, schematic, scene.scopes);
    draw_generators(&painter, *view, rect, schematic, scene.generators);
    draw_lights(
        &painter,
        *view,
        rect,
        schematic,
        scene.catalog,
        scene.lights,
    );
    draw_screens(
        &painter,
        *view,
        rect,
        schematic,
        scene.catalog,
        scene.screens,
    );
    draw_shafts(
        &painter,
        *view,
        rect,
        schematic,
        scene.catalog,
        scene.shafts,
    );
    draw_sounds(
        &painter,
        *view,
        rect,
        schematic,
        scene.catalog,
        scene.sounds,
    );
    draw_lamps(&painter, *view, rect, schematic, scene.catalog, scene.lamps);
    if overlay.moved.is_none() {
        draw_values(&painter, *view, rect, scene);
    }
    let boxes = draw_probes(
        &painter,
        *view,
        rect,
        schematic,
        document.selection(),
        scene.catalog,
        scene.tags,
    );
    editor.set_tag_boxes(boxes);
    if let Some(live) = live_scene {
        draw_live(
            &painter,
            *view,
            rect,
            document.schematic(),
            scene.catalog,
            live,
        );
        for v in &values {
            let frame = slider::on_screen(v.place, rect.min + view.offset, view.scale);
            slider::draw_value(&painter, frame, control_text(&live.controls[v.index]));
        }
        for s in &sliders {
            let c = &live.controls[s.index];
            let slider = Slider {
                frame: slider::on_screen(s.place, rect.min + view.offset, view.scale),
                value: c.value,
                min: c.min,
                max: c.max,
            };
            slider.draw(&painter, &s.response);
        }
    }
    if let (Some(entry), Some((live, gesture))) = (typing, live) {
        let place = values.iter().find(|v| v.index == entry.index);
        if let (Some(v), Some(c)) = (place, live.controls.get(entry.index)) {
            let frame = slider::on_screen(v.place, rect.min + view.offset, view.scale);
            let index = entry.index;
            let (mut kept, mut value) =
                entry_field(ui.ctx(), frame, entry, c, document.schematic());
            // (A slow click on a field leaves the keyboard where it was.)
            if gesture.entry.is_some()
                && let Some(left) = kept.take()
            {
                value = typed_value(&left, c);
            }
            actions.extend(value.map(|value| LiveAction::Set { index, value }));
            // (A click on another field has opened that one; on the same one, it starts from what
            // was typed.)
            if let (Some(next), Some(value)) = (&mut gesture.entry, value)
                && next.index == index
            {
                next.text = c.control.text(value).unwrap_or_default();
            }
            gesture.entry = gesture.entry.take().or(kept);
        }
    }
    let ctx = ui.ctx().clone();
    if live_scene.is_none() {
        editor.label_field(&ctx, |p| fixed.to_screen(rect, p), document);
        editor.text_field(&ctx, |p| fixed.to_screen(rect, p), document);
    }
    let hover = response.hover_pos().map(|pos| to_sheet(&fixed, pos));
    view.last = Some((rect, view.offset, view.scale));
    Shown {
        response,
        hover,
        actions,
    }
}

/// Whether a control is typed in a field: a date or a time.
fn is_typed(control: Control) -> bool {
    matches!(control, Control::Date | Control::Time)
}

/// What `control`'s field says while it is not worked.
fn control_text(control: &ControlState) -> String {
    let typed = control.control.text(control.value);
    typed.unwrap_or_else(|| knob_text(control.value))
}

/// The value typed in `entry`, if it is one and not the one `control` has.
fn typed_value(entry: &Entry, control: &ControlState) -> Option<f64> {
    let value = control.control.read(&entry.text)?;
    (value != control.value.floor()).then_some(value)
}

/// The box in which `entry`, the date or the time `control`, is set, beside its field, `frame`:
/// typed, or stepped by the buttons under it. Set or Enter sets it, and so does a click elsewhere
/// if it was changed; Cancel and Escape do not. Gives back the entry while it goes on, and the
/// value to set.
fn entry_field(
    ctx: &egui::Context,
    frame: Rect,
    mut entry: Entry,
    control: &ControlState,
    schematic: &Schematic,
) -> (Option<Entry>, Option<f64>) {
    let part = schematic.parts.iter().find(|p| p.id == control.part);
    let name = part.map_or("", |p| p.name.as_str());
    let (what, typed, example, numbers) = match control.control {
        Control::Date => (
            "date",
            "2026-12-31",
            "such as 2026-12-31, from 2000 to 2099",
            ["Year", "Month", "Day"],
        ),
        _ => (
            "time",
            "18:30:00",
            "such as 18:30:00",
            ["Hour", "Minute", "Second"],
        ),
    };
    // The same again sets it again: half a step more tells the chip.
    let set = |v: f64| {
        if v == control.value { v + 0.5 } else { v }
    };
    let mut out = (None, None);
    let area = egui::Id::unique("live entry");
    let place = ctx.memory(|m| m.area_rect(area));
    egui::Area::new(area)
        .fixed_pos(frame.right_top() + Vec2::new(16.0, -8.0))
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_width(ENTRY_WIDTH);
                let label = ui.label(format!("Set the {what} of {name}:")).id;
                let id = egui::Id::unique("live entry field");
                let edit = egui::TextEdit::singleline(&mut entry.text).id(id);
                let field = ui.add(edit.desired_width(f32::INFINITY)).labelled_by(label);
                if std::mem::take(&mut entry.fresh) {
                    field.request_focus();
                    let mut state =
                        egui::text_edit::TextEditState::load(ctx, id).unwrap_or_default();
                    let all = egui::text::CCursorRange::select_all_str(&entry.text);
                    state.cursor.set_char_range(Some(all));
                    state.store(ctx, id);
                }
                entry.refused &= !field.changed();
                let mut in_box = field.has_focus();
                in_box |= entry_steps(ui, &mut entry, control, numbers);
                let value = control.control.read(&entry.text);
                if entry.refused {
                    let problem = format!("Write a {what} {example}");
                    ui.colored_label(ui.visuals().error_fg_color, problem);
                } else {
                    ui.weak(format!("Or type it as {typed}, then Enter"));
                }
                let (sets, cancels) = ui
                    .horizontal(|ui| (ui.button("Set"), ui.button("Cancel")))
                    .inner;
                in_box |= sets.has_focus() || cancels.has_focus();
                let pressed = |key| ui.input(|i| i.key_pressed(key));
                if cancels.clicked() || pressed(egui::Key::Escape) {
                    return;
                }
                let entered = field.lost_focus() && pressed(egui::Key::Enter);
                if sets.clicked() || entered {
                    out.1 = value.map(set);
                    if value.is_none() {
                        entry.refused = true;
                        field.request_focus();
                        out.0 = Some(entry);
                    }
                    return;
                }
                if in_box {
                    out.0 = Some(entry);
                    return;
                }
                let (clicked, at, keys) = ui.input(|i| {
                    let key = |e: &egui::Event| matches!(e, egui::Event::Key { pressed: true, .. });
                    let clicked = i.pointer.any_pressed() || i.pointer.any_released();
                    (clicked, i.pointer.interact_pos(), i.events.iter().any(key))
                });
                if clicked && !place.zip(at).is_some_and(|(r, at)| r.contains(at)) {
                    out.1 = typed_value(&entry, control);
                    return;
                }
                // Nobody left it: a click in the box, or something else took the keyboard, such
                // as the system. (A key may be moving it to a button of the box.)
                if !keys {
                    field.request_focus();
                }
                out.0 = Some(entry);
            });
        });
    out
}

/// How wide the box of a date or a time is inside, in points.
const ENTRY_WIDTH: f32 = 190.0;
/// A button held down steps again after the first of these times, then each second one, in seconds.
const STEP_AGAIN: [f64; 2] = [0.5, 0.08];

/// The buttons that step each of the `numbers` of `entry`, one more above its name and one less
/// under it; what is no date or time is stepped from the value `control` has. Gives back whether
/// one of them has the keyboard.
fn entry_steps(
    ui: &mut egui::Ui,
    entry: &mut Entry,
    control: &ControlState,
    numbers: [&str; 3],
) -> bool {
    let now = ui.input(|i| i.time);
    let (mut focused, mut held, mut wanted) = (false, None, None);
    ui.columns(3, |columns| {
        for (place, (ui, number)) in columns.iter_mut().zip(numbers).enumerate() {
            ui.vertical_centered_justified(|ui| {
                for up in [true, false] {
                    let button = ui.button(if up { "+" } else { "−" });
                    let more = if up { "more" } else { "less" };
                    let name = format!("One {} {more}", number.to_lowercase());
                    button
                        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
                    focused |= button.has_focus();
                    let next = entry.held;
                    if button.is_pointer_button_down_on() {
                        let due = next.is_none_or(|next| now >= next);
                        let wait = STEP_AGAIN[usize::from(next.is_some())];
                        held = if due { Some(now + wait) } else { next };
                        wanted = wanted.or(due.then_some((place, up)));
                    } else if button.clicked() && next.is_none() {
                        // By the keyboard, or pressed and let go within a frame.
                        wanted = Some((place, up));
                    }
                    if up {
                        ui.label(number);
                    }
                }
            });
        }
    });
    entry.held = held;
    if let Some(next) = held {
        let wait = (next - now).max(0.0);
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_secs_f64(wait));
    }
    if let Some((place, up)) = wanted {
        let from = control.control.read(&entry.text);
        let from = from.unwrap_or(control.value.floor());
        let to = control.control.step(from, place, up);
        entry.text = control.control.text(to).unwrap_or_default();
        entry.refused = false;
    }
    focused
}

/// A knob's slider on the sheet.
struct KnobSlider {
    /// Its control.
    index: usize,
    /// Where it is on the sheet, in grid units.
    place: Rect,
    /// Where it was put for the pointer this frame, with the value shown.
    slider: Slider,
    response: egui::Response,
}

/// Where a knob whose slider is closed says its value.
struct KnobValue {
    /// Its control.
    index: usize,
    /// Where it is on the sheet, in grid units.
    place: Rect,
}

/// The slider of the knob `open`, and where `live`'s other knobs say their values: on the area
/// that the part's symbol has for each, or beside the part, where it covers the least.
fn sense_sliders(
    ui: &egui::Ui,
    rect: Rect,
    view: View,
    schematic: &Schematic,
    catalog: &Catalog,
    live: &LiveScene<'_>,
    open: Option<usize>,
) -> (Vec<KnobSlider>, Vec<KnobValue>) {
    let knob = |c: &ControlState| c.on_sheet && (c.control == Control::Knob || is_typed(c.control));
    let mut out = (Vec::new(), Vec::new());
    if !live.controls.iter().any(knob) {
        return out;
    }
    let mut taken = drawn(schematic, catalog);
    let Some(room) = sheet_bounds(schematic, catalog) else {
        return out;
    };
    // As much round the circuit as fitting it leaves.
    let room = grid_rect(room).expand(FIT_MARGIN);
    for (index, c) in live.controls.iter().enumerate().filter(|(_, c)| knob(c)) {
        let Some(body) = bounds(schematic, catalog, Some(&BTreeSet::from([c.part]))) else {
            continue;
        };
        let opened = open == Some(index);
        let own = control_area(schematic, catalog, c);
        if let Some(place) = own {
            out.1.push(KnobValue { index, place });
            if !opened {
                continue;
            }
        }
        let size = if opened {
            slider::SIZE
        } else if is_typed(c.control) {
            slider::TYPED_SIZE
        } else {
            slider::VALUE_SIZE
        };
        let place = slider::place(grid_rect(body), &taken, room, size, view.scale);
        taken.push(place);
        if !opened {
            out.1.push(KnobValue { index, place });
            continue;
        }
        let slider = Slider {
            frame: slider::on_screen(place, rect.min + view.offset, view.scale),
            value: c.value,
            min: c.min,
            max: c.max,
        };
        let part = schematic.parts.iter().find(|p| p.id == c.part);
        let name = format!("{} {}", part.map_or("", |p| p.name.as_str()), c.name);
        let id = egui::Id::unique("knob slider").with((c.part, &c.name));
        let response = slider
            .sense(ui, id, rect, &name)
            .on_hover_text(slider::hint(&name));
        out.0.push(KnobSlider {
            index,
            place,
            slider,
            response,
        });
    }
    out
}

/// The area that the symbol of its part has for `control` (a board's button, one of several
/// knobs), on the sheet, in grid units.
fn control_area(schematic: &Schematic, catalog: &Catalog, control: &ControlState) -> Option<Rect> {
    let part = schematic.parts.iter().find(|p| p.id == control.part)?;
    let symbol = catalog.drawing(part, schematic).ok()?;
    let areas = &symbol.controls;
    let area = areas
        .iter()
        .find(|a| a.parameter.eq_ignore_ascii_case(&control.name))?;
    let corner = |p: SymbolPoint| Pos2::from(place_f(p, part.at, part.rotation, part.mirror));
    Some(Rect::from_two_pos(corner(area.from), corner(area.to)))
}

/// The pad on which a stick is pushed, on the symbol of its part.
struct Pad<'a> {
    part: &'a simf_schematic::Part,
    /// Its middle on the symbol, and its radius.
    center: SymbolPoint,
    radius: f32,
    /// Its controls, from left to right and upwards.
    controls: [usize; 2],
}

impl Pad<'_> {
    /// The stick's cap, in parts of the pad's radius; it goes as far as the pad's edge.
    const CAP: f32 = 0.4;

    /// The one of control `index` of `live`, if that is a stick's.
    fn of<'a>(
        schematic: &'a Schematic,
        catalog: &Catalog,
        live: &LiveScene<'_>,
        index: usize,
    ) -> Option<Pad<'a>> {
        let control = &live.controls[index];
        let part = schematic.parts.iter().find(|p| p.id == control.part)?;
        let symbol = catalog.drawing(part, schematic).ok()?;
        let area = (symbol.controls.iter()).find(|a| {
            a.parameters()
                .any(|p| p.eq_ignore_ascii_case(&control.name))
        })?;
        let named = |name: &str| {
            let is = |c: &ControlState| c.part == part.id && c.name.eq_ignore_ascii_case(name);
            live.controls.iter().position(is)
        };
        let (from, to) = (area.from, area.to);
        Some(Pad {
            part,
            center: [(from[0] + to[0]) / 2.0, (from[1] + to[1]) / 2.0],
            radius: (to[0] - from[0]).abs().min((to[1] - from[1]).abs()) / 2.0,
            controls: [named(&area.parameter)?, named(area.vertical.as_ref()?)?],
        })
    }

    /// Where a point of the pad is on the sheet: `x` to the right and `y` upwards on the symbol,
    /// in parts of its radius.
    fn place(&self, x: f32, y: f32) -> [f32; 2] {
        let [cx, cy] = self.center;
        let at = [cx + x * self.radius, cy - y * self.radius];
        place_f(at, self.part.at, self.part.rotation, self.part.mirror)
    }

    /// How far the stick is pushed, -1 to 1 each way, by a pointer at `at` on the sheet: no
    /// farther than the pad's edge.
    fn pushed(&self, at: [f32; 2]) -> [f64; 2] {
        // The pad's own directions on the sheet: a turned part's stick turns with it.
        let middle = self.place(0.0, 0.0);
        let from = |p: [f32; 2]| Vec2::new(p[0] - middle[0], p[1] - middle[1]);
        let along = |axis: Vec2| from(at).dot(axis) / axis.length_sq() / (1.0 - Self::CAP);
        let push = Vec2::new(
            along(from(self.place(1.0, 0.0))),
            along(from(self.place(0.0, 1.0))),
        );
        let push = push / push.length().max(1.0);
        [push.x.into(), push.y.into()]
    }
}

/// What a control is, `push` (-1 to 1) from its middle.
fn pushed_value(control: &ControlState, push: f64) -> f64 {
    let (middle, half) = (
        (control.min + control.max) / 2.0,
        (control.max - control.min) / 2.0,
    );
    middle + push * half
}

/// The stick of `pad` where it is pushed to, on its pad.
fn draw_stick(painter: &Painter, view: View, rect: Rect, pad: &Pad<'_>, live: LiveScene<'_>) {
    let colors = theme::of(painter.ctx());
    let screen = |p: [f32; 2]| rect.min + view.offset + Vec2::from(p) * view.scale;
    let [x, y] = pad.controls.map(|k| {
        let c = &live.controls[k];
        let half = (c.max - c.min) / 2.0;
        ((c.value - (c.min + c.max) / 2.0) / half) as f32
    });
    // (Values given in the schematic may be in the pad's corners.)
    let push = Vec2::new(x, y);
    let push = push / push.length().max(1.0) * (1.0 - Pad::CAP);
    let radius = pad.radius * view.scale;
    let (middle, cap) = (
        screen(pad.place(0.0, 0.0)),
        screen(pad.place(push.x, push.y)),
    );
    painter.circle(middle, radius, colors.sheet, Stroke::new(2.0, colors.told));
    let away = push != Vec2::ZERO;
    let color = if away { colors.touch } else { colors.told };
    painter.line_segment(
        [middle, cap],
        Stroke::new(radius * 0.2, color.gamma_multiply(0.6)),
    );
    painter.circle(
        cap,
        radius * Pad::CAP,
        color.gamma_multiply(0.45),
        Stroke::new(2.0, color),
    );
}

/// Where a label is drawn, in grid units.
fn label_rect(place: &LabelPlace) -> Rect {
    let (low, high) = place.area();
    Rect::from_min_max(low.into(), high.into())
}

/// The corners of the drawing, for fitting it: its items' ([`bounds`]), its parts' names
/// and values, and its labels' drawings.
pub fn sheet_bounds(schematic: &Schematic, catalog: &Catalog) -> Option<(Point, Point)> {
    let captions = schematic.parts.iter().flat_map(|part| {
        let symbol = catalog.drawing(part, schematic);
        symbol.map_or_else(|_| Vec::new(), |s| caption_boxes(catalog, part, &s))
    });
    let captions = captions.map(|(low, high)| Rect::from_min_max(low.into(), high.into()));
    let places = label_places(schematic, catalog);
    let labels = places.values().map(label_rect);
    bounds_with(schematic, catalog, captions.chain(labels))
}

/// The corners of the items of `schematic` and of `more`.
fn bounds_with(
    schematic: &Schematic,
    catalog: &Catalog,
    more: impl Iterator<Item = Rect>,
) -> Option<(Point, Point)> {
    let (mut low, mut high) = bounds(schematic, catalog, None)?;
    for at in more {
        low.x = low.x.min(at.left().floor() as i32);
        low.y = low.y.min(at.top().floor() as i32);
        high.x = high.x.max(at.right().ceil() as i32);
        high.y = high.y.max(at.bottom().ceil() as i32);
    }
    Some((low, high))
}

/// Two corners on the sheet as a rectangle, in grid units.
fn grid_rect((low, high): (Point, Point)) -> Rect {
    Rect::from_min_max(grid_pos(low), grid_pos(high))
}

fn grid_pos(p: Point) -> Pos2 {
    Pos2::new(p.x as f32, p.y as f32)
}

/// What the drawing of `schematic` takes on the sheet, in grid units: its parts with their
/// names and values, its wires, its labels, its grounds, its probes and its texts. A text's width is
/// an estimate, a probe's tag has room for any reading: what a run shows moves no slider.
pub(crate) fn drawn(schematic: &Schematic, catalog: &Catalog) -> Vec<Rect> {
    /// A probe's tag with a long reading.
    const TAG: Vec2 = Vec2::new(5.5, 1.2);
    let item = |id: ItemId| {
        let at = bounds(schematic, catalog, Some(&BTreeSet::from([id])))?;
        Some(grid_rect(at).expand(0.3))
    };
    let mut out = Vec::new();
    for part in &schematic.parts {
        out.extend(item(part.id));
        let Ok(symbol) = catalog.drawing(part, schematic) else {
            continue;
        };
        out.extend(
            caption_boxes(catalog, part, &symbol)
                .into_iter()
                .map(|(low, high)| Rect::from_min_max(low.into(), high.into())),
        );
    }
    out.extend(
        schematic
            .wires
            .iter()
            .map(|w| Rect::from_two_pos(grid_pos(w.from), grid_pos(w.to)).expand(0.3)),
    );
    out.extend(schematic.grounds.iter().filter_map(|g| item(g.id)));
    out.extend(label_places(schematic, catalog).values().map(label_rect));
    out.extend(schematic.texts.iter().map(|t| grid_rect(t.corners())));
    out.extend(schematic.probes.iter().filter_map(|p| {
        let place = probe_place(schematic, catalog, p).or_else(|| probe_fallback(schematic, p))?;
        let [x, y] = place.anchor();
        let align = tag_align(Vec2::new(place.out[0], place.out[1]));
        Some(align.anchor_size(Pos2::new(x, y), TAG))
    }));
    out
}

/// The control of `live` whose part is at `at` on the sheet, if one.
fn control_at(
    schematic: &Schematic,
    catalog: &Catalog,
    live: &LiveScene<'_>,
    at: [f32; 2],
    scale: f32,
    tags: &TagBoxes,
) -> Option<usize> {
    // On a part itself first: zoomed out, what is near a label or a ground on its pins
    // would leave nothing of it.
    let worked = |id: &ItemId| live.controls.iter().any(|c| c.part == *id && c.on_sheet);
    let id = hit_drawn(schematic, catalog, at, 0.0, tags)
        .filter(worked)
        .or_else(|| hit_drawn(schematic, catalog, at, CONTROL_PIXELS / scale, tags))?;
    // A symbol with control areas (a board's buttons) is worked only on them, each
    // area its own parameter; any other part anywhere on it, by its first control.
    let part = schematic.parts.iter().find(|p| p.id == id)?;
    let symbol = catalog.drawing(part, schematic).ok()?;
    if !symbol.controls.is_empty() {
        let parameter = symbol.control_at(part, at)?;
        return live
            .controls
            .iter()
            .position(|c| c.part == id && c.on_sheet && c.name.eq_ignore_ascii_case(parameter));
    }
    live.controls
        .iter()
        .position(|c| c.part == id && c.on_sheet)
}

/// How close (in pixels) the pointer must be to a part to work it.
const CONTROL_PIXELS: f32 = 8.0;

/// The pointer on a live run's sheet: knobs turned by their sliders (a click on the part
/// opens it) or the wheel,
/// buttons pressed while held, switches flipped by a click; an Alt+click probes, a
/// click elsewhere selects.
#[allow(clippy::too_many_arguments)]
fn live_pointer(
    ui: &egui::Ui,
    response: &egui::Response,
    to_sheet: impl Fn(Pos2) -> [f32; 2],
    hovered: Option<usize>,
    sliders: &[KnobSlider],
    document: &Document,
    catalog: &Catalog,
    live: LiveScene<'_>,
    gesture: &mut Gesture,
    scale: f32,
    tags: &TagBoxes,
) -> Vec<LiveAction> {
    let mut actions = Vec::new();
    let controls = live.controls;
    let (primary_pressed, primary_down, alt, wheel) = ui.input(|i| {
        (
            i.pointer.primary_pressed(),
            i.pointer.primary_down(),
            i.modifiers.alt,
            wheel_turn(&i.raw.events),
        )
    });
    let kind = |k: usize| controls[k].control;
    let set = |actions: &mut Vec<LiveAction>, k: usize, value: f64| {
        let c = &controls[k];
        let value = value.clamp(c.min, c.max);
        // Against what this frame set already (a tap presses and releases in one frame),
        // else the value shown.
        let now = actions
            .iter()
            .rev()
            .find_map(|a| match a {
                LiveAction::Set { index, value } if *index == k => Some(*value),
                _ => None,
            })
            .unwrap_or(c.value);
        if value != now {
            actions.push(LiveAction::Set { index: k, value });
        }
    };

    // A push button: pressed while the primary button is held on it.
    if primary_pressed
        && !alt
        && let Some(k) = hovered.filter(|&k| kind(k) == Control::Press)
    {
        gesture.pressed = Some(k);
        set(&mut actions, k, 1.0);
    }
    if let Some(k) = gesture.pressed
        && (!primary_down || hovered != Some(k))
    {
        gesture.pressed = None;
        set(&mut actions, k, 0.0);
    }

    // A stick: it follows the pointer while the primary button is held, and springs back to its
    // middle when it is let go; with Shift, it stays where it is.
    if primary_pressed
        && !alt
        && let Some(k) = hovered.filter(|&k| kind(k) == Control::Stick)
    {
        gesture.stick = Pad::of(document.schematic(), catalog, &live, k).map(|p| p.controls);
    }
    if let Some(pair) = gesture.stick {
        let (at, shift) = ui.input(|i| (i.pointer.latest_pos(), i.modifiers.shift));
        let pad = Pad::of(document.schematic(), catalog, &live, pair[0]);
        let push = match (primary_down, pad, at) {
            (true, Some(pad), Some(at)) => Some(pad.pushed(to_sheet(at))),
            (true, ..) => None,
            (false, ..) => (!shift).then_some([0.0; 2]),
        };
        for (k, push) in pair.into_iter().zip(push.into_iter().flatten()) {
            set(&mut actions, k, pushed_value(&controls[k], push));
        }
        if !primary_down {
            gesture.stick = None;
        }
    }

    // A knob: its slider, by the pointer and the keyboard.
    for s in sliders {
        // Alt+click probes what is under it, as anywhere on the sheet.
        if alt
            && s.response.clicked()
            && let Some(pos) = s.response.interact_pointer_pos()
        {
            actions.push(LiveAction::Probe(to_sheet(pos)));
        }
        let c = &controls[s.index];
        let mut drag = gesture.knob.filter(|(k, _)| *k == s.index).map(|(_, d)| d);
        let going = drag.is_some();
        let step = KNOB_NOTCH * (c.max - c.min);
        if let Some(value) = s.slider.work(ui, &s.response, &mut drag, step) {
            set(&mut actions, s.index, value);
        }
        if going || drag.is_some() {
            gesture.knob = drag.map(|d| (s.index, d));
        }
    }
    // A click on a knob's part opens its slider; one anywhere else, in the window too,
    // closes it. (An Alt+click only probes.)
    if ui.input(|i| i.pointer.primary_clicked())
        && !alt
        && !sliders.iter().any(|s| s.response.clicked())
    {
        let knob = hovered.filter(|&k| kind(k) == Control::Knob);
        if gesture.open != knob {
            gesture.open = knob;
            ui.ctx().request_repaint();
        }
    }
    // A click on a date or a time, however slow, opens the box where it is typed.
    let typed = hovered.filter(|&k| is_typed(kind(k)));
    if primary_pressed {
        let on_slider = sliders.iter().any(|s| s.response.contains_pointer());
        gesture.entry_press = typed.filter(|_| !alt && !on_slider);
    }
    if ui.input(|i| i.pointer.primary_released())
        && let Some(index) = gesture.entry_press.take()
        && typed == Some(index)
    {
        gesture.entry = Some(Entry {
            index,
            text: control_text(&controls[index]),
            fresh: true,
            held: None,
            refused: false,
        });
        ui.ctx().request_repaint();
    }
    // Or the wheel over the slider or the part: a notch a step, a touchpad's small scrolls
    // adding up to one.
    let notches = gesture.wheel(hovered.filter(|&k| kind(k) == Control::Knob), wheel);
    if notches != 0.0
        && let Some(k) = hovered.filter(|&k| kind(k) == Control::Knob)
    {
        let c = &controls[k];
        set(
            &mut actions,
            k,
            c.value + f64::from(notches) * KNOB_NOTCH * (c.max - c.min),
        );
    }

    // A click: flips a switch, probes with Alt, selects anything else.
    if response.clicked()
        && let Some(pos) = response.interact_pointer_pos()
    {
        let at = to_sheet(pos);
        if alt {
            actions.push(LiveAction::Probe(at));
        } else {
            match hovered {
                Some(k) if kind(k) == Control::Toggle => {
                    let flipped = if controls[k].value > 0.5 { 0.0 } else { 1.0 };
                    set(&mut actions, k, flipped);
                }
                Some(_) => {}
                None => {
                    let id = hit_drawn(
                        document.schematic(),
                        catalog,
                        at,
                        CONTROL_PIXELS / scale,
                        tags,
                    );
                    actions.push(LiveAction::Select(id));
                }
            }
        }
    }
    actions
}

/// The light of each part that glows: brightest at the middle of its pins (where the
/// diode of an LED is; its symbol's arrows stand to one side), fading out to nothing.
fn draw_glows(
    painter: &Painter,
    view: View,
    rect: Rect,
    schematic: &Schematic,
    catalog: &Catalog,
    glows: &[GlowState],
) {
    /// The circles and the spokes the fading is drawn with.
    const RINGS: usize = 12;
    const SPOKES: usize = 48;
    let colors = theme::of(painter.ctx());
    for glow in glows.iter().filter(|g| g.brightness > 0.0) {
        let Some(part) = schematic.parts.iter().find(|p| p.id == glow.part) else {
            continue;
        };
        let Some((middle, reach)) = glow_place(part, schematic, catalog) else {
            continue;
        };
        let middle = rect.min + view.offset + middle * view.scale;
        let reach = reach * view.scale;
        let [r, g, b] = glow.color;
        let color = Color32::from_rgb(r, g, b);
        let shade = |out: f32| theme::glow(&colors, color, glow.brightness, out);
        let mut mesh = egui::Mesh::default();
        mesh.colored_vertex(middle, shade(0.0));
        for ring in 1..=RINGS {
            let out = ring as f32 / RINGS as f32;
            for spoke in 0..SPOKES {
                let angle = spoke as f32 / SPOKES as f32 * std::f32::consts::TAU;
                mesh.colored_vertex(middle + Vec2::angled(angle) * out * reach, shade(out));
            }
        }
        // Vertex `spoke` of ring `ring`: the middle is ring 0.
        let vertex = |ring: usize, spoke: usize| match ring {
            0 => 0,
            _ => (1 + (ring - 1) * SPOKES + spoke % SPOKES) as u32,
        };
        for ring in 0..RINGS {
            for spoke in 0..SPOKES {
                let (a, b) = (vertex(ring, spoke), vertex(ring, spoke + 1));
                let (c, d) = (vertex(ring + 1, spoke), vertex(ring + 1, spoke + 1));
                mesh.add_triangle(a, c, d);
                if ring > 0 {
                    mesh.add_triangle(a, d, b);
                }
            }
        }
        painter.add(egui::Shape::mesh(mesh));
    }
}

/// Where the light of `part` is centred on the sheet and how far it reaches, in grid units.
fn glow_place(part: &Part, schematic: &Schematic, catalog: &Catalog) -> Option<(Vec2, f32)> {
    let symbol = catalog.drawing(part, schematic).ok()?;
    let mut pins = Rect::NOTHING;
    for pin in &symbol.pins {
        let at = [pin.at.x as f32, pin.at.y as f32];
        let [x, y] = place_f(at, part.at, part.rotation, part.mirror);
        pins.extend_with(Pos2::new(x, y));
    }
    pins.is_finite().then(|| {
        let reach = 0.5 * pins.width().max(pins.height()) + 1.2;
        (pins.center().to_vec2(), reach)
    })
}

/// A live run's parts worked by the pointer: each control's state beside it, and a frame round
/// the part and its name and value.
fn draw_live(
    painter: &Painter,
    view: View,
    rect: Rect,
    schematic: &Schematic,
    catalog: &Catalog,
    live: LiveScene<'_>,
) {
    let colors = theme::of(painter.ctx());
    let screen = |r: Rect| {
        let at = |p: Pos2| rect.min + view.offset + p.to_vec2() * view.scale;
        Rect::from_min_max(at(r.min), at(r.max))
    };
    // A part with its pins, and its frame: a little out of the part and its name and value, but
    // a little in from the end of a pin along its lead, where labels are.
    let area = |id: ItemId| {
        let body = grid_rect(bounds(schematic, catalog, Some(&BTreeSet::from([id])))?);
        let part = schematic.parts.iter().find(|p| p.id == id)?;
        let mut frame = body.expand(0.3);
        let Ok(symbol) = catalog.drawing(part, schematic) else {
            return Some((screen(body), screen(frame)));
        };
        let on_sheet = |p| Pos2::from(place_f(p, part.at, part.rotation, part.mirror));
        for pin in &symbol.pins {
            let end = [pin.at.x as f32, pin.at.y as f32];
            let next = symbol.shapes.iter().find_map(|s| match s {
                Shape::Line { points } if points.first() == Some(&end) => points.get(1),
                Shape::Line { points } if points.last() == Some(&end) => points.iter().nth_back(1),
                _ => None,
            });
            let Some(&next) = next else {
                continue;
            };
            let (end, next) = (on_sheet(end), on_sheet(next));
            let lead = next - end;
            let inset = 0.5_f32.min(lead.length());
            if lead.x.abs() > lead.y.abs() {
                if lead.x > 0.0 && end.x == body.left() {
                    frame.min.x = end.x + inset;
                } else if lead.x < 0.0 && end.x == body.right() {
                    frame.max.x = end.x - inset;
                }
            } else if lead.y > 0.0 && end.y == body.top() {
                frame.min.y = end.y + inset;
            } else if lead.y < 0.0 && end.y == body.bottom() {
                frame.max.y = end.y - inset;
            }
        }
        let mut frame = screen(frame);
        let placing = Placing {
            view,
            rect,
            at: part.at,
            rotation: part.rotation,
            mirror: part.mirror,
        };
        let font = caption_font(view.scale);
        for (at, anchor, text) in captions(&placing, catalog, part, &symbol, font.size) {
            let size = painter
                .layout_no_wrap(text, font.clone(), colors.told)
                .size();
            frame = frame.union(anchor.anchor_size(at, size).expand(0.3 * view.scale));
        }
        Some((screen(body), frame))
    };
    let font = FontId::proportional((view.scale * 0.65).clamp(9.0, 15.0));
    for (index, c) in live.controls.iter().enumerate().filter(|(_, c)| c.on_sheet) {
        // A stick's two controls have one pad.
        if c.control == Control::Stick {
            if let Some(pad) = Pad::of(schematic, catalog, &live, index)
                && pad.controls[0] == index
            {
                draw_stick(painter, view, rect, &pad, live);
            }
            continue;
        }
        // An area of the symbol's own: outlined in cyan where it is, a button's filled while
        // pressed; the rest of the part (its pins) stays as drawn.
        if let Some(at) = control_area(schematic, catalog, c) {
            let screen = |p: Pos2| rect.min + view.offset + p.to_vec2() * view.scale;
            let at = Rect::from_min_max(screen(at.min), screen(at.max));
            let button = matches!(c.control, Control::Press | Control::Toggle);
            if button && c.value > 0.5 {
                painter.rect_filled(at, 2.0, colors.told.gamma_multiply(0.45));
            }
            painter.rect_stroke(
                at,
                2.0,
                Stroke::new(if button { 2.0 } else { 1.0 }, colors.told),
                egui::StrokeKind::Outside,
            );
            continue;
        }
        let Some((body, frame)) = area(c.part) else {
            continue;
        };
        let (text, on) = match c.control {
            // Its slider, or the text in its place, says the value.
            Control::Knob | Control::Stick | Control::Date | Control::Time => (String::new(), true),
            Control::Press => {
                let on = c.value > 0.5;
                ((if on { "pressed" } else { "press" }).to_string(), on)
            }
            Control::Toggle => {
                let on = c.value > 0.5;
                ((if on { "on" } else { "off" }).to_string(), on)
            }
        };
        let color = if on { colors.touch } else { colors.weak };
        painter.rect_stroke(
            frame,
            3.0,
            Stroke::new(1.5, color),
            egui::StrokeKind::Outside,
        );
        if text.is_empty() {
            continue;
        }
        let galley = painter.layout_no_wrap(text, font.clone(), color);
        let at = Align2::CENTER_TOP.anchor_size(
            Pos2::new(
                body.center().x,
                body.bottom().max(frame.bottom()) + view.scale * 0.4,
            ),
            galley.size(),
        );
        painter.rect_filled(at.expand(1.5), 2.0, colors.sheet.gamma_multiply(0.85));
        painter.galley(at.min, galley, color);
    }
}

/// A knob's value as shown: two decimals.
pub fn knob_text(value: f64) -> String {
    format!("{value:.2}")
}

/// The operating point's values: voltages above their wire, currents beside their
/// part, each on a backing so that it reads over the drawing.
fn draw_values(painter: &Painter, view: View, rect: Rect, scene: &Scene<'_>) {
    let colors = theme::of(painter.ctx());
    let font = FontId::monospace((view.scale * 0.7).clamp(8.0, 16.0));
    for label in scene.values {
        let mut color = match label.kind {
            LabelKind::Voltage => colors.told,
            LabelKind::Current => colors.current,
        };
        if scene.stale {
            color = colors.weak;
        }
        let at = rect.min + view.offset + Vec2::new(label.at[0], label.at[1]) * view.scale;
        let (anchor, shift) = match label.kind {
            LabelKind::Voltage => (Align2::CENTER_BOTTOM, Vec2::new(0.0, -view.scale * 0.3)),
            LabelKind::Current => (Align2::LEFT_CENTER, Vec2::new(view.scale * 1.2, 0.0)),
        };
        let galley = painter.layout_no_wrap(label.text.clone(), font.clone(), color);
        let text_rect = anchor.anchor_size(at + shift, galley.size());
        painter.rect_filled(
            text_rect.expand(1.5),
            2.0,
            colors.sheet.gamma_multiply(0.85),
        );
        painter.galley(text_rect.min, galley, color);
    }
}

/// What a probe's tag says.
#[derive(Debug, Clone, PartialEq)]
pub struct ProbeTag {
    /// The text: a value (`2.35 V`), or `V` / `I` while there is none.
    pub text: String,
    /// What the text is.
    pub state: TagState,
}

/// What a probe's tag text is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TagState {
    /// A value the circuit gave.
    Value,
    /// No value yet: no run, or one this probe cannot read.
    Idle,
    /// The probe reads nothing (off its wire, its pin gone).
    Broken,
}

/// What a meter's display shows.
#[derive(Debug, Clone, PartialEq)]
pub struct MeterFace {
    /// A reading (`2.5 V`), or dashes while there is none.
    pub text: String,
    /// What the text is.
    pub state: TagState,
    /// The display's box on the symbol, `[[left, top], [right, bottom]]`.
    pub display: [SymbolPoint; 2],
}

/// The shapes of the parts' components that light up (`[lights]`, a display's segments):
/// dark, or as much of their colour as they are lit (from `lit`).
fn draw_lights(
    painter: &Painter,
    view: View,
    rect: Rect,
    schematic: &Schematic,
    catalog: &Catalog,
    lit: &HashMap<(ItemId, String), (f32, [u8; 3])>,
) {
    let colors = theme::of(painter.ctx());
    for part in &schematic.parts {
        let PartKind::Component(name) = &part.kind else {
            continue;
        };
        let Ok(def) = catalog.component(name) else {
            continue;
        };
        let Some(lights) = &def.lights else {
            continue;
        };
        let to = |p: SymbolPoint| {
            let [x, y] = place_f(p, part.at, part.rotation, part.mirror);
            rect.min + view.offset + Vec2::new(x, y) * view.scale
        };
        for light in &lights.shapes {
            let light_now = lit.get(&(part.id, light.name.clone()));
            let (color, edge) = match light_now {
                Some(&(brightness, [r, g, b])) => {
                    let color = Color32::from_rgb(r, g, b);
                    let lit = theme::lit_shape(&colors, color, brightness);
                    (lit, theme::light_edge(&colors, color))
                }
                None => (colors.line, None),
            };
            let edge = edge.map_or(Stroke::NONE, |edge| Stroke::new(1.0, edge));
            match &light.shape {
                LightShape::Polygon(points) => {
                    let points = points.iter().map(|&p| to(p)).collect();
                    painter.add(egui::Shape::convex_polygon(points, color, edge));
                }
                LightShape::Circle { center, radius } => {
                    painter.circle(to(*center), radius * view.scale, color, edge);
                }
            }
        }
    }
}

/// What the displays (`[screen]`) and the lights of any colour (`[pixels]`) show: a character
/// display's dots over its backlight, or on a dark glass the dots of one that makes its own
/// light.
fn draw_screens(
    painter: &Painter,
    view: View,
    rect: Rect,
    schematic: &Schematic,
    catalog: &Catalog,
    faces: &HashMap<ItemId, ScreenFace>,
) {
    for part in &schematic.parts {
        let (PartKind::Component(name), Some(face)) = (&part.kind, faces.get(&part.id)) else {
            continue;
        };
        let Ok(def) = catalog.component(name) else {
            continue;
        };
        let to = |p: SymbolPoint| {
            let [x, y] = place_f(p, part.at, part.rotation, part.mirror);
            rect.min + view.offset + Vec2::new(x, y) * view.scale
        };
        let mut mesh = egui::Mesh::default();
        if let (Some(lights), Some(pixels)) = (face.screen.lights(), &def.pixels) {
            for (place, light) in pixels.lit(lights) {
                // Lights of one colour say only how bright they are.
                let lit = match pixels.color {
                    Some(_) => theme::one_color_light(face.color, light[0]),
                    None => theme::pixel_light(light),
                };
                for (edge, color) in [(0.0, theme::GLASS), (0.1, lit)] {
                    corners(&mut mesh, place.corners(edge), color, to);
                }
            }
            painter.add(egui::Shape::mesh(mesh));
            continue;
        }
        let Some(place) = &def.screen else {
            continue;
        };
        // The dots are whole pixels, from a centre moved to the nearest one.
        let pixels = painter.ctx().pixels_per_point();
        let [[left, top], [right, bottom]] = place.area;
        let center = to([(left + right) / 2.0, (top + bottom) / 2.0]);
        let shift = (center * pixels).round() / pixels - center;
        let to = |p| to(p) + shift;
        let pixels = view.scale * pixels;
        match &face.screen {
            Screen::Characters(shown) => {
                let color = theme::screen_dot(face.color, shown.contrast as f32);
                if color != Color32::TRANSPARENT {
                    for (dot, light) in dots(shown, place.area, pixels) {
                        square(&mut mesh, dot, color.gamma_multiply(light), to);
                    }
                }
            }
            Screen::Dots(shown) => {
                square(&mut mesh, [left, top, right, bottom], theme::GLASS, to);
                let color = theme::screen_light(face.color, shown.brightness as f32);
                for run in runs(shown, place.area, pixels) {
                    square(&mut mesh, run, color, to);
                }
            }
            Screen::Lights(_) => {}
        }
        painter.add(egui::Shape::mesh(mesh));
    }
}

/// Adds a rectangle of a symbol (left, top, right and bottom) to `mesh`.
fn square(
    mesh: &mut egui::Mesh,
    [left, top, right, bottom]: [f32; 4],
    color: Color32,
    to: impl Fn(SymbolPoint) -> Pos2,
) {
    let four = [[left, top], [right, top], [right, bottom], [left, bottom]];
    corners(mesh, four, color, to);
}

/// Adds the square of a symbol with these corners to `mesh`.
fn corners(
    mesh: &mut egui::Mesh,
    four: [SymbolPoint; 4],
    color: Color32,
    to: impl Fn(SymbolPoint) -> Pos2,
) {
    let first = mesh.vertices.len() as u32;
    for corner in four {
        mesh.colored_vertex(to(corner), color);
    }
    mesh.add_triangle(first, first + 1, first + 2);
    mesh.add_triangle(first, first + 2, first + 3);
}

/// The lit dots of `shown` in the middle of `area`, on a sheet of `pixels` to the grid unit:
/// a rectangle (left, top, right and bottom) for each row of dots that touch. They are
/// squares of whole pixels, all alike, where there is a pixel for each.
fn runs(shown: &simf_core::Dots, area: [SymbolPoint; 2], pixels: f32) -> Vec<[f32; 4]> {
    let [[left, top], [right, bottom]] = area;
    let (across, down) = (shown.columns as f32, shown.rows as f32);
    let side = ((right - left) * pixels / across).min((bottom - top) * pixels / down);
    let side = if side >= 1.0 {
        (side + 0.01).floor()
    } else {
        side
    };
    let start = |dots: f32| {
        let start = -dots * side / 2.0;
        if side >= 1.0 { start.floor() } else { start }
    };
    let x = |dot: usize| (left + right) / 2.0 + (start(across) + side * dot as f32) / pixels;
    let y = |dot: usize| (top + bottom) / 2.0 + (start(down) + side * dot as f32) / pixels;
    let mut runs = Vec::new();
    for row in 0..shown.rows {
        let mut from = None;
        for column in 0..=shown.columns {
            let lit = column < shown.columns && shown.is_lit(column, row);
            match (from, lit) {
                (None, true) => from = Some(column),
                (Some(first), false) => {
                    runs.push([x(first), y(row), x(column), y(row + 1)]);
                    from = None;
                }
                _ => {}
            }
        }
    }
    runs
}

/// The lit dots of `screen` in the middle of `area`, on a sheet of `pixels` to the grid unit:
/// rectangles (left, top, right and bottom) and how strong each is.
///
/// Every dot has the same whole number of pixels and the same gap, or some gaps would be
/// drawn a pixel wide and others not at all: lines across the text that no display has. So
/// the text takes at most the area, with what is left around it. A gap thinner than a pixel is
/// a pixel that is partly the dot's.
fn dots(
    screen: &simf_core::Characters,
    area: [SymbolPoint; 2],
    pixels: f32,
) -> Vec<([f32; 4], f32)> {
    /// The gap between two dots, as a part of the distance between them.
    const GAP: f32 = 0.12;
    let [[left, top], [right, bottom]] = area;
    // Five dots and a gap for each character, eight and a gap for each row.
    let across = (6 * screen.columns).saturating_sub(1).max(1) as f32;
    let down = (9 * screen.rows).saturating_sub(1).max(1) as f32;
    let wide = (right - left) * pixels / across;
    let high = (bottom - top) * pixels / down;
    // Too small for whole pixels: only a grey of text is seen.
    let whole = wide.min(high) >= 1.99;
    let size = |s: f32| if whole { (s + 0.01).floor() } else { s };
    // Neither side of a dot is more than a third longer than the other.
    let (wide, high) = (size(wide), size(high));
    let (wide, high) = (wide.min(size(1.34 * high)), high.min(size(1.34 * wide)));
    let start = |dots: f32, size: f32| {
        let start = -dots * size / 2.0;
        if whole { start.floor() } else { start }
    };
    let (from_x, from_y) = (start(across, wide), start(down, high));
    // Each side of a dot: its own part, then its gap and what is seen of the dot in it.
    let parts = |size: f32| {
        let gap = GAP * size;
        if !whole {
            [(0.0, size, 1.0), (size, size, 0.0)]
        } else if gap < 1.0 {
            [(0.0, size - 1.0, 1.0), (size - 1.0, size, 1.0 - gap)]
        } else {
            [(0.0, size - gap.round(), 1.0), (size, size, 0.0)]
        }
    };
    let (sides_x, sides_y) = (parts(wide), parts(high));
    let (middle_x, middle_y) = ((left + right) / 2.0, (top + bottom) / 2.0);
    let mut rectangles = Vec::new();
    for (k, cell) in screen.cells.iter().enumerate() {
        let (row, column) = (k / screen.columns, k % screen.columns);
        for (y, line) in cell.iter().enumerate() {
            for x in (0..5).filter(|x| line >> (4 - x) & 1 == 1) {
                let at_x = from_x + wide * (6 * column + x) as f32;
                let at_y = from_y + high * (9 * row + y) as f32;
                for (x0, x1, light_x) in sides_x {
                    for (y0, y1, light_y) in sides_y {
                        if light_x * light_y > 0.0 {
                            let square = [
                                middle_x + (at_x + x0) / pixels,
                                middle_y + (at_y + y0) / pixels,
                                middle_x + (at_x + x1) / pixels,
                                middle_y + (at_y + y1) / pixels,
                            ];
                            rectangles.push((square, light_x * light_y));
                        }
                    }
                }
            }
        }
    }
    rectangles
}

/// Where the point `p` of `shaft` is on the symbol when it has turned by `degrees`.
fn turned(p: SymbolPoint, shaft: &Shaft, degrees: f32) -> SymbolPoint {
    // (y goes down: a positive angle is clockwise as seen.)
    let clockwise = if shaft.clockwise { degrees } else { -degrees };
    let (sin, cos) = clockwise.to_radians().sin_cos();
    let center = shaft.center;
    let (x, y) = (p[0] - center[0], p[1] - center[1]);
    [center[0] + x * cos - y * sin, center[1] + x * sin + y * cos]
}

/// The turning parts of the symbols (`[shaft]`): a motor's shaft as it stands in a live
/// run (from `faces`), its speed or angle beside it; at 0, saying nothing, without one.
fn draw_shafts(
    painter: &Painter,
    view: View,
    rect: Rect,
    schematic: &Schematic,
    catalog: &Catalog,
    faces: &HashMap<ItemId, ShaftFace>,
) {
    let colors = theme::of(painter.ctx());
    for part in &schematic.parts {
        let PartKind::Component(name) = &part.kind else {
            continue;
        };
        let Ok(def) = catalog.component(name) else {
            continue;
        };
        let Some(shaft) = &def.shaft else {
            continue;
        };
        let to = |p: SymbolPoint| {
            let [x, y] = place_f(p, part.at, part.rotation, part.mirror);
            rect.min + view.offset + Vec2::new(x, y) * view.scale
        };
        let face = faces.get(&part.id);
        let degrees = face.map_or(0.0, |f| f.degrees);
        for polygon in &shaft.polygons {
            let points = polygon
                .iter()
                .map(|&p| to(turned(p, shaft, degrees)))
                .collect();
            painter.add(egui::Shape::convex_polygon(
                points,
                colors.told,
                Stroke::NONE,
            ));
        }
        if let Some(face) = face {
            painter.text(
                to(shaft.reading),
                Align2::LEFT_CENTER,
                &face.text,
                FontId::monospace((view.scale * 0.8).clamp(7.0, 24.0)),
                colors.told,
            );
        }
    }
}

/// The parts that sound (`[sound]`): three waves that leave each, and its frequency.
fn draw_sounds(
    painter: &Painter,
    view: View,
    rect: Rect,
    schematic: &Schematic,
    catalog: &Catalog,
    sounds: &HashMap<ItemId, String>,
) {
    let colors = theme::of(painter.ctx());
    for part in &schematic.parts {
        let (PartKind::Component(name), Some(text)) = (&part.kind, sounds.get(&part.id)) else {
            continue;
        };
        let Ok(def) = catalog.component(name) else {
            continue;
        };
        let Some(sound) = &def.sound else {
            continue;
        };
        let to = |p: SymbolPoint| {
            let [x, y] = place_f(p, part.at, part.rotation, part.mirror);
            rect.min + view.offset + Vec2::new(x, y) * view.scale
        };
        let [x, y] = sound.at;
        for radius in [0.6, 1.1, 1.6] {
            let arc = (-4..=4).map(|step| {
                let (sin, cos) = (step as f32 * 10.0).to_radians().sin_cos();
                to([x + radius * cos, y + radius * sin])
            });
            let stroke = Stroke::new(1.5, colors.told);
            painter.add(egui::Shape::line(arc.collect(), stroke));
        }
        painter.text(
            to(sound.reading),
            Align2::LEFT_CENTER,
            text,
            FontId::monospace((view.scale * 0.8).clamp(7.0, 24.0)),
            colors.told,
        );
    }
}

/// The lamps of the parts' components (`[[lamp]]`): a small round light on the symbol,
/// as the Serial monitor's TX and RX lamps are drawn, in its colour while lit (from
/// `lit`), dark otherwise; its label beside it.
fn draw_lamps(
    painter: &Painter,
    view: View,
    rect: Rect,
    schematic: &Schematic,
    catalog: &Catalog,
    lit: &HashMap<(ItemId, String), [u8; 3]>,
) {
    let colors = theme::of(painter.ctx());
    let to = |p: [f32; 2]| rect.min + view.offset + Vec2::new(p[0], p[1]) * view.scale;
    let font = FontId::proportional((view.scale * 0.45).clamp(7.0, 12.0));
    for part in &schematic.parts {
        let PartKind::Component(name) = &part.kind else {
            continue;
        };
        let Ok(def) = catalog.component(name) else {
            continue;
        };
        for lamp in &def.lamps {
            let at = to(place_f(lamp.at, part.at, part.rotation, part.mirror));
            let radius = (view.scale * 0.32).clamp(3.0, 9.0);
            let color = match lit.get(&(part.id, lamp.name.clone())) {
                Some(&[r, g, b]) => Color32::from_rgb(r, g, b),
                None => colors.line,
            };
            painter.circle_filled(at, radius, color);
            if lit.contains_key(&(part.id, lamp.name.clone()))
                && let Some(edge) = theme::light_edge(&colors, color)
            {
                painter.circle_stroke(at, radius, Stroke::new(1.0, edge));
            }
            if !lamp.label.is_empty() {
                painter.text(
                    at + Vec2::new(radius * 1.6, 0.0),
                    Align2::LEFT_CENTER,
                    &lamp.label,
                    font.clone(),
                    colors.weak,
                );
            }
        }
    }
}

/// The meters' displays: a dark box on the symbol, turned and mirrored with it, with
/// the reading in cyan (weak while there is none, in the warning colour when the meter
/// reads nothing) in the monospace font, as large as fits.
fn draw_meters(
    painter: &Painter,
    view: View,
    rect: Rect,
    schematic: &Schematic,
    faces: &HashMap<ItemId, MeterFace>,
) {
    let colors = theme::screen(painter.ctx());
    if faces.is_empty() {
        return;
    }
    let to = |p: [f32; 2]| rect.min + view.offset + Vec2::new(p[0], p[1]) * view.scale;
    for part in &schematic.parts {
        let Some(face) = faces.get(&part.id) else {
            continue;
        };
        let [a, b] = face.display;
        let corner = |p: SymbolPoint| to(place_f(p, part.at, part.rotation, part.mirror));
        let display = Rect::from_two_pos(corner(a), corner(b));
        let color = match face.state {
            TagState::Value => colors.told,
            TagState::Idle => colors.weak,
            TagState::Broken => colors.warn,
        };
        let edge = match face.state {
            TagState::Value => colors.told.gamma_multiply(0.45),
            TagState::Idle => colors.line,
            TagState::Broken => colors.warn.gamma_multiply(0.6),
        };
        let round = (view.scale * 0.15).clamp(1.0, 4.0);
        painter.rect(
            display,
            round,
            colors.sheet,
            Stroke::new(1.0, edge),
            egui::StrokeKind::Inside,
        );
        // As large as fits: at most 0.6 of the box's height, and narrower than it.
        let mut size = (display.height() * 0.6).clamp(6.0, 40.0);
        let mut galley = painter.layout_no_wrap(face.text.clone(), FontId::monospace(size), color);
        let room = display.width() * 0.9;
        if galley.size().x > room && galley.size().x > 0.0 {
            size = (size * room / galley.size().x).max(5.0);
            galley = painter.layout_no_wrap(face.text.clone(), FontId::monospace(size), color);
        }
        let at = Align2::CENTER_CENTER.anchor_size(display.center(), galley.size());
        painter.galley(at.min, galley, color);
    }
}

/// The text of a probe's tag when it has no value: `V` or `I`.
pub fn idle_text(kind: &ProbeKind) -> &'static str {
    match kind {
        ProbeKind::Voltage { .. } => "V",
        ProbeKind::Current { .. } => "I",
    }
}

/// The probes of `schematic`: a stem from the tip to a rounded tag with its text in
/// the monospace font; a dot at a voltage probe's tip, an arrow at a current probe's
/// the way a positive reading flows. Values are cyan, a tag with none is drawn weak,
/// one that reads nothing in the warning colour; a selected probe has an orange
/// outline. Drawn over everything else. Returns the box each tag was drawn in, in grid
/// units of the sheet, for clicks to find it by.
fn draw_probes(
    painter: &Painter,
    view: View,
    rect: Rect,
    schematic: &Schematic,
    selection: &BTreeSet<ItemId>,
    catalog: &Catalog,
    tags: &HashMap<ItemId, ProbeTag>,
) -> TagBoxes {
    let colors = theme::of(painter.ctx());
    let mut boxes = TagBoxes::new();
    let back = |p: Pos2| {
        let p = (p - rect.min - view.offset) / view.scale;
        [p.x, p.y]
    };
    let font = FontId::monospace((view.scale * 0.7).clamp(9.0, 16.0));
    let width = (view.scale / 12.0).clamp(1.0, 2.0);
    let to = |p: [f32; 2]| rect.min + view.offset + Vec2::new(p[0], p[1]) * view.scale;
    for probe in &schematic.probes {
        let Some(place) =
            probe_place(schematic, catalog, probe).or_else(|| probe_fallback(schematic, probe))
        else {
            continue;
        };
        let (text, state) = match tags.get(&probe.id) {
            Some(tag) => (tag.text.clone(), tag.state),
            None => (idle_text(&probe.kind).to_string(), TagState::Idle),
        };
        let color = match state {
            TagState::Value => colors.told,
            TagState::Idle => colors.told.gamma_multiply(0.55),
            TagState::Broken => colors.warn,
        };
        let text_color = match state {
            TagState::Idle => colors.weak,
            _ => color,
        };
        let tip = to(place.tip);
        let anchor = to(place.anchor());
        painter.line_segment([tip, anchor], Stroke::new(width, color));
        match place.arrow {
            Some(d) => {
                // A small triangle on the tip, pointing along `d`.
                let along = Vec2::new(d[0], d[1]);
                let across = Vec2::new(-along.y, along.x);
                let size = (view.scale * 0.35).clamp(3.0, 8.0);
                let points = vec![
                    tip + along * size,
                    tip - along * size + across * size * 0.8,
                    tip - along * size - across * size * 0.8,
                ];
                painter.add(egui::Shape::convex_polygon(points, color, Stroke::NONE));
            }
            None => {
                painter.circle_filled(tip, (view.scale * 0.2).clamp(2.0, 5.0), color);
            }
        }
        let galley = painter.layout_no_wrap(text, font.clone(), text_color);
        let pad = Vec2::new(font.size * 0.6, font.size * 0.25);
        let size = galley.size() + pad * 2.0;
        let out = Vec2::new(place.out[0], place.out[1]);
        let pill = tag_align(out).anchor_size(anchor, size);
        let outline = if selection.contains(&probe.id) {
            Stroke::new(width + 1.0, colors.touch)
        } else {
            Stroke::new(width, color)
        };
        painter.rect(
            pill,
            size.y / 2.0,
            colors.sheet,
            outline,
            egui::StrokeKind::Inside,
        );
        painter.galley(pill.min + pad, galley, text_color);
        boxes.insert(probe.id, (back(pill.min), back(pill.max)));
    }
    boxes
}

/// How a probe's tag is held at its stem's end, the stem going `out`.
fn tag_align(out: Vec2) -> Align2 {
    if out.y < 0.0 {
        Align2::CENTER_BOTTOM
    } else if out.y > 0.0 {
        Align2::CENTER_TOP
    } else if out.x > 0.0 {
        Align2::LEFT_CENTER
    } else {
        Align2::RIGHT_CENTER
    }
}

/// Where and how a sheet is drawn.
struct Sheet<'a> {
    painter: &'a Painter,
    view: View,
    rect: Rect,
    /// Whether names, values and the text inside symbols are written (not in a
    /// picture: too small to read).
    texts: bool,
    /// What a live run's parts are set to, for what moves on them.
    controls: &'a [ControlState],
}

impl Sheet<'_> {
    /// How far what `moving` says has moved on `part`, 0 to 1: as a live run has it, or as the
    /// part is set. It takes a moment to go there.
    fn moved(&self, part: &Part, moving: &Move) -> f32 {
        let named = |name: &str| name.eq_ignore_ascii_case(&moving.parameter);
        let live = |c: &&ControlState| c.part == part.id && named(&c.name);
        let to = match self.controls.iter().find(live) {
            Some(c) => c.value as f32,
            None => {
                let set = part.parameters.iter().find(|(name, _)| named(name));
                set.and_then(|(_, v)| v.trim().parse().ok())
                    .unwrap_or(moving.rest)
            }
        };
        let id = egui::Id::unique(("moves", part.id, &moving.parameter));
        let context = self.painter.ctx();
        context.animate_value_with_time(id, to.clamp(0.0, 1.0), MOVE_SECONDS)
    }

    /// Draws a title or a note from its upper left corner. Its size follows the zoom, so it
    /// always takes the same room of the sheet.
    fn draw_text(&self, at: Point, text: &str, size: TextSize, color: Color32) {
        let pixels = size.font() * self.view.scale;
        if !self.texts || pixels < 2.0 {
            return;
        }
        let font = FontId::proportional(pixels);
        let galley = self.painter.layout_no_wrap(text.into(), font, color);
        let from = self.view.to_screen(self.rect, at);
        self.painter.galley(from, galley, color);
    }

    /// Draws a net label called `name`: its lead, its diamond and its name.
    fn draw_label(&self, label: &LabelPlace, name: &str, color: Color32) {
        let scale = self.view.scale;
        let to = |[x, y]: [f32; 2]| self.rect.min + self.view.offset + Vec2::new(x, y) * scale;
        let out = Vec2::new(label.out()[0], label.out()[1]);
        let stroke = Stroke::new((scale / 10.0).clamp(1.0, 3.0), color);
        let near = to(label.along(LABEL_LEAD));
        let far = to(label.along(LABEL_LEAD + LABEL_MARK));
        let side = out.rot90() * (far - near).length() / 2.0;
        let middle = near + (far - near) / 2.0;
        self.painter
            .line_segment([to(label.along(0.0)), near], stroke);
        self.painter.add(egui::Shape::closed_line(
            vec![near, middle + side, far, middle - side],
            stroke,
        ));
        if !self.texts || name.is_empty() {
            return;
        }
        let from = to(label.text_from());
        let font = FontId::proportional((scale * 0.8).clamp(8.0, 20.0));
        let galley = self.painter.layout_no_wrap(name.into(), font, color);
        let size = galley.size();
        match label.text {
            LabelText::Level => {
                let at = tag_align(out).anchor_size(from, size);
                self.painter.galley(at.min, galley, color);
            }
            LabelText::Upwards => {
                let bottom = from.y + if out.y > 0.0 { size.x } else { 0.0 };
                let corner = Pos2::new(from.x - size.y / 2.0, bottom);
                self.painter.add(upwards(corner, galley, color));
            }
        }
    }

    /// Draws `schematic`: in `only` if given (a preview), otherwise selected items in
    /// the selection color and `faulty` ones in the error color.
    fn draw(
        &self,
        schematic: &Schematic,
        selection: &BTreeSet<ItemId>,
        faulty: &HashSet<ItemId>,
        connectivity: Option<&Connectivity>,
        catalog: &Catalog,
        only: Option<Color32>,
    ) {
        let colors = theme::of(self.painter.ctx());
        let (painter, view, rect) = (self.painter, &self.view, self.rect);
        let ink = colors.ink;
        let faint = colors.weak;
        let error = colors.error;
        let selected = colors.touch;
        let wire_color = colors.wire;
        let width = (view.scale / 10.0).clamp(1.0, 3.0);
        let font = caption_font(view.scale);
        let small = FontId::proportional((view.scale * 0.6).clamp(7.0, 16.0));
        let color_of = |id: ItemId, normal: Color32| {
            if let Some(color) = only {
                color
            } else if faulty.contains(&id) {
                error
            } else if selection.contains(&id) {
                selected
            } else {
                normal
            }
        };

        // Under everything, as a click finds them.
        for t in &schematic.texts {
            self.draw_text(t.at, &t.text, t.size, color_of(t.id, ink));
        }
        for w in &schematic.wires {
            painter.line_segment(
                [view.to_screen(rect, w.from), view.to_screen(rect, w.to)],
                Stroke::new(width, color_of(w.id, wire_color)),
            );
        }

        let style = Style {
            width,
            small: small.clone(),
            faint,
        };
        for part in &schematic.parts {
            let color = color_of(part.id, ink);
            let Ok(symbol) = catalog.drawing(part, schematic) else {
                // Unknown component: a cross at its position.
                let c = view.to_screen(rect, part.at);
                let d = Vec2::splat(view.scale);
                painter.line_segment([c - d, c + d], Stroke::new(width, error));
                painter.line_segment(
                    [c + Vec2::new(-d.x, d.y), c + Vec2::new(d.x, -d.y)],
                    Stroke::new(width, error),
                );
                painter.text(c + d, Align2::LEFT_TOP, &part.name, font.clone(), error);
                continue;
            };
            let placing = Placing {
                view: *view,
                rect,
                at: part.at,
                rotation: part.rotation,
                mirror: part.mirror,
            };
            let symbol = if self.texts {
                symbol
            } else {
                std::sync::Arc::new(Symbol {
                    shapes: symbol
                        .shapes
                        .iter()
                        .filter(|s| !matches!(s, Shape::Text { .. }))
                        .cloned()
                        .collect(),
                    pin_labels: false,
                    ..(*symbol).clone()
                })
            };
            let moves: Vec<f32> = (symbol.moves.iter()).map(|m| self.moved(part, m)).collect();
            draw_symbol(painter, &placing, &symbol, &moves, color, &style);
            if !self.texts {
                continue;
            }
            for (at, anchor, text) in captions(&placing, catalog, part, &symbol, font.size) {
                painter.text(at, anchor, text, font.clone(), color);
            }
        }

        let dot = width * 2.2;
        for j in &schematic.junctions {
            painter.circle_filled(view.to_screen(rect, j.at), dot, color_of(j.id, wire_color));
        }
        if let Some(connectivity) = connectivity {
            for &p in &connectivity.dots {
                painter.circle_filled(view.to_screen(rect, p), dot, wire_color);
            }
        }
        let places = label_places(schematic, catalog);
        for l in &schematic.labels {
            if let Some(place) = places.get(&l.id) {
                self.draw_label(place, &l.name, color_of(l.id, colors.net_label));
            }
        }
        if let Ok(ground) = catalog.ground() {
            for g in &schematic.grounds {
                let placing = Placing {
                    view: *view,
                    rect,
                    at: g.at,
                    rotation: Rotation::R0,
                    mirror: false,
                };
                draw_symbol(painter, &placing, &ground, &[], color_of(g.id, ink), &style);
            }
        }
    }
}

/// How the lines and texts of symbols look at the current zoom.
struct Style {
    /// Line width, in pixels.
    width: f32,
    /// The font of pin labels.
    small: FontId,
    /// The color of pin labels.
    faint: Color32,
}

/// Where a symbol is drawn: its part's position and turn, on the canvas `rect`.
struct Placing {
    view: View,
    rect: Rect,
    at: Point,
    rotation: Rotation,
    mirror: bool,
}

impl Placing {
    /// The screen position of the symbol's point `p`.
    fn point(&self, p: SymbolPoint) -> Pos2 {
        self.on_screen(place_f(p, self.at, self.rotation, self.mirror))
    }

    /// The screen position of a point of the sheet.
    fn on_screen(&self, [x, y]: [f32; 2]) -> Pos2 {
        self.rect.min + self.view.offset + Vec2::new(x, y) * self.view.scale
    }

    /// The screen direction of the symbol's direction `d` (turned and mirrored).
    fn direction(&self, d: SymbolPoint) -> Vec2 {
        self.point(d) - self.point([0.0, 0.0])
    }
}

/// How a text written with `align` at a symbol's point is anchored on the screen, the
/// symbol's +x pointing `along` there. Text stays upright, so its alignment turns with the
/// symbol: a left-aligned text runs along +x from its point, whichever way +x points.
fn anchor(along: Vec2, align: Align) -> Align2 {
    let forward = match align {
        Align::Center => return Align2::CENTER_CENTER,
        Align::Left => true,
        Align::Right => false,
    };
    if along.x.abs() >= along.y.abs() {
        if forward == (along.x > 0.0) {
            Align2::LEFT_CENTER
        } else {
            Align2::RIGHT_CENTER
        }
    } else if forward == (along.y > 0.0) {
        Align2::CENTER_TOP
    } else {
        Align2::CENTER_BOTTOM
    }
}

/// A text written upwards from `corner`, the bottom left of the room it takes.
fn upwards(corner: Pos2, galley: std::sync::Arc<egui::Galley>, color: Color32) -> egui::Shape {
    let text = egui::epaint::TextShape::new(corner, galley, color);
    text.with_angle(-std::f32::consts::FRAC_PI_2).into()
}

/// The font of the parts' names and values at `scale` pixels per grid unit: no smaller than
/// can be read, however far the sheet is zoomed out.
fn caption_font(scale: f32) -> FontId {
    FontId::proportional((scale * 0.8).clamp(8.0, 20.0))
}

/// A part's name and value as they are written: where, how they are anchored, and the text.
fn captions(
    placing: &Placing,
    catalog: &Catalog,
    part: &simf_schematic::Part,
    symbol: &Symbol,
    size: f32,
) -> Vec<(Pos2, Align2, String)> {
    let texts =
        [part.name.clone(), catalog.caption(part)].map(|t| Some(t).filter(|t| !t.is_empty()));
    let places = caption_places(
        placing,
        captions_beside(symbol, part.at, part.rotation, part.mirror),
        symbol.name.filter(|_| texts[0].is_some()),
        symbol.value.filter(|_| texts[1].is_some()),
        size * 1.2,
    );
    let both = places.into_iter().zip(texts);
    both.filter_map(|(place, text)| {
        place
            .zip(text)
            .map(|((at, anchor), text)| (at, anchor, text))
    })
    .collect()
}

/// Where a part's name and value are drawn and how they are anchored, each at its
/// symbol point. When a turn puts the two on one row, they are stacked at their midpoint
/// instead, the name above the value, `line` pixels apart, so they never run together. Of
/// two centred texts, over and under a part, the name is the upper one however it is turned.
/// `beside` is where they start, on the sheet, when they go beside the part
/// ([`captions_beside`]).
fn caption_places(
    placing: &Placing,
    beside: Option<[f32; 2]>,
    name: Option<TextPlace>,
    value: Option<TextPlace>,
    line: f32,
) -> [Option<(Pos2, Align2)>; 2] {
    let step = Vec2::new(0.0, line);
    if let Some(at) = beside {
        let at = placing.on_screen(at);
        let up = if name.is_some() && value.is_some() {
            step * 0.5
        } else {
            Vec2::ZERO
        };
        return [
            name.map(|_| (at - up, Align2::LEFT_CENTER)),
            value.map(|_| (at + up, Align2::LEFT_CENTER)),
        ];
    }
    let along = placing.direction([1.0, 0.0]);
    let place = |p: TextPlace| (placing.point(p.at), anchor(along, p.align));
    let (Some(name), Some(value)) = (name.map(place), value.map(place)) else {
        return [name.map(place), value.map(place)];
    };
    let centred = [name.1, value.1] == [Align2::CENTER_CENTER; 2];
    if (name.0.y - value.0.y).abs() >= 0.5 * placing.view.scale {
        if centred && name.0.y > value.0.y {
            return [Some(value), Some(name)];
        }
        return [Some(name), Some(value)];
    }
    let mid = name.0 + (value.0 - name.0) * 0.5;
    let (name_at, value_at) = match name.1.y() {
        egui::Align::Min => (mid, mid + step),
        egui::Align::Max => (mid - step, mid),
        egui::Align::Center => (mid - step * 0.5, mid + step * 0.5),
    };
    [Some((name_at, name.1)), Some((value_at, name.1))]
}

/// The points of an arc, `from` counter-clockwise to `to` degrees (as seen on the
/// sheet, whose y axis points down), in the symbol's grid. Equal angles make a circle.
fn arc_points(center: SymbolPoint, radius: f32, from: f32, to: f32) -> Vec<SymbolPoint> {
    let sweep = (to - from).rem_euclid(360.0);
    let sweep = if sweep == 0.0 { 360.0 } else { sweep };
    let steps = ((sweep / 10.0).ceil() as usize).max(2);
    (0..=steps)
        .map(|k| {
            let angle = (from + sweep * k as f32 / steps as f32).to_radians();
            [
                center[0] + radius * angle.cos(),
                center[1] - radius * angle.sin(),
            ]
        })
        .collect()
}

/// Draws `symbol`'s shapes and its pins (a dot at each, and its label inside when the
/// symbol shows them), each of its `moves` as far as `moved` says; names and values are the
/// caller's.
fn draw_symbol(
    painter: &Painter,
    placing: &Placing,
    symbol: &Symbol,
    moved: &[f32],
    color: Color32,
    style: &Style,
) {
    let stroke = Stroke::new(style.width, color);
    let scale = placing.view.scale;
    let moving: Vec<Shape> = (symbol.moves.iter().enumerate())
        .flat_map(|(k, m)| m.at(moved.get(k).copied().unwrap_or(m.rest)))
        .collect();
    for shape in symbol.shapes.iter().chain(&moving) {
        match shape {
            Shape::Line { points } => {
                let points = points.iter().map(|&p| placing.point(p)).collect();
                painter.add(egui::Shape::line(points, stroke));
            }
            Shape::Polygon { points, fill } => {
                let points: Vec<Pos2> = points.iter().map(|&p| placing.point(p)).collect();
                if *fill {
                    painter.add(egui::Shape::convex_polygon(points, color, stroke));
                } else {
                    painter.add(egui::Shape::closed_line(points, stroke));
                }
            }
            Shape::Circle {
                center,
                radius,
                fill,
            } => {
                let c = placing.point(*center);
                if *fill {
                    painter.circle_filled(c, radius * scale, color);
                } else {
                    painter.circle_stroke(c, radius * scale, stroke);
                }
            }
            Shape::Arc {
                center,
                radius,
                from,
                to,
            } => {
                let points = arc_points(*center, *radius, *from, *to)
                    .into_iter()
                    .map(|p| placing.point(p))
                    .collect();
                painter.add(egui::Shape::line(points, stroke));
            }
            Shape::Text {
                at,
                text,
                size,
                align,
                ..
            } => {
                let font = FontId::proportional((size * scale).max(4.0));
                let along = placing.direction([1.0, 0.0]);
                let on_side = along.x.abs() < along.y.abs();
                if on_side && *align == Align::Center && text.chars().count() > 1 {
                    // Words run along the part (a sign stays upright).
                    let galley = painter.layout_no_wrap(text.clone(), font, color);
                    let half = galley.size() / 2.0;
                    let corner = placing.point(*at) + Vec2::new(-half.y, half.x);
                    painter.add(upwards(corner, galley, color));
                    continue;
                }
                painter.text(placing.point(*at), anchor(along, *align), text, font, color);
            }
        }
    }
    let (low, high) = symbol.body;
    let lay = |text: &str, size: f32| {
        let font = FontId::new(size, style.small.family.clone());
        painter.layout_no_wrap(text.into(), font, style.faint)
    };
    for pin in &symbol.pins {
        let at = [pin.at.x as f32, pin.at.y as f32];
        painter.circle_filled(placing.point(at), style.width * 1.2, color);
        if !symbol.pin_labels || scale < 12.0 {
            continue;
        }
        // Inward from the side of the body the pin is on, past its lead.
        let inward: SymbolPoint = if pin.at.x <= low.x {
            [1.0, 0.0]
        } else if pin.at.x >= high.x {
            [-1.0, 0.0]
        } else if pin.at.y <= low.y {
            [0.0, 1.0]
        } else {
            [0.0, -1.0]
        };
        let label_at = [at[0] + 1.3 * inward[0], at[1] + 1.3 * inward[1]];
        let mut galley = lay(&pin.label, style.small.size);
        // Smaller, both, when it would run into the label of the pin across from it.
        let across = symbol.pins.iter().find(|p| match inward[1] {
            0.0 => p.at.y == pin.at.y && p.at.x == low.x + high.x - pin.at.x,
            _ => p.at.x == pin.at.x && p.at.y == low.y + high.y - pin.at.y,
        });
        if let Some(across) = across.filter(|p| p.name != pin.name) {
            let apart = (across.at.x - pin.at.x).abs() + (across.at.y - pin.at.y).abs();
            // (The pins' 1.3 on both sides, and a gap.)
            let room = ((apart as f32 - 2.6 - 0.2) * scale).max(1.0);
            let both = galley.size().x + lay(&across.label, style.small.size).size().x;
            if both > room {
                galley = lay(&pin.label, (style.small.size * room / both).max(1.0));
            }
        }
        let size = galley.size();
        let from = placing.point(label_at);
        let d = placing.direction(inward);
        if d.x.abs() > 0.5 * scale {
            let left = if d.x > 0.0 { 0.0 } else { size.x };
            let corner = from - Vec2::new(left, size.y / 2.0);
            painter.galley(corner, galley, style.faint);
        } else {
            // Along the pin, upwards.
            let down = if d.y > 0.0 { size.x } else { 0.0 };
            let corner = from + Vec2::new(-size.y / 2.0, down);
            painter.add(upwards(corner, galley, style.faint));
        }
    }
}

/// `schematic` without its titles and notes, which would only leave an empty place.
fn without_texts(schematic: &Schematic) -> std::borrow::Cow<'_, Schematic> {
    let mut bare = std::borrow::Cow::Borrowed(schematic);
    if !schematic.texts.is_empty() {
        bare.to_mut().texts.clear();
    }
    bare
}

/// Draws `schematic` fitted in `rect` on the sheet's colour, as the canvas draws it with
/// nothing selected: a picture of a file.
pub fn draw_picture(painter: &Painter, rect: Rect, schematic: &Schematic, catalog: &Catalog) {
    let colors = theme::of(painter.ctx());
    painter.rect_filled(rect, 4.0, colors.sheet);
    let mut view = View::default();
    // (Without the texts, which it does not draw.)
    let bare = without_texts(schematic);
    let schematic = &*bare;
    let places = label_places(schematic, catalog);
    let marks = places.values().map(LabelPlace::mark);
    let marks = marks.map(|(low, high)| Rect::from_min_max(low.into(), high.into()));
    let drawn = bounds_with(schematic, catalog, marks);
    view.fit(rect, drawn);
    let clipped = painter.with_clip_rect(rect);
    let sheet = Sheet {
        painter: &clipped,
        view,
        rect,
        texts: false,
        controls: &[],
    };
    sheet.draw(
        schematic,
        &BTreeSet::new(),
        &HashSet::new(),
        None,
        catalog,
        None,
    );
}

/// Draws the whole of `schematic` with its texts, nothing selected and nothing running, on the
/// sheet's colour: a picture for a document. The sheet's origin is at `offset`, and `scale`
/// points are a grid unit.
pub(crate) fn draw_whole(
    painter: &Painter,
    offset: Vec2,
    scale: f32,
    schematic: &Schematic,
    catalog: &Catalog,
    connectivity: &Connectivity,
) {
    let rect = painter.clip_rect();
    painter.rect_filled(rect, 0.0, theme::of(painter.ctx()).sheet);
    let view = View {
        offset,
        scale,
        fit_pending: false,
        ..View::default()
    };
    let sheet = Sheet {
        painter,
        view,
        rect,
        texts: true,
        controls: &[],
    };
    let none = BTreeSet::new();
    sheet.draw(
        schematic,
        &none,
        &HashSet::new(),
        Some(connectivity),
        catalog,
        None,
    );
    // What the sheet shows before Play: lights that are off, shafts that stand still.
    draw_lights(painter, view, rect, schematic, catalog, &HashMap::new());
    draw_shafts(painter, view, rect, schematic, catalog, &HashMap::new());
    draw_lamps(painter, view, rect, schematic, catalog, &HashMap::new());
    draw_probes(
        painter,
        view,
        rect,
        schematic,
        &none,
        catalog,
        &HashMap::new(),
    );
}

/// Draws `symbol` as small as fits in `rect`, centred, for a list of parts: its
/// drawing and pins without their labels, in `color`.
pub fn draw_thumbnail(painter: &Painter, rect: Rect, symbol: &Symbol, color: Color32) {
    let (low, high) = symbol.body;
    let size = Vec2::new(
        (high.x - low.x).max(1) as f32,
        (high.y - low.y).max(1) as f32,
    );
    let scale = (rect.width() / size.x).min(rect.height() / size.y).min(6.0);
    let center = Vec2::new((low.x + high.x) as f32 / 2.0, (low.y + high.y) as f32 / 2.0);
    let placing = Placing {
        view: View {
            offset: rect.size() / 2.0 - center * scale,
            scale,
            fit_pending: false,
            ..View::default()
        },
        rect,
        at: Point::new(0, 0),
        rotation: Rotation::R0,
        mirror: false,
    };
    let style = Style {
        width: 1.2,
        small: FontId::proportional(4.0),
        faint: Color32::TRANSPARENT,
    };
    // Pin labels are left out below a scale of 12; text inside a box is too small to
    // read, so only the drawing's lines are kept.
    let drawing = Symbol {
        shapes: symbol
            .shapes
            .iter()
            .filter(|s| !matches!(s, Shape::Text { .. }))
            .cloned()
            .collect(),
        pin_labels: false,
        ..symbol.clone()
    };
    draw_symbol(
        &painter.with_clip_rect(rect),
        &placing,
        &drawing,
        &[],
        color,
        &style,
    );
}

/// The wheel's turn in `events`, in notches (up positive): a line a notch, 50 points a
/// notch for a wheel that scrolls by points (a touchpad's: its small scrolls are parts of
/// a notch, which [`Gesture::wheel`] adds up).
fn wheel_turn(events: &[egui::Event]) -> f32 {
    let turn: f32 = events
        .iter()
        .filter_map(|e| match e {
            egui::Event::MouseWheel { unit, delta, .. } => Some(match unit {
                egui::MouseWheelUnit::Line => delta.y,
                egui::MouseWheelUnit::Point => delta.y / 50.0,
                egui::MouseWheelUnit::Page => delta.y * 10.0,
            }),
            _ => None,
        })
        .sum();
    turn
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wheel(unit: egui::MouseWheelUnit, y: f32) -> egui::Event {
        egui::Event::MouseWheel {
            unit,
            delta: egui::vec2(0.0, y),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            modifiers: egui::Modifiers::NONE,
        }
    }

    /// A display of 16 by 2 with every dot lit.
    fn all_lit() -> simf_core::Characters {
        simf_core::Characters {
            columns: 16,
            rows: 2,
            cells: vec![[0x1F; 8]; 32],
            contrast: 1.0,
        }
    }

    #[test]
    fn a_screen_s_dots_are_where_its_characters_say() {
        let mut screen = all_lit();
        (screen.columns, screen.cells) = (2, vec![[0; 8]; 4]);
        // The left top dot of the first character, the right bottom one of the last.
        screen.cells[0][0] = 0x10;
        screen.cells[3][7] = 0x01;
        // 11 dots by 17, each of 20 pixels, and gaps of 2.4: 2 pixels.
        let squares = dots(&screen, [[1.0, 2.0], [12.0, 19.0]], 20.0);
        let near = |a: [f32; 4], b: [f32; 4]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-4);
        assert_eq!(squares.len(), 2);
        assert!(near(squares[0].0, [1.0, 2.0, 1.9, 2.9]), "{squares:?}");
        assert!(near(squares[1].0, [11.0, 18.0, 11.9, 18.9]), "{squares:?}");
    }

    /// Dots that touch are one rectangle, each of the same whole number of pixels, in the middle
    /// of the area.
    #[test]
    fn an_oled_s_dots_are_runs_of_whole_pixels() {
        let mut shown = simf_core::Dots {
            columns: 16,
            rows: 8,
            lit: vec![0; 16],
            brightness: 1.0,
        };
        shown.lit[0] = 0b1110_0000;
        shown.lit[1] = 0b0000_0001;
        shown.lit[15] = 0b1000_0001;
        // 2.5 pixels for each dot: 2, so 32 by 16 pixels in 40 by 20.
        let runs = runs(&shown, [[0.0, 0.0], [4.0, 2.0]], 10.0);
        let dots: Vec<[i32; 4]> = runs
            .iter()
            .map(|run| {
                let [l, t, r, b] = run.map(|v| 10.0 * v);
                [l - 4.0, t - 2.0, r - 4.0, b - 2.0].map(|v| {
                    assert!((v - v.round()).abs() < 1e-3, "{v}");
                    v.round() as i32
                })
            })
            .collect();
        let expected = [
            [0, 0, 6, 2],
            [30, 0, 32, 2],
            [16, 14, 18, 16],
            [30, 14, 32, 16],
        ];
        assert_eq!(dots, expected);
    }

    /// At any zoom each column and each row of dots looks as the others do, and the text is in
    /// its area. (Unequal gaps drew lines through it.)
    #[test]
    fn a_screen_s_dots_are_all_alike_at_any_zoom() {
        let screen = all_lit();
        let area = [[0.0, 0.0], [18.0, 3.3]];
        for zoom in 0..400 {
            let pixels = 11.0 + 0.25 * zoom as f32;
            let mut widths = BTreeSet::new();
            for ([left, top, right, bottom], light) in dots(&screen, area, pixels) {
                // From the text's middle, which the canvas puts on a pixel.
                let edges = [
                    (left - 9.0) * pixels,
                    (right - 9.0) * pixels,
                    (top - 1.65) * pixels,
                    (bottom - 1.65) * pixels,
                ];
                for edge in edges {
                    assert!((edge - edge.round()).abs() < 0.01, "{pixels}: {edge}");
                }
                let [left_edge, right_edge, top_edge, bottom_edge] =
                    edges.map(|e| e.round() as i32);
                widths.insert((
                    right_edge - left_edge,
                    bottom_edge - top_edge,
                    (light * 1000.0) as i32,
                ));
                assert!(left_edge as f32 >= -9.0 * pixels - 1.0);
                assert!(right_edge as f32 <= 9.0 * pixels + 1.0);
                assert!(bottom_edge as f32 <= 1.65 * pixels + 1.0);
            }
            // Each dot is itself, and at most its gap's two sides and their corner.
            assert!(widths.len() <= 4, "{pixels}: {widths:?}");
            let rectangles = dots(&screen, area, pixels).len();
            assert!(
                [1280, 2 * 1280, 4 * 1280].contains(&rectangles),
                "{pixels}: {rectangles}"
            );
        }
    }

    #[test]
    fn a_shaft_turns_the_way_its_file_says() {
        let mut shaft = Shaft {
            turned: simf_components::TurnedBy::Angle("angle".into()),
            clockwise: true,
            center: [2.0, 1.0],
            polygons: Vec::new(),
            reading: [0.0, 0.0],
        };
        let near = |p: SymbolPoint, x: f32, y: f32| {
            assert!((p[0] - x).hypot(p[1] - y) < 1e-5, "{p:?}, not {x}, {y}");
        };
        // From the right, a quarter clockwise is down on the sheet; the other way, up.
        near(turned([5.0, 1.0], &shaft, 90.0), 2.0, 4.0);
        shaft.clockwise = false;
        near(turned([5.0, 1.0], &shaft, 90.0), 2.0, -2.0);
        near(turned([5.0, 1.0], &shaft, 0.0), 5.0, 1.0);
    }

    #[test]
    fn a_probe_s_tag_counts_as_drawn() {
        let catalog = Catalog::for_folder(std::path::Path::new("."), &[]);
        let mut schematic = Schematic::new();
        schematic.add_wire(Point::new(0, 0), Point::new(10, 0));
        assert_eq!(drawn(&schematic, &catalog).len(), 1);
        schematic.add_voltage_probe(Point::new(5, 0), Rotation::R0);
        let taken = drawn(&schematic, &catalog);
        let place = probe_place(&schematic, &catalog, &schematic.probes[0]).unwrap();
        let [x, y] = place.anchor();
        let past = Pos2::new(x + 0.5 * place.out[0], y + 0.5 * place.out[1]);
        assert!(taken[1].contains(past), "{taken:?}");
    }

    #[test]
    fn a_wheel_turn_is_counted_in_notches() {
        use egui::MouseWheelUnit::{Line, Page, Point};
        assert_eq!(wheel_turn(&[]), 0.0);
        assert_eq!(wheel_turn(&[wheel(Line, 2.0)]), 2.0);
        assert_eq!(wheel_turn(&[wheel(Line, -1.0)]), -1.0);
        // 50 points a notch, and the events of a frame add up.
        assert_eq!(wheel_turn(&[wheel(Point, 100.0)]), 2.0);
        assert_eq!(wheel_turn(&[wheel(Point, 40.0), wheel(Point, 40.0)]), 1.6);
        assert_eq!(wheel_turn(&[wheel(Point, -75.0)]), -1.5);
        // A small turn (a touchpad's) is a part of a notch.
        assert_eq!(wheel_turn(&[wheel(Point, 3.0)]), 0.06);
        assert_eq!(wheel_turn(&[wheel(Page, 1.0)]), 10.0);
    }

    #[test]
    fn a_knob_s_wheel_turns_add_up_to_whole_notches_while_over_it() {
        let mut g = Gesture::default();
        assert_eq!(g.wheel(Some(0), 1.0), 1.0);
        // Parts of a notch add up; what is over a notch is kept.
        assert_eq!(g.wheel(Some(0), 0.5), 0.0);
        assert_eq!(g.wheel(Some(0), 0.25), 0.0);
        assert_eq!(g.wheel(Some(0), 0.5), 1.0);
        assert_eq!(g.wheel(Some(0), -0.5), 0.0);
        assert_eq!(g.wheel(Some(0), -0.75), -1.0);
        // Over no knob nothing turns, and another knob starts afresh.
        assert_eq!(g.wheel(Some(0), 0.75), 0.0);
        assert_eq!(g.wheel(None, 0.5), 0.0);
        assert_eq!(g.wheel(Some(1), 0.5), 0.0);
        assert_eq!(g.wheel(Some(1), 0.5), 1.0);
        assert_eq!(g.wheel(Some(2), 2.5), 2.0);
    }

    #[test]
    fn a_circuit_hidden_by_a_panel_is_fitted_until_the_panel_stops_growing() {
        let sheet = |height| Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, height));
        // One part, 200 to 260 points down.
        let drawn = || {
            vec![Rect::from_min_max(
                Pos2::new(10.0, 20.0),
                Pos2::new(14.0, 26.0),
            )]
        };
        let mut view = View {
            offset: Vec2::ZERO,
            scale: 10.0,
            fit_pending: false,
            ..View::default()
        };
        let mut frame = |height| {
            view.keep_in_sight(sheet(height), drawn);
            let fits = view.fit_pending;
            if fits {
                view.fit(
                    sheet(height),
                    Some((Point::new(10, 20), Point::new(14, 26))),
                );
            }
            view.last = Some((sheet(height), view.offset, view.scale));
            fits
        };
        let heights = [
            400.0, 300.0, 230.0, 190.0, 150.0, 120.0, 120.0, 100.0, 400.0,
        ];
        let fits = heights.map(&mut frame);
        assert_eq!(
            fits,
            [false, false, false, true, true, true, false, false, false]
        );
    }

    fn placing(rotation: Rotation, mirror: bool) -> Placing {
        Placing {
            view: View {
                offset: Vec2::new(500.0, 500.0),
                scale: 10.0,
                fit_pending: false,
                ..View::default()
            },
            rect: Rect::from_min_size(Pos2::ZERO, Vec2::splat(1000.0)),
            at: Point::new(0, 0),
            rotation,
            mirror,
        }
    }

    fn near(a: SymbolPoint, b: SymbolPoint) -> bool {
        (a[0] - b[0]).abs() < 1e-5 && (a[1] - b[1]).abs() < 1e-5
    }

    /// Counter-clockwise as seen: the sheet's y axis points down, so 90° is up.
    #[test]
    fn arcs_turn_counter_clockwise_as_seen() {
        let quarter = arc_points([0.0, 0.0], 1.0, 0.0, 90.0);
        assert!(near(quarter[0], [1.0, 0.0]));
        assert!(near(*quarter.last().unwrap(), [0.0, -1.0]));
        assert!(quarter.iter().all(|p| p[0] >= -1e-5 && p[1] <= 1e-5));
        // 270° to 90° is the right half, through 0°.
        let right = arc_points([0.0, 0.0], 1.0, 270.0, 90.0);
        assert!(near(right[0], [0.0, 1.0]));
        assert!(near(*right.last().unwrap(), [0.0, -1.0]));
        assert!(right.iter().any(|&p| near(p, [1.0, 0.0])));
        assert!(right.iter().all(|p| p[0] >= -1e-5));
        // Angles more than a turn apart: 450° to 0° is three quarters, through 180°.
        let three = arc_points([0.0, 0.0], 1.0, 450.0, 0.0);
        assert!(near(*three.last().unwrap(), [1.0, 0.0]));
        assert!(three.iter().any(|&p| near(p, [-1.0, 0.0])));
        assert!(three.iter().all(|p| p[0] <= 1e-5 || p[1] >= -1e-5));
        // Equal angles: the whole circle.
        let circle = arc_points([1.0, 2.0], 0.5, 30.0, 30.0);
        assert!(near(circle[0], *circle.last().unwrap()));
        assert!(circle.len() >= 37);
    }

    #[test]
    fn text_alignment_turns_with_the_symbol() {
        let cases = [
            (Rotation::R0, false, Align2::LEFT_CENTER),
            (Rotation::R0, true, Align2::RIGHT_CENTER),
            (Rotation::R180, false, Align2::RIGHT_CENTER),
            (Rotation::R180, true, Align2::LEFT_CENTER),
            (Rotation::R90, false, Align2::CENTER_TOP),
            (Rotation::R270, false, Align2::CENTER_BOTTOM),
        ];
        for (rotation, mirror, left) in cases {
            let along = placing(rotation, mirror).direction([1.0, 0.0]);
            assert_eq!(anchor(along, Align::Left), left, "{rotation:?} {mirror}");
            assert_eq!(anchor(along, Align::Center), Align2::CENTER_CENTER);
            let right = anchor(along, Align::Right);
            assert_eq!(right.x(), left.x().flipped(), "{rotation:?} {mirror}");
            assert_eq!(right.y(), left.y().flipped(), "{rotation:?} {mirror}");
        }
    }

    /// A two-pin element's captions: beside it as drawn, stacked under or over it when
    /// a quarter turn lays it flat, never on one row.
    #[test]
    fn captions_never_run_together() {
        let name = Some(TextPlace {
            at: [1.2, 1.5],
            align: Align::Left,
        });
        let value = Some(TextPlace {
            at: [1.2, 2.5],
            align: Align::Left,
        });
        let [n, v] = caption_places(&placing(Rotation::R0, false), None, name, value, 12.0);
        let ((n, na), (v, va)) = (n.unwrap(), v.unwrap());
        assert_eq!((na, va), (Align2::LEFT_CENTER, Align2::LEFT_CENTER));
        assert_eq!((n, v), (Pos2::new(512.0, 515.0), Pos2::new(512.0, 525.0)));

        for (rotation, anchor) in [
            (Rotation::R90, Align2::CENTER_TOP),
            (Rotation::R270, Align2::CENTER_BOTTOM),
        ] {
            let p = placing(rotation, false);
            let [n, v] = caption_places(&p, None, name, value, 12.0);
            let ((n, na), (v, va)) = (n.unwrap(), v.unwrap());
            assert_eq!((na, va), (anchor, anchor), "{rotation:?}");
            // One column, at the midpoint of the two points; the name above.
            let mid = p.point([1.2, 2.0]);
            assert_eq!(n.x, mid.x, "{rotation:?}");
            assert_eq!(v.x, mid.x, "{rotation:?}");
            assert!((v.y - n.y - 12.0).abs() < 1e-3, "{rotation:?}: {n:?} {v:?}");
            // Stacked away from the body: below it when it hangs below.
            match anchor.y() {
                egui::Align::Min => assert_eq!(n.y, mid.y),
                _ => assert_eq!(v.y, mid.y),
            }
        }
        // Over and under a part: the name is the upper one upside down too.
        let over = Some(TextPlace {
            at: [4.0, -0.7],
            align: Align::Center,
        });
        let under = Some(TextPlace {
            at: [4.0, 4.7],
            align: Align::Center,
        });
        for rotation in [Rotation::R0, Rotation::R180] {
            let p = placing(rotation, false);
            let [n, v] = caption_places(&p, None, over, under, 12.0);
            let (n, v) = (n.unwrap().0, v.unwrap().0);
            let mut ends = [p.point([4.0, -0.7]), p.point([4.0, 4.7])];
            ends.sort_by(|a, b| a.y.total_cmp(&b.y));
            assert_eq!([n, v], ends, "{rotation:?}");
        }
        // Beside it: from that point of the sheet, one over the other at its height.
        let p = placing(Rotation::R90, false);
        let at = p.on_screen([3.5, 4.0]);
        let [n, v] = caption_places(&p, Some([3.5, 4.0]), over, under, 12.0);
        let up = Vec2::new(0.0, 6.0);
        assert_eq!(n, Some((at - up, Align2::LEFT_CENTER)));
        assert_eq!(v, Some((at + up, Align2::LEFT_CENTER)));
        let [n, v] = caption_places(&p, Some([3.5, 4.0]), over, None, 12.0);
        assert_eq!((n, v), (Some((at, Align2::LEFT_CENTER)), None));
        // Only one: at its point.
        let [n, v] = caption_places(&placing(Rotation::R90, false), None, name, None, 12.0);
        assert_eq!(
            n,
            Some((
                placing(Rotation::R90, false).point([1.2, 1.5]),
                Align2::CENTER_TOP
            ))
        );
        assert_eq!(v, None);
    }
}
