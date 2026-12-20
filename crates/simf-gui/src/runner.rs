//! The window's parts for running simulations: Simulate › Advanced analysis… and Run
//! for…, a netlist edited as text, and the problems a run reports, with what they point
//! at.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use eframe::egui::{self, Align2, RichText, TextStyle};
use simf_netlist::{ParseError, RunError};
use simf_schematic::{Connectivity, Generated, ItemId, LineSource, Schematic, SchematicError};

use crate::run::sheet::{PART_SLOT, line_items, shown_message};
use crate::run::{Analysis, Fields, Spacing, named_items};

// ---------------------------------------------------------------------------------
// Problems
// ---------------------------------------------------------------------------------

/// Something a run reported: an error, or a warning.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunProblem {
    /// What it says.
    pub message: String,
    /// The parts and wires it is about.
    pub items: BTreeSet<ItemId>,
    /// Whether it is about the simulation command.
    pub command: bool,
    /// The line of a netlist edited as text it is about (1-based).
    pub line: Option<usize>,
    /// A warning, not an error.
    pub warning: bool,
}

impl RunProblem {
    pub(crate) fn new(message: String) -> Self {
        Self {
            message,
            items: BTreeSet::new(),
            command: false,
            line: None,
            warning: false,
        }
    }
}

/// A mistake of the schematic itself, which stops its netlist from being written.
pub fn schematic_problem(problem: &simf_schematic::Problem) -> RunProblem {
    let mut found = RunProblem::new(problem.message.clone());
    found.items.extend(problem.item);
    found
}

/// A problem as Messages shows it: a failed compile's message (its first
/// line, then the compiler's lines, such as `sketch.ino:5:3: error: …`) as one problem
/// a line, each about what the whole is about (the part whose firmware it is); any
/// other problem as it is.
pub fn listed(problem: RunProblem) -> Vec<RunProblem> {
    let mut lines = problem.message.lines().filter(|l| !l.trim().is_empty());
    let Some(first) = lines.next() else {
        return vec![problem];
    };
    if !first.contains("could not compile") {
        return vec![problem];
    }
    std::iter::once(first)
        .chain(lines)
        .map(|line| RunProblem {
            message: line.trim_end().to_string(),
            // The compiler's warnings stay warnings.
            warning: problem.warning || line.contains(": warning: "),
            ..problem.clone()
        })
        .collect()
}

/// The worker's own failure (a bug in SimF).
pub fn crash_problem(message: &str) -> RunProblem {
    RunProblem::new(format!(
        "the simulation failed unexpectedly (a bug in SimF; please report it): {message}"
    ))
}

/// What a schematic's netlist was, for problems: its text's line map and its nets.
pub struct Origin<'a> {
    /// The schematic.
    pub schematic: &'a Schematic,
    /// Its netlist.
    pub generated: &'a Generated,
}

impl Origin<'_> {
    fn connectivity(&self) -> &Connectivity {
        &self.generated.connectivity
    }

    fn source(&self, line: usize) -> Option<LineSource> {
        self.generated.source(line)
    }
}

/// The problem a netlist that could not be read is: from a schematic (`origin`), about
/// its part or command, as `simf_schematic` words it; else about its line.
pub fn parse_problem(error: ParseError, origin: Option<&Origin<'_>>) -> RunProblem {
    let Some(origin) = origin else {
        let line = (error.file.is_none() && error.line > 0).then_some(error.line);
        let mut problem = RunProblem::new(error.to_string());
        problem.line = line;
        return problem;
    };
    let source = if error.file.is_none() {
        origin.source(error.line)
    } else {
        None
    };
    let part = match source {
        Some(LineSource::Part(id)) => origin.schematic.part(id).map(|p| p.name.clone()),
        _ => None,
    };
    // The part's name goes in after the run's names are shown (it is one already).
    let shown_part = part.clone();
    let part = part.map(|_| PART_SLOT.to_string());
    let found = line_items(source);
    let message = SchematicError::Netlist {
        error,
        source,
        part,
        generated: Box::new(origin.generated.clone()),
    }
    .to_string();
    let message = shown_message(
        &message,
        origin.schematic,
        Some(origin.connectivity()),
        shown_part.as_deref(),
    );
    let mut problem = RunProblem::new(message);
    problem.items = found.items;
    problem.command = found.command;
    problem.items.extend(named_items(
        &problem.message,
        origin.schematic,
        Some(origin.connectivity()),
    ));
    problem
}

