//! File → Import KiCad schematic…: what the file cannot say is asked in a dialog (the parts
//! SimF does not have, the voltages of the supplies), then the circuit opens as a new one and
//! another dialog tells what was left out and what to look at.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use eframe::egui::{self, Id, RichText};
use simf_components::ComponentDef;
use simf_kicad::{
    Choice, Choices, Import, ImportError, KicadSchematic, Questions, Unknown, same_pin,
};
use simf_schematic::{Catalog, Document};

use super::models_pane::text;
use super::{SimfApp, has_extension};
use crate::dialog::{Buttons, Pressed};
use crate::theme;

/// The ending of KiCad's schematics.
const EXTENSION: &str = "kicad_sch";

/// What the window knows of an import.
#[derive(Default)]
pub(super) struct KicadPane {
    asked: Option<Asked>,
    /// What the last import has to say, until it is closed.
    report: Option<Report>,
    /// KiCad's file, whose name the circuit takes when it is saved.
    pub(super) from: Option<PathBuf>,
}

struct Report {
    name: String,
    left_out: Vec<String>,
    notes: Vec<String>,
}

/// The dialog's answer for parts of one kind.
#[derive(Clone, PartialEq, Default)]
enum Answer {
    #[default]
    Open,
    LeaveOut,
    Component {
        name: String,
        /// SimF's pin for each of KiCad's that was chosen by hand; `None` is unconnected.
        pins: BTreeMap<String, Option<String>>,
    },
}

/// A supply's row.
struct Volts {
    name: String,
    text: String,
    /// Something in the circuit gives it: no source.
    made: bool,
}

/// An import that waits for answers.
struct Asked {
    path: PathBuf,
    kicad: KicadSchematic,
    catalog: Catalog,
    /// What can be chosen, by title.
    components: Vec<Arc<ComponentDef>>,
    /// The parts SimF does not know, as first asked, and the answers.
    parts: Vec<(Unknown, Answer)>,
    supplies: Vec<Volts>,
    questions: Questions,
    search: String,
    error: Option<String>,
    /// The parts list is to be read again: a model was added meanwhile.
    stale: bool,
    /// Where the dialog was drawn.
    drawn: egui::Rect,
}

fn title(def: &ComponentDef) -> &str {
    if def.title.is_empty() {
        &def.name
    } else {
        &def.title
    }
}

/// A voltage as typed: `5`, `3.3 V`.
fn volts(text: &str) -> Option<f64> {
    let number = text.trim().trim_end_matches(['V', 'v']).trim_end();
    number.parse().ok().filter(|v: &f64| v.is_finite())
}

/// `R1, R2, R3 and 4 more`.
fn several(references: &[String]) -> String {
    const MOST: usize = 6;
    let shown = references[..references.len().min(MOST)].join(", ");
    match references.len().saturating_sub(MOST) {
        0 => shown,
        more => format!("{shown} and {more} more"),
    }
}

impl Asked {
    fn new(path: &Path, kicad: KicadSchematic, libraries: &[PathBuf]) -> Self {
        let catalog = Catalog::new(libraries.to_vec());
        let questions = kicad.questions(&catalog, &Choices::default());
        let parts = questions
            .unknown
            .iter()
            .map(|u| (u.clone(), Answer::Open))
            .collect();
        let mut asked = Self {
            path: path.to_path_buf(),
            kicad,
            components: components(&catalog),
            catalog,
            parts,
            supplies: Vec::new(),
            questions,
            search: String::new(),
            error: None,
            stale: false,
            drawn: egui::Rect::NOTHING,
        };
        asked.update();
        asked
    }

