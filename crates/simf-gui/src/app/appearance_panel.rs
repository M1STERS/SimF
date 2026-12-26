//! The Appearance panel: the themes, and the colours of one of the user's own. It is
//! drawn in the colours of the theme of SimF's that the worn one started from, which can
//! always be read: a theme that cannot is repaired here.

use std::path::PathBuf;

use eframe::egui::{
    self, Align2, Color32, CornerRadius, Pos2, Rect, Response, RichText, Role, Sense, Shape,
    Stroke, StrokeKind, Ui, Vec2, WidgetInfo,
};

use super::SimfApp;
use crate::appearance::Appearance;
use crate::dialog::{Buttons, Pressed};
use crate::icons::{self, Icon};
use crate::settings::{Grid, SIZES};
use crate::theme::{self, Fault, Hsv, MAIN, Palette, ROLES};

/// The panel's width at first.
const WIDTH: f32 = 330.0;
/// The widest it can be dragged.
const WIDEST: f32 = 520.0;
/// The gap between the cards of two themes.
const GAP: f32 = 8.0;
/// A theme's picture.
const PICTURE: f32 = 64.0;

/// The panel's state that is not the look itself.
#[derive(Debug, Default)]
pub(super) struct AppearancePanel {
    open: bool,
    /// Whether every colour is listed, not only the main ones.
    all: bool,
    /// The colour being picked, as the picker shows it (a grey has no hue of its own: the
    /// picker keeps the one it had).
    picking: Option<(&'static str, Hsv)>,
    /// What is being typed in a colour's field.
    typing: Option<(&'static str, String)>,
    /// The name being typed, and the theme it is for.
    naming: Option<(String, String)>,
    /// The theme that Delete asks about.
    deleting: Option<String>,
    /// The colours hard to read, when last looked at.
    faults: Vec<Fault>,
}

impl SimfApp {
    /// Keeps the window's look in `look` from now on.
    pub fn use_appearance(&mut self, look: Appearance) {
        self.look = look;
    }

    /// The window's look.
    pub fn appearance(&self) -> &Appearance {
        &self.look
    }

    pub fn appearance_mut(&mut self) -> &mut Appearance {
        &mut self.look
    }

    /// Whether the Appearance panel is open.
    pub fn appearance_open(&self) -> bool {
        self.look_panel.open
    }

    /// Opens or closes the Appearance panel.
    pub fn show_appearance(&mut self, open: bool) {
        self.look_panel = AppearancePanel {
            open,
            ..AppearancePanel::default()
        };
    }

    /// View › Theme.
    pub(super) fn theme_menu(&mut self, ui: &mut Ui) {
        let current = self.look.current().to_string();
        let shipped = theme::BUILT_IN.len();
        for (k, (id, name)) in self.look.themes().into_iter().enumerate() {
            if k == shipped {
                ui.separator();
            }
            if ui.radio(id == current, name).clicked() {
                self.look.choose(&id);
            }
        }
        ui.separator();
        let mut follow = self.look.follows_system();
        if ui.checkbox(&mut follow, "Same as the system").changed() {
            self.look.follow_system(follow);
        }
    }

    /// The panel, at the window's right, while it is open.
    pub(super) fn appearance_panel(&mut self, ui: &mut Ui) {
        if !self.look_panel.open {
            return;
        }
        let ctx = ui.ctx().clone();
        let safe = self.look.base().palette;
        let mut close = false;
        let mut export = false;
        let mut import = false;
        let size = self
            .look
            .panel_size("appearance", WIDTH, super::beside(&ctx));
        let shown = theme::in_colors(&ctx, safe, || {
            egui::Panel::right("appearance")
                .resizable(true)
                .default_size(size)
                .size_range(280.0..=WIDEST)
                .frame(
                    egui::Frame::new()
                        .fill(safe.chrome)
                        .inner_margin(egui::Margin::symmetric(12, 8)),
                )
                .show(ui, |ui| {
                    ui.set_style(theme::style(&safe));
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Appearance").font(theme::bold_font(17.0)));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            close = icons::small(ui, Icon::Close, "Close Appearance").clicked();
                        });
                    });
                    ui.add_space(4.0);
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            // (Clear of the scroll bar.)
                            ui.set_max_width(ui.available_width() - 10.0);
                            self.look_panel.themes(ui, &mut self.look);
                            self.look_panel
                                .own_theme(ui, &mut self.look, &mut export, &mut import);
                            interface(ui, &mut self.look);
                        });
                })
                .response
                .rect
        });
        self.look.panel_drawn(ui, "appearance", shown.width());
        if close {
            self.show_appearance(false);
        }
        if export {
            self.export_dialog();
        }
        if import {
            self.import_dialog();
        }
    }

    fn export_dialog(&mut self) {
        let name = self
            .look
            .current_own()
            .map_or(self.look.base().name, |t| t.name.as_str());
        // (A theme may be called anything; a file may not.)
        let name = name.replace(|c: char| "\\/:*?\"<>|".contains(c), " ");
        let chosen = rfd::FileDialog::new()
            .set_title("Export the theme")
            .add_filter("SimF theme", &["toml"])
            .set_file_name(format!("{}.toml", name.trim()))
            .save_file();
        if let Some(path) = chosen {
            self.look.export(&path);
        }
    }

    fn import_dialog(&mut self) {
        let chosen: Option<PathBuf> = rfd::FileDialog::new()
            .set_title("Import a theme")
            .add_filter("SimF theme", &["toml"])
            .pick_file();
        if let Some(path) = chosen {
            self.look.import(&path);
        }
    }
}