/// The line of the netlist a run error is about, if one.
fn error_line(error: &RunError) -> Option<usize> {
    match error {
        RunError::Build(e) => Some(e.line),
        RunError::Analysis { line, .. } | RunError::InvalidOption { line, .. } => Some(*line),
        RunError::InvalidStep { line, .. } => Some(*line),
        RunError::Stepped { error, .. } => error_line(error),
        RunError::Parse(e) => (e.file.is_none()).then_some(e.line),
        _ => None,
    }
    .filter(|&l| l > 0)
}

/// The problem a failed run is: about the line it names (in a schematic, the part or
/// the command that line is), and about the parts and nets its message names.
pub fn run_problem(error: &RunError, origin: Option<&Origin<'_>>) -> RunProblem {
    about_line(error.to_string(), error_line(error), origin)
}

/// A problem whose message may name `line` of the netlist run: in a text netlist the
/// line is kept (to jump to); in a schematic "line N: " becomes the part, command or
/// directive written on that line.
fn about_line(mut message: String, line: Option<usize>, origin: Option<&Origin<'_>>) -> RunProblem {
    let Some(origin) = origin else {
        let mut problem = RunProblem::new(message);
        problem.line = line;
        return problem;
    };
    let source = line.and_then(|l| origin.source(l));
    // The part the line is, put in after the run's names are shown (it is one already).
    let mut part = None;
    // "line 7: …" names a line of a netlist the user never sees: say what it is.
    if let Some(l) = line {
        let what = match source {
            Some(LineSource::Command) => origin
                .generated
                .text
                .lines()
                .nth(l - 1)
                .map(|line| format!("{}: ", simf_schematic::analysis_named(line))),
            Some(LineSource::Part(id)) => origin.schematic.part(id).map(|p| {
                part = Some(p.name.clone());
                format!("part `{PART_SLOT}`: ")
            }),
            Some(LineSource::Directive(i)) => Some(format!("directive {}: ", i + 1)),
            _ => None,
        };
        if let Some(what) = what {
            message = message.replacen(&format!("line {l}: "), &what, 1);
        }
    }
    // The run names parts by their netlist names (`XLED1`): say the names shown.
    let message = shown_message(
        &message,
        origin.schematic,
        Some(origin.connectivity()),
        part.as_deref(),
    );
    let found = line_items(source);
    let mut problem = RunProblem::new(message);
    problem.items = found.items;
    problem.command = found.command;
    problem.items.extend(named_items(
        &problem.message,
        origin.schematic,
        Some(origin.connectivity()),
    ));
    problem
}

/// A warning of a run, about the line it starts with ("line N: ", a line of the netlist
/// run) and the items it names.
pub fn warning(message: &str, origin: Option<&Origin<'_>>) -> RunProblem {
    let line = message
        .strip_prefix("line ")
        .and_then(|rest| rest.split_once(": "))
        .and_then(|(n, _)| n.parse::<usize>().ok())
        .filter(|&n| n > 0);
    let mut problem = about_line(message.to_string(), line, origin);
    problem.warning = true;
    problem
}

// ---------------------------------------------------------------------------------
// Simulate › Advanced analysis…
// ---------------------------------------------------------------------------------

/// What the dialog's buttons said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DialogAnswer {
    /// Still open.
    Open,
    /// Closed without a change.
    Cancel,
    /// Run: save this command in the schematic and run it.
    Command(String),
    /// Clear: the schematic has no command any more (Play's default again).
    Clear,
}

