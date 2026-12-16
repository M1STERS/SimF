//! The property panel: what is selected, and its values to edit. A field's change is
//! one undo step, made when the field is left (Enter, Tab, or a click elsewhere).
//! Parameters are checked as the netlist checks them, with its messages.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;

use eframe::egui::{self, RichText};
use simf_components::ParameterKind;
use simf_netlist::{ParameterProblem, check_parameters};
use simf_schematic::{
    Catalog, Document, Item, ItemId, Part, PartKind, Rotation, label_name_problem, name_problem,
};

use crate::editor::Editor;

/// The text of the fields being edited, until they are left.
#[derive(Debug, Default)]
pub struct Properties {
    /// Field key to the text typed so far.
    edits: HashMap<String, String>,
    /// The selection the fields belong to.
    selection: BTreeSet<ItemId>,
    /// The folders, after the schematic's own, where included files are looked up.
    libraries: Vec<PathBuf>,
    /// Why Edit could not open a file parameter's file: the field's key and the reason.
    open_failed: Option<(String, String)>,
    /// The last check of a part's parameters: the document's revision, the part, the
    /// values given, and what was found (included files are not read every frame).
    checked: Option<Checked>,
}

/// A part's parameters as last checked.
#[derive(Debug)]
struct Checked {
    revision: u64,
    part: ItemId,
    given: Vec<(String, String)>,
    problems: Vec<ParameterProblem>,
}

/// What a field did this frame.
struct Field {
    /// The text it shows (what is typed, or the value).
    text: String,
    /// The new value, when it was left changed.
    committed: Option<String>,
}

/// The values the part `part` gives its parameters, with those typed in the panel
/// over them (an empty one is the default).
fn given(part: &Part, edits: &HashMap<String, String>) -> Vec<(String, String)> {
    let mut values: BTreeMap<String, String> = part.parameters.clone();
    for (key, text) in edits {
        if let Some(name) = key.strip_prefix("param:") {
            if text.trim().is_empty() {
                values.remove(name);
            } else {
                values.insert(name.to_string(), text.clone());
            }
        }
    }
    values.into_iter().collect()
}

impl Properties {
    /// A panel whose checks look up included files in the schematic's folder, then in
    /// `libraries`.
    pub fn new(libraries: Vec<PathBuf>) -> Self {
        Self {
            libraries,
            ..Self::default()
        }
    }

    /// A one-line (or, if `multiline`, several-line) field showing `current`.
    fn field(
        &mut self,
        ui: &mut egui::Ui,
        label: egui::Id,
        key: &str,
        current: &str,
        hint: &str,
        multiline: bool,
    ) -> Field {
        let mut text = self
            .edits
            .get(key)
            .cloned()
            .unwrap_or_else(|| current.to_string());
        let edit = if multiline {
            egui::TextEdit::multiline(&mut text).desired_rows(4)
        } else {
            egui::TextEdit::singleline(&mut text)
        };
        let response = ui
            .add(
                edit.id(egui::Id::unique(("property", key)))
                    .hint_text(RichText::new(hint).weak())
                    .desired_width(f32::INFINITY),
            )
            .labelled_by(label);
        if response.changed() {
            self.edits.insert(key.to_string(), text.clone());
        }
        let mut committed = None;
        if response.lost_focus() {
            self.edits.remove(key);
            // Escape leaves the field as it was; the sheet does not see the key.
            let escaped = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
            if escaped {
                text = current.to_string();
            } else if text != current {
                committed = Some(text.clone());
            }
        }
        Field { text, committed }
    }

    /// Keeps `text` in the field `key` (a value that cannot be used yet).
    fn keep(&mut self, key: &str, text: String) {
        self.edits.insert(key.to_string(), text);
    }

