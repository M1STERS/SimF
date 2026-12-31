//! The property panel: what is selected, and its values to edit. A field's change is
//! one undo step, made when the field is left (Enter, Tab, or a click elsewhere).
//! Parameters are checked as the netlist checks them, with its messages.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;

use eframe::egui::{self, RichText};
use simf_components::{Parameter, ParameterKind};
use simf_netlist::arduino::{CompileError, check_folder, is_source};
use simf_netlist::{ParameterProblem, check_parameters};
use simf_schematic::{
    Catalog, Document, Item, ItemId, Part, PartKind, Rotation, SheetText, TextSize,
    label_name_problem, name_problem,
};

use crate::app::is_cargo;
use crate::code::new_program::Kind;
use crate::editor::Editor;
use crate::theme;

/// The text of the fields being edited, until they are left.
#[derive(Debug, Default)]
pub struct Properties {
    /// Field key to the text typed so far.
    edits: HashMap<String, String>,
    /// The selection the fields belong to.
    selection: BTreeSet<ItemId>,
    /// The folders, after the schematic's own, where included files are looked up.
    libraries: Vec<PathBuf>,
    /// Why Edit could not open a file parameter's file, or why the folder picked for it
    /// was refused: the field's key and the reason.
    open_failed: Option<(String, String)>,
    /// The last check of a part's parameters: the document's revision, the part, the
    /// values given, and what was found (included files are not read every frame).
    checked: Option<Checked>,
    /// The signal Plot in Graphs asked for, until the window takes it.
    plot: Option<String>,
    /// The meter Plot in Graphs asked for, until the window takes it.
    plot_meter: Option<ItemId>,
    /// What the selected oscilloscope reads, as the window gives it each frame.
    scope: Option<ScopeView>,
    /// The scope whose panel Show its panel asked for, until the window takes it.
    show_scope: Option<ItemId>,
    /// The part whose program Edit code asked for.
    edit_code: Option<ItemId>,
    /// The part New… asked to make a program for.
    new_program: Option<ItemId>,
    /// What the panel says of the circuit, as the window gives it each frame.
    circuit: CircuitView,
    /// What the circuit's own buttons asked for, until the window takes it.
    circuit_ask: Option<CircuitAsk>,
}

/// What the panel says of the circuit when nothing is selected, beside what is in its
/// schematic.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CircuitView {
    /// The file's name, once it has one.
    pub file: Option<String>,
    /// Whether its properties and its analysis can be changed now (not during a run).
    pub can_change: bool,
}

/// A dialog of the circuit's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CircuitAsk {
    /// File › Circuit properties….
    Properties,
    /// Simulate › Advanced analysis….
    Analysis,
}

/// What the panel shows for an oscilloscope: the window works out its channels.
#[derive(Debug, Clone, PartialEq)]
pub struct ScopeView {
    /// The scope.
    pub part: ItemId,
    /// What each channel reads, in words (`A: V(out)`, `B: not connected`).
    pub channels: Vec<String>,
    /// Whether its panel is in a window of its own.
    pub popped: bool,
}

/// What the panel shows for a meter: the window works out its reading.
#[derive(Debug, Clone, PartialEq)]
pub struct MeterView {
    /// The meter.
    pub part: ItemId,
    /// Its reading (`2.5 V`) and what it was taken over, or why there is none.
    pub reading: Result<(String, String), String>,
}

/// What the panel shows for a probe: the window works it out from the netlist.
#[derive(Debug, Clone, PartialEq)]
pub struct ProbeView {
    /// Whether it is a voltage probe (else a current probe).
    pub voltage: bool,
    /// What it reads (`V(out)`), or why it reads nothing.
    pub reads: Result<String, String>,
    /// The signal Plot in Graphs plots, if any.
    pub signal: Option<String>,
    /// Its value now in words (`V(out) = 2.35 V now`), or why there is none; none when
    /// it reads nothing.
    pub value: Option<String>,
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

    /// Drops what was typed in the circuit's fields and not entered (the dialog closed).
    pub fn forget_circuit_edits(&mut self) {
        for key in ["title", "directives"] {
            self.edits.remove(key);
        }
    }