/// Simulate › Advanced analysis…: the schematic's simulation command (`.op`, `.dc`,
/// `.ac`, `.tran`, or one typed as text), which Run saves and runs.
#[derive(Debug, Clone, PartialEq)]
pub struct CommandDialog {
    /// The fields.
    pub fields: Fields,
    /// The command as text, when it has a form the fields do not write.
    pub text: Option<String>,
    /// Whether the schematic has a command, which Clear removes.
    pub has_command: bool,
}

impl CommandDialog {
    /// A dialog showing `command` (empty: none yet, the default transient's fields).
    pub fn new(command: &str) -> Self {
        let has_command = !command.trim().is_empty();
        let shown = if has_command {
            command
        } else {
            simf_schematic::DEFAULT_TRANSIENT
        };
        match Fields::read(shown) {
            Some(fields) => Self {
                fields,
                text: None,
                has_command,
            },
            None => Self {
                fields: Fields::default(),
                text: Some(command.to_string()),
                has_command,
            },
        }
    }

    /// The command OK would write, or why it cannot.
    pub fn result(&self) -> Result<String, Vec<String>> {
        match &self.text {
            Some(text) if text.trim().is_empty() => Err(vec!["The command is empty".into()]),
            Some(text) => Ok(text.trim().to_string()),
            None => {
                let problems = self.fields.problems();
                if problems.is_empty() {
                    Ok(self.fields.text())
                } else {
                    Err(problems)
                }
            }
        }
    }

