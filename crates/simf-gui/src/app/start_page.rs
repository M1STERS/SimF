//! The start page, shown in place of the sheet when the window opens with no file and
//! from File › Start page: New circuit, Open…, the recent files, and the examples, each
//! with a picture drawn from its file and opened as a copy saved where the user
//! chooses.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use eframe::egui::{self, RichText, Role, Sense, Vec2, WidgetInfo};

use super::{Leave, SimfApp};
use crate::canvas;
use crate::examples::{EXAMPLES, suggested_folder};
use crate::recent::RecentFiles;
use crate::said;
use crate::theme;

/// The size of an example's picture, in points.
const PICTURE: Vec2 = Vec2::new(260.0, 150.0);

/// The size of SimF's icon beside its name, in points.
const LOGO: Vec2 = Vec2::splat(56.0);

/// Between a card's edge and what is in it, and between its lines, in points.
const CARD: (f32, f32) = (11.0, 4.0);

/// The widest the page's column grows, in points.
const COLUMN: f32 = 880.0;

/// SimF's icon at half its pixels, which is near the size it is drawn at.
fn logo(ctx: &egui::Context) -> egui::TextureHandle {
    let icon = crate::window_icon();
    let (w, h) = (icon.width as usize, icon.height as usize);
    let mut half = Vec::with_capacity(w * h);
    for (y, x) in (0..h / 2).flat_map(|y| (0..w / 2).map(move |x| (y, x))) {
        let four = [(0, 0), (0, 1), (1, 0), (1, 1)].map(|(down, right)| {
            let k = 4 * ((2 * y + down) * w + 2 * x + right);
            <[u8; 4]>::try_from(&icon.rgba[k..k + 4])
                .expect("four bytes a pixel")
                .map(u32::from)
        });
        // The mean of the four, each colour by how much of it is there.
        let alpha: u32 = four.iter().map(|p| p[3]).sum();
        for c in 0..3 {
            let sum: u32 = four.iter().map(|p| p[c] * p[3]).sum();
            half.push((sum / alpha.max(1)) as u8);
        }
        half.push((alpha / 4) as u8);
    }
    let half = egui::ColorImage::from_rgba_unmultiplied([w / 2, h / 2], &half);
    ctx.load_texture("SimF", half, egui::TextureOptions::LINEAR)
}

impl SimfApp {
    /// Shows the start page in place of the sheet (what is open stays open behind it).
    pub fn show_start_page(&mut self) {
        self.start = true;
    }

    /// Whether the start page is shown.
    pub fn start_page_shown(&self) -> bool {
        self.start
    }

    /// Keeps the recent files in `recent` from now on, with the file open now first.
    pub fn use_recent_list(&mut self, recent: RecentFiles) {
        self.recent = recent;
        if let Some(path) = self.current_path().map(Path::to_path_buf) {
            self.recent.add(&path);
        }
    }

    /// The files opened or saved last, newest first.
    pub fn recent_files(&self) -> Vec<PathBuf> {
        self.recent.files()
    }

    /// Writes a copy of the example `EXAMPLES[k]` into `folder` and opens it, in place of
    /// what is open (unsaved changes are lost: the caller asks first). Its path, or why
    /// not: a changed file of the same name there is never written over.
    pub fn open_example_in(&mut self, k: usize, folder: &Path) -> Result<PathBuf, String> {
        let path = EXAMPLES[k].copy_to(folder)?;
        self.open(&path);
        if self.document.path() == Some(path.as_path()) {
            Ok(path)
        } else {
            Err(self.status.clone().unwrap_or_default())
        }
    }

    /// Asks where to save a copy of the example `EXAMPLES[k]`, then opens the copy.
    pub(super) fn example_dialog(&mut self, k: usize) {
        let mut dialog = rfd::FileDialog::new().set_title(format!(
            "Where to save a copy of the example \u{201c}{}\u{201d}",
            EXAMPLES[k].name
        ));
        if let Some(folder) = suggested_folder() {
            // Made, so that the dialog can open there.
            if std::fs::create_dir_all(&folder).is_ok() {
                dialog = dialog.set_directory(folder);
            }
        }
        if let Some(folder) = dialog.pick_folder()
            && let Err(e) = self.open_example_in(k, &folder)
        {
            self.status = Some(e);
        }
    }

    /// The start page.
    pub(super) fn start_page(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        egui::ScrollArea::vertical().show(ui, |ui| {
            let width = (ui.available_width() - 32.0).clamp(200.0, COLUMN);
            let margin = ((ui.available_width() - width) / 2.0).max(16.0);
            ui.horizontal(|ui| {
                ui.add_space(margin);
                ui.vertical(|ui| {
                    ui.set_width(width);
                    ui.add_space(24.0);
                    self.start_top(ui, &ctx);
                    ui.add_space(24.0);
                    self.start_recent(ui, &ctx);
                    ui.add_space(24.0);
                    self.start_examples(ui, &ctx);
                    ui.add_space(24.0);
                });
            });
        });
    }