    fn choices(&self) -> Choices {
        let mut choices = Choices::default();
        for (unknown, answer) in &self.parts {
            let choice = match answer {
                Answer::Open => continue,
                Answer::LeaveOut => Choice::LeaveOut,
                Answer::Component { name, pins } => Choice::Component {
                    name: name.clone(),
                    pins: pins.clone(),
                },
            };
            for r in &unknown.references {
                choices.parts.insert(r.clone(), choice.clone());
            }
        }
        for s in &self.supplies {
            if s.made {
                choices.supplies.insert(s.name.clone(), None);
            } else if let Some(v) = volts(&s.text) {
                choices.supplies.insert(s.name.clone(), Some(v));
            }
        }
        choices
    }

    /// Asks again with the answers so far.
    fn update(&mut self) {
        if std::mem::take(&mut self.stale) {
            self.catalog.refresh();
            self.components = components(&self.catalog);
        }
        self.questions = self.kicad.questions(&self.catalog, &self.choices());
        // A supply that shows up once its parts are known starts with the voltage of its name.
        let mut added = false;
        for s in &self.questions.supplies {
            if s.fed_by.is_none() && !self.supplies.iter().any(|v| v.name == s.name) {
                self.supplies.push(Volts {
                    name: s.name.clone(),
                    text: s.proposal.map(|v| v.to_string()).unwrap_or_default(),
                    made: false,
                });
                added = true;
            }
        }
        if added {
            self.questions = self.kicad.questions(&self.catalog, &self.choices());
        }
    }

    /// What is still missing for these parts; `None` if nothing is.
    fn open(&self, unknown: &Unknown) -> Option<&Unknown> {
        let ours = |r: &String| unknown.references.contains(r);
        let same = |u: &&Unknown| u.references.iter().any(ours);
        self.questions.unknown.iter().find(same)
    }