    /// Draws the panel for the document's selection.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        document: &mut Document,
        catalog: &Catalog,
        editor: &mut Editor,
    ) {
        if *document.selection() != self.selection {
            self.selection = document.selection().clone();
            self.edits.clear();
        }
        let ids: Vec<ItemId> = self.selection.iter().copied().collect();
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| match ids.as_slice() {
                [] => self.sheet(ui, document),
                [id] => match document.schematic().item(*id) {
                    Some(Item::Part(part)) => {
                        let part = part.clone();
                        self.part(ui, document, catalog, &part);
                    }
                    Some(Item::Label(label)) => {
                        let (id, name) = (label.id, label.name.clone());
                        ui.heading("Net label");
                        let label = ui.label("Name").id;
                        let field = self.field(ui, label, "label", &name, "net name", false);
                        let problem = label_name_problem(&field.text);
                        if let Some(problem) = &problem {
                            ui.colored_label(ui.visuals().error_fg_color, problem);
                        }
                        if let Some(new) = field.committed {
                            if problem.is_some() {
                                self.keep("label", new);
                            } else {
                                document.change("Rename label", |s| {
                                    if let Some(l) = s.labels.iter_mut().find(|l| l.id == id) {
                                        l.name = new;
                                    }
                                });
                            }
                        }
                    }
                    Some(Item::Wire(w)) => {
                        ui.heading("Wire");
                        ui.label(format!("from {} to {}", w.from, w.to));
                    }
                    Some(Item::Junction(j)) => {
                        ui.heading("Junction");
                        ui.label(format!("at {}", j.at));
                    }
                    Some(Item::Ground(g)) => {
                        ui.heading("Ground");
                        ui.label(format!("at {} (node 0)", g.at));
                    }
                    None => {}
                },
                many => {
                    ui.heading(format!("{} items", many.len()));
                    ui.horizontal(|ui| {
                        if ui.button("Rotate").clicked() {
                            editor.rotate(document, catalog);
                        }
                        if ui.button("Mirror").clicked() {
                            editor.mirror(document, catalog);
                        }
                        if ui.button("Delete").clicked() {
                            editor.delete(document);
                        }
                    });
                }
            });
    }

    /// The sheet's own values: its title, command and directives.
    fn sheet(&mut self, ui: &mut egui::Ui, document: &mut Document) {
        ui.heading("Schematic");
        let s = document.schematic().clone();
        let label = ui.label("Title").id;
        if let Some(title) = self
            .field(ui, label, "title", &s.title, "the file's name", false)
            .committed
        {
            document.change("Title", |s| s.title = title);
        }
        let label = ui.label("Simulation command").id;
        if let Some(command) = self
            .field(ui, label, "command", &s.command, ".tran 0 10m", false)
            .committed
        {
            document.change("Simulation command", |s| s.command = command.trim().into());
        }
        let label = ui.label("Directives, one per line").id;
        let text = s.directives.join("\n");
        if let Some(directives) = self
            .field(
                ui,
                label,
                "directives",
                &text,
                ".model D1N4148 D(Is=2.5n)",
                true,
            )
            .committed
        {
            document.change("Directives", |s| {
                s.directives = directives
                    .lines()
                    .map(str::trim_end)
                    .filter(|l| !l.trim().is_empty())
                    .map(str::to_string)
                    .collect();
            });
        }
    }

    /// One part: its name, turn, and value or parameters.
    fn part(&mut self, ui: &mut egui::Ui, document: &mut Document, catalog: &Catalog, part: &Part) {
        let id = part.id;
        match &part.kind {
            PartKind::Element(e) => {
                ui.heading(format!("{} — {}", e.letter(), e.description()));
            }
            PartKind::Component(c) => {
                ui.heading(c);
                if let Ok(def) = catalog.component(c)
                    && !def.description.is_empty()
                {
                    ui.label(RichText::new(&def.description).weak());
                }
            }
        }

        let label = ui.label("Name").id;
        let field = self.field(ui, label, "name", &part.name, "", false);
        let problem = name_problem(document.schematic(), id, &field.text);
        if let Some(problem) = &problem {
            ui.colored_label(ui.visuals().error_fg_color, problem);
        }
        if let Some(name) = field.committed {
            if problem.is_some() {
                self.keep("name", name);
            } else {
                document.change("Rename", |s| {
                    if let Some(p) = s.part_mut(id) {
                        p.name = name;
                    }
                });
            }
        }

        ui.horizontal(|ui| {
            let mut rotation = part.rotation;
            egui::ComboBox::from_label("turned")
                .selected_text(format!("{}°", rotation.degrees()))
                .show_ui(ui, |ui| {
                    for r in [Rotation::R0, Rotation::R90, Rotation::R180, Rotation::R270] {
                        ui.selectable_value(&mut rotation, r, format!("{}°", r.degrees()));
                    }
                });
            let mut mirror = part.mirror;
            ui.checkbox(&mut mirror, "mirrored");
            if (rotation, mirror) != (part.rotation, part.mirror) {
                document.change("Turn", |s| {
                    if let Some(p) = s.part_mut(id) {
                        p.rotation = rotation;
                        p.mirror = mirror;
                    }
                });
            }
        });
        ui.separator();

        match &part.kind {
            PartKind::Element(_) => {
                let label = ui.label("Value (the rest of its netlist line)").id;
                let hint = if part.value.is_empty() {
                    "needs a value: a model name, or a controlling source"
                } else {
                    ""
                };
                if let Some(value) = self
                    .field(ui, label, "value", &part.value, hint, false)
                    .committed
                {
                    document.change("Value", |s| {
                        if let Some(p) = s.part_mut(id) {
                            p.value = value.trim().to_string();
                        }
                    });
                }
            }
            PartKind::Component(name) => {
                let def = match catalog.component(name) {
                    Ok(def) => def,
                    Err(e) => {
                        ui.colored_label(ui.visuals().error_fg_color, e);
                        return;
                    }
                };
                let given = given(part, &self.edits);
                let revision = document.revision();
                let fresh = self
                    .checked
                    .as_ref()
                    .is_some_and(|c| c.revision == revision && c.part == id && c.given == given);
                if !fresh {
                    let problems = check_parameters(
                        &part.name,
                        &def,
                        &given,
                        &document.schematic().directives,
                        &document.folder(),
                        &self.libraries,
                    );
                    self.checked = Some(Checked {
                        revision,
                        part: id,
                        given,
                        problems,
                    });
                }
                let problems = self
                    .checked
                    .as_ref()
                    .map(|c| c.problems.clone())
                    .unwrap_or_default();
                let error = ui.visuals().error_fg_color;
                for p in problems.iter().filter(|p| p.parameter.is_none()) {
                    ui.colored_label(error, &p.message);
                }
                if def.parameters.is_empty() {
                    ui.label("It has no parameters.");
                }
                for parameter in &def.parameters {
                    let key = format!("param:{}", parameter.name);
                    let current = part
                        .parameters
                        .iter()
                        .find(|(k, _)| k.eq_ignore_ascii_case(&parameter.name))
                        .map(|(_, v)| v.clone())
                        .unwrap_or_default();
                    let default = parameter
                        .default
                        .as_ref()
                        .map(|d| d.text.clone())
                        .unwrap_or_else(|| "(must be given)".into());
                    let mut about = Vec::new();
                    if let Some(unit) = &parameter.unit {
                        about.push(unit.clone());
                    }
                    match (parameter.min, parameter.max) {
                        (Some(min), Some(max)) => about.push(format!("{min} … {max}")),
                        (Some(min), None) => about.push(format!("≥ {min}")),
                        (None, Some(max)) => about.push(format!("≤ {max}")),
                        (None, None) => {}
                    }
                    if parameter.kind == ParameterKind::Text {
                        about.push("text".into());
                    }
                    if parameter.live {
                        about.push("live".into());
                    }
                    let heading = ui.horizontal(|ui| {
                        let name = ui.strong(&parameter.name).id;
                        if !about.is_empty() {
                            ui.label(RichText::new(about.join(", ")).weak());
                        }
                        name
                    });
                    if let Some(description) = &parameter.description {
                        heading.response.on_hover_text(description);
                    }
                    let field = self.field(ui, heading.inner, &key, &current, &default, false);
                    let mine: Vec<&str> = problems
                        .iter()
                        .filter(|p| {
                            p.parameter
                                .as_deref()
                                .is_some_and(|n| n.eq_ignore_ascii_case(&parameter.name))
                        })
                        .map(|p| p.message.as_str())
                        .collect();
                    for message in &mine {
                        ui.colored_label(error, *message);
                    }
                    let mut chosen = field.committed;
                    if parameter.file {
                        ui.horizontal(|ui| {
                            if ui
                                .button("Browse…")
                                .on_hover_text("Pick the file (a sketch's .ino, a .cpp, a .hex)")
                                .clicked()
                            {
                                let saved = document.path().is_some().then(|| document.folder());
                                let mut dialog = rfd::FileDialog::new()
                                    .add_filter("Sketches and firmware", FIRMWARE_FILES)
                                    .add_filter("All files", &["*"]);
                                if let Some(dir) = &saved {
                                    dialog = dialog.set_directory(dir);
                                }
                                if let Some(path) = dialog.pick_file() {
                                    chosen = Some(file_value(&path, saved.as_deref()));
                                }
                            }
                            let named = !current.trim().is_empty();
                            if ui
                                .add_enabled(named, egui::Button::new("Edit"))
                                .on_hover_text("Open the file in the system's editor for it")
                                .clicked()
                            {
                                let path = document.folder().join(current.trim());
                                self.open_failed =
                                    open_in_editor(&path).err().map(|e| (key.clone(), e));
                            }
                        });
                        if let Some((k, e)) = &self.open_failed
                            && *k == key
                        {
                            ui.colored_label(error, e);
                        }
                    }
                    if let Some(value) = chosen {
                        let name = parameter.name.clone();
                        document.change(format!("Set {name}"), |s| {
                            if let Some(p) = s.part_mut(id) {
                                p.parameters.retain(|k, _| !k.eq_ignore_ascii_case(&name));
                                let value = value.trim();
                                if !value.is_empty() {
                                    p.parameters.insert(name, value.to_string());
                                }
                            }
                        });
                    }
                }
            }
        }
    }
}