    /// Whether a value is typed and not entered.
    pub fn is_typing(&self) -> bool {
        !self.edits.is_empty()
    }

    /// Keeps `text` in the field `key` (a value that cannot be used yet).
    fn keep(&mut self, key: &str, text: String) {
        self.edits.insert(key.to_string(), text);
    }

    /// The signal Plot in Graphs asked for, once.
    pub fn take_plot(&mut self) -> Option<String> {
        self.plot.take()
    }

    /// The meter Plot in Graphs asked for, once.
    pub fn take_plot_meter(&mut self) -> Option<ItemId> {
        self.plot_meter.take()
    }

    /// What the selected oscilloscope reads, for the next [`Properties::show`].
    pub fn set_scope(&mut self, scope: Option<ScopeView>) {
        self.scope = scope;
    }

    /// What the panel says of the circuit when nothing is selected.
    pub fn set_circuit(&mut self, circuit: CircuitView) {
        self.circuit = circuit;
    }

    /// The dialog that one of the circuit's buttons asked for, once.
    pub fn take_circuit_ask(&mut self) -> Option<CircuitAsk> {
        self.circuit_ask.take()
    }

    /// With nothing selected: the circuit's title, how many parts it has, its analysis,
    /// and the way to change them.
    fn nothing_selected(&mut self, ui: &mut egui::Ui, schematic: &simf_schematic::Schematic) {
        let colors = theme::of(ui.ctx());
        let weak = |ui: &mut egui::Ui, text: &str| {
            ui.label(RichText::new(text).color(colors.weak));
        };
        let title = schematic.title.trim();
        let file = self.circuit.file.as_deref();
        let name = match file {
            _ if !title.is_empty() => title,
            Some(file) => file,
            None => "New circuit",
        };
        ui.label(RichText::new(name).font(theme::bold_font(17.0)));
        if let Some(file) = file
            && file != name
        {
            weak(ui, file);
        }
        ui.label(match schematic.parts.len() {
            0 => "No parts yet".to_string(),
            1 => "1 part".to_string(),
            n => format!("{n} parts"),
        });
        ui.add_space(8.0);
        let command = schematic.command.trim();
        if command.is_empty() {
            weak(ui, "No analysis of its own: Play (F5) needs none.");
        } else {
            weak(ui, "Its analysis");
            ui.label(RichText::new(command).monospace());
        }
        ui.add_space(8.0);
        let buttons = [
            ("Circuit properties…", CircuitAsk::Properties),
            ("Advanced analysis…", CircuitAsk::Analysis),
        ];
        for (name, ask) in buttons {
            let size = egui::Vec2::new(ui.available_width(), 0.0);
            let button = egui::Button::new(name).min_size(size);
            if ui
                .add_enabled(self.circuit.can_change, button)
                .on_disabled_hover_text("Stop the run first")
                .clicked()
            {
                self.circuit_ask = Some(ask);
            }
        }
        ui.add_space(8.0);
        weak(
            ui,
            "Click a part on the sheet to see its values and change them.",
        );
    }

    /// The scope whose panel Show its panel asked for, once.
    pub fn take_show_scope(&mut self) -> Option<ItemId> {
        self.show_scope.take()
    }

    /// The part whose program Edit code asked to edit here, once.
    pub fn take_edit_code(&mut self) -> Option<ItemId> {
        self.edit_code.take()
    }

    /// The part New… asked to make a program for, once.
    pub fn take_new_program(&mut self) -> Option<ItemId> {
        self.new_program.take()
    }

    /// An oscilloscope's channels, and the key to its panel.
    fn scope(&mut self, ui: &mut egui::Ui, part: ItemId) {
        let colors = theme::of(ui.ctx());
        let Some(scope) = self.scope.clone().filter(|s| s.part == part) else {
            return;
        };
        ui.add_space(4.0);
        // A generator has no channels: only the key to its panel.
        if !scope.channels.is_empty() {
            ui.label("Its channels read");
            for line in &scope.channels {
                ui.label(RichText::new(line).monospace().color(colors.weak));
            }
        }
        let text = if scope.popped {
            "Bring its window to the front"
        } else {
            "Show its panel"
        };
        if ui.button(text).clicked() {
            self.show_scope = Some(part);
        }
    }

