//! An oscilloscope's front panel, laid out and worked as a bench digital scope is: the
//! screen with its status bar, channel boxes and measurements; soft keys beside it for
//! the menus; and the Run control, Menus, Vertical, Horizontal and Trigger sections of
//! keys and knobs. It is drawn at its own size ([`PANEL`]) and scaled to its room, in
//! the drawer's Instruments tab or in a window of its own.

use eframe::egui::{
    self, Align2, Color32, FontId, Id, Pos2, Rect, Response, Role, Sense, Shape, Stroke,
    StrokeKind, Ui, UiBuilder, Vec2, WidgetInfo,
};
use simf_schematic::ItemId;

use super::SimfApp;
use super::scope::{Menu, ScopeRequest, scope_of, settings_of};
use crate::knob::Knob;
use crate::run::scope::{
    Coupling, CursorMode, DETENTS_PER_DIVISION, DIVISIONS_ACROSS, DIVISIONS_DOWN,
    MAX_DELAY_DIVISIONS, MAX_MEASURES, MAX_POSITION, MeasureKind, Screen, ScreenState, Settings,
    Slope, TriggerMode, cursor_readout, letter, reading, step_along, time_steps, volt_steps,
};
use crate::theme::{self, Palette, channel_color};
use crate::waves::scale::engineering;

/// The panel's own size, in points; it is scaled to the room it has.
pub const PANEL: Vec2 = Vec2::new(1000.0, 416.0);

/// It is never drawn smaller than this share of its size (it scrolls instead).
pub const MIN_SCALE: f32 = 0.6;

/// It is never drawn larger than this.
pub const MAX_SCALE: f32 = 1.6;

/// The screen's division, in points at full size.
const DIVISION: f32 = 38.0;

/// The scale of a panel shown in `room`.
pub(super) fn panel_scale(room: Vec2) -> f32 {
    (room.x / PANEL.x)
        .min(room.y / PANEL.y)
        .clamp(MIN_SCALE, MAX_SCALE)
}

/// The screen's width at full size when the room is not wider than the panel, and how much
/// wider it gets in more room.
const SCREEN: f32 = DIVISION * 10.0;
const MAX_WIDER: f32 = SCREEN;

/// How much wider than its own size the panel is at scale `k` in `room`, in the panel's
/// units: the screen has all of it.
fn wider(room: Vec2, k: f32) -> f32 {
    (room.x / k - PANEL.x).clamp(0.0, MAX_WIDER)
}

/// What a channel button does when pressed, as on a bench scope: a channel that is off
/// goes on and is selected; the selected one shows its menu, or goes off if its menu
/// shows already (`shown`; another that is on is then selected); another that is on is
/// selected. Whether its menu shows now.
pub(super) fn press_channel(s: &mut Settings, k: usize, shown: bool) -> bool {
    if !s.channels[k].on {
        s.channels[k].on = true;
        s.selected = k;
        true
    } else if s.selected == k && !shown {
        true
    } else if s.selected == k {
        s.channels[k].on = false;
        if let Some(other) = s.channels.iter().position(|c| c.on) {
            s.selected = other;
        }
        false
    } else {
        s.selected = k;
        true
    }
}

/// `x` moved by `detents` of [`DETENTS_PER_DIVISION`] (in divisions), on the detent
/// grid, within `limit` either way.
fn by_detents(x: f64, detents: i32, limit: f64) -> f64 {
    let steps = (x * DETENTS_PER_DIVISION).round() + f64::from(detents);
    (steps / DETENTS_PER_DIVISION).clamp(-limit, limit)
}

/// How a key looks.
#[derive(Debug, Clone, Copy)]
pub(super) struct Look {
    fill: Color32,
    edge: Color32,
    text: Color32,
}

impl Look {
    pub(super) fn plain(colors: &Palette) -> Self {
        Self {
            fill: colors.raised,
            edge: colors.line,
            text: colors.text,
        }
    }

    /// Lit in `color`, as a bench scope's channel keys light.
    pub(super) fn lit(colors: &Palette, color: Color32) -> Self {
        Self {
            fill: color.gamma_multiply(0.22),
            edge: color,
            text: theme::on_lit(colors, color, 0.22),
        }
    }

    pub(super) fn blank(colors: &Palette) -> Self {
        Self {
            fill: colors.chrome,
            edge: colors.line,
            text: colors.weak,
        }
    }
}

/// The panel being drawn: where it is and how large.
pub(super) struct Layout {
    pub(super) origin: Pos2,
    pub(super) k: f32,
    /// What its ids are made from: the scope, and whether the panel is in its window
    /// (so that a panel popped out or docked in a frame is two sets of widgets, one on
    /// each layer).
    pub(super) salt: (ItemId, bool),
}

impl Layout {
    /// A rectangle given at full size from the panel's corner.
    pub(super) fn at(&self, x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect::from_min_size(
            self.origin + Vec2::new(x, y) * self.k,
            Vec2::new(w, h) * self.k,
        )
    }

    pub(super) fn font(&self, size: f32) -> FontId {
        FontId::proportional(size * self.k)
    }

    pub(super) fn mono(&self, size: f32) -> FontId {
        FontId::monospace(size * self.k)
    }

    pub(super) fn id(&self, what: &str) -> Id {
        Id::unique(("scope panel", self.salt, what))
    }

    /// A key: `top` in small weak text over `text` (or `text` alone), called `label` for
    /// a screen reader and tests.
    pub(super) fn key(
        &self,
        ui: &mut Ui,
        rect: Rect,
        label: &str,
        top: Option<&str>,
        text: &str,
        look: Look,
    ) -> Response {
        let colors = theme::of(ui.ctx());
        let response = ui.interact(rect, self.id(label), Sense::click());
        let label = label.to_string();
        response.widget_info(|| WidgetInfo::labeled(Role::Button, true, &label));
        let fill = if response.is_pointer_button_down_on() {
            colors.raised_active
        } else {
            look.fill
        };
        let edge = if response.hovered() {
            colors.touch
        } else {
            look.edge
        };
        let painter = ui.painter();
        painter.rect(
            rect,
            4.0 * self.k,
            fill,
            Stroke::new(1.0, edge),
            StrokeKind::Inside,
        );
        match top {
            Some(top) => {
                painter.text(
                    Pos2::new(rect.center().x, rect.center().y - 1.0 * self.k),
                    Align2::CENTER_BOTTOM,
                    top,
                    self.font(11.0),
                    colors.weak,
                );
                painter.text(
                    Pos2::new(rect.center().x, rect.center().y + 1.0 * self.k),
                    Align2::CENTER_TOP,
                    text,
                    FontId::new(13.0 * self.k, theme::bold()),
                    look.text,
                );
            }
            None => {
                painter.text(
                    rect.center(),
                    Align2::CENTER_CENTER,
                    text,
                    FontId::new(13.0 * self.k, theme::bold()),
                    look.text,
                );
            }
        }
        response
    }