/// The kinds of file Browse… offers first for a file parameter: sketches, source code,
/// and built firmware.
const FIRMWARE_FILES: &[&str] = &["ino", "cpp", "c", "hex", "eep"];

/// A file picked for a parameter, as the schematic stores it: relative to the
/// schematic's folder `saved` (with `/`, so that the file reads the same everywhere)
/// when the file is inside it, else absolute; absolute too while the schematic has no
/// file of its own yet (`saved` is `None`).
pub(crate) fn file_value(path: &std::path::Path, saved: Option<&std::path::Path>) -> String {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let inside = saved
        .and_then(|dir| std::path::absolute(dir).ok())
        .and_then(|dir| {
            absolute
                .strip_prefix(dir)
                .ok()
                .map(std::path::Path::to_path_buf)
        });
    match inside {
        Some(relative) => relative
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/"),
        None => absolute.display().to_string(),
    }
}

/// The program, and its arguments, that open `path` in the system's editor for it.
pub(crate) fn editor_command(path: &std::path::Path) -> (&'static str, Vec<std::ffi::OsString>) {
    if cfg!(windows) {
        // Explorer opens a file with the program set for its kind, and no shell reads
        // the path (a `&` or a `%` in it is a character of the name, not a command). It
        // needs `\` between the parts: a parameter stores `/`.
        let path = path.as_os_str().to_string_lossy().replace('/', "\\");
        return ("explorer", vec![path.into()]);
    }
    let path = path.as_os_str().to_os_string();
    if cfg!(target_os = "macos") {
        ("open", vec![path])
    } else {
        ("xdg-open", vec![path])
    }
}