    /// Draws the panel for the document's selection. `probe` is what the selected
    /// probe reads, when one alone is selected.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        document: &mut Document,
        catalog: &Catalog,
        editor: &mut Editor,
        probe: Option<&ProbeView>,
        meter: Option<&MeterView>,
    ) {
        if *document.selection() != self.selection {
            self.selection = document.selection().clone();
            self.edits.clear();
        }
        let ids: Vec<ItemId> = self.selection.iter().copied().collect();
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| match ids.as_slice() {
                [] => self.nothing_selected(ui, document.schematic()),
                [id] => match document.schematic().item(*id) {
                    Some(Item::Part(part)) => {
                        let part = part.clone();
                        let meter = meter.filter(|m| m.part == part.id);
                        self.part(ui, document, catalog, &part, meter);
                    }
                    Some(Item::Label(label)) => {
                        let (id, name) = (label.id, label.name.clone());
                        ui.heading("Net label");
                        let label = ui.label("Name").id;
                        let field = self.field(ui, label, "label", &name, "wire name", false);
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
                    Some(Item::Text(text)) => {
                        let text = text.clone();
                        self.text(ui, document, &text);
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
                        ui.label(format!("at {} (0 V)", g.at));
                    }
                    Some(Item::Probe(_)) => {
                        if let Some(probe) = probe {
                            self.probe(ui, document, catalog, editor, probe);
                        }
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

    /// A title or a note: what it says, and how large.
    fn text(&mut self, ui: &mut egui::Ui, document: &mut Document, text: &SheetText) {
        let id = text.id;
        ui.heading("Text");
        let label = ui.label("What it says").id;
        let field = self.field(ui, label, "text", &text.text, "", true);
        let empty = field.text.trim().is_empty();
        if empty {
            ui.colored_label(ui.visuals().error_fg_color, "a text has no words");
        }
        let mut set = |label: &str, change: &dyn Fn(&mut SheetText)| {
            document.change(label, |s| {
                if let Some(t) = s.texts.iter_mut().find(|t| t.id == id) {
                    change(t);
                }
            });
        };
        if let Some(new) = field.committed {
            if empty {
                self.keep("text", new);
            } else {
                set("Edit text", &|t| t.text.clone_from(&new));
            }
        }
        let shown = |size: TextSize| match size {
            TextSize::Normal => "Normal",
            TextSize::Heading => "Heading",
            TextSize::Title => "Title",
        };
        let mut size = text.size;
        egui::ComboBox::from_label("size")
            .selected_text(shown(size))
            .show_ui(ui, |ui| {
                for s in TextSize::ALL {
                    ui.selectable_value(&mut size, s, shown(s));
                }
            });
        if size != text.size {
            set("Text size", &|t| t.size = size);
        }
        ui.label("It connects nothing and is not in the netlist.");
    }

    /// A probe: what it reads (or why nothing), Plot in Graphs, and for a voltage
    /// probe a turn of its tag.
    fn probe(
        &mut self,
        ui: &mut egui::Ui,
        document: &mut Document,
        catalog: &Catalog,
        editor: &mut Editor,
        probe: &ProbeView,
    ) {
        let colors = theme::of(ui.ctx());
        ui.label(
            RichText::new(if probe.voltage {
                "Voltage probe"
            } else {
                "Current probe"
            })
            .font(theme::bold_font(17.0)),
        );
        ui.add_space(4.0);
        match &probe.reads {
            Ok(reads) => {
                ui.horizontal(|ui| {
                    ui.label("Reads");
                    ui.label(RichText::new(reads).monospace().color(colors.told));
                });
            }
            Err(why) => {
                ui.colored_label(colors.warn, why);
            }
        }
        if let Some(value) = &probe.value {
            ui.label(RichText::new(value).monospace().color(colors.text));
        }
        ui.label(
            RichText::new(if probe.voltage {
                "Its value shows on the sheet during Play, and after a run."
            } else {
                "Its value shows on the sheet during Play, and after a run. The arrow \
                 shows which way a positive current flows."
            })
            .color(colors.weak),
        );
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let plot = ui.add_enabled(probe.signal.is_some(), egui::Button::new("Plot in Graphs"));
            if plot.clicked() {
                self.plot = probe.signal.clone();
            }
            if probe.voltage && ui.button("Turn tag").on_hover_text("R").clicked() {
                editor.rotate(document, catalog);
            }
            if ui.button("Delete").on_hover_text("Del").clicked() {
                editor.delete(document);
            }
        });
    }

    /// A meter's reading, what it was taken over, and Plot in Graphs.
    fn reading(&mut self, ui: &mut egui::Ui, meter: &MeterView) {
        let colors = theme::of(ui.ctx());
        ui.add_space(4.0);
        match &meter.reading {
            Ok((value, over)) => {
                ui.horizontal(|ui| {
                    ui.label("Reading");
                    ui.label(RichText::new(value).monospace().color(colors.told));
                });
                ui.label(RichText::new(over).color(colors.weak));
            }
            Err(why) => {
                ui.horizontal(|ui| {
                    ui.label("Reading");
                    ui.label(
                        RichText::new(crate::app::NO_READING)
                            .monospace()
                            .color(colors.weak),
                    );
                });
                ui.label(RichText::new(why).color(colors.weak));
            }
        }
        if ui.button("Plot in Graphs").clicked() {
            self.plot_meter = Some(meter.part);
        }
        ui.add_space(4.0);
    }

    /// The circuit's own values: its title and directives (File › Circuit properties…;
    /// the simulation command is in Simulate › Advanced analysis…).
    pub fn circuit(&mut self, ui: &mut egui::Ui, document: &mut Document) {
        let s = document.schematic().clone();
        let label = ui.label("Title").id;
        if let Some(title) = self
            .field(ui, label, "title", &s.title, "the file's name", false)
            .committed
        {
            document.change("Title", |s| s.title = title);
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
    fn part(
        &mut self,
        ui: &mut egui::Ui,
        document: &mut Document,
        catalog: &Catalog,
        part: &Part,
        meter: Option<&MeterView>,
    ) {
        let colors = theme::of(ui.ctx());
        let id = part.id;
        match &part.kind {
            PartKind::Element(e) => {
                ui.heading(crate::app::element_title(*e));
                // The note on its value, if it has one: "(value: its model)".
                let note = e
                    .description()
                    .split_once(" (")
                    .map(|(_, note)| note.trim_end_matches(')'));
                let what = match note {
                    Some(note) => format!("SPICE element {}; {note}", e.letter()),
                    None => format!("SPICE element {}", e.letter()),
                };
                ui.label(RichText::new(what).color(colors.weak));
            }
            PartKind::Component(c) => {
                let def = catalog.component(c).ok();
                let title = def
                    .as_ref()
                    .filter(|d| !d.title.is_empty())
                    .map_or(c.as_str(), |d| d.title.as_str());
                ui.heading(title);
                let mut what = format!("Component {c}");
                if let Some(def) = def.as_ref().filter(|d| !d.description.is_empty()) {
                    what = format!("{what}: {}", def.description);
                }
                ui.label(RichText::new(what).color(colors.weak));
            }
        }
        if let Some(meter) = meter {
            self.reading(ui, meter);
        }
        self.scope(ui, id);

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
                    let mut chosen = if parameter.choices.is_empty() {
                        self.field(ui, heading.inner, &key, &current, &default, false)
                            .committed
                    } else {
                        choice(ui, heading.inner, &key, parameter, &current, &default)
                    };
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
                    if parameter.file {
                        // A program is edited here; what is already built, or an EEPROM's
                        // contents, only outside.
                        let path = document.folder().join(current.trim());
                        let code = !current.trim().is_empty()
                            && parameter.name.eq_ignore_ascii_case("firmware")
                            && (is_source(&path) || is_cargo(&path));
                        if code
                            && ui
                                .add(theme::main_button(&colors, "Edit code"))
                                .on_hover_text("Edit the program in the Code tab")
                                .clicked()
                        {
                            self.edit_code = Some(id);
                        }
                        ui.horizontal_wrapped(|ui| {
                            if parameter.name.eq_ignore_ascii_case("firmware")
                                && !Kind::of(&def).is_empty()
                                && ui
                                    .button("New…")
                                    .on_hover_text("Make a new program beside the schematic")
                                    .clicked()
                            {
                                self.new_program = Some(id);
                            }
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
                            if parameter.folder
                                && ui
                                    .button("Folder…")
                                    .on_hover_text(
                                        "Pick a folder: a sketch's, or a Cargo project's",
                                    )
                                    .clicked()
                            {
                                let saved = document.path().is_some().then(|| document.folder());
                                let mut dialog = rfd::FileDialog::new();
                                if let Some(dir) = &saved {
                                    dialog = dialog.set_directory(dir);
                                }
                                if let Some(path) = dialog.pick_folder() {
                                    match folder_value(&path, saved.as_deref()) {
                                        Ok(value) => {
                                            self.open_failed = None;
                                            chosen = Some(value);
                                        }
                                        Err(e) => self.open_failed = Some((key.clone(), e)),
                                    }
                                }
                            }
                            let named = !current.trim().is_empty();
                            if ui
                                .add_enabled(named, egui::Button::new("Open outside"))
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

/// The list of a parameter chosen from `choices`, labelled by the widget `label`: the
/// name picked, or an empty value for the default's. `current` is what the part gives, a
/// name or a formula of its place in the list (from a netlist's `.param`), or nothing.
fn choice(
    ui: &mut egui::Ui,
    label: egui::Id,
    key: &str,
    parameter: &Parameter,
    current: &str,
    default: &str,
) -> Option<String> {
    let written = current.trim().trim_matches('"');
    let now = match written {
        "" => parameter.choice(default),
        name => parameter.choice(name),
    };
    let shown = |name: &str| name.replace('_', " ");
    let mut chosen = None;
    egui::ComboBox::from_id_salt(key)
        .selected_text(now.map_or(written.to_string(), |k| shown(&parameter.choices[k])))
        .show_ui(ui, |ui| {
            for (k, name) in parameter.choices.iter().enumerate() {
                if ui.selectable_label(now == Some(k), shown(name)).clicked() && now != Some(k) {
                    let is_default = parameter.choice(default) == Some(k);
                    chosen = Some(if is_default {
                        String::new()
                    } else {
                        name.clone()
                    });
                }
            }
        })
        .response
        .labelled_by(label);
    chosen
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
        // The schematic's own folder.
        Some(relative) if relative.as_os_str().is_empty() => ".".into(),
        Some(relative) => relative
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/"),
        None => absolute.display().to_string(),
    }
}

/// A folder picked for a parameter, as the schematic stores it ([`file_value`]), or why
/// it is refused: it is neither a Cargo project nor a sketch.
fn folder_value(
    folder: &std::path::Path,
    saved: Option<&std::path::Path>,
) -> Result<String, String> {
    if !folder.join("Cargo.toml").is_file()
        && let Err(e) = check_folder(folder)
    {
        return Err(match e {
            CompileError::NotSketch { main, .. } => format!(
                "`{}` is neither a Cargo project (it has no Cargo.toml) nor a sketch (it has no {main})",
                folder.display()
            ),
            e => e.to_string(),
        });
    }
    Ok(file_value(folder, saved))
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
pub(crate) fn open_in_editor(path: &std::path::Path) -> Result<(), String> {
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
    fn a_picked_folder_is_a_project_or_a_sketch() {
        let dir = std::env::temp_dir().join(format!("simf-props-folder-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for file in [
            "fw/Cargo.toml",
            "blink/blink.ino",
            "other/blink.ino",
            "sheet.simf",
        ] {
            let path = dir.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "").unwrap();
        }
        let picked =
            |folder: &str, saved: &str| folder_value(&dir.join(folder), Some(&dir.join(saved)));
        assert_eq!(picked("fw", ""), Ok("fw".into()));
        assert_eq!(picked("blink", ""), Ok("blink".into()));
        // The schematic's own folder: an empty value would be no firmware at all.
        assert_eq!(picked("blink", "blink"), Ok(".".into()));
        // Neither: refused, saying what was expected.
        for (folder, main) in [("other", "other.ino"), ("", "simf-props-folder-")] {
            let e = picked(folder, "").unwrap_err();
            assert!(e.contains("Cargo.toml") && e.contains(main), "{e}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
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
