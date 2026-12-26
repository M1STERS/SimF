//! The Libraries tab under a Cargo project: the crates its `Cargo.toml` asks for, a
//! search of the registry, and the crate chosen there. cargo does the work, as it would
//! in a terminal, and edits the manifest.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eframe::egui::{self, RichText};
use simf_netlist::cargo::BuildError;
use simf_netlist::crates::{Add, Crates, FoundCrate, Info};

use super::SimfApp;
use super::libraries_pane::{
    Kind, Row, act, column, error_ui, heading, named, results, row, search_field, weak,
};
use crate::cargo_project::{Dependency, dependencies};
use crate::theme;

/// The project's manifest as last read.
#[derive(Debug)]
struct Manifest {
    folder: PathBuf,
    text: String,
    at: Instant,
    crates: Result<Vec<Dependency>, String>,
}

/// The crate chosen, and how it would be added.
#[derive(Debug)]
struct Chosen {
    found: FoundCrate,
    version: String,
    info: Option<Info>,
    default_features: bool,
    features: BTreeSet<String>,
}

/// The state of the Libraries tab under a Cargo project.
#[derive(Debug, Default)]
pub(super) struct CratesPane {
    /// The manifest that cargo edits now, or that a command which waits will: it is not
    /// saved here meanwhile, as one would go over the other.
    pub(super) edits: Option<PathBuf>,
    manifest: Option<Manifest>,
    query: String,
    found: Option<(String, Vec<FoundCrate>)>,
    chosen: Option<Chosen>,
}

impl CratesPane {
    /// The project's dependency on the crate `name`, as its manifest has it.
    fn project_has(&self, name: &str) -> Option<&Dependency> {
        let crates = self.manifest.as_ref()?.crates.as_ref().ok()?;
        crates
            .iter()
            .find(|d| d.package.as_ref().unwrap_or(&d.name) == name)
    }
}

/// What a dependency's row says after its name.
fn described(d: &Dependency) -> String {
    let with = (!d.features.is_empty()).then(|| format!("with {}", d.features.join(", ")));
    let version = (!d.version.is_empty()).then(|| d.version.clone());
    let parts: Vec<String> = [version, d.from.clone(), with]
        .into_iter()
        .flatten()
        .collect();
    parts.join(", ")
}