    /// A knob of diameter 48 at full size, its top-left corner at `(x, y)`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn knob(
        &self,
        ui: &mut Ui,
        x: f32,
        y: f32,
        caption: &str,
        label: &str,
        value: &str,
        ring: Color32,
        push: Option<&str>,
    ) -> crate::knob::Turned {
        let size = 48.0 * self.k;
        let footprint = Knob::footprint(size);
        let rect = Rect::from_min_size(self.origin + Vec2::new(x, y) * self.k, footprint);
        let mut knob = Knob::new(caption, value)
            .label(label)
            .id_salt(("scope knob", self.salt, label))
            .ring(ring)
            .size(size);
        if let Some(push) = push {
            knob = knob.push(push);
        }
        // A child that leaves the parent's cursor where the panel put it: a scope would
        // move it back up to the knob, and the next panel in the drawer would overlap.
        knob.show(&mut ui.new_child(UiBuilder::new().max_rect(rect)))
    }

    /// A section's title, in small capitals over its keys.
    pub(super) fn title(&self, ui: &Ui, x: f32, y: f32, text: &str) {
        let colors = theme::of(ui.ctx());
        ui.painter().text(
            self.origin + Vec2::new(x, y) * self.k,
            Align2::LEFT_TOP,
            text,
            FontId::new(11.0 * self.k, theme::bold()),
            colors.weak,
        );
    }
}

/// A channel's box under the screen is at least this wide: four, 4 apart, are as wide as
/// the screen.
const TAG: f32 = 92.0;

/// The channel boxes' widths and their text's size, in the panel's units, for `texts`
/// side by side under a screen `screen` wide, `measure` giving a text's width at a size: the text's
/// width and a margin, at least [`TAG`]; where they would pass the screen's side, just
/// the text's, in smaller letters if need be.
fn tags(texts: &[String], screen: f32, measure: impl Fn(&str, f32) -> f32) -> (Vec<f32>, f32) {
    const SIZE: f32 = 11.0;
    const MARGIN: f32 = 8.0;
    let room = screen - 4.0 * texts.len().saturating_sub(1) as f32;
    let wide =
        |size: f32| -> Vec<f32> { texts.iter().map(|t| measure(t, size) + MARGIN).collect() };
    let natural = wide(SIZE);
    let boxes: Vec<f32> = natural.iter().map(|w| w.max(TAG)).collect();
    if boxes.iter().sum::<f32>() <= room {
        return (boxes, SIZE);
    }
    let margins = MARGIN * texts.len() as f32;
    let size = SIZE * ((room - margins) / (natural.iter().sum::<f32>() - margins)).min(1.0);
    (wide(size), size)
}

/// A channel's box under the screen: `A 1 V DC`, `B off`.
fn channel_text(s: &Settings, k: usize) -> String {
    let c = &s.channels[k];
    if !c.on {
        return format!("{} off", letter(k));
    }
    let coupling = match c.coupling {
        Coupling::Dc => "DC",
        Coupling::Ac => "AC",
        Coupling::Gnd => "GND",
    };
    let invert = if c.invert { " inv" } else { "" };
    format!(
        "{} {} {coupling}{invert}",
        letter(k),
        engineering(c.scale, "V")
    )
}

/// A measurement as the screen shows it: `Freq(A) 1.000 kHz`, `Duty(A) 25.0 %`.
fn measure_text(kind: MeasureKind, k: usize, value: Option<f64>) -> String {
    let value = match kind {
        MeasureKind::Frequency => reading(value, "Hz"),
        MeasureKind::Period => reading(value, "s"),
        MeasureKind::Duty => value
            .filter(|v| v.is_finite())
            .map_or("– –".into(), |d| format!("{:.1} %", 100.0 * d)),
        _ => reading(value, "V"),
    };
    format!("{}({}) {value}", kind.label(), letter(k))
}

/// The status bar's pieces, each with its colour.
fn status_pieces(colors: &Palette, screen: &Screen, s: &Settings) -> Vec<(String, Color32)> {
    let mut out = Vec::new();
    if let Some(state) = screen.state {
        let color = match state {
            ScreenState::Triggered => colors.running,
            ScreenState::Auto | ScreenState::Run => colors.told,
            ScreenState::Wait => colors.warn,
            ScreenState::Stop => colors.error,
        };
        out.push((state.label().to_string(), color));
    }
    out.push((format!("H {}", engineering(s.time, "s")), colors.text));
    out.push((format!("D {}", engineering(s.delay, "s")), colors.text));
    let slope = match s.slope {
        Slope::Rising => "↑",
        Slope::Falling => "↓",
    };
    out.push((
        format!(
            "T {} {slope} {}",
            letter(s.source),
            reading(Some(s.level), "V")
        ),
        theme::on_sheet(colors, channel_color(colors, s.source)),
    ));
    out.push((
        format!("f {}", reading(screen.frequency, "Hz")),
        colors.text,
    ));
    out
}

