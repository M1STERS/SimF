//! The schematic drawn on the screen: symbols, wires, junctions, labels and
//! grounds, with pan and zoom, and what the editor is doing over it.

use std::collections::{BTreeSet, HashSet};

use eframe::egui::{
    self, Align2, Color32, FontId, Painter, PointerButton, Pos2, Rect, Sense, Stroke, Vec2,
};
use simf_components::Control;
use simf_schematic::{
    Align, Catalog, Connectivity, Document, ItemId, PartKind, Point, Rotation, Schematic, Shape,
    Symbol, SymbolPoint, TextPlace, bounds, hit, place_f,
};

use crate::editor::{Editor, Overlay};
use crate::run::{LabelKind, OpLabel};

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
        control_at(document.schematic(), scene.catalog, live, at, view.scale)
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

    let visuals = ui.visuals().clone();
    let faint = visuals.weak_text_color().gamma_multiply(0.35);
    painter.rect_filled(rect, 0.0, visuals.extreme_bg_color);
    // The grid, when its dots are far enough apart to help.
    if view.scale >= 8.0 {
        let (x0, y0) = view.to_sheet(rect, rect.min);
        let (x1, y1) = view.to_sheet(rect, rect.max);
        let step = if view.scale >= 16.0 { 1 } else { 2 };
        let mut y = (y0.floor() as i32).div_euclid(step) * step;
        while y as f32 <= y1 {
            let mut x = (x0.floor() as i32).div_euclid(step) * step;
            while x as f32 <= x1 {
                painter.circle_filled(view.to_screen(rect, Point::new(x, y)), 0.8, faint);
                x += step;
            }
            y += step;
        }
    }

    let sheet = Sheet {
        painter: &painter,
        view: *view,
        rect,
        visuals: &visuals,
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
    let preview = visuals.selection.stroke.color.gamma_multiply(0.7);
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
    if overlay.moved.is_none() {
        draw_values(&painter, *view, rect, &visuals, scene);
    }
    if let Some(live) = live_scene {
        draw_live(
            &painter,
            *view,
            rect,
            &visuals,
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
) -> Option<usize> {
    let id = hit(schematic, catalog, at, CONTROL_PIXELS / scale)?;
    live.controls.iter().position(|c| c.part == id)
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
) -> Vec<LiveAction> {
    let mut actions = Vec::new();
    let controls = live.controls;
    let (primary_pressed, primary_down, alt, shift, wheel, origin) = ui.input(|i| {
        (
            i.pointer.primary_pressed(),
            i.pointer.primary_down(),
            i.modifiers.alt,
            i.modifiers.shift,
            wheel_notches(&i.raw.events),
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
        && let Some(k) = control_at(document.schematic(), catalog, &live, to_sheet(start), scale)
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
    // Or the wheel over it: a notch a step.
    if wheel != 0.0
        && let Some(k) = hovered.filter(|&k| kind(k) == Control::Knob)
    {
        let notches = wheel;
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
                    let id = hit(document.schematic(), catalog, at, CONTROL_PIXELS / scale);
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
    visuals: &egui::Visuals,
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
    for c in live.controls {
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
        let color = if on {
            Color32::from_rgb(40, 160, 90)
        } else {
            visuals.weak_text_color()
        };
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
        painter.rect_filled(
            at.expand(1.5),
            2.0,
            visuals.extreme_bg_color.gamma_multiply(0.85),
        );
        painter.galley(at.min, galley, color);
    }
}

/// A knob's value as shown: two decimals.
pub fn knob_text(value: f64) -> String {
    format!("{value:.2}")
}

/// The operating point's values: voltages above their wire, currents beside their
/// part, each on a backing so that it reads over the drawing.
fn draw_values(
    painter: &Painter,
    view: View,
    rect: Rect,
    visuals: &egui::Visuals,
    scene: &Scene<'_>,
) {
    let font = FontId::monospace((view.scale * 0.7).clamp(8.0, 16.0));
    for label in scene.values {
        let mut color = match label.kind {
            LabelKind::Voltage => Color32::from_rgb(40, 150, 200),
            LabelKind::Current => Color32::from_rgb(210, 120, 40),
        };
        if scene.stale {
            color = visuals.weak_text_color().gamma_multiply(0.6);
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
            visuals.extreme_bg_color.gamma_multiply(0.85),
        );
        painter.galley(text_rect.min, galley, color);
    }
}

/// Where and how a sheet is drawn.
struct Sheet<'a> {
    painter: &'a Painter,
    view: View,
    rect: Rect,
    visuals: &'a egui::Visuals,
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
        let visuals = self.visuals;
        let ink = visuals.strong_text_color();
        let faint = visuals.weak_text_color().gamma_multiply(0.35);
        let error = visuals.error_fg_color;
        let selected = visuals.selection.stroke.color;
        let wire_color = Color32::from_rgb(70, 160, 90);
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
            faint: faint.gamma_multiply(2.5),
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
            draw_symbol(painter, &placing, &symbol, color, &style);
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
            let color = color_of(l.id, Color32::from_rgb(90, 140, 220));
            painter.line_segment(
                [at, at + Vec2::new(0.0, -view.scale * 0.4)],
                Stroke::new(width, color),
            );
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

/// The wheel's turn in `events`, in notches (up positive): a line a notch, 50 points a
/// notch for a wheel that scrolls by points, at least one notch for any turn.
fn wheel_notches(events: &[egui::Event]) -> f32 {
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
    match turn.round() {
        0.0 if turn != 0.0 => turn.signum(),
        n => n,
    }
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
        assert_eq!(wheel_notches(&[]), 0.0);
        assert_eq!(wheel_notches(&[wheel(Line, 2.0)]), 2.0);
        assert_eq!(wheel_notches(&[wheel(Line, -1.0)]), -1.0);
        // 50 points a notch, and the events of a frame add up.
        assert_eq!(wheel_notches(&[wheel(Point, 100.0)]), 2.0);
        assert_eq!(
            wheel_notches(&[wheel(Point, 40.0), wheel(Point, 40.0)]),
            2.0
        );
        assert_eq!(wheel_notches(&[wheel(Point, -75.0)]), -2.0);
        // A small turn (a touchpad's) is a notch, in its direction.
        assert_eq!(wheel_notches(&[wheel(Point, 3.0)]), 1.0);
        assert_eq!(wheel_notches(&[wheel(Point, -3.0)]), -1.0);
        assert_eq!(wheel_notches(&[wheel(Page, 1.0)]), 10.0);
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