    /// Draws it; `sources` are the schematic's sources, for a DC sweep.
    pub fn show(&mut self, ctx: &egui::Context, sources: &[String]) -> DialogAnswer {
        let mut answer = DialogAnswer::Open;
        let modal = egui::Modal::new(egui::Id::unique("simulation command")).show(ctx, |ui| {
            ui.heading("Advanced analysis");
            ui.label(
                RichText::new(
                    "Play (F5) needs none of this. Run saves the analysis with the circuit \
                     and runs it now.",
                )
                .color(crate::theme::WEAK),
            );
            ui.add_space(4.0);
            if let Some(text) = &mut self.text {
                let label =
                    ui.label("This command has a form the fields do not write; edit it as text:");
                ui.add(
                    egui::TextEdit::singleline(text)
                        .font(TextStyle::Monospace)
                        .desired_width(360.0)
                        .id_salt("command text"),
                )
                .labelled_by(label.id);
                if ui.button("Use the fields instead").clicked() {
                    self.text = None;
                }
            } else {
                self.fields_ui(ui, sources);
            }
            ui.add_space(6.0);
            let result = self.result();
            match &result {
                Ok(command) => {
                    ui.label(RichText::new(command).monospace().strong());
                }
                Err(problems) => {
                    for p in problems {
                        ui.colored_label(ui.visuals().error_fg_color, p);
                    }
                }
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(result.is_ok(), egui::Button::new("Run"))
                    .on_hover_text("Save the analysis with the circuit and run it")
                    .clicked()
                    && let Ok(command) = result
                {
                    answer = DialogAnswer::Command(command);
                }
                if ui.button("Cancel").clicked() {
                    answer = DialogAnswer::Cancel;
                }
                if self.has_command
                    && ui
                        .button("Clear")
                        .on_hover_text(format!(
                            "Remove the circuit's analysis: Play and simf run use {} again",
                            simf_schematic::DEFAULT_TRANSIENT
                        ))
                        .clicked()
                {
                    answer = DialogAnswer::Clear;
                }
            });
        });
        if answer == DialogAnswer::Open && modal.should_close() {
            answer = DialogAnswer::Cancel;
        }
        answer
    }

    fn fields_ui(&mut self, ui: &mut egui::Ui, sources: &[String]) {
        let f = &mut self.fields;
        ui.horizontal(|ui| {
            for a in Analysis::ALL {
                ui.selectable_value(&mut f.analysis, a, a.title());
            }
        });
        ui.separator();
        let field = |ui: &mut egui::Ui, label: &str, value: &mut String, hint: &str| {
            let name = ui.label(label);
            ui.add(
                egui::TextEdit::singleline(value)
                    .hint_text(hint)
                    .desired_width(120.0)
                    .id_salt(label),
            )
            .labelled_by(name.id);
            ui.end_row();
        };
        egui::Grid::new("command fields")
            .num_columns(2)
            .spacing([12.0, 6.0])
            .show(ui, |ui| match f.analysis {
                Analysis::Tran => {
                    field(ui, "Stop time", &mut f.stop, "10m");
                    field(ui, "Time step", &mut f.step, "automatic");
                    field(ui, "Start recording at", &mut f.start, "0");
                    field(ui, "Largest step", &mut f.max_step, "no limit");
                    ui.label("");
                    ui.checkbox(&mut f.uic, "Skip the operating point (uic)");
                    ui.end_row();
                }
                Analysis::Ac => {
                    ui.label("Spacing");
                    ui.horizontal(|ui| {
                        for s in Spacing::ALL {
                            ui.selectable_value(&mut f.spacing, s, s.keyword());
                        }
                    });
                    ui.end_row();
                    let points = f.spacing.points_label();
                    field(ui, points, &mut f.points, "20");
                    field(ui, "First frequency", &mut f.fstart, "1");
                    field(ui, "Last frequency", &mut f.fstop, "1meg");
                }
                Analysis::Dc => {
                    let name = ui.label("Source");
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut f.source)
                                .desired_width(80.0)
                                .id_salt("dc source"),
                        )
                        .labelled_by(name.id);
                        egui::ComboBox::from_id_salt("dc sources")
                            .selected_text("pick")
                            .show_ui(ui, |ui| {
                                for s in sources {
                                    ui.selectable_value(&mut f.source, s.clone(), s);
                                }
                            });
                    });
                    ui.end_row();
                    field(ui, "From", &mut f.from, "0");
                    field(ui, "To", &mut f.to, "5");
                    field(ui, "Step", &mut f.by, "0.1");
                }
                Analysis::Op => {
                    ui.label("The DC operating point: its values are written on the schematic.");
                    ui.end_row();
                }
            });
    }
}

// ---------------------------------------------------------------------------------
// Simulate › Run for…
// ---------------------------------------------------------------------------------

/// What Run for…'s buttons said.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RunForAnswer {
    /// Still open.
    Open,
    /// Closed without running.
    Cancel,
    /// Run for this many seconds.
    Run(f64),
}

/// Simulate › Run for…: how long a transient to run, as fast as it can.
#[derive(Debug, Clone, PartialEq)]
pub struct RunForDialog {
    /// The time as typed, in engineering units (`500m`, `2`).
    pub text: String,
    /// The fastest sine the schematic's signal generators make, in hertz: a run long for
    /// it is said before it runs.
    pub sine: Option<f64>,
    /// Whether the field has had the keys yet.
    focused: bool,
}

impl RunForDialog {
    /// A dialog showing `text`.
    pub fn new(text: &str) -> Self {
        Self {
            text: text.to_string(),
            sine: None,
            focused: false,
        }
    }

    /// The time Run would run, in seconds, or why it cannot.
    pub fn seconds(&self) -> Result<f64, String> {
        let text = self.text.trim();
        match simf_netlist::parse_value(text) {
            _ if text.is_empty() => Err("Give a time, such as 500m or 2".into()),
            Some(t) if t.is_finite() && t > 0.0 => Ok(t),
            Some(t) if !t.is_finite() => Err(format!("`{text}` is too large a time")),
            Some(_) => Err("The time is more than 0".into()),
            None => Err(format!("`{text}` is not a time: write 500m, 2 or 10u")),
        }
    }