fn title(ui: &mut Ui, text: &str) {
    ui.add_space(14.0);
    ui.label(RichText::new(text).font(theme::bold_font(14.5)));
    ui.add_space(2.0);
}

fn weak(ui: &mut Ui, text: &str) {
    let colors = theme::of(ui.ctx());
    ui.add(egui::Label::new(RichText::new(text).color(colors.weak)).wrap());
}

/// The interface's size, the grid, the instruments' screens.
fn interface(ui: &mut Ui, look: &mut Appearance) {
    title(ui, "Interface size");
    let size = look.settings().size;
    ui.horizontal(|ui| {
        let step = |by: f32| ((size * 10.0).round() + by) / 10.0;
        let smaller = egui::Button::new("Smaller").shortcut_text("Ctrl+-");
        if ui.add_enabled(size > *SIZES.start(), smaller).clicked() {
            look.set_size(step(-1.0));
        }
        ui.label(format!("{:.0} %", size * 100.0));
        let larger = egui::Button::new("Larger").shortcut_text("Ctrl++");
        if ui.add_enabled(size < *SIZES.end(), larger).clicked() {
            look.set_size(step(1.0));
        }
    });
    if size != 1.0 && ui.button("Back to 100 %").clicked() {
        look.set_size(1.0);
    }

    title(ui, "Grid of the sheet");
    ui.horizontal(|ui| {
        for (grid, name) in [
            (Grid::Dots, "Dots"),
            (Grid::Lines, "Lines"),
            (Grid::None, "No grid"),
        ] {
            if ui.radio(look.settings().grid == grid, name).clicked() {
                look.set_grid(grid);
            }
        }
    });

    title(ui, "Screens of the instruments");
    let as_theme = look.settings().screens_as_theme;
    if ui.radio(!as_theme, "Always dark, as on a bench").clicked() {
        look.set_screens_as_theme(false);
    }
    if ui.radio(as_theme, "As the theme").clicked() {
        look.set_screens_as_theme(true);
    }
    ui.add_space(12.0);
}