    /// The dialog's contents: what was pressed, and whether an answer changed.
    fn ui(&mut self, ui: &mut egui::Ui) -> (Option<Pressed>, bool) {
        let colors = theme::of(ui.ctx());
        let mut changed = false;
        let name = self.path.file_name().unwrap_or_default();
        ui.heading(format!("Import {}", name.to_string_lossy()));
        ui.add_space(4.0);
        let height = (ui.ctx().content_rect().height() - 220.0).max(120.0);
        egui::ScrollArea::vertical()
            .max_height(height)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                if !self.parts.is_empty() {
                    text(
                        ui,
                        "SimF needs your help with these parts. Choose a part of SimF's for each, \
                         or leave it out: its wires stay.",
                        colors.text,
                    );
                    ui.add_space(4.0);
                    for k in 0..self.parts.len() {
                        changed |= self.part_ui(ui, k);
                    }
                }
                changed |= self.supplies_ui(ui);
            });
        if let Some(error) = &self.error {
            ui.add_space(6.0);
            text(ui, error, colors.error);
        }
        let open = self.parts.iter().any(|(_, a)| *a == Answer::Open);
        let mut buttons = Buttons::new("Import")
            .can(self.questions.settled())
            .without_enter();
        if open {
            let hint = "Leaves out every part that has no answer yet";
            buttons = buttons.other("Leave out the rest", hint.into());
        }
        let pressed = buttons.show(ui);
        if pressed == Some(Pressed::Other) {
            for (_, answer) in &mut self.parts {
                if *answer == Answer::Open {
                    *answer = Answer::LeaveOut;
                }
            }
            return (None, true);
        }
        (pressed, changed)
    }

    fn part_ui(&mut self, ui: &mut egui::Ui, k: usize) -> bool {
        let colors = theme::of(ui.ctx());
        let unknown = self.parts[k].0.clone();
        let before = self.parts[k].1.clone();
        let mut answer = before.clone();
        let shown = match &answer {
            Answer::Open => "Choose…".to_string(),
            Answer::LeaveOut => "Leave it out".to_string(),
            Answer::Component { name, .. } => self
                .components
                .iter()
                .find(|c| c.name == *name)
                .map_or_else(|| name.clone(), |c| title(c).to_string()),
        };
        ui.push_id(k, |ui| {
            ui.horizontal(|ui| {
                let references = several(&unknown.references);
                let label = RichText::new(format!("{references}  {}", unknown.value)).strong();
                let room = (ui.available_width() - 250.0).max(100.0);
                let label = ui
                    .allocate_ui_with_layout(
                        egui::vec2(room, ui.spacing().interact_size.y),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            ui.set_width(room);
                            ui.add(egui::Label::new(label).truncate())
                                .on_hover_text(format!(
                                    "{}: {} ({})",
                                    unknown.references.join(", "),
                                    unknown.value,
                                    unknown.symbol
                                ))
                        },
                    )
                    .inner;
                egui::ComboBox::from_id_salt("part")
                    .selected_text(shown)
                    .width(230.0)
                    .height(320.0)
                    .truncate()
                    .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                    .show_ui(ui, |ui| self.choose_ui(ui, &mut answer))
                    .response
                    .labelled_by(label.id);
            });
            let open = self.open(&unknown);
            if let Some(hint) = open.map(|u| u.hint.as_str()).filter(|h| !h.is_empty()) {
                text(ui, hint, colors.weak);
            }
            if let Answer::Component { name, pins } = &mut answer {
                self.pins_ui(ui, &unknown, name, pins);
            }
        });
        ui.add_space(4.0);
        let changed = answer != before;
        self.parts[k].1 = answer;
        changed
    }

    /// The list of what a part can become, with a search.
    fn choose_ui(&mut self, ui: &mut egui::Ui, answer: &mut Answer) {
        let mut chosen = None;
        let search = ui.add(
            egui::TextEdit::singleline(&mut self.search)
                .hint_text("Search")
                .desired_width(f32::INFINITY),
        );
        // Typing right after opening the list searches.
        if ui.memory(|m| m.focused().is_none()) {
            search.request_focus();
        }
        let leave = *answer == Answer::LeaveOut;
        if ui.selectable_label(leave, "Leave it out").clicked() {
            chosen = Some(Answer::LeaveOut);
        }
        ui.separator();
        let wanted = self.search.to_lowercase();
        for def in &self.components {
            let fits = |t: &str| t.to_lowercase().contains(&wanted);
            if !fits(&def.name) && !fits(&def.title) && !fits(&def.description) {
                continue;
            }
            let current = matches!(answer, Answer::Component { name, .. } if *name == def.name);
            let row = ui.selectable_label(current, title(def));
            if row.on_hover_text(&def.description).clicked() && !current {
                chosen = Some(Answer::Component {
                    name: def.name.clone(),
                    pins: BTreeMap::new(),
                });
            }
        }
        if let Some(chosen) = chosen {
            *answer = chosen;
            self.search.clear();
            ui.close();
        }
    }

    /// Which of the component's pins is each of KiCad's that is wired.
    fn pins_ui(
        &self,
        ui: &mut egui::Ui,
        unknown: &Unknown,
        component: &str,
        pins: &mut BTreeMap<String, Option<String>>,
    ) {
        let Ok(def) = self.catalog.component(component) else {
            return;
        };
        let wired = || unknown.pins.iter().filter(|p| p.connected);
        ui.indent("pins", |ui| {
            egui::Grid::new("pins").num_columns(2).show(ui, |ui| {
                for pin in wired() {
                    let name = match pin.name.as_str() {
                        "" | "~" => format!("Pin {}", pin.number),
                        name if name == pin.number => format!("Pin {}", pin.number),
                        name => format!("Pin {} ({name})", pin.number),
                    };
                    let label = ui.label(name).id;
                    let to = match pins.get(&pin.number) {
                        Some(chosen) => Some(chosen.clone()),
                        None => same_pin(&def.name, &def.pins, pin).map(Some),
                    };
                    let shown = match &to {
                        None => "Choose…",
                        Some(None) => "Not connected",
                        Some(Some(own)) => own,
                    };
                    egui::ComboBox::from_id_salt(&pin.number)
                        .selected_text(shown)
                        .show_ui(ui, |ui| {
                            let mut now = to.clone();
                            for own in &def.pins {
                                ui.selectable_value(&mut now, Some(Some(own.clone())), own);
                            }
                            ui.selectable_value(&mut now, Some(None), "Not connected");
                            if now != to
                                && let Some(now) = now
                            {
                                pins.insert(pin.number.clone(), now);
                            }
                        })
                        .response
                        .labelled_by(label);
                    ui.end_row();
                }
            });
        });
    }

    fn supplies_ui(&mut self, ui: &mut egui::Ui) -> bool {
        let mut changed = false;
        if self.questions.supplies.is_empty() {
            return false;
        }
        let colors = theme::of(ui.ctx());
        ui.add_space(4.0);
        text(
            ui,
            "KiCad's file does not say what feeds these supplies. SimF adds a voltage source to \
             each, unless the circuit makes it.",
            colors.text,
        );
        ui.add_space(4.0);
        egui::Grid::new("supplies").num_columns(3).show(ui, |ui| {
            for supply in &self.questions.supplies {
                let label = ui.label(RichText::new(&supply.name).strong()).id;
                let row = self.supplies.iter_mut().find(|v| v.name == supply.name);
                match (&supply.fed_by, row) {
                    (None, Some(row)) => {
                        ui.horizontal(|ui| {
                            let bad = !row.made && volts(&row.text).is_none();
                            let mut field =
                                egui::TextEdit::singleline(&mut row.text).desired_width(60.0);
                            if bad {
                                field = field.text_color(colors.error);
                            }
                            let field = ui.add_enabled(!row.made, field);
                            changed |= field.labelled_by(label).changed();
                            ui.label("V");
                        });
                        let made = ui.checkbox(&mut row.made, "The circuit makes it");
                        changed |= made.changed();
                    }
                    (by, _) => {
                        let by = by.as_deref().unwrap_or("the circuit");
                        ui.label(RichText::new(format!("from {by}")).color(colors.weak));
                        ui.label("");
                    }
                }
                ui.end_row();
            }
        });
        changed
    }
}