impl SimfApp {
    /// The drawer's Instruments tab: each instrument's front panel (scopes and signal
    /// generators, in the schematic's order), or a line to dock it back for one in its
    /// own window.
    pub(super) fn instruments_ui(&mut self, ui: &mut Ui) {
        let colors = theme::of(ui.ctx());
        let room = ui.available_size();
        let instruments: Vec<(ItemId, String, bool)> = self
            .document
            .schematic()
            .parts
            .iter()
            .filter_map(|p| {
                let scope = scope_of(p, &self.catalog).is_some();
                (scope || super::generator::generator_of(p, &self.catalog).is_some())
                    .then(|| (p.id, p.name.clone(), scope))
            })
            .collect();
        egui::ScrollArea::both()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for (id, name, scope) in instruments {
                    if !scope {
                        let k = super::generator_panel::panel_scale(room);
                        self.generator_in_drawer(ui, id, &name, k);
                    } else if self.scopes.get(&id).is_some_and(|s| s.popped) {
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new(format!(
                                    "The panel of oscilloscope {name} is in its own window."
                                ))
                                .color(colors.weak),
                            );
                            if ui.button("Dock").clicked() {
                                self.scopes.entry(id).or_default().popped = false;
                            }
                        });
                    } else {
                        let k = panel_scale(room);
                        self.scope_panel(ui, id, false, k, wider(room, k));
                    }
                    ui.add_space(8.0);
                }
            });
    }

    /// The windows of the scopes whose panels are popped out. A window closed by its
    /// own ✕ docks its panel back.
    pub(super) fn scope_windows(&mut self, ctx: &egui::Context) {
        let colors = theme::of(ctx);
        let popped: Vec<(ItemId, String)> = self
            .document
            .schematic()
            .parts
            .iter()
            .filter(|p| self.scopes.get(&p.id).is_some_and(|s| s.popped))
            .map(|p| (p.id, p.name.clone()))
            .collect();
        let focus = self.focus_viewport.take();
        for (id, name) in popped {
            let viewport = egui::ViewportId::from_hash_of(("scope window", id));
            if focus == Some(viewport) {
                ctx.send_viewport_cmd_to(viewport, egui::ViewportCommand::Focus);
            }
            let builder = egui::ViewportBuilder::default()
                .with_title(format!("Oscilloscope {name}"))
                .with_inner_size(PANEL + Vec2::splat(16.0))
                .with_min_inner_size(PANEL * MIN_SCALE);
            ctx.show_viewport_immediate(viewport, builder, |ui, class| {
                if ui.input(|i| i.viewport().close_requested()) {
                    self.scopes.entry(id).or_default().popped = false;
                    return;
                }
                // Without windows of their own (a test's harness, or a platform without
                // them) it is drawn in a window inside the main one, which takes the size
                // of what is in it: at full size, or the two would grow each other.
                if class == egui::ViewportClass::EmbeddedWindow {
                    self.scope_panel(ui, id, true, 1.0, 0.0);
                    return;
                }
                egui::CentralPanel::default()
                    .frame(egui::Frame::new().fill(colors.chrome).inner_margin(8.0))
                    .show(ui, |ui| {
                        let room = ui.available_size();
                        let k = panel_scale(room);
                        let more = wider(room, k);
                        egui::ScrollArea::both()
                            .auto_shrink([false, false])
                            .show(ui, |ui| self.scope_panel(ui, id, true, k, more));
                    });
            });
        }
    }

    /// Opens scope `id`'s panel: in the drawer, or its window brought to the front.
    pub(super) fn show_scope_panel(&mut self, id: ItemId) {
        let popped = self.scopes.get(&id).is_some_and(|s| s.popped);
        if popped {
            let viewport = egui::ViewportId::from_hash_of(("scope window", id));
            self.focus_viewport = Some(viewport);
        } else {
            self.show_drawer(super::Drawer::Instruments);
        }
    }

    /// The front panel of scope `id`, at scale `k` and with a screen `more` wider than its
    /// own size, in its window (`popped`) or in the drawer.
    fn scope_panel(&mut self, ui: &mut Ui, id: ItemId, popped: bool, k: f32, more: f32) {
        let colors = theme::of(ui.ctx());
        let Some(part) = self.document.schematic().part(id).cloned() else {
            return;
        };
        let Some(def) = scope_of(&part, &self.catalog) else {
            return;
        };
        let probes = self.scope_probes(&part, &def);
        let (settings, _) = settings_of(&part, &def, &probes);
        let mut s = settings.clone();
        let state = self.scopes.entry(id).or_default();
        let screen = state.screen.clone();
        let stopped = state.stopped;
        let mut menu = state.menu;
        let mut pick = state.pick;
        let mut dragging = state.dragging;
        let mut requests = Vec::new();
        let mut run_stop = false;
        let mut pop = None;
        let n = s.channels.len();

        let (rect, _) = ui.allocate_exact_size((PANEL + Vec2::new(more, 0.0)) * k, Sense::hover());
        let l = Layout {
            origin: rect.min,
            k,
            salt: (id, popped),
        };
        // What stands to the right of the screen.
        let right = Layout {
            origin: l.origin + Vec2::new(more * k, 0.0),
            ..l
        };
        let across = SCREEN + more;
        ui.painter().rect(
            rect,
            6.0 * k,
            colors.chrome,
            Stroke::new(1.0, colors.line),
            StrokeKind::Inside,
        );
        ui.painter().text(
            l.origin + Vec2::new(10.0, 6.0) * k,
            Align2::LEFT_TOP,
            format!("Oscilloscope {}", part.name),
            FontId::new(14.0 * k, theme::bold()),
            colors.text,
        );
        let (label, text) = if popped {
            ("Dock", "Dock")
        } else {
            ("Pop out", "Pop out")
        };
        if right
            .key(
                ui,
                right.at(400.0, 4.0, 88.0, 22.0),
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

        // The screen and what is round it.
        let graticule = l.at(8.0, 52.0, across, DIVISION * 8.0);
        self.draw_status(ui, &l, across, &screen, &s);
        draw_screen(ui, &l, graticule, &screen, &s);
        // Cursors are dragged on the screen.
        let response = ui.interact(graticule, l.id("screen"), Sense::click_and_drag());
        response.widget_info(|| WidgetInfo::labeled(Role::Image, true, "Screen"));
        if s.cursor != CursorMode::Off {
            // Where the button went down picks the cursor: by the time the drag has
            // started, a quick pointer is already off it.
            if response.drag_started()
                && let Some(p) = ui
                    .input(|i| i.pointer.press_origin())
                    .or(response.interact_pointer_pos())
            {
                dragging = nearest_cursor(graticule, &s, p, 10.0 * k);
            }
            if response.dragged()
                && let (Some(c), Some(p)) = (dragging, response.interact_pointer_pos())
            {
                s.cursors[c] = cursor_at(graticule, &s, p);
            }
        }
        if response.drag_stopped() {
            dragging = None;
        }
        // Each channel's box, then the measurements.
        let mut x = 8.0;
        let texts: Vec<String> = (0..n).map(|c| channel_text(&s, c)).collect();
        let (widths, size) = tags(&texts, across, |text, size| {
            let galley = ui
                .painter()
                .layout_no_wrap(text.into(), l.mono(size), colors.text);
            galley.size().x / k
        });
        for (c, text) in texts.into_iter().enumerate() {
            let (fill, color) = if s.channels[c].on {
                (
                    channel_color(&colors, c).gamma_multiply(0.15),
                    theme::on_lit(&colors, channel_color(&colors, c), 0.15),
                )
            } else {
                (colors.sheet, colors.weak)
            };
            let r = l.at(x, 360.0, widths[c], 20.0);
            ui.painter().rect(
                r,
                3.0 * k,
                fill,
                Stroke::new(1.0, color.gamma_multiply(0.6)),
                StrokeKind::Inside,
            );
            ui.painter()
                .text(r.center(), Align2::CENTER_CENTER, text, l.mono(size), color);
            x += widths[c] + 4.0;
        }
        let measures: Vec<String> = s
            .measures
            .iter()
            .zip(&screen.measures)
            .map(|(&(kind, c), &v)| measure_text(kind, c, v))
            .collect();
        let line = if measures.is_empty() {
            "No measurements: MEASURE › Add".to_string()
        } else {
            measures.join("   ")
        };
        ui.painter().text(
            l.origin + Vec2::new(8.0, 386.0) * k,
            Align2::LEFT_TOP,
            line,
            l.mono(12.0),
            if measures.is_empty() {
                colors.weak
            } else {
                colors.text
            },
        );

        // The soft keys and their menu, and what follows them.
        let l = right;
        self.soft_keys(ui, &l, &mut s, &mut menu, &mut pick);

        // Run control.
        l.title(ui, 512.0, 34.0, "RUN CONTROL");
        let (look, text) = if stopped {
            (Look::lit(&colors, colors.error), "STOP")
        } else {
            (Look::lit(&colors, colors.running), "RUN")
        };
        if l.key(
            ui,
            l.at(512.0, 52.0, 96.0, 34.0),
            "RUN/STOP",
            Some("RUN/STOP"),
            text,
            look,
        )
        .on_hover_text("Freezes the screen, or runs it again: the simulation goes on")
        .clicked()
        {
            run_stop = true;
        }
        let single = if s.mode == TriggerMode::Single && !stopped {
            Look::lit(&colors, colors.touch)
        } else {
            Look::plain(&colors)
        };
        if l.key(
            ui,
            l.at(512.0, 92.0, 96.0, 30.0),
            "SINGLE",
            None,
            "SINGLE",
            single,
        )
        .on_hover_text("Waits for one trigger, shows that sweep, and stops")
        .clicked()
        {
            requests.push(ScopeRequest::Single);
        }
        if l.key(
            ui,
            l.at(512.0, 128.0, 96.0, 30.0),
            "AUTOSET",
            None,
            "AUTOSET",
            Look::plain(&colors),
        )
        .on_hover_text("Sets the scales, the time per division and the level from the signals")
        .clicked()
        {
            requests.push(ScopeRequest::Autoset);
        }
        l.title(ui, 512.0, 176.0, "MENUS");
        for (y, label, which) in [
            (194.0, "MEASURE", Menu::Measure),
            (230.0, "CURSOR", Menu::Cursor),
        ] {
            let look = if menu == which {
                Look::lit(&colors, colors.touch)
            } else {
                Look::plain(&colors)
            };
            if l.key(ui, l.at(512.0, y, 96.0, 30.0), label, None, label, look)
                .clicked()
            {
                menu = if menu == which { Menu::None } else { which };
            }
        }

        // Vertical.
        let selected = s.selected.min(n - 1);
        let ring = channel_color(&colors, selected);
        l.title(ui, 624.0, 34.0, "VERTICAL");
        for c in 0..n {
            let look = if s.channels[c].on {
                Look::lit(&colors, channel_color(&colors, c))
            } else {
                Look::plain(&colors)
            };
            let text = letter(c).to_string();
            let r = l.at(624.0 + 38.0 * c as f32, 52.0, 32.0, 28.0);
            let hint = if !s.channels[c].on {
                "Turns the channel on and selects it"
            } else if s.selected == c && menu == Menu::Channel(c) {
                "Turns the channel off"
            } else if s.selected == c {
                "Shows the channel's menu: coupling and invert"
            } else {
                "Selects the channel for the knobs"
            };
            if l.key(ui, r, &format!("Channel {text}"), None, &text, look)
                .on_hover_text(hint)
                .clicked()
            {
                if press_channel(&mut s, c, menu == Menu::Channel(c)) {
                    menu = Menu::Channel(c);
                } else if menu == Menu::Channel(c) {
                    menu = Menu::None;
                }
            }
        }
        let scale_text = format!("{}/div", engineering(s.channels[selected].scale, "V"));
        let turned = l.knob(
            ui,
            624.0,
            88.0,
            "SCALE",
            "Vertical SCALE",
            &scale_text,
            ring,
            None,
        );
        if turned.detents != 0 {
            let c = &mut s.channels[selected];
            c.scale = step_along(&volt_steps(), c.scale, -turned.detents);
        }
        let position = s.channels[selected].position * s.channels[selected].scale;
        let position_text = reading(Some(position), "V");
        let turned = l.knob(
            ui,
            700.0,
            88.0,
            "POSITION",
            "Vertical POSITION",
            &position_text,
            ring,
            Some("back to 0"),
        );
        let c = &mut s.channels[selected];
        if turned.detents != 0 {
            c.position = by_detents(c.position, turned.detents, MAX_POSITION);
        }
        if turned.pushed {
            c.position = 0.0;
        }

        // Horizontal.
        l.title(ui, 790.0, 34.0, "HORIZONTAL");
        let time_text = format!("{}/div", engineering(s.time, "s"));
        let turned = l.knob(
            ui,
            796.0,
            52.0,
            "SCALE",
            "Horizontal SCALE",
            &time_text,
            colors.line,
            None,
        );
        if turned.detents != 0 {
            s.time = step_along(&time_steps(), s.time, -turned.detents);
            let limit = MAX_DELAY_DIVISIONS * s.time;
            s.delay = s.delay.clamp(-limit, limit);
        }
        let delay_text = reading(Some(s.delay), "s");
        let turned = l.knob(
            ui,
            796.0,
            168.0,
            "POSITION",
            "Horizontal POSITION",
            &delay_text,
            colors.line,
            Some("trigger back to the centre"),
        );
        if turned.detents != 0 {
            // Clockwise moves the trigger point right: the screen's centre comes earlier.
            let divisions = by_detents(-s.delay / s.time, turned.detents, MAX_DELAY_DIVISIONS);
            s.delay = -divisions * s.time;
        }
        if turned.pushed {
            s.delay = 0.0;
        }

        // Trigger.
        l.title(ui, 884.0, 34.0, "TRIGGER");
        let source = s.source.min(n - 1);
        let level_text = reading(Some(s.level), "V");
        let turned = l.knob(
            ui,
            890.0,
            52.0,
            "LEVEL",
            "Trigger LEVEL",
            &level_text,
            channel_color(&colors, source),
            Some("50 %"),
        );
        if turned.detents != 0 {
            let scale = s.channels[source].scale;
            let divisions = by_detents(s.level / scale, turned.detents, f64::INFINITY);
            s.level = divisions * scale;
        }
        if turned.pushed {
            requests.push(ScopeRequest::Level);
        }
        let look = if menu == Menu::Trigger {
            Look::lit(&colors, colors.touch)
        } else {
            Look::plain(&colors)
        };
        if l.key(
            ui,
            l.at(884.0, 168.0, 104.0, 28.0),
            "Trigger MENU",
            None,
            "MENU",
            look,
        )
        .clicked()
        {
            menu = if menu == Menu::Trigger {
                Menu::None
            } else {
                Menu::Trigger
            };
        }
        let mode = match s.mode {
            TriggerMode::Auto => "Auto",
            TriggerMode::Normal => "Normal",
            TriggerMode::Single => "Single",
        };
        if l.key(
            ui,
            l.at(884.0, 202.0, 104.0, 36.0),
            "MODE",
            Some("MODE"),
            mode,
            Look::plain(&colors),
        )
        .on_hover_text("Auto, Normal or Single: how the scope waits for its trigger")
        .clicked()
        {
            s.mode = match s.mode {
                TriggerMode::Auto => TriggerMode::Normal,
                TriggerMode::Normal => TriggerMode::Single,
                TriggerMode::Single => TriggerMode::Auto,
            };
            // Single from here waits for a trigger from now on, as SINGLE does.
            if s.mode == TriggerMode::Single {
                requests.push(ScopeRequest::Single);
            }
        }
        if l.key(
            ui,
            l.at(884.0, 244.0, 104.0, 28.0),
            "FORCE",
            None,
            "FORCE",
            Look::plain(&colors),
        )
        .on_hover_text("One sweep now, without a trigger")
        .clicked()
        {
            requests.push(ScopeRequest::Force);
        }

        let state = self.scopes.entry(id).or_default();
        state.menu = menu;
        state.pick = pick;
        state.dragging = dragging;
        if let Some(pop) = pop {
            state.popped = pop;
        }
        state.requests.extend(requests);
        if run_stop {
            self.scope_run_stop(id);
        }
        if s != settings {
            self.set_scope(id, &s);
        }
    }

    /// The status bar over the screen, `across` wide.
    fn draw_status(&self, ui: &Ui, l: &Layout, across: f32, screen: &Screen, s: &Settings) {
        let colors = theme::screen(ui.ctx());
        let bar = l.at(8.0, 30.0, across, 20.0);
        let painter = ui.painter();
        painter.rect_filled(bar, 3.0 * l.k, colors.sheet);
        let mut x = bar.left() + 6.0 * l.k;
        for (text, color) in status_pieces(&colors, screen, s) {
            let galley = painter.layout_no_wrap(text, l.mono(12.0), color);
            let width = galley.size().x;
            painter.galley(
                Pos2::new(x, bar.center().y - 0.5 * galley.size().y),
                galley,
                color,
            );
            x += width + 12.0 * l.k;
        }
    }

    /// The soft keys beside the screen: the keys of `menu`, with its name over them.
    fn soft_keys(
        &mut self,
        ui: &mut Ui,
        l: &Layout,
        s: &mut Settings,
        menu: &mut Menu,
        pick: &mut (usize, usize),
    ) {
        let colors = theme::of(ui.ctx());
        let n = s.channels.len();
        let cycle = |k: usize| (k + 1) % n;
        let title = match *menu {
            Menu::None => String::new(),
            Menu::Channel(c) => format!("CH {}", letter(c)),
            Menu::Trigger => "TRIGGER".into(),
            Menu::Measure => "MEASURE".into(),
            Menu::Cursor => "CURSOR".into(),
        };
        l.title(ui, 396.0, 34.0, &title);
        let mut keys: Vec<(String, String, String)> = Vec::new();
        match *menu {
            Menu::None => {}
            Menu::Channel(c) => {
                let ch = &s.channels[c];
                let coupling = match ch.coupling {
                    Coupling::Dc => "DC",
                    Coupling::Ac => "AC",
                    Coupling::Gnd => "GND",
                };
                keys.push(("coupling".into(), "Coupling".into(), coupling.into()));
                let invert = if ch.invert { "On" } else { "Off" };
                keys.push(("invert".into(), "Invert".into(), invert.into()));
            }
            Menu::Trigger => {
                keys.push((
                    "source".into(),
                    "Source".into(),
                    letter(s.source).to_string(),
                ));
                let slope = match s.slope {
                    Slope::Rising => "Rising",
                    Slope::Falling => "Falling",
                };
                keys.push(("slope".into(), "Slope".into(), slope.into()));
            }
            Menu::Measure => {
                keys.push(("source".into(), "Source".into(), letter(pick.1).to_string()));
                let kind = MeasureKind::ALL[pick.0 % MeasureKind::ALL.len()];
                keys.push(("type".into(), "Type".into(), kind.label().into()));
                keys.push(("add".into(), String::new(), "Add".into()));
                keys.push(("clear".into(), String::new(), "Clear".into()));
            }
            Menu::Cursor => {
                let mode = match s.cursor {
                    CursorMode::Off => "Off",
                    CursorMode::Time => "Time",
                    CursorMode::Voltage => "Voltage",
                };
                keys.push(("mode".into(), "Mode".into(), mode.into()));
                keys.push((
                    "source".into(),
                    "Source".into(),
                    letter(s.cursor_source).to_string(),
                ));
            }
        }
        let height = (DIVISION * 8.0 - 4.0 * 6.0) / 5.0;
        for (slot, (what, top, value)) in keys.iter().enumerate() {
            let r = l.at(396.0, 52.0 + slot as f32 * (height + 6.0), 100.0, height);
            let label = if top.is_empty() {
                value.clone()
            } else {
                format!("{top}: {value}")
            };
            let top = (!top.is_empty()).then_some(top.as_str());
            if !l
                .key(ui, r, &label, top, value, Look::plain(&colors))
                .clicked()
            {
                continue;
            }
            match (*menu, what.as_str()) {
                (Menu::Channel(c), "coupling") => {
                    let ch = &mut s.channels[c];
                    ch.coupling = match ch.coupling {
                        Coupling::Dc => Coupling::Ac,
                        Coupling::Ac => Coupling::Gnd,
                        Coupling::Gnd => Coupling::Dc,
                    };
                }
                (Menu::Channel(c), "invert") => s.channels[c].invert = !s.channels[c].invert,
                (Menu::Trigger, "source") => s.source = cycle(s.source),
                (Menu::Trigger, "slope") => {
                    s.slope = match s.slope {
                        Slope::Rising => Slope::Falling,
                        Slope::Falling => Slope::Rising,
                    };
                }
                (Menu::Measure, "source") => pick.1 = cycle(pick.1),
                (Menu::Measure, "type") => pick.0 = (pick.0 + 1) % MeasureKind::ALL.len(),
                (Menu::Measure, "add") => {
                    let item = (MeasureKind::ALL[pick.0 % MeasureKind::ALL.len()], pick.1);
                    if !s.measures.contains(&item) {
                        // Full: the oldest makes room, as on a bench scope.
                        if s.measures.len() >= MAX_MEASURES {
                            s.measures.remove(0);
                        }
                        s.measures.push(item);
                    }
                }
                (Menu::Measure, "clear") => s.measures.clear(),
                (Menu::Cursor, "mode") => {
                    s.cursor = match s.cursor {
                        CursorMode::Off => CursorMode::Time,
                        CursorMode::Time => CursorMode::Voltage,
                        CursorMode::Voltage => CursorMode::Off,
                    };
                    // Each mode's cursors start 2 divisions either side of the middle.
                    s.cursors = match s.cursor {
                        CursorMode::Off => [0.0, 0.0],
                        CursorMode::Time => [-2.0 * s.time, 2.0 * s.time],
                        CursorMode::Voltage => {
                            let c = &s.channels[s.cursor_source];
                            let middle = -c.position * c.scale;
                            [middle - 2.0 * c.scale, middle + 2.0 * c.scale]
                        }
                    };
                }
                (Menu::Cursor, "source") => s.cursor_source = cycle(s.cursor_source),
                _ => {}
            }
        }
    }
}