    /// Draws it. Enter runs, as Run does.
    pub fn show(&mut self, ctx: &egui::Context) -> RunForAnswer {
        let mut answer = RunForAnswer::Open;
        let modal = egui::Modal::new(egui::Id::unique("run for")).show(ctx, |ui| {
            ui.heading("Run for");
            ui.label(
                RichText::new(
                    "A transient of this length, run as fast as it can; its results go \
                     to Graphs.",
                )
                .color(crate::theme::WEAK),
            );
            ui.add_space(4.0);
            let seconds = self.seconds();
            let field = ui
                .horizontal(|ui| {
                    let label = ui.label("Time (s)");
                    let field = ui
                        .add(
                            egui::TextEdit::singleline(&mut self.text)
                                .hint_text("1")
                                .desired_width(120.0)
                                .id_salt("run for time"),
                        )
                        .labelled_by(label.id);
                    if let Ok(t) = &seconds {
                        ui.label(
                            RichText::new(crate::waves::scale::engineering(*t, "s"))
                                .color(crate::theme::WEAK),
                        );
                    }
                    field
                })
                .inner;
            // Until the field has the keys once (a modal's first frame only sizes it).
            if !self.focused {
                field.request_focus();
                self.focused = field.has_focus();
            }
            if let Err(why) = &seconds {
                ui.colored_label(ui.visuals().error_fg_color, why);
            }
            if let Some(note) = seconds
                .as_ref()
                .ok()
                .and_then(|&t| crate::run::generator::long_run_note(self.sine, t))
            {
                ui.colored_label(crate::theme::WARN, note);
            }
            let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let run = ui.add_enabled(seconds.is_ok(), egui::Button::new("Run"));
                if (run.clicked() || enter)
                    && let Ok(t) = seconds
                {
                    answer = RunForAnswer::Run(t);
                }
                if ui.button("Cancel").clicked() {
                    answer = RunForAnswer::Cancel;
                }
            });
        });
        if answer == RunForAnswer::Open && modal.should_close() {
            answer = RunForAnswer::Cancel;
        }
        answer
    }
}

// ---------------------------------------------------------------------------------
// A netlist edited as text
// ---------------------------------------------------------------------------------

/// A netlist file open as text.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TextNetlist {
    /// Its file, once saved or opened.
    pub path: Option<PathBuf>,
    /// The text.
    pub text: String,
    saved: String,
    /// The line an error is about (1-based), marked in the margin.
    pub mark: Option<usize>,
    /// Whether the next frame scrolls to the marked line and puts the cursor there.
    jump: bool,
}

impl TextNetlist {
    /// The netlist in `path`, read as SimF reads netlists (UTF-8, or LTspice's UTF-16).
    pub fn open(path: &Path) -> std::io::Result<Self> {
        let text = crate::waves::load::decode(&std::fs::read(path)?);
        Ok(Self {
            path: Some(path.to_path_buf()),
            saved: text.clone(),
            text,
            mark: None,
            jump: false,
        })
    }

    /// Whether the text changed since it was opened or saved.
    pub fn is_dirty(&self) -> bool {
        self.text != self.saved
    }

    /// The folder its files are looked up in: its own, or the working folder.
    pub fn folder(&self) -> PathBuf {
        match self.path.as_deref().and_then(Path::parent) {
            Some(dir) if !dir.as_os_str().is_empty() => dir.to_path_buf(),
            _ => PathBuf::from("."),
        }
    }

    /// Writes it to `path`, which becomes its file.
    pub fn save_as(&mut self, path: &Path) -> std::io::Result<()> {
        std::fs::write(path, &self.text)?;
        self.path = Some(path.to_path_buf());
        self.saved = self.text.clone();
        Ok(())
    }

    /// Marks line `line` (1-based) and shows it.
    pub fn mark_line(&mut self, line: usize) {
        self.mark = Some(line);
        self.jump = true;
    }