/// The components that can be chosen, by title.
fn components(catalog: &Catalog) -> Vec<Arc<ComponentDef>> {
    let mut list = catalog.library().list().0;
    list.sort_by_key(|d| title(d).to_lowercase());
    list
}

/// Whether `path` is a schematic of KiCad's, by its name.
pub(super) fn is_kicad(path: &Path) -> bool {
    has_extension(path, EXTENSION)
}

impl SimfApp {
    /// Whether a dialog of an import is open.
    pub fn import_dialog_open(&self) -> bool {
        self.kicad.asked.is_some() || self.kicad.report.is_some()
    }

    /// Whether an import still waits for answers, before something else opens. A report that is
    /// only to be read closes.
    pub(super) fn keep_import_dialog(&mut self) -> bool {
        self.kicad.report = None;
        self.kicad.asked.is_some()
    }

    /// Asks for KiCad's file, then [`SimfApp::import_kicad`].
    pub(super) fn import_kicad_dialog(&mut self) {
        let mut dialog = rfd::FileDialog::new().add_filter("KiCad schematic", &[EXTENSION]);
        if let Some(dir) = self.current_path().and_then(Path::parent) {
            dialog = dialog.set_directory(dir);
        }
        if let Some(path) = dialog.pick_file() {
            self.import_kicad(&path);
        }
    }

    /// Opens KiCad's schematic `path` as a new circuit, in place of the current one (unsaved
    /// changes are lost: the caller asks first). What the file does not say is asked first.
    pub fn import_kicad(&mut self, path: &Path) {
        let kicad = match KicadSchematic::read(path) {
            Ok(kicad) => kicad,
            Err(e) => {
                self.status = Some(format!("Cannot import {}: {e}", path.display()));
                return;
            }
        };
        let asked = Asked::new(path, kicad, &self.libraries);
        // The voltages are SimF's guess from the names: they are shown even if all are known.
        if asked.parts.is_empty() && asked.supplies.is_empty() {
            self.finish_import(asked);
        } else {
            self.kicad.asked = Some(asked);
        }
    }