impl SimfApp {
    /// Runs `ask` with cargo in the project of `folder`, in the background, then `done`
    /// with what it gave; what went wrong is shown, in cargo's words.
    fn crate_command<T: Send + 'static>(
        &mut self,
        kind: Kind,
        folder: &Path,
        ask: impl FnOnce(&Crates) -> Result<T, BuildError> + Send + 'static,
        done: impl FnOnce(&mut SimfApp, T) + Send + 'static,
    ) {
        let settings = self.cargo.clone();
        let project = folder.to_path_buf();
        self.library_job(
            kind,
            Some(folder),
            move || {
                Crates::new(&settings, &project)
                    .and_then(|c| ask(&c))
                    .map_err(|e| e.to_string())
            },
            done,
        );
    }

    fn search_crates(&mut self, folder: &Path) {
        let query = self.library_pane.crates.query.trim().to_string();
        if query.is_empty() {
            return;
        }
        let asked = query.clone();
        self.crate_command(
            Kind::Search,
            folder,
            move |c| c.search(&asked),
            |app, found| app.library_pane.crates.found = Some((query, found)),
        );
    }

    fn choose_crate(&mut self, folder: &Path, found: FoundCrate) {
        let (name, version) = (found.name.clone(), found.version.clone());
        self.library_pane.crates.chosen = Some(Chosen {
            version: version.clone(),
            found,
            info: None,
            default_features: true,
            features: BTreeSet::new(),
        });
        let asked = name.clone();
        self.crate_command(
            Kind::Details,
            folder,
            move |c| c.info(&asked, &version),
            move |app, info| {
                let chosen = app.library_pane.crates.chosen.as_mut();
                if let Some(chosen) = chosen.filter(|c| c.found.name == name) {
                    chosen.info = Some(info);
                }
            },
        );
    }

    /// Has cargo edit the manifest of `folder`: what is not saved of it is saved first,
    /// and its tab shows what cargo made of it.
    fn change_crates(
        &mut self,
        folder: &Path,
        doing: String,
        did: String,
        change: impl FnOnce(&Crates) -> Result<(), BuildError> + Send + 'static,
    ) {
        let manifest = folder.join("Cargo.toml");
        if !self.save_files(|path| path == manifest) {
            return;
        }
        self.status = Some(doing);
        self.library_pane.crates.edits = Some(manifest);
        self.crate_command(Kind::Change, folder, change, move |app, ()| {
            app.library_pane.crates.manifest = None;
            app.check_code();
            app.status = Some(did);
        });
    }

    /// Reads the crates of the project in `folder` again if its manifest, as it is being
    /// typed or on the disk, may be another.
    fn read_crates(&mut self, folder: &Path) {
        let file = folder.join("Cargo.toml");
        let read = self.library_pane.crates.manifest.as_ref();
        let read = read.filter(|m| m.folder == folder);
        let text = match self.open_text(&file) {
            Some(text) if read.is_some_and(|m| m.text == text) => return,
            Some(text) => Ok(text.to_string()),
            None if read.is_some_and(|m| m.at.elapsed() < Duration::from_secs(1)) => return,
            None => std::fs::read_to_string(&file).map_err(|e| e.to_string()),
        };
        self.library_pane.crates.manifest = Some(Manifest {
            folder: folder.to_path_buf(),
            crates: text.as_deref().map_err(Clone::clone).and_then(dependencies),
            text: text.unwrap_or_default(),
            at: Instant::now(),
        });
    }

    /// The tab: the project's crates, the search, the one chosen.
    pub(super) fn crates_ui(&mut self, ui: &mut egui::Ui, folder: &Path) {
        self.read_crates(folder);
        let width = ui.available_width();
        egui::Panel::left("crates of the project")
            .resizable(false)
            .exact_size((width * 0.36).min(460.0))
            .frame(column(4))
            .show(ui, |ui| self.project_ui(ui, folder));
        egui::Panel::right("crate chosen")
            .resizable(false)
            .exact_size((width * 0.28).min(380.0))
            .frame(column(12))
            .show(ui, |ui| self.crate_ui(ui, folder));
        egui::CentralPanel::default()
            .frame(column(12))
            .show(ui, |ui| self.crate_search_ui(ui, folder));
    }

    fn project_ui(&mut self, ui: &mut egui::Ui, folder: &Path) {
        let free = !self.library_pane.jobs.has(Kind::Change);
        let mut remove = None;
        egui::ScrollArea::vertical()
            .id_salt("crates of the project")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                heading(ui, "Crates of this project");
                let manifest = self.library_pane.crates.manifest.as_ref();
                match manifest.map(|m| &m.crates) {
                    None => {}
                    Some(Err(e)) => {
                        error_ui(ui, Some(&format!("Cargo.toml cannot be read: {e}")));
                    }
                    Some(Ok(crates)) if crates.is_empty() => weak(ui, "None."),
                    Some(Ok(crates)) => {
                        for d in crates {
                            row(
                                ui,
                                named(&theme::of(ui.ctx()), &d.name, &described(d), true),
                                |ui| {
                                    if d.from.is_none()
                                        && act(ui, free, "Remove", &format!("Remove {}", d.name))
                                            .clicked()
                                    {
                                        remove = Some(d.name.clone());
                                    }
                                },
                            );
                        }
                    }
                }
            });
        if let Some(name) = remove {
            self.change_crates(
                folder,
                format!("Removing {name}…"),
                format!("{name} removed from Cargo.toml"),
                move |c| c.remove(&name),
            );
        }
    }

    fn crate_search_ui(&mut self, ui: &mut egui::Ui, folder: &Path) {
        let hint = "Search crates.io";
        if search_field(
            ui,
            &mut self.library_pane.crates.query,
            "Search crates",
            hint,
        ) {
            self.search_crates(folder);
        }
        let pane = &self.library_pane.crates;
        let Some((query, found)) = &pane.found else {
            if self.library_pane.jobs.has(Kind::Search) {
                weak(ui, "Searching…");
            }
            return;
        };
        if found.is_empty() {
            weak(ui, &format!("No crate matches `{query}`."));
            return;
        }
        let rows: Vec<Row<'_>> = found
            .iter()
            .map(|f| Row {
                name: &f.name,
                aside: &f.version,
                about: &f.about,
                fits: true,
            })
            .collect();
        let chosen = pane.chosen.as_ref().map(|c| c.found.name.as_str());
        if let Some(k) = results(ui, &rows, chosen) {
            let found = found[k].clone();
            self.choose_crate(folder, found);
        }
    }

    /// The crate chosen, and how to add it.
    fn crate_ui(&mut self, ui: &mut egui::Ui, folder: &Path) {
        let colors = theme::of(ui.ctx());
        egui::Panel::bottom("crates note")
            .frame(egui::Frame::new())
            .show_separator_line(false)
            .show(ui, |ui| {
                ui.add_space(4.0);
                weak(
                    ui,
                    "On this chip a crate must work without the standard library (no_std): \
                     SimF cannot tell which do.",
                );
            });
        let free = !self.library_pane.jobs.has(Kind::Change);
        let asking = self.library_pane.jobs.has(Kind::Details);
        let error = self.library_pane.error_of(Some(folder)).map(str::to_string);
        let mut add = None;
        let pane = &mut self.library_pane.crates;
        let name = pane.chosen.as_ref().map(|c| c.found.name.clone());
        let there = name.and_then(|n| pane.project_has(&n).cloned());
        egui::ScrollArea::vertical()
            .id_salt("crate chosen")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                error_ui(ui, error.as_deref());
                let Some(chosen) = &mut pane.chosen else {
                    weak(ui, "Search, then choose a crate to see what it is for.");
                    return;
                };
                ui.label(RichText::new(&chosen.found.name).font(theme::bold_font(17.0)));
                let about = chosen
                    .info
                    .as_ref()
                    .map_or(&chosen.found.about, |i| &i.about);
                if !about.is_empty() {
                    ui.label(about);
                }
                if let Some(d) = &there {
                    if d.package.is_some() {
                        weak(
                            ui,
                            &format!("In Cargo.toml as {}: change it there.", d.name),
                        );
                        return;
                    }
                    if let Some(from) = &d.from {
                        weak(ui, &format!("In Cargo.toml {from}: change it there."));
                        return;
                    }
                    let version = &d.version;
                    let said = "cargo keeps the features it has.";
                    weak(ui, &format!("In Cargo.toml as {version}. {said}"));
                }
                ui.horizontal(|ui| {
                    let field = egui::TextEdit::singleline(&mut chosen.version).desired_width(90.0);
                    let field = ui.add(field).on_hover_text("The version to ask for");
                    ui.ctx()
                        .accesskit_node_builder(field.id, |node| node.set_label("Version"));
                    let version = chosen.version.trim();
                    // Asked for as it is there, with nothing more, it would stay so.
                    let same = there.as_ref().is_some_and(|d| {
                        d.version == version
                            && chosen.features.iter().all(|f| d.features.contains(f))
                    });
                    let can = free && !version.is_empty() && !same;
                    let name = if there.is_some() { "Change" } else { "Add" };
                    if ui
                        .add_enabled(can, theme::main_button(&colors, name))
                        .clicked()
                    {
                        add = Some(Add {
                            name: chosen.found.name.clone(),
                            version: version.to_string(),
                            default_features: there
                                .as_ref()
                                .map_or(chosen.default_features, |d| d.default_features),
                            features: chosen.features.iter().cloned().collect(),
                        });
                    }
                });
                let Some(info) = &chosen.info else {
                    if asking {
                        weak(ui, "Asking for its features…");
                    }
                    return;
                };
                if info.has_default {
                    // cargo leaves a crate that is there already as it is.
                    let mut on = there
                        .as_ref()
                        .map_or(chosen.default_features, |d| d.default_features);
                    let marked: Vec<&str> = info
                        .features
                        .iter()
                        .filter(|f| f.by_default)
                        .map(|f| f.name.as_str())
                        .collect();
                    let hint = format!("Turns on: {}", marked.join(", "));
                    let check = egui::Checkbox::new(&mut on, "Default features");
                    if ui
                        .add_enabled(there.is_none(), check)
                        .on_hover_text(hint)
                        .changed()
                    {
                        chosen.default_features = on;
                    }
                }
                for feature in &info.features {
                    let name = &feature.name;
                    let has = there.as_ref().is_some_and(|d| d.features.contains(name));
                    let mut on = has || chosen.features.contains(name);
                    let check = egui::Checkbox::new(&mut on, name.as_str());
                    if ui.add_enabled(!has, check).changed() {
                        if on {
                            chosen.features.insert(name.clone());
                        } else {
                            chosen.features.remove(name);
                        }
                    }
                }
            });
        if let Some(add) = add {
            let (name, version) = (&add.name, &add.version);
            self.change_crates(
                folder,
                format!("Adding {name} {version}…"),
                format!("{name} {version} added to Cargo.toml"),
                move |c| c.add(&add),
            );
        }
    }
}
