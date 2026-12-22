//! The schematic drawn on the screen: symbols, wires, junctions, labels and
//! grounds, with pan and zoom, and what the editor is doing over it.

use std::collections::{BTreeSet, HashMap, HashSet};

use eframe::egui::{
    self, Align2, Color32, FontId, Painter, PointerButton, Pos2, Rect, Sense, Stroke, Vec2,
};
use simf_components::Control;
use simf_schematic::{
    Align, Catalog, Connectivity, Document, ItemId, PartKind, Point, ProbeKind, Rotation,
    Schematic, Shape, Symbol, SymbolPoint, TagBoxes, TextPlace, bounds, hit_drawn, place_f,
    probe_fallback, probe_place,
};

use crate::editor::{Editor, Overlay};
use crate::run::{LabelKind, OpLabel};
use crate::theme;

/// Pixels per grid unit at zoom 1.
const BASE_SCALE: f32 = 16.0;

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
}

impl Default for View {
    fn default() -> Self {
        Self {
            offset: Vec2::new(40.0, 40.0),
            scale: BASE_SCALE,
            fit_pending: true,
            rect: None,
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
        let margin = 3.0;
        let scale = ((rect.width() / (size.x + 2.0 * margin))
            .min(rect.height() / (size.y + 2.0 * margin)))
        .clamp(2.0, 64.0);
        let center = Vec2::new((low.x + high.x) as f32 / 2.0, (low.y + high.y) as f32 / 2.0);
        self.scale = scale;
        self.offset = rect.size() / 2.0 - center * scale;
        self.fit_pending = false;
    }
}

/// Pixels of vertical drag that turn a knob from one end to the other (ten times as
/// many with Shift held, for fine turns).
pub const KNOB_TRAVEL: f32 = 200.0;

/// How much of a knob's range one notch of the wheel turns it.
pub const KNOB_NOTCH: f64 = 0.01;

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

/// A gesture on a live run's part that lasts several frames.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Gesture {
    /// The push button held down: its control.
    pressed: Option<usize>,
    /// The knob being dragged: its control, its value and the pointer's height when
    /// the drag began.
    knob: Option<(usize, f64, f32)>,
    /// The knob under the pointer, and the part of a notch the wheel has turned it by
    /// since the last whole one.
    wheel: (Option<usize>, f32),
}

impl Gesture {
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
}

