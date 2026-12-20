//! The start page, shown in place of the sheet when the window opens with no file and
//! from File › Start page: New circuit, Open…, the recent files, and the examples, each
//! with a picture drawn from its file and opened as a copy saved where the user
//! chooses.

use std::path::{Path, PathBuf};

use eframe::egui::{self, RichText, Sense, Vec2};

use super::{Leave, SimfApp};
use crate::canvas;
use crate::examples::{EXAMPLES, suggested_folder};
use crate::recent::RecentFiles;
use crate::theme;

/// The size of an example's picture, in points.
const PICTURE: Vec2 = Vec2::new(260.0, 150.0);

/// The widest the page's column grows, in points.
const COLUMN: f32 = 880.0;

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
        ui.label(RichText::new("SimF").size(32.0).strong());
        ui.label(RichText::new("Build a circuit, press Play, and measure it.").color(theme::WEAK));
        ui.add_space(16.0);
        ui.horizontal(|ui| {
            let new = egui::Button::new(
                RichText::new("New circuit")
                    .color(theme::ON_ORANGE)
                    .strong(),
            )
            .fill(theme::ORANGE)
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
            ui.label(RichText::new(status).color(theme::WARN));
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
        ui.label(RichText::new("Recent").size(18.0).strong());
        ui.add_space(4.0);
        let files = self.recent.files();
        if files.is_empty() {
            ui.label(
                RichText::new("No recent files yet: the files you open or save are listed here.")
                    .color(theme::WEAK),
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
                    ui.label(RichText::new(folder.display().to_string()).color(theme::WEAK));
                }
            });
        }
    }

    /// The examples: a picture of each, its name and what it shows; a click asks where
    /// to save a copy, then opens it.
    fn start_examples(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.label(RichText::new("Examples").size(18.0).strong());
        ui.label(
            RichText::new("Each opens as a copy, saved in a folder you choose.").color(theme::WEAK),
        );
        ui.add_space(8.0);
        let pictures = self
            .pictures
            .get_or_insert_with(|| EXAMPLES.iter().map(|e| e.schematic()).collect())
            .clone();
        let mut chosen = None;
        // As many cards in a row as fit: a picture, and the frame's margins and gap.
        let card = PICTURE.x + 2.0 * 10.0 + 2.0;
        let gap = 16.0;
        let across = (((ui.available_width() + gap) / (card + gap)).floor() as usize).max(1);
        for (row, examples) in EXAMPLES.chunks(across).enumerate() {
            if row > 0 {
                ui.add_space(gap);
            }
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(gap, gap);
                for (k, example) in examples
                    .iter()
                    .enumerate()
                    .map(|(j, e)| (row * across + j, e))
                {
                    egui::Frame::new()
                        .fill(theme::RAISED)
                        .stroke(egui::Stroke::new(1.0, theme::LINE))
                        .corner_radius(6.0)
                        .inner_margin(10.0)
                        .show(ui, |ui| {
                            ui.set_width(PICTURE.x);
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);
                                let (rect, picture) =
                                    ui.allocate_exact_size(PICTURE, Sense::click());
                                canvas::draw_picture(
                                    ui.painter(),
                                    rect,
                                    &pictures[k],
                                    &self.catalog,
                                );
                                ui.label(RichText::new(example.name).strong());
                                ui.add(egui::Label::new(
                                    RichText::new(example.description).color(theme::WEAK),
                                ));
                                let open = ui.button("Open a copy…");
                                if picture
                                    .on_hover_text("Open a copy of this example")
                                    .clicked()
                                    || open.clicked()
                                {
                                    chosen = Some(k);
                                }
                            });
                        });
                }
            });
        }
        if let Some(k) = chosen {
            self.ask_or(Leave::Example(k), ctx);
        }
    }
}