impl AppearancePanel {
    /// Every theme, each with its picture.
    fn themes(&mut self, ui: &mut Ui, look: &mut Appearance) {
        let mut follow = look.follows_system();
        if ui.checkbox(&mut follow, "Same as the system").changed() {
            look.follow_system(follow);
        }
        if follow {
            weak(
                ui,
                "SimF turns light or dark with your system. The theme you choose here is for \
                 how the system is now.",
            );
        }
        if look.is_for_session() {
            weak(
                ui,
                "SimF was started with this theme (--theme). Choose one to keep it.",
            );
        }
        ui.add_space(6.0);
        let current = look.current().to_string();
        let themes = look.themes();
        let width = ((ui.available_width() - GAP) / 2.0).floor();
        let mut chosen = None;
        for pair in themes.chunks(2) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = GAP;
                for (id, name) in pair {
                    let Some(palette) = look.palette_of(id) else {
                        continue;
                    };
                    if card(ui, width, name, &palette, *id == current).clicked() {
                        chosen = Some(id.clone());
                    }
                }
            });
        }
        if let Some(id) = chosen {
            look.choose(&id);
            self.forget();
        }
        for why in look.unread() {
            let colors = theme::of(ui.ctx());
            ui.add(egui::Label::new(RichText::new(why).color(colors.warn)).wrap());
        }
    }

    /// Forgets what was being typed and asked about another theme.
    fn forget(&mut self) {
        self.picking = None;
        self.typing = None;
        self.naming = None;
        self.deleting = None;
    }

    /// What can be done with the theme worn; its colours, if it is the user's.
    fn own_theme(
        &mut self,
        ui: &mut Ui,
        look: &mut Appearance,
        export: &mut bool,
        import: &mut bool,
    ) {
        let colors = theme::of(ui.ctx());
        ui.add_space(6.0);
        let Some(own) = look.current_own() else {
            weak(
                ui,
                &format!(
                    "{}: {}. SimF's own themes never change: Customize makes a copy that is \
                     yours to change.",
                    look.base().name,
                    look.base().about.to_lowercase()
                ),
            );
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                if ui.add(theme::main_button(&colors, "Customize")).clicked() {
                    look.copy();
                    self.forget();
                }
                *import = ui.button("Import…").clicked();
                *export = ui.button("Export…").clicked();
            });
            return;
        };
        let (name, base) = (own.name.clone(), own.base().name);
        ui.horizontal(|ui| {
            let label = ui.label("Name");
            let id = look.current().to_string();
            let mut text = match &self.naming {
                Some((of, text)) if *of == id => text.clone(),
                _ => name.clone(),
            };
            let field = ui
                .add(egui::TextEdit::singleline(&mut text).desired_width(f32::INFINITY))
                .labelled_by(label.id);
            if field.lost_focus() {
                if !ui.input(|i| i.key_pressed(egui::Key::Escape)) && text != name {
                    look.rename(&text);
                }
                self.naming = None;
            } else if field.changed() {
                self.naming = Some((id, text));
            }
        });
        weak(ui, &format!("Started from {base}."));
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(look.can_undo(), egui::Button::new("Undo change"))
                .clicked()
            {
                look.undo();
                self.typing = None;
            }
            if ui
                .add_enabled(look.can_redo(), egui::Button::new("Redo change"))
                .clicked()
            {
                look.redo();
                self.typing = None;
            }
            let any = look.current_own().is_some_and(|t| t.colors().count() > 0);
            if ui
                .add_enabled(any, egui::Button::new("Reset colours"))
                .clicked()
            {
                look.reset_colors();
                self.typing = None;
            }
            if ui.button("Duplicate").clicked() {
                look.copy();
                self.forget();
            }
            *import = ui.button("Import…").clicked();
            *export = ui.button("Export…").clicked();
            if ui.button("Delete theme…").clicked() {
                self.deleting = Some(look.current().to_string());
            }
        });
        if self.deleting.as_deref() == Some(look.current()) {
            ui.add_space(4.0);
            ui.label(format!(
                "Delete \u{201c}{name}\u{201d}? It cannot be brought back."
            ));
            // In the panel, not in a dialog of its own: Enter stays the panel's.
            let buttons = Buttons::new("Delete the theme").cancel("Keep it");
            match buttons.without_enter().show(ui) {
                Some(Pressed::Main) => {
                    look.delete();
                    self.forget();
                }
                Some(_) => self.deleting = None,
                None => {}
            }
        }
        // (The theme may be another by now.)
        if look.current_own().is_none() {
            return;
        }
        title(ui, "Main colours");
        weak(ui, "The other colours follow from these.");
        for key in MAIN {
            self.color(ui, look, key);
        }
        self.hard_to_read(ui, look);
        ui.add_space(8.0);
        let others = ROLES.len() - MAIN.len();
        if icons::section(ui, "All the other colours", Some(others), self.all) {
            self.all = !self.all;
        }
        if self.all {
            weak(
                ui,
                "One you set here follows no more, until its arrow is pressed.",
            );
            for role in ROLES.iter().filter(|r| !MAIN.contains(&r.key)) {
                self.color(ui, look, role.key);
            }
        }
    }

    /// The colours hard to read, with Fix.
    fn hard_to_read(&mut self, ui: &mut Ui, look: &mut Appearance) {
        let colors = theme::of(ui.ctx());
        // Not while something is dragged: a line more or less would move the picker from
        // under the pointer.
        if !ui.input(|i| i.pointer.any_down()) {
            self.faults = look.faults();
        }
        if self.faults.is_empty() {
            return;
        }
        title(ui, "Hard to read");
        let mut fix = None;
        for fault in &self.faults {
            ui.add(egui::Label::new(RichText::new(fault.text()).color(colors.warn)).wrap());
            let title = title_of(fault.key);
            let button = ui.button("Fix");
            button.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("Fix {title}")));
            if button.clicked() {
                fix = Some(fault.key);
            }
        }
        let all = self.faults.len() > 1 && ui.button("Fix all").clicked();
        weak(
            ui,
            "Fix makes a colour lighter or darker, no more. You may leave it as it is.",
        );
        if all {
            look.fix_all();
        } else if let Some(key) = fix {
            look.fix(key);
        } else {
            return;
        }
        self.typing = None;
    }

    /// The row of the colour `key`: its swatch, which opens the picker, its name, its
    /// number, and the way back to what it follows from.
    fn color(&mut self, ui: &mut Ui, look: &mut Appearance, key: &'static str) {
        let Some(own) = look.current_own() else {
            return;
        };
        let set = own.is_set(key);
        let role = theme::role(key).expect("a colour of a palette");
        let Some(palette) = look.palette_of(look.current()) else {
            return;
        };
        let color = (role.get)(&palette);
        ui.push_id(key, |ui| {
            ui.horizontal(|ui| {
                let picking = self.picking.is_some_and(|(k, _)| k == key);
                if swatch(ui, color, role.title, picking).clicked() {
                    self.picking = (!picking).then(|| (key, Hsv::of(color)));
                }
                let name = ui.add(egui::Label::new(role.title).truncate().selectable(false));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let back = format!("{}: follow the others again", role.title);
                    if set {
                        if icons::small(ui, Icon::Undo, &back).clicked() {
                            look.unset_color(key);
                            self.typing = None;
                        }
                    } else {
                        ui.add_space(28.0 + ui.spacing().item_spacing.x);
                    }
                    let mut text = match &self.typing {
                        Some((of, text)) if *of == key => text.clone(),
                        _ => theme::hex(color),
                    };
                    let field = ui
                        .add(
                            egui::TextEdit::singleline(&mut text)
                                // (Its own: the arrow beside it comes and goes.)
                                .id(ui.scope_id().with((key, "number")))
                                .font(egui::TextStyle::Monospace)
                                .desired_width(84.0),
                        )
                        .labelled_by(name.id);
                    if field.changed() {
                        // As soon as it is a whole colour, the window shows it.
                        if text.trim().trim_start_matches('#').len() == 6
                            && let Some(color) = theme::parse_hex(&text)
                        {
                            look.set_color(key, color);
                        }
                        self.typing = Some((key, text));
                    } else if field.lost_focus() {
                        if let Some(color) = theme::parse_hex(&text)
                            && !ui.input(|i| i.key_pressed(egui::Key::Escape))
                            && self.typing.is_some()
                        {
                            look.set_color(key, color);
                        }
                        self.typing = None;
                    }
                });
            });
            if let Some((_, mut picked)) = self.picking.filter(|(k, _)| *k == key) {
                // Changed otherwise (typed, undone): the picker follows.
                if picked.color() != color {
                    picked = Hsv::of(color);
                }
                if picker(ui, &mut picked) {
                    look.set_color(key, picked.color());
                    self.typing = None;
                }
                self.picking = Some((key, picked));
                ui.add_space(6.0);
            }
        });
    }
}