/// What an oscilloscope's small screen on the sheet shows: the traces of its panel.
#[derive(Debug, Clone, PartialEq)]
pub struct ScopeFace {
    /// Each trace shown: its channel's colour, and its points from the screen's left
    /// and top, each from 0 to 1.
    pub traces: Vec<(Color32, Vec<[f32; 2]>)>,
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
            theme::LINE
        } else {
            theme::CYAN.gamma_multiply(0.45)
        };
        painter.rect(
            display,
            round,
            theme::SHEET,
            Stroke::new(1.0, edge),
            egui::StrokeKind::Inside,
        );
        let inner = display.shrink((display.height() * 0.06).max(1.0));
        let painter = painter.with_clip_rect(inner.intersect(painter.clip_rect()));
        // The graticule, when there is room for it.
        if inner.width() > 60.0 {
            let grid = Stroke::new(1.0, theme::GRID);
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
        for (color, points) in &face.traces {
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
                painter.add(egui::Shape::line(points, Stroke::new(width, *color)));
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
    let to = |p: [f32; 2]| rect.min + view.offset + Vec2::new(p[0], p[1]) * view.scale;
    for part in &schematic.parts {
        let Some(face) = faces.get(&part.id) else {
            continue;
        };
        let [a, b] = face.display;
        let corner = |p: SymbolPoint| to(place_f(p, part.at, part.rotation, part.mirror));
        let display = Rect::from_two_pos(corner(a), corner(b));
        let round = (view.scale * 0.15).clamp(1.0, 4.0);
        let lit = if face.on { theme::CYAN } else { theme::WEAK };
        painter.rect(
            display,
            round,
            theme::SHEET,
            Stroke::new(1.0, lit.gamma_multiply(0.45)),
            egui::StrokeKind::Inside,
        );
        let inner = display.shrink((display.height() * 0.08).max(1.0));
        let painter = painter.with_clip_rect(inner.intersect(painter.clip_rect()));
        let h = inner.height();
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
        let big = FontId::monospace((h * 0.3).clamp(5.0, 22.0));
        let small = FontId::monospace((h * 0.22).clamp(4.0, 16.0));
        painter.text(
            Pos2::new(x, inner.top() + h * 0.08),
            Align2::LEFT_TOP,
            &face.frequency,
            big,
            lit,
        );
        painter.text(
            Pos2::new(x, inner.top() + h * 0.48),
            Align2::LEFT_TOP,
            &face.amplitude,
            small.clone(),
            lit,
        );
        // The OUTPUT lamp, bottom right.
        let lamp = Pos2::new(inner.right() - h * 0.1, inner.bottom() - h * 0.12);
        let (fill, text) = if face.on {
            (theme::RUNNING, theme::TEXT)
        } else {
            (theme::RAISED, theme::WEAK)
        };
        painter.circle(lamp, h * 0.08, fill, Stroke::new(1.0, theme::LINE));
        painter.text(
            lamp - Vec2::new(h * 0.16, 0.0),
            Align2::RIGHT_CENTER,
            "OUT",
            small,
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
    live: Option<(LiveScene<'_>, &mut Gesture)>,
) -> Shown {
    let (response, painter) = ui.allocate_painter(ui.available_size(), Sense::click_and_drag());
    let rect = response.rect;
    view.rect = Some(rect);
    if view.fit_pending {
        view.fit(rect, bounds(document.schematic(), scene.catalog, None));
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
            let before = view.to_sheet(rect, pointer);
            view.scale = (view.scale * factor).clamp(2.0, 64.0);
            let after = view.to_sheet(rect, pointer);
            view.offset += Vec2::new(after.0 - before.0, after.1 - before.1) * view.scale;
        }
    }

    let fixed = *view;
    let mut actions = Vec::new();
    let live_scene = live.as_ref().map(|(l, _)| *l);
    let overlay = match live {
        Some((live, gesture)) => {
            actions = live_pointer(
                ui,
                &response,
                |pos| to_sheet(&fixed, pos),
                hovered,
                document,
                scene.catalog,
                live,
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

    painter.rect_filled(rect, 0.0, theme::SHEET);
    // The grid, when its dots are far enough apart to help.
    if view.scale >= 8.0 {
        let (x0, y0) = view.to_sheet(rect, rect.min);
        let (x1, y1) = view.to_sheet(rect, rect.max);
        let step = if view.scale >= 16.0 { 1 } else { 2 };
        let mut y = (y0.floor() as i32).div_euclid(step) * step;
        while y as f32 <= y1 {
            let mut x = (x0.floor() as i32).div_euclid(step) * step;
            while x as f32 <= x1 {
                painter.circle_filled(view.to_screen(rect, Point::new(x, y)), 1.0, theme::GRID);
                x += step;
            }
            y += step;
        }
    }

    let sheet = Sheet {
        painter: &painter,
        view: *view,
        rect,
        texts: true,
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
    let preview = theme::ORANGE.gamma_multiply(0.7);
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
    for &(a, b) in &overlay.wire {
        if a != b {
            painter.line_segment(
                [view.to_screen(rect, a), view.to_screen(rect, b)],
                Stroke::new(width, preview),
            );
        }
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
    }
    let ctx = ui.ctx().clone();
    if live_scene.is_none() {
        editor.label_field(&ctx, |p| fixed.to_screen(rect, p), document);
    }
    let hover = response.hover_pos().map(|pos| to_sheet(&fixed, pos));
    Shown {
        response,
        hover,
        actions,
    }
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
    let id = hit_drawn(schematic, catalog, at, CONTROL_PIXELS / scale, tags)?;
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

/// The pointer on a live run's sheet: knobs turned by a vertical drag or the wheel,
/// buttons pressed while held, switches flipped by a click; an Alt+click probes, a
/// click elsewhere selects.
#[allow(clippy::too_many_arguments)]
fn live_pointer(
    ui: &egui::Ui,
    response: &egui::Response,
    to_sheet: impl Fn(Pos2) -> [f32; 2],
    hovered: Option<usize>,
    document: &Document,
    catalog: &Catalog,
    live: LiveScene<'_>,
    gesture: &mut Gesture,
    scale: f32,
    tags: &TagBoxes,
) -> Vec<LiveAction> {
    let mut actions = Vec::new();
    let controls = live.controls;
    let (primary_pressed, primary_down, alt, shift, wheel, origin) = ui.input(|i| {
        (
            i.pointer.primary_pressed(),
            i.pointer.primary_down(),
            i.modifiers.alt,
            i.modifiers.shift,
            wheel_turn(&i.raw.events),
            i.pointer.press_origin(),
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

    // A knob: a vertical drag from it, up to turn it up.
    if response.drag_started_by(PointerButton::Primary)
        && !alt
        && let Some(start) = origin
        && let Some(k) = control_at(
            document.schematic(),
            catalog,
            &live,
            to_sheet(start),
            scale,
            tags,
        )
        && kind(k) == Control::Knob
    {
        gesture.knob = Some((k, controls[k].value, start.y));
    }
    if let Some((k, from, y0)) = gesture.knob {
        if response.dragged_by(PointerButton::Primary)
            && let Some(pos) = response.interact_pointer_pos()
        {
            let travel = if shift {
                10.0 * KNOB_TRAVEL
            } else {
                KNOB_TRAVEL
            };
            let c = &controls[k];
            let value = from + f64::from((y0 - pos.y) / travel) * (c.max - c.min);
            set(&mut actions, k, value);
        }
        if !primary_down {
            gesture.knob = None;
        }
    }
    // Or the wheel over it: a notch a step, a touchpad's small scrolls adding up to one.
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

/// A live run's parts: each glowing part's light, and each control's state beside it.
fn draw_live(
    painter: &Painter,
    view: View,
    rect: Rect,
    schematic: &Schematic,
    catalog: &Catalog,
    live: LiveScene<'_>,
) {
    let area = |part: ItemId| {
        let (lo, hi) = bounds(schematic, catalog, Some(&BTreeSet::from([part])))?;
        Some(Rect::from_two_pos(
            view.to_screen(rect, lo),
            view.to_screen(rect, hi),
        ))
    };
    for glow in live.glows {
        let Some(body) = area(glow.part) else {
            continue;
        };
        if glow.brightness <= 0.0 {
            continue;
        }
        let [r, g, b] = glow.color;
        let radius = body.width().max(body.height()) * 0.5 + view.scale * 0.6;
        // A halo: rings fading outwards, the whole as bright as the part.
        for (k, fade) in [(1.0f32, 0.25f32), (0.7, 0.45), (0.4, 0.75)] {
            let alpha = (255.0 * glow.brightness * fade).round() as u8;
            painter.circle_filled(
                body.center(),
                radius * k,
                Color32::from_rgba_unmultiplied(r, g, b, alpha),
            );
        }
    }
    let font = FontId::proportional((view.scale * 0.65).clamp(9.0, 15.0));
    // A control area of the part's symbol (a board's button), if it has one for `c`.
    let button = |c: &ControlState| {
        let part = schematic.parts.iter().find(|p| p.id == c.part)?;
        let symbol = catalog.drawing(part, schematic).ok()?;
        let area = symbol
            .controls
            .iter()
            .find(|a| a.parameter.eq_ignore_ascii_case(&c.name))?;
        let screen = |p: SymbolPoint| {
            let [x, y] = place_f(p, part.at, part.rotation, part.mirror);
            rect.min + view.offset + Vec2::new(x, y) * view.scale
        };
        Some(Rect::from_two_pos(screen(area.from), screen(area.to)))
    };
    for c in live.controls.iter().filter(|c| c.on_sheet) {
        // A button of the symbol's own: outlined in cyan where it is, filled while
        // pressed; the rest of the part (its pins) stays as drawn.
        if let Some(at) = button(c) {
            if c.value > 0.5 {
                painter.rect_filled(at, 2.0, theme::CYAN.gamma_multiply(0.45));
            }
            painter.rect_stroke(
                at,
                2.0,
                Stroke::new(2.0, theme::CYAN),
                egui::StrokeKind::Outside,
            );
            continue;
        }
        let Some(body) = area(c.part) else {
            continue;
        };
        let (text, on) = match c.control {
            Control::Knob => (format!("{} {}", c.name, knob_text(c.value)), true),
            Control::Press => {
                let on = c.value > 0.5;
                ((if on { "pressed" } else { "press" }).to_string(), on)
            }
            Control::Toggle => {
                let on = c.value > 0.5;
                ((if on { "on" } else { "off" }).to_string(), on)
            }
        };
        let color = if on { theme::ORANGE } else { theme::WEAK };
        painter.rect_stroke(
            body.expand(view.scale * 0.3),
            3.0,
            Stroke::new(1.5, color),
            egui::StrokeKind::Outside,
        );
        let galley = painter.layout_no_wrap(text, font.clone(), color);
        let at = Align2::CENTER_TOP.anchor_size(
            body.center_bottom() + Vec2::new(0.0, view.scale * 0.4),
            galley.size(),
        );
        painter.rect_filled(at.expand(1.5), 2.0, theme::SHEET.gamma_multiply(0.85));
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
    let font = FontId::monospace((view.scale * 0.7).clamp(8.0, 16.0));
    for label in scene.values {
        let mut color = match label.kind {
            LabelKind::Voltage => theme::CYAN,
            LabelKind::Current => theme::CURRENT,
        };
        if scene.stale {
            color = theme::WEAK;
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
            theme::SHEET.gamma_multiply(0.85),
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
                None => theme::LINE,
            };
            painter.circle_filled(at, radius, color);
            if !lamp.label.is_empty() {
                painter.text(
                    at + Vec2::new(radius * 1.6, 0.0),
                    Align2::LEFT_CENTER,
                    &lamp.label,
                    font.clone(),
                    theme::WEAK,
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
            TagState::Value => theme::CYAN,
            TagState::Idle => theme::WEAK,
            TagState::Broken => theme::WARN,
        };
        let edge = match face.state {
            TagState::Value => theme::CYAN.gamma_multiply(0.45),
            TagState::Idle => theme::LINE,
            TagState::Broken => theme::WARN.gamma_multiply(0.6),
        };
        let round = (view.scale * 0.15).clamp(1.0, 4.0);
        painter.rect(
            display,
            round,
            theme::SHEET,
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
            TagState::Value => theme::CYAN,
            TagState::Idle => theme::CYAN.gamma_multiply(0.55),
            TagState::Broken => theme::WARN,
        };
        let text_color = match state {
            TagState::Idle => theme::WEAK,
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
        let align = if out.y < 0.0 {
            Align2::CENTER_BOTTOM
        } else if out.y > 0.0 {
            Align2::CENTER_TOP
        } else if out.x > 0.0 {
            Align2::LEFT_CENTER
        } else {
            Align2::RIGHT_CENTER
        };
        let pill = align.anchor_size(anchor, size);
        let outline = if selection.contains(&probe.id) {
            Stroke::new(width + 1.0, theme::ORANGE)
        } else {
            Stroke::new(width, color)
        };
        painter.rect(
            pill,
            size.y / 2.0,
            theme::SHEET,
            outline,
            egui::StrokeKind::Inside,
        );
        painter.galley(pill.min + pad, galley, text_color);
        boxes.insert(probe.id, (back(pill.min), back(pill.max)));
    }
    boxes
}

/// Where and how a sheet is drawn.
struct Sheet<'a> {
    painter: &'a Painter,
    view: View,
    rect: Rect,
    /// Whether names, values and the text inside symbols are written (not in a
    /// picture: too small to read).
    texts: bool,
}

impl Sheet<'_> {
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
        let (painter, view, rect) = (self.painter, &self.view, self.rect);
        let ink = theme::INK;
        let faint = theme::WEAK;
        let error = theme::ERROR;
        let selected = theme::ORANGE;
        let wire_color = theme::WIRE;
        let width = (view.scale / 10.0).clamp(1.0, 3.0);
        let font = FontId::proportional((view.scale * 0.8).clamp(8.0, 20.0));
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
            draw_symbol(painter, &placing, &symbol, color, &style);
            if !self.texts {
                continue;
            }
            let value = match &part.kind {
                PartKind::Element(_) => part.value.as_str(),
                PartKind::Component(name) => name.as_str(),
            };
            let name = Some(part.name.as_str()).filter(|t| !t.is_empty());
            let value = Some(value).filter(|t| !t.is_empty());
            let places = caption_places(
                &placing,
                symbol.name.filter(|_| name.is_some()),
                symbol.value.filter(|_| value.is_some()),
                font.size * 1.2,
            );
            for (place, text) in places.into_iter().zip([name, value]) {
                if let (Some((at, anchor)), Some(text)) = (place, text) {
                    painter.text(at, anchor, text, font.clone(), color);
                }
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
        for l in &schematic.labels {
            let at = view.to_screen(rect, l.at);
            let color = color_of(l.id, theme::NET_LABEL);
            painter.line_segment(
                [at, at + Vec2::new(0.0, -view.scale * 0.4)],
                Stroke::new(width, color),
            );
            if !self.texts {
                continue;
            }
            painter.text(
                at + Vec2::new(2.0, -view.scale * 0.3),
                Align2::LEFT_BOTTOM,
                &l.name,
                font.clone(),
                color,
            );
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
                draw_symbol(painter, &placing, &ground, color_of(g.id, ink), &style);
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
        let [x, y] = place_f(p, self.at, self.rotation, self.mirror);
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

/// Where a part's name and value are drawn and how they are anchored, each at its
/// symbol point. When a turn puts the two on one row, they are stacked at their midpoint
/// instead, the name above the value, `line` pixels apart, so they never run together.
fn caption_places(
    placing: &Placing,
    name: Option<TextPlace>,
    value: Option<TextPlace>,
    line: f32,
) -> [Option<(Pos2, Align2)>; 2] {
    let along = placing.direction([1.0, 0.0]);
    let place = |p: TextPlace| (placing.point(p.at), anchor(along, p.align));
    let (Some(name), Some(value)) = (name.map(place), value.map(place)) else {
        return [name.map(place), value.map(place)];
    };
    if (name.0.y - value.0.y).abs() >= 0.5 * placing.view.scale {
        return [Some(name), Some(value)];
    }
    let mid = name.0 + (value.0 - name.0) * 0.5;
    let step = Vec2::new(0.0, line);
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
/// symbol shows them); names and values are the caller's.
fn draw_symbol(
    painter: &Painter,
    placing: &Placing,
    symbol: &Symbol,
    color: Color32,
    style: &Style,
) {
    let stroke = Stroke::new(style.width, color);
    let scale = placing.view.scale;
    for shape in &symbol.shapes {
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
            } => {
                let font = FontId::proportional((size * scale).max(4.0));
                let anchor = anchor(placing.direction([1.0, 0.0]), *align);
                painter.text(placing.point(*at), anchor, text, font, color);
            }
        }
    }
    let (low, high) = symbol.body;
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
        let d = placing.direction(inward);
        let anchor = if d.x > 0.5 * scale {
            Align2::LEFT_CENTER
        } else if d.x < -0.5 * scale {
            Align2::RIGHT_CENTER
        } else if d.y > 0.0 {
            Align2::CENTER_TOP
        } else {
            Align2::CENTER_BOTTOM
        };
        painter.text(
            placing.point(label_at),
            anchor,
            &pin.label,
            style.small.clone(),
            style.faint,
        );
    }
}

/// Draws `schematic` fitted in `rect` on the sheet's colour, as the canvas draws it with
/// nothing selected: a picture of a file.
pub fn draw_picture(painter: &Painter, rect: Rect, schematic: &Schematic, catalog: &Catalog) {
    painter.rect_filled(rect, 4.0, theme::SHEET);
    let mut view = View::default();
    view.fit(rect, bounds(schematic, catalog, None));
    let clipped = painter.with_clip_rect(rect);
    let sheet = Sheet {
        painter: &clipped,
        view,
        rect,
        texts: false,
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
            rect: None,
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

    fn placing(rotation: Rotation, mirror: bool) -> Placing {
        Placing {
            view: View {
                offset: Vec2::new(500.0, 500.0),
                scale: 10.0,
                fit_pending: false,
                rect: None,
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
        let [n, v] = caption_places(&placing(Rotation::R0, false), name, value, 12.0);
        let ((n, na), (v, va)) = (n.unwrap(), v.unwrap());
        assert_eq!((na, va), (Align2::LEFT_CENTER, Align2::LEFT_CENTER));
        assert_eq!((n, v), (Pos2::new(512.0, 515.0), Pos2::new(512.0, 525.0)));

        for (rotation, anchor) in [
            (Rotation::R90, Align2::CENTER_TOP),
            (Rotation::R270, Align2::CENTER_BOTTOM),
        ] {
            let p = placing(rotation, false);
            let [n, v] = caption_places(&p, name, value, 12.0);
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
        // Only one: at its point.
        let [n, v] = caption_places(&placing(Rotation::R90, false), name, None, 12.0);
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