/// Opens `path` in the system's editor for it (without waiting for it).
fn open_in_editor(path: &std::path::Path) -> Result<(), String> {
    if !path.exists() {
        return Err(format!("`{}` does not exist", path.display()));
    }
    let (program, args) = editor_command(path);
    std::process::Command::new(program)
        .args(args)
        .spawn()
        .map(drop)
        .map_err(|e| format!("cannot open `{}`: {e}", path.display()))
}

#[cfg(test)]
mod file_tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn a_picked_file_is_stored_relative_to_the_schematic() {
        let dir = std::env::temp_dir().join("simf-props-file");
        let inside = dir.join("blink").join("blink.ino");
        assert_eq!(file_value(&inside, Some(&dir)), "blink/blink.ino");
        assert_eq!(file_value(&dir.join("a.hex"), Some(&dir)), "a.hex");
        // Outside the folder, or before the schematic is saved: absolute.
        let outside = std::env::temp_dir().join("elsewhere").join("x.hex");
        let absolute = std::path::absolute(&outside).unwrap().display().to_string();
        assert_eq!(file_value(&outside, Some(&dir)), absolute);
        assert_eq!(file_value(&outside, None), absolute);
        assert_eq!(
            file_value(&inside, None),
            std::path::absolute(&inside).unwrap().display().to_string()
        );
    }

    #[test]
    fn the_system_editor_is_asked_to_open_the_file() {
        let (program, args) = editor_command(Path::new("R&D %x%/blink.ino"));
        assert_eq!(args.len(), 1);
        let path = args[0].to_string_lossy().into_owned();
        if cfg!(windows) {
            // The name as it is, with no shell to read `&` or `%`.
            assert_eq!(program, "explorer");
            assert_eq!(path, "R&D %x%\\blink.ino");
        } else {
            assert_eq!(path, "R&D %x%/blink.ino");
            assert!(program == "open" || program == "xdg-open");
        }
        assert!(open_in_editor(Path::new("no/such/file.ino")).is_err());
    }
}