fn title_of(key: &str) -> &str {
    theme::role(key).map_or(key, |r| r.title)
}

/// A button filled with `color`, which reports `name`.
fn swatch(ui: &mut Ui, color: Color32, name: &str, chosen: bool) -> Response {
    let colors = theme::of(ui.ctx());
    let (rect, response) = ui.allocate_exact_size(Vec2::new(36.0, 24.0), Sense::click());
    let name = format!("Pick {name}");
    response.widget_info(|| WidgetInfo::selected(Role::Button, true, chosen, &name));
    if ui.is_rect_visible(rect) {
        let edge = if response.has_focus() {
            Stroke::new(2.0, colors.told)
        } else if chosen {
            Stroke::new(2.0, colors.touch)
        } else if response.hovered() {
            Stroke::new(1.5, colors.text)
        } else {
            Stroke::new(1.0, colors.weak)
        };
        ui.painter()
            .rect(rect, CornerRadius::same(5), color, edge, StrokeKind::Inside);
    }
    response
}

/// Draws `rect` filled with the colours of `color_at`, which is given the place from the
/// left and from the top, each from 0 to 1.
fn shade(painter: &egui::Painter, rect: Rect, rows: usize, color_at: impl Fn(f32, f32) -> Color32) {
    const COLUMNS: usize = 24;
    let mut mesh = egui::Mesh::default();
    for row in 0..=rows {
        for column in 0..=COLUMNS {
            let (x, y) = (column as f32 / COLUMNS as f32, row as f32 / rows as f32);
            mesh.colored_vertex(rect.lerp_inside(Vec2::new(x, y)), color_at(x, y));
        }
    }
    let across = COLUMNS as u32 + 1;
    for row in 0..rows as u32 {
        for column in 0..COLUMNS as u32 {
            let at = row * across + column;
            mesh.add_triangle(at, at + 1, at + across);
            mesh.add_triangle(at + 1, at + across, at + across + 1);
        }
    }
    painter.add(Shape::mesh(mesh));
}