    fn finish_import(&mut self, mut asked: Asked) {
        match asked.kicad.import(&asked.catalog, &asked.choices()) {
            Ok(import) => self.show_import(&asked.path, import),
            Err(e) => {
                asked.error = Some(match e {
                    ImportError::Refused(e) => e.to_string(),
                    ImportError::Questions(_) => "Some answers are missing.".into(),
                });
                asked.update();
                self.kicad.asked = Some(asked);
            }
        }
    }

    fn show_import(&mut self, path: &Path, import: Import) {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        self.replace_document(Document::new(import.schematic));
        self.kicad.from = Some(path.to_path_buf());
        let parts = self.document.schematic().parts.len();
        self.status = Some(format!(
            "Imported {name}: {parts} parts, wired as in KiCad's file"
        ));
        if !import.left_out.is_empty() || !import.notes.is_empty() {
            self.kicad.report = Some(Report {
                name: name.into_owned(),
                left_out: import.left_out,
                notes: import.notes,
            });
        }
    }

    /// The dialogs of an import, if one is open.
    pub(super) fn kicad_dialogs(&mut self, ctx: &egui::Context) {
        if let Some(report) = &self.kicad.report {
            let mut close = false;
            let modal = egui::Modal::new(Id::unique("kicad report")).show(ctx, |ui| {
                ui.set_width(560.0);
                close = report_ui(ui, report);
            });
            if close || modal.should_close() {
                self.kicad.report = None;
            }
        }
        // A model being added has the window first; the list of parts then has it.
        if self.model_dialog_open() {
            if let Some(asked) = &mut self.kicad.asked {
                asked.stale = true;
            }
            return;
        }
        let Some(mut asked) = self.kicad.asked.take() else {
            return;
        };
        if asked.stale {
            asked.update();
        }
        let (mut pressed, mut changed) = (None, false);
        let modal = egui::Modal::new(Id::unique("kicad")).show(ctx, |ui| {
            ui.set_width(560.0);
            (pressed, changed) = asked.ui(ui);
        });
        // The dialog is centred by the size it had: with another size it moves at the next
        // drawing, which must come before a click.
        if std::mem::replace(&mut asked.drawn, modal.response.rect) != modal.response.rect {
            ctx.request_repaint();
        }
        if changed {
            asked.error = None;
            asked.update();
            // What the answers changed is shown at once.
            ctx.request_repaint();
        }
        if pressed == Some(Pressed::Main) {
            self.finish_import(asked);
        } else if pressed != Some(Pressed::Cancel) && !modal.should_close() {
            self.kicad.asked = Some(asked);
        }
    }
}

/// What the import has to say; whether it was closed.
fn report_ui(ui: &mut egui::Ui, report: &Report) -> bool {
    let colors = theme::of(ui.ctx());
    ui.heading(format!("{} is imported", report.name));
    ui.add_space(4.0);
    let height = (ui.ctx().content_rect().height() - 200.0).max(120.0);
    egui::ScrollArea::vertical()
        .max_height(height)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for (title, lines) in [
                ("Left out", &report.left_out),
                ("Look at these before Play", &report.notes),
            ] {
                if lines.is_empty() {
                    continue;
                }
                ui.label(RichText::new(title).strong());
                let mut said = BTreeSet::new();
                for line in lines.iter().filter(|l| said.insert(l.as_str())) {
                    text(ui, &format!("• {line}"), colors.text);
                }
                ui.add_space(6.0);
            }
        });
    Buttons::close().show(ui).is_some()
}