    /// The page's title and its buttons.
    fn start_top(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let colors = theme::of(ui.ctx());
        let logo = self.logo.get_or_insert_with(|| logo(ui.ctx())).id();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 14.0;
            ui.image((logo, LOGO));
            ui.vertical(|ui| {
                ui.label(RichText::new("SimF").size(32.0).strong());
                let what = "Build a circuit, press Play, and measure it.";
                ui.label(RichText::new(what).color(colors.weak));
            });
        });
        ui.add_space(16.0);
        ui.horizontal(|ui| {
            let new = egui::Button::new(
                RichText::new("New circuit")
                    .color(colors.on_button)
                    .strong(),
            )
            .fill(colors.button)
            .min_size(Vec2::new(140.0, 32.0));
            if ui
                .add(new)
                .on_hover_text("An empty sheet (Ctrl+N)")
                .clicked()
            {
                self.ask_or(Leave::New, ctx);
            }
            if ui
                .add(egui::Button::new("Open…").min_size(Vec2::new(110.0, 32.0)))
                .on_hover_text(
                    "A schematic (.simf), or a netlist (.cir, .net, .sp) as text (Ctrl+O)",
                )
                .clicked()
            {
                self.ask_or(Leave::Open, ctx);
            }
            if ui
                .add(egui::Button::new("Appearance…").min_size(Vec2::new(110.0, 32.0)))
                .on_hover_text("Themes, your own colours, the interface's size (Ctrl+,)")
                .clicked()
            {
                self.show_appearance(!self.appearance_open());
            }
            if let Some(back) = self.back_text()
                && ui
                    .add(egui::Button::new(back).min_size(Vec2::new(110.0, 32.0)))
                    .clicked()
            {
                self.start = false;
            }
        });
        if let Some(status) = &self.status {
            ui.add_space(8.0);
            let font = egui::TextStyle::Body.resolve(ui.style());
            ui.label(said::job(status, &font, colors.warn));
        }
    }

    /// What the button back to what is open says, if anything is open.
    fn back_text(&self) -> Option<String> {
        let named = self
            .current_path()
            .and_then(Path::file_name)
            .map(|n| format!("Back to {}", n.to_string_lossy()));
        named.or_else(|| {
            (self.text.is_some() || !self.document.schematic().is_empty())
                .then(|| "Back to the circuit".to_string())
        })
    }

    /// The recent files: a click opens one.
    fn start_recent(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let colors = theme::of(ui.ctx());
        ui.label(RichText::new("Recent").size(18.0).strong());
        ui.add_space(4.0);
        let files = self.recent.files();
        if files.is_empty() {
            ui.label(
                RichText::new("No recent files yet: the files you open or save are listed here.")
                    .color(colors.weak),
            );
            return;
        }
        for path in files {
            let name = path.file_name().map_or_else(
                || path.display().to_string(),
                |n| n.to_string_lossy().into_owned(),
            );
            ui.horizontal(|ui| {
                if ui
                    .add(egui::Button::new(name).frame(false))
                    .on_hover_text(path.display().to_string())
                    .clicked()
                {
                    self.ask_or(Leave::OpenPath(path.clone()), ctx);
                }
                if let Some(folder) = path.parent() {
                    ui.label(RichText::new(folder.display().to_string()).color(colors.weak));
                }
            });
        }
    }

    /// The examples: a picture of each, its name and what it shows; a click asks where
    /// to save a copy, then opens it.
    fn start_examples(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let colors = theme::of(ui.ctx());
        ui.label(RichText::new("Examples").size(18.0).strong());
        ui.label(
            RichText::new("Each opens as a copy, saved in a folder you choose.").color(colors.weak),
        );
        ui.add_space(8.0);
        let pictures = self
            .pictures
            .get_or_insert_with(|| EXAMPLES.iter().map(|e| e.schematic()).collect())
            .clone();
        let mut chosen = None;
        // As many cards in a row as fit; those of a row as high as its highest.
        let (margin, line) = CARD;
        let card = PICTURE.x + 2.0 * margin;
        let gap = 16.0;
        let across = (((ui.available_width() + gap) / (card + gap)).floor() as usize).max(1);
        let text = |ui: &egui::Ui, text: &str, strong: bool| {
            let color = if strong {
                ui.visuals().strong_text_color()
            } else {
                colors.weak
            };
            let font = egui::TextStyle::Body.resolve(ui.style());
            ui.painter().layout(text.into(), font, color, PICTURE.x)
        };
        for (row, examples) in EXAMPLES.chunks(across).enumerate() {
            if row > 0 {
                ui.add_space(gap);
            }
            let texts: Vec<_> = examples
                .iter()
                .map(|e| [text(ui, e.name, true), text(ui, e.description, false)])
                .collect();
            let words = |[name, what]: &[Arc<egui::Galley>; 2]| name.size().y + what.size().y;
            let highest = texts.iter().map(words).fold(0.0, f32::max);
            let size = Vec2::new(card, PICTURE.y + highest + 2.0 * (margin + line));
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(gap, gap);
                for (j, (example, [name, what])) in examples.iter().zip(texts).enumerate() {
                    let k = row * across + j;
                    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
                    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, example.name));
                    response.ctx.accesskit_node_builder(response.id, |node| {
                        node.set_description(example.description);
                    });
                    if response.gained_focus() {
                        response.scroll_to_me(None);
                    }
                    if ui.is_rect_visible(rect) {
                        let lit = response.hovered() || response.has_focus();
                        let edge = if lit {
                            ui.visuals().selection.stroke.color
                        } else {
                            colors.line
                        };
                        let painter = ui.painter();
                        painter.rect(
                            rect,
                            6.0,
                            colors.raised,
                            egui::Stroke::new(1.0, edge),
                            egui::StrokeKind::Inside,
                        );
                        let mut at = rect.min + Vec2::splat(margin);
                        let picture = egui::Rect::from_min_size(at, PICTURE);
                        canvas::draw_picture(painter, picture, &pictures[k], &self.catalog);
                        at.y += PICTURE.y + line;
                        let below = name.size().y + line;
                        painter.galley(at, name, colors.text);
                        at.y += below;
                        painter.galley(at, what, colors.text);
                    }
                    let response = response
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text("Open a copy of this example");
                    if response.clicked() {
                        chosen = Some(k);
                    }
                }
            });
        }
        if let Some(k) = chosen {
            self.ask_or(Leave::Example(k), ctx);
        }
    }
}