/// A square of how strong (across) and how bright (up) the colour is, over a bar of hues:
/// pressed or dragged on. Whether `picked` was changed.
fn picker(ui: &mut Ui, picked: &mut Hsv) -> bool {
    let colors = theme::of(ui.ctx());
    let before = *picked;
    let width = ui.available_width();
    let edge = Stroke::new(1.0, colors.weak);
    let place = |response: &Response| {
        response.interact_pointer_pos().map(|p| {
            let r = response.rect;
            let part = (p - r.min) / r.size();
            part.clamp(Vec2::ZERO, Vec2::splat(1.0))
        })
    };

    let (rect, square) = ui.allocate_exact_size(Vec2::new(width, 150.0), Sense::click_and_drag());
    square.widget_info(|| WidgetInfo::labeled(Role::Slider, true, "Strength and brightness"));
    if let Some(at) = place(&square) {
        (picked.s, picked.v) = (at.x, 1.0 - at.y);
    }
    let now = *picked;
    shade(ui.painter(), rect, 12, |x, y| {
        Hsv {
            s: x,
            v: 1.0 - y,
            ..now
        }
        .color()
    });
    ui.painter()
        .rect_stroke(rect, 0.0, edge, StrokeKind::Outside);
    let at = rect.lerp_inside(Vec2::new(now.s, 1.0 - now.v));
    let mark = Stroke::new(2.0, theme::mark_on(now.color()));
    ui.painter().circle(at, 7.0, now.color(), mark);

    let (rect, bar) = ui.allocate_exact_size(Vec2::new(width, 20.0), Sense::click_and_drag());
    bar.widget_info(|| WidgetInfo::labeled(Role::Slider, true, "Hue"));
    if let Some(at) = place(&bar) {
        picked.h = at.x;
    }
    let pure = |h: f32| Hsv { h, s: 1.0, v: 1.0 }.color();
    shade(ui.painter(), rect, 1, |x, _| pure(x));
    ui.painter()
        .rect_stroke(rect, 0.0, edge, StrokeKind::Outside);
    let x = rect.left() + rect.width() * picked.h;
    let mark = Rect::from_center_size(Pos2::new(x, rect.center().y), Vec2::new(8.0, 24.0));
    let line = Stroke::new(2.0, theme::mark_on(pure(picked.h)));
    ui.painter()
        .rect(mark, 2.0, pure(picked.h), line, StrokeKind::Inside);
    *picked != before
}