/// Where on the screen `rect` the time `t` of `screen`'s sweep is.
fn x_of(rect: Rect, screen: &Screen, t: f64) -> Option<f32> {
    let sweep = screen.sweep?;
    let span = sweep.end - sweep.start;
    (span > 0.0).then(|| rect.left() + ((t - sweep.start) / span) as f32 * rect.width())
}

/// Where the value `v` of channel `c` is on the screen `rect`.
fn y_of(rect: Rect, s: &Settings, c: usize, v: f64) -> f32 {
    let ch = &s.channels[c];
    let div = rect.height() / DIVISIONS_DOWN as f32;
    rect.center().y - ((v / ch.scale + ch.position) as f32) * div
}

/// Where cursor `i` is on the screen: an x for time cursors, a y for voltage ones.
fn cursor_place(rect: Rect, s: &Settings, i: usize) -> f32 {
    let div = rect.width() / DIVISIONS_ACROSS as f32;
    match s.cursor {
        CursorMode::Voltage => y_of(rect, s, s.cursor_source, s.cursors[i]),
        _ => rect.center().x + (s.cursors[i] / s.time) as f32 * div,
    }
}

/// The cursor within `reach` of `p`, the nearer of the two.
fn nearest_cursor(rect: Rect, s: &Settings, p: Pos2, reach: f32) -> Option<usize> {
    let along = |i: usize| {
        let at = cursor_place(rect, s, i);
        match s.cursor {
            CursorMode::Voltage => (p.y - at).abs(),
            _ => (p.x - at).abs(),
        }
    };
    let (a, b) = (along(0), along(1));
    let (i, d) = if a <= b { (0, a) } else { (1, b) };
    (d <= reach).then_some(i)
}