    /// Draws the text with line numbers in the margin; `label` names it.
    pub fn show(&mut self, ui: &mut egui::Ui, label: egui::Id) {
        let font = TextStyle::Monospace.resolve(ui.style());
        let lines = self.text.split('\n').count();
        let digits = lines.to_string().len().max(3);
        let gutter = ui.fonts_mut(|f| f.glyph_width(&font, '0')) * digits as f32 + 12.0;
        let (weak, error) = (ui.visuals().weak_text_color(), ui.visuals().error_fg_color);
        egui::ScrollArea::both()
            .id_salt("netlist text")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.horizontal_top(|ui| {
                    ui.add_space(gutter);
                    let output = egui::TextEdit::multiline(&mut self.text)
                        .font(TextStyle::Monospace)
                        .code_editor()
                        .desired_width(f32::INFINITY)
                        .desired_rows(24)
                        .lock_focus(true)
                        .id_salt("netlist editor")
                        .show(ui);
                    output.response.response.clone().labelled_by(label);
                    if output.response.changed() {
                        self.mark = None;
                    }
                    let painter = ui.painter();
                    let left = output.response.rect.left() - 6.0;
                    let mut index = 0;
                    let mut mark_rect = None;
                    for (n, line) in self.text.split('\n').enumerate() {
                        let rect = output
                            .galley
                            .pos_from_cursor(egui::text::CCursor::new(index))
                            .translate(output.galley_pos.to_vec2());
                        let marked = self.mark == Some(n + 1);
                        if marked {
                            mark_rect = Some((rect, index));
                        }
                        painter.text(
                            egui::pos2(left, rect.center().y),
                            Align2::RIGHT_CENTER,
                            (n + 1).to_string(),
                            font.clone(),
                            if marked { error } else { weak },
                        );
                        index += line.chars().count() + 1;
                    }
                    if self.jump
                        && let Some((rect, index)) = mark_rect
                    {
                        self.jump = false;
                        ui.scroll_to_rect(rect.expand(40.0), Some(egui::Align::Center));
                        let mut state = output.state;
                        let at = egui::text::CCursor::new(index);
                        state
                            .cursor
                            .set_char_range(Some(egui::text::CCursorRange::one(at)));
                        state.store(ui.ctx(), output.response.id);
                        output.response.request_focus();
                    }
                });
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_compile_is_listed_a_line_a_problem() {
        let mut problem = RunProblem::new(
            "part `XUNO`: arduino-cli could not compile `blink.ino` for arduino:avr:uno \
             (arduino-cli 1.1.1):\n\
             C:/s/blink.ino:5:3: error: expected ';' before '}' token\n\
             \n\
             C:/s/blink.ino:2:7: warning: unused variable 'x'\n"
                .into(),
        );
        problem.items.insert(ItemId(4));
        let listed = listed(problem);
        let messages: Vec<&str> = listed.iter().map(|p| p.message.as_str()).collect();
        assert_eq!(
            messages,
            [
                "part `XUNO`: arduino-cli could not compile `blink.ino` for arduino:avr:uno (arduino-cli 1.1.1):",
                "C:/s/blink.ino:5:3: error: expected ';' before '}' token",
                "C:/s/blink.ino:2:7: warning: unused variable 'x'",
            ]
        );
        assert!(listed.iter().all(|p| p.items.contains(&ItemId(4))));
        assert_eq!(
            listed.iter().map(|p| p.warning).collect::<Vec<_>>(),
            [false, false, true]
        );
        // Any other problem, of one line or more, stays whole.
        let other = RunProblem::new("line one\nline two".into());
        assert_eq!(listed_one(other.clone()), other);
    }

    fn listed_one(problem: RunProblem) -> RunProblem {
        let mut all = listed(problem);
        assert_eq!(all.len(), 1);
        all.remove(0)
    }
}