/// A theme's card: a circuit drawn in its colours, over its name.
fn card(ui: &mut Ui, width: f32, name: &str, theme: &Palette, chosen: bool) -> Response {
    let colors = theme::of(ui.ctx());
    let size = Vec2::new(width, PICTURE + 30.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, chosen, name));
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let fill = if chosen {
        colors.touch_tint
    } else if response.hovered() {
        colors.raised_hover
    } else {
        colors.raised
    };
    let edge = if response.has_focus() {
        Stroke::new(2.0, colors.told)
    } else if chosen {
        Stroke::new(2.0, colors.touch)
    } else {
        Stroke::new(1.0, colors.field_line)
    };
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    painter.rect(rect, CornerRadius::same(8), fill, edge, StrokeKind::Inside);
    let picture = Rect::from_min_size(
        rect.min + Vec2::splat(5.0),
        Vec2::new(width - 10.0, PICTURE),
    );
    draw_theme(&painter, picture, theme);
    let galley = egui::WidgetText::from(name).into_galley(
        ui,
        Some(egui::TextWrapMode::Truncate),
        width - 16.0,
        egui::TextStyle::Body,
    );
    let at = Pos2::new(
        rect.left() + 8.0,
        picture.bottom() + (rect.bottom() - picture.bottom() - galley.size().y) / 2.0,
    );
    let ink = if chosen { colors.touch } else { colors.text };
    painter.galley_with_override_text_color(at, galley, ink);
    response
}

/// A small window in the colours of `p`: a panel with a button, and a sheet with a
/// resistor, what it reads and a trace.
fn draw_theme(painter: &egui::Painter, rect: Rect, p: &Palette) {
    let round = CornerRadius::same(5);
    painter.rect_filled(rect, round, p.sheet);
    let panel = Rect::from_min_size(rect.min, Vec2::new(26.0, rect.height()));
    painter.rect_filled(
        panel,
        CornerRadius {
            ne: 0,
            se: 0,
            ..round
        },
        p.chrome,
    );
    painter.rect_filled(
        Rect::from_min_size(panel.min + Vec2::splat(5.0), Vec2::new(16.0, 9.0)),
        3.0,
        p.button,
    );
    for (k, color) in [(1.0, p.text), (2.0, p.weak), (3.0, p.weak)] {
        let y = panel.top() + 10.0 + 11.0 * k;
        painter.hline(
            panel.left() + 5.0..=panel.right() - 5.0,
            y,
            Stroke::new(2.0, color),
        );
    }
    let sheet = Rect::from_min_max(Pos2::new(panel.right(), rect.top()), rect.max).shrink(4.0);
    let mut x = sheet.left() + 4.0;
    while x < sheet.right() {
        let mut y = sheet.top() + 4.0;
        while y < sheet.bottom() {
            painter.circle_filled(Pos2::new(x, y), 0.7, p.grid);
            y += 9.0;
        }
        x += 9.0;
    }
    // A wire into a resistor, and out of it.
    let y = sheet.top() + 15.0;
    let (left, right) = (sheet.left() + 14.0, sheet.left() + 44.0);
    let wire = Stroke::new(1.5, p.wire);
    painter.hline(sheet.left() + 2.0..=left, y, wire);
    painter.hline(right..=sheet.right() - 2.0, y, wire);
    let zigzag = (0..=12).map(|k| {
        let up = [0.0, -5.0, 0.0, 5.0][k % 4];
        Pos2::new(left + (right - left) * k as f32 / 12.0, y + up)
    });
    painter.add(Shape::line(zigzag.collect(), Stroke::new(1.5, p.ink)));
    painter.circle_filled(Pos2::new(right + 12.0, y), 3.0, p.touch);
    painter.text(
        Pos2::new(sheet.right() - 3.0, y + 13.0),
        Align2::RIGHT_CENTER,
        "5 V",
        theme::bold_font(11.0),
        p.told,
    );
    for (k, color) in p.traces.iter().take(3).enumerate() {
        let wave = (0..=24).map(|i| {
            let t = i as f32 / 24.0;
            let phase = std::f32::consts::TAU * (t * 1.5 + k as f32 / 3.0);
            Pos2::new(
                sheet.left() + 4.0 + t * (sheet.width() * 0.55),
                sheet.bottom() - 11.0 + 7.0 * phase.sin(),
            )
        });
        painter.add(Shape::line(wave.collect(), Stroke::new(1.5, *color)));
    }
}