/// The cursor value at `p`: seconds from the screen's centre, or volts of the source.
fn cursor_at(rect: Rect, s: &Settings, p: Pos2) -> f64 {
    match s.cursor {
        CursorMode::Voltage => {
            let ch = &s.channels[s.cursor_source];
            let divisions =
                f64::from(rect.center().y - p.y) * DIVISIONS_DOWN / f64::from(rect.height());
            (divisions - ch.position) * ch.scale
        }
        _ => {
            let divisions = f64::from(p.x - rect.center().x) * DIVISIONS_ACROSS;
            divisions / f64::from(rect.width()) * s.time
        }
    }
}

/// The screen: its graticule, the traces, each channel's 0 V mark, the trigger's marks,
/// the cursors with their readouts, and why it is dark or what it notes.
fn draw_screen(ui: &Ui, l: &Layout, rect: Rect, screen: &Screen, s: &Settings) {
    let colors = theme::screen(ui.ctx());
    let k = l.k;
    let painter = ui.painter().with_clip_rect(rect.expand(1.0));
    painter.rect_filled(rect, 2.0 * k, colors.sheet);
    // (A division is wider than it is high on a wide screen.)
    let div = rect.width() / DIVISIONS_ACROSS as f32;
    let down = rect.height() / DIVISIONS_DOWN as f32;
    let grid = Stroke::new(1.0, colors.grid);
    for i in 0..=DIVISIONS_ACROSS as usize {
        let x = rect.left() + i as f32 * div;
        painter.add(Shape::dashed_line(
            &[Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
            grid,
            2.0 * k,
            3.0 * k,
        ));
    }
    for j in 0..=DIVISIONS_DOWN as usize {
        let y = rect.top() + j as f32 * down;
        painter.add(Shape::dashed_line(
            &[Pos2::new(rect.left(), y), Pos2::new(rect.right(), y)],
            grid,
            2.0 * k,
            3.0 * k,
        ));
    }
    // Finer ticks on the centre lines, five a division.
    let tick = Stroke::new(1.0, colors.weak.gamma_multiply(0.6));
    let c = rect.center();
    for i in 0..=(DIVISIONS_ACROSS as usize * 5) {
        let x = rect.left() + i as f32 * div / 5.0;
        painter.line_segment(
            [Pos2::new(x, c.y - 3.0 * k), Pos2::new(x, c.y + 3.0 * k)],
            tick,
        );
    }
    for j in 0..=(DIVISIONS_DOWN as usize * 5) {
        let y = rect.top() + j as f32 * down / 5.0;
        painter.line_segment(
            [Pos2::new(c.x - 3.0 * k, y), Pos2::new(c.x + 3.0 * k, y)],
            tick,
        );
    }
    painter.rect_stroke(
        rect,
        2.0 * k,
        Stroke::new(1.0, colors.line),
        StrokeKind::Inside,
    );
    if let Some(why) = &screen.dark {
        let galley = painter.layout(why.clone(), l.font(13.0), colors.weak, rect.width() * 0.8);
        let at = Align2::CENTER_CENTER.anchor_size(rect.center(), galley.size());
        painter.galley(at.min, galley, colors.weak);
        return;
    }
    // The traces, B under A.
    for (c, trace) in screen.traces.iter().enumerate().rev() {
        if trace.len() < 2 {
            continue;
        }
        let points: Vec<Pos2> = trace
            .iter()
            .filter_map(|&(t, v)| Some(Pos2::new(x_of(rect, screen, t)?, y_of(rect, s, c, v))))
            .collect();
        painter.add(Shape::line(
            points,
            Stroke::new(1.5 * k, channel_color(&colors, c)),
        ));
    }
    // Each channel's 0 V line: its letter at the left.
    for (c, ch) in s.channels.iter().enumerate() {
        if !ch.on {
            continue;
        }
        let y = y_of(rect, s, c, 0.0).clamp(rect.top() + 6.0 * k, rect.bottom() - 6.0 * k);
        let x = rect.left();
        painter.add(Shape::convex_polygon(
            vec![
                Pos2::new(x, y - 6.0 * k),
                Pos2::new(x + 12.0 * k, y - 6.0 * k),
                Pos2::new(x + 17.0 * k, y),
                Pos2::new(x + 12.0 * k, y + 6.0 * k),
                Pos2::new(x, y + 6.0 * k),
            ],
            channel_color(&colors, c),
            Stroke::NONE,
        ));
        painter.text(
            Pos2::new(x + 6.0 * k, y),
            Align2::CENTER_CENTER,
            letter(c).to_string(),
            FontId::new(10.0 * k, theme::bold()),
            theme::on_mark(&colors, channel_color(&colors, c)),
        );
    }
    // The trigger point at the top (the centre, moved by the delay) and its level at
    // the right.
    let source = s.source.min(s.channels.len() - 1);
    let tx = (c.x - (s.delay / s.time) as f32 * div).clamp(rect.left(), rect.right());
    painter.add(Shape::convex_polygon(
        vec![
            Pos2::new(tx - 6.0 * k, rect.top()),
            Pos2::new(tx + 6.0 * k, rect.top()),
            Pos2::new(tx, rect.top() + 8.0 * k),
        ],
        colors.touch,
        Stroke::NONE,
    ));
    let ly = y_of(rect, s, source, s.level).clamp(rect.top() + 6.0 * k, rect.bottom() - 6.0 * k);
    painter.add(Shape::convex_polygon(
        vec![
            Pos2::new(rect.right(), ly - 6.0 * k),
            Pos2::new(rect.right(), ly + 6.0 * k),
            Pos2::new(rect.right() - 9.0 * k, ly),
        ],
        channel_color(&colors, source),
        Stroke::NONE,
    ));
    // The cursors.
    if s.cursor != CursorMode::Off {
        let stroke = Stroke::new(1.0, colors.touch);
        for i in 0..2 {
            let at = cursor_place(rect, s, i);
            let line = match s.cursor {
                CursorMode::Voltage => [Pos2::new(rect.left(), at), Pos2::new(rect.right(), at)],
                _ => [Pos2::new(at, rect.top()), Pos2::new(at, rect.bottom())],
            };
            painter.add(Shape::dashed_line(&line, stroke, 5.0 * k, 4.0 * k));
        }
        let text: Vec<String> = cursor_readout(s)
            .into_iter()
            .map(|(name, value)| {
                let unit = match name {
                    "1/ΔT" => "Hz",
                    "ΔT" => "s",
                    _ => "V",
                };
                format!("{name} {}", reading(Some(value), unit))
            })
            .collect();
        painter.text(
            rect.left_top() + Vec2::new(22.0, 6.0) * k,
            Align2::LEFT_TOP,
            text.join("   "),
            l.mono(12.0),
            colors.touch,
        );
    }
    if let Some(note) = &screen.note {
        let galley = painter.layout(
            note.clone(),
            l.font(11.0),
            colors.warn,
            rect.width() - 30.0 * k,
        );
        let at = rect.left_bottom() + Vec2::new(22.0 * k, -6.0 * k - galley.size().y);
        painter.galley(at, galley, colors.warn);
    }
    if screen.state == Some(ScreenState::Wait) && screen.sweep.is_none() {
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            "Waiting for a trigger",
            l.font(13.0),
            colors.warn,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_channel_button_turns_on_selects_and_turns_off() {
        let mut s = Settings::new(4);
        // A is on and selected, its menu not shown: its menu shows.
        assert!(press_channel(&mut s, 0, false));
        assert!(s.channels[0].on);
        assert_eq!(s.selected, 0);
        // B is off: on and selected, its menu shown.
        assert!(press_channel(&mut s, 1, false));
        assert!(s.channels[1].on);
        assert_eq!(s.selected, 1);
        // A is on, not selected: selected (whatever menu shows).
        assert!(press_channel(&mut s, 0, true));
        assert_eq!(s.selected, 0);
        assert!(s.channels[0].on);
        // A selected with its menu shown: off, and B (on) is selected.
        assert!(!press_channel(&mut s, 0, true));
        assert!(!s.channels[0].on);
        assert_eq!(s.selected, 1);
        // The last channel on goes off too; the selection stays on it.
        assert!(!press_channel(&mut s, 1, true));
        assert!(s.channels.iter().all(|c| !c.on));
        assert_eq!(s.selected, 1);
    }

    #[test]
    fn measurements_and_channel_boxes_read_as_a_scope_writes_them() {
        assert_eq!(
            measure_text(MeasureKind::Frequency, 0, Some(1000.0)),
            "Freq(A) 1.000 kHz"
        );
        assert_eq!(
            measure_text(MeasureKind::Duty, 0, Some(0.25)),
            "Duty(A) 25.0 %"
        );
        assert_eq!(measure_text(MeasureKind::Duty, 1, None), "Duty(B) – –");
        assert_eq!(
            measure_text(MeasureKind::Period, 2, Some(1e-3)),
            "Period(C) 1.000 ms"
        );
        assert_eq!(
            measure_text(MeasureKind::PeakToPeak, 3, Some(5.0)),
            "Vpp(D) 5.000 V"
        );
        let mut s = Settings::new(2);
        assert_eq!(channel_text(&s, 0), "A 1 V DC");
        assert_eq!(channel_text(&s, 1), "B off");
        s.channels[1].on = true;
        s.channels[1].scale = 0.5;
        s.channels[1].coupling = Coupling::Ac;
        s.channels[1].invert = true;
        assert_eq!(channel_text(&s, 1), "B 500 mV AC inv");
    }

    #[test]
    fn every_channel_boxes_text_fits_it_and_the_boxes_fit_the_screen() {
        let mut texts = Vec::new();
        let mut s = Settings::new(4);
        for scale in crate::run::scope::volt_steps() {
            for coupling in [Coupling::Dc, Coupling::Ac, Coupling::Gnd] {
                for invert in [false, true] {
                    for c in &mut s.channels {
                        (c.on, c.scale, c.coupling, c.invert) = (true, scale, coupling, invert);
                    }
                    texts.push((0..4).map(|k| channel_text(&s, k)).collect::<Vec<_>>());
                }
            }
        }
        // One long among three that are off, too.
        let off = |k: usize| channel_text(&Settings::new(4), k);
        s.channels[1].scale = 0.5;
        texts.push(vec![off(1), channel_text(&s, 1), off(2), off(3)]);
        let checked = std::rc::Rc::new(std::cell::Cell::new(0));
        let count = checked.clone();
        let mut h = egui_kittest::Harness::new_ui(move |ui| {
            let measure = |text: &str, size: f32| {
                let font = FontId::monospace(size);
                let galley = ui
                    .painter()
                    .layout_no_wrap(text.into(), font, theme::SIMF.text);
                galley.size().x
            };
            for row in &texts {
                let (widths, size) = tags(row, SCREEN, measure);
                for (text, width) in row.iter().zip(&widths) {
                    let text_width = measure(text, size);
                    assert!(
                        text_width + 4.0 <= *width,
                        "{text}: {text_width} in {width}"
                    );
                }
                let whole = widths.iter().sum::<f32>() + 4.0 * 3.0;
                assert!(whole <= DIVISION * 10.0 + 0.5, "{row:?}: {whole}");
                assert!(size >= 8.0, "{row:?}: letters of {size}");
            }
            // The usual ones as they were.
            let usual = ["A 1 V DC".to_string(), "B off".to_string()];
            assert_eq!(tags(&usual, SCREEN, measure), (vec![TAG, TAG], 11.0));
            count.set(count.get() + 1);
        });
        theme::apply(&h.ctx);
        let before = checked.get();
        h.run();
        assert!(checked.get() > before, "measured in the window's fonts");
    }

    #[test]
    fn detents_move_by_fiftieths_of_a_division_within_the_limit() {
        assert_eq!(by_detents(0.0, 25, 4.0), 0.5);
        assert_eq!(by_detents(-2.5, -1, 4.0), -2.52);
        assert_eq!(by_detents(3.99, 5, 4.0), 4.0);
        assert_eq!(by_detents(-3.99, -5, 4.0), -4.0);
        // Off the grid: back on it.
        assert_eq!(by_detents(0.013, 0, 4.0), 0.02);
    }

    #[test]
    fn the_panel_scales_to_its_room_within_its_limits() {
        assert_eq!(panel_scale(PANEL), 1.0);
        assert_eq!(panel_scale(PANEL * 0.8), 0.8);
        assert!((panel_scale(Vec2::new(PANEL.x, PANEL.y * 0.7)) - 0.7).abs() < 1e-6);
        assert_eq!(panel_scale(PANEL * 0.3), MIN_SCALE);
        assert_eq!(panel_scale(PANEL * 3.0), MAX_SCALE);
        // The width left goes to the screen, up to twice its own.
        assert_eq!(wider(PANEL, 1.0), 0.0);
        assert_eq!(wider(PANEL * 0.3, MIN_SCALE), 0.0);
        assert_eq!(wider(Vec2::new(1000.0, 208.0), 0.8), 250.0);
        assert_eq!(wider(Vec2::new(4000.0, 416.0), 1.0), 380.0);
    }

    #[test]
    fn cursor_places_and_values_agree() {
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(380.0, 304.0));
        let mut s = Settings::new(2);
        s.cursor = CursorMode::Time;
        s.cursors = [-2e-3, 1e-3];
        let x = cursor_place(rect, &s, 1);
        assert_eq!(x, 190.0 + 38.0);
        assert!((cursor_at(rect, &s, Pos2::new(x, 0.0)) - 1e-3).abs() < 1e-12);
        assert_eq!(
            nearest_cursor(rect, &s, Pos2::new(x + 3.0, 50.0), 10.0),
            Some(1)
        );
        assert_eq!(nearest_cursor(rect, &s, Pos2::new(190.0, 50.0), 10.0), None);
        s.cursor = CursorMode::Voltage;
        s.cursor_source = 1;
        s.channels[1].scale = 2.0;
        s.channels[1].position = -1.0;
        s.cursors = [2.0, 0.0];
        // 2 V on 2 V/div, its 0 V a division down: at the middle.
        assert_eq!(cursor_place(rect, &s, 0), 152.0);
        assert!((cursor_at(rect, &s, Pos2::new(0.0, 152.0)) - 2.0).abs() < 1e-12);
    }
}
