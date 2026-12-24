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
    /// Where in a program's code it is, when a compiler said so and the file is there.
    pub place: Option<Place>,
    /// A warning, not an error.
    pub warning: bool,
}

/// A place in a program's code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    /// The file, as the compiler names it, from the folder it ran in.
    pub file: PathBuf,
    /// The line and the column, both from 1 (column 1 when only the line was given).
    pub line: usize,
    pub column: usize,
}

impl RunProblem {
    pub(crate) fn new(message: String) -> Self {
        Self {
            message,
            items: BTreeSet::new(),
            command: false,
            line: None,
            place: None,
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
/// other problem as it is. The code gcc shows under a line stays with it.
pub fn listed(problem: RunProblem) -> Vec<RunProblem> {
    let mut lines = problem.message.lines().filter(|l| !l.trim().is_empty());
    let Some(first) = lines.next() else {
        return vec![problem];
    };
    if first.contains("cargo could not build") {
        return cargo_listed(&problem);
    }
    if !first.contains("could not compile") {
        return vec![problem];
    }
    let mut blocks = vec![first.trim_end().to_string()];
    for line in lines {
        // The code it is about, and the `^` under it, go with the line above.
        match blocks.last_mut() {
            Some(said) if line.starts_with(' ') => {
                said.push('\n');
                said.push_str(line.trim_end());
            }
            _ => blocks.push(line.trim_end().to_string()),
        }
    }
    blocks
        .into_iter()
        .map(|message| RunProblem {
            // The compiler's warnings stay warnings.
            warning: problem.warning || message.contains(": warning: "),
            place: gcc_place(&message),
            message,
            ..problem.clone()
        })
        .collect()
}

/// A failed cargo build as Messages lists it: its first line, then each of cargo's
/// diagnostics (a line that starts `error` or `warning`, with the lines under it that
/// show where), one problem each, about what the whole is about; a warning stays one.
fn cargo_listed(problem: &RunProblem) -> Vec<RunProblem> {
    let mut lines = problem.message.lines();
    let mut blocks: Vec<String> = vec![lines.next().unwrap_or("").trim_end().to_string()];
    for line in lines.filter(|l| !is_progress(l)) {
        let starts = line.starts_with("error") || line.starts_with("warning");
        if starts || blocks.len() == 1 {
            if !line.trim().is_empty() {
                blocks.push(line.trim_end().to_string());
            }
        } else if let Some(block) = blocks.last_mut() {
            block.push('\n');
            block.push_str(line.trim_end());
        }
    }
    // cargo names files from the workspace's folder, or in full.
    let folders: Vec<PathBuf> = problem
        .message
        .split_once("cargo could not build `")
        .and_then(|(_, rest)| rest.split_once('`'))
        .map(|(folder, _)| Path::new(folder))
        .map(|f| vec![crate::cargo_project::workspace_root(f), f.to_path_buf()])
        .unwrap_or_default();
    blocks
        .into_iter()
        .map(|b| b.trim_end().to_string())
        .map(|message| RunProblem {
            warning: problem.warning || message.starts_with("warning"),
            place: cargo_place(&message, &folders),
            message,
            ..problem.clone()
        })
        .collect()
}

/// Whether `line` is one that cargo writes of its progress: a verb that ends at the
/// twelfth column (`   Compiling serde v1.0.228`).
fn is_progress(line: &str) -> bool {
    line.starts_with(' ')
        && line.split_at_checked(12).is_some_and(|(verb, rest)| {
            let verb = verb.trim_start();
            rest.starts_with(' ')
                && verb.starts_with(|c: char| c.is_ascii_uppercase())
                && verb.chars().all(|c| c.is_ascii_alphabetic())
        })
}

/// The place gcc's `line` starts with: `C:/s/blink.ino:5:3: error: …`, or only the line,
/// as its linker writes it. `None` without one, or if there is no such file.
fn gcc_place(line: &str) -> Option<Place> {
    fn place(line: &str) -> Option<Place> {
        // Each `:` may be a drive's, or in the message: the first with a number after it.
        line.match_indices(':').find_map(|(at, _)| {
            let (number, rest) = line[at + 1..].split_once(':')?;
            let number = number.parse().ok()?;
            let column = rest
                .split_once(':')
                .and_then(|(column, _)| column.parse().ok());
            Some(Place {
                file: PathBuf::from(line[..at].trim_start()),
                line: number,
                column: column.unwrap_or(1),
            })
        })
    }
    let mut place = place(line).filter(|p| p.line > 0 && p.file.is_file())?;
    // Arduino's gcc (7.3) counts a column in bytes; cargo, and the editor, in letters.
    if let Ok(text) = std::fs::read_to_string(&place.file)
        && let Some(line) = text.lines().nth(place.line - 1)
    {
        let before = line.floor_char_boundary(place.column.saturating_sub(1));
        if before < line.len() {
            place.column = line[..before].chars().count() + 1;
        }
    }
    Some(place)
}

/// The first place a diagnostic of cargo's shows (` --> src/main.rs:7:5`), its file from
/// the first of `folders` that has it.
fn cargo_place(message: &str, folders: &[PathBuf]) -> Option<Place> {
    let shown = message
        .lines()
        .find_map(|l| l.trim_start().strip_prefix("--> "))?;
    let mut parts = shown.trim_end().rsplitn(3, ':');
    let column = parts.next()?.parse().ok()?;
    let line = parts.next()?.parse().ok()?;
    let file = parts.next()?;
    folders
        .iter()
        .map(|f| f.join(file))
        .find(|f| f.is_file())
        .map(|file| Place { file, line, column })
}

/// The header a sketch's compile did not find, from what gcc says of it (`blink.ino:1:10:
/// fatal error: Servo.h: No such file or directory`).
pub fn missing_header(message: &str) -> Option<&str> {
    let (_, said) = message.lines().next()?.split_once(": fatal error: ")?;
    let header = said
        .trim_end()
        .strip_suffix(": No such file or directory")?;
    let kind = Path::new(header).extension()?;
    ["h", "hpp"].iter().any(|k| kind == *k).then_some(header)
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

/// The warnings of a run as Messages lists them: each as it is, but a microcontroller's
/// reads and writes of registers SimF does not model (an ESP32-C3's `esp_hal::init`
/// touches some 35) one line for the chip, which counts them by peripheral.
#[derive(Debug, Default)]
pub struct Warnings {
    groups: Vec<Unmodeled>,
}

/// One chip's registers SimF does not model, and where its line is.
#[derive(Debug)]
struct Unmodeled {
    chip: String,
    /// The first's own message, its time, and the line's place in the list.
    first: String,
    time: String,
    at: usize,
    /// What the line says now, to know it is still there.
    shown: String,
    /// Each peripheral (in the order first used) with how many.
    blocks: Vec<(String, usize)>,
}

impl Unmodeled {
    fn message(&self) -> String {
        let count: usize = self.blocks.iter().map(|(_, n)| n).sum();
        if count == 1 {
            return self.first.clone();
        }
        let blocks: Vec<String> = self
            .blocks
            .iter()
            .map(|(name, n)| format!("{name} {n}"))
            .collect();
        format!(
            "{}: the program used {count} registers SimF does not model, the first at \
             t = {} s: {}. Each reads what was last written (0 at first); `simf run` \
             lists each one",
            self.chip,
            self.time,
            blocks.join(", ")
        )
    }
}

/// The chip, time and peripheral of a warning about a register SimF does not model.
fn unmodeled(message: &str) -> Option<(&str, &str, &str)> {
    let (chip, rest) = message.split_once(": at t = ")?;
    let (time, rest) = rest.split_once(" s, the program ")?;
    let what = match rest.strip_prefix("read ") {
        Some(what) => what,
        None => rest.strip_prefix("wrote ")?.split_once(" to ")?.1,
    };
    if what.starts_with("the reserved peripheral address 0x") {
        return Some((chip, time, "reserved addresses"));
    }
    let (block, tail) = what.split_once(" at 0x")?;
    tail.contains(", which SimF does not model")
        .then_some((chip, time, block))
}

impl Warnings {
    /// Adds warning `message` of the run to `problems`, the list Messages shows.
    pub fn add(
        &mut self,
        problems: &mut Vec<RunProblem>,
        message: &str,
        origin: Option<&Origin<'_>>,
    ) {
        let Some((chip, time, block)) = unmodeled(message) else {
            problems.push(warning(message, origin));
            return;
        };
        // Its chip's line, if the list still has it where it was put.
        let group = self.groups.iter_mut().find(|g| g.chip == chip);
        let group = match group {
            Some(g) if problems.get(g.at).is_some_and(|p| p.message == g.shown) => g,
            _ => {
                self.groups.retain(|g| g.chip != chip);
                let line = warning(message, origin);
                let shown = line.message.clone();
                problems.push(line);
                self.groups.push(Unmodeled {
                    shown,
                    chip: chip.to_string(),
                    first: message.to_string(),
                    time: time.to_string(),
                    at: problems.len() - 1,
                    blocks: vec![(block.to_string(), 1)],
                });
                return;
            }
        };
        match group.blocks.iter_mut().find(|(name, _)| name == block) {
            Some((_, n)) => *n += 1,
            None => group.blocks.push((block.to_string(), 1)),
        }
        problems[group.at] = warning(&group.message(), origin);
        group.shown = problems[group.at].message.clone();
    }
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
             C:/s/blink.ino:5:3: error: expected ';' before '}' token\n   }\n   ^\n\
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
                "C:/s/blink.ino:5:3: error: expected ';' before '}' token\n   }\n   ^",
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

    /// A folder of its own for a test, its name with a space and a letter not in ASCII,
    /// with the files `files`.
    fn folder(test: &str, files: &[&str]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("simf ñ {test} {}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for file in files {
            let path = dir.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "").unwrap();
        }
        dir
    }

    fn places(message: String) -> Vec<Option<(PathBuf, usize, usize)>> {
        listed(RunProblem::new(message))
            .into_iter()
            .map(|p| p.place.map(|p| (p.file, p.line, p.column)))
            .collect()
    }

    #[test]
    fn a_column_of_gccs_counts_letters_not_their_bytes() {
        // As avr-gcc 7.3 says it: `foo` is the 31st character, at the 32nd byte.
        let dir = folder("gcc-bytes", &["blink/blink.ino"]);
        let path = dir.join("blink/blink.ino");
        std::fs::write(&path, "\nvoid f(){ const char*s=\"año\"; foo(); }\n").unwrap();
        let column = |at: &str| {
            let line = format!("{}:{at}: error: x", path.display());
            super::gcc_place(&line).unwrap().column
        };
        assert_eq!([column("2:32"), column("2:5"), column("9:4")], [31, 5, 4]);
    }

    #[test]
    fn a_compilers_line_says_where_it_is() {
        let dir = folder("gcc", &["blink/blink.ino", "blink/pins.h", "lib/S.h"]);
        // With this machine's drive, and a `..` in the path.
        let (d, up) = (dir.display(), dir.join("lib/../blink/pins.h"));
        let found = places(format!(
            "part `Uno1`: the firmware `blink`: arduino-cli could not compile `{d}/blink` for a:b:c (1):\n\
             {d}/blink/blink.ino: In function 'void setup()':\n\
             {d}/blink/blink.ino:5:3: error: expected ';' before '}}' token\n\
             {}:2:7: warning: unused\n\
             {d}/lib/S.h:12:10: fatal error: at 3:4: no\n\
             {d}/blink/blink.ino:9: undefined reference to `f'\n\
             {d}/blink/gone.h:1:1: error: x\n\
             error: 5:3: x\n\
             collect2.exe: error: ld returned 1 exit status\n",
            up.display()
        ));
        let ino = PathBuf::from(format!("{d}/blink/blink.ino"));
        assert_eq!(
            found,
            [
                None,
                None,
                Some((ino.clone(), 5, 3)),
                Some((up, 2, 7)),
                Some((PathBuf::from(format!("{d}/lib/S.h")), 12, 10)),
                Some((ino, 9, 1)),
                None,
                None,
                None,
            ]
        );
    }

    #[test]
    fn a_cargo_diagnostic_says_where_it_is_from_the_workspaces_folder() {
        let files = ["ws/fw/src/main.rs", "ws/fw/Cargo.toml", "dep/src/lib.rs"];
        let dir = folder("cargo", &files);
        std::fs::write(
            dir.join("ws/Cargo.toml"),
            "[workspace]\nmembers = [\"fw\"]\n",
        )
        .unwrap();
        std::fs::write(dir.join("ws/fw/Cargo.toml"), "[package]\nname = \"fw\"\n").unwrap();
        let project = dir.join("ws/fw");
        let dep = dir.join("dep/src/lib.rs");
        let found = places(format!(
            "part `C3`: cargo could not build `{}`:\n\
             error[E0425]: cannot find value `y`\n  --> fw/src/main.rs:7:5\n   |\n  --> fw/src/main.rs:1:1\n\n\
             warning: x\n --> {}:3:9\n\n\
             error: expected `=`\n --> Cargo.toml:2:4\n\n\
             error: y\n --> fw/src/gone.rs:3:9\n\n\
             error: could not compile `fw` (bin \"fw\") due to 1 previous error\n",
            project.display(),
            dep.display(),
        ));
        let root = std::path::absolute(dir.join("ws")).unwrap();
        assert_eq!(
            found,
            [
                None,
                Some((root.join("fw/src/main.rs"), 7, 5)),
                Some((dep, 3, 9)),
                Some((root.join("Cargo.toml"), 2, 4)),
                None,
                None,
            ]
        );
    }

    #[test]
    fn a_failed_cargo_build_is_listed_a_diagnostic_a_problem() {
        let mut problem = RunProblem::new(
            "part `XDevKit1`: cargo could not build `C:/p/blink`:\n    \
             Updating crates.io index\n  Downloaded x v1.0.0\n   Compiling x v1.0.0\n\
             warning: unused variable: `x`\n --> src/main.rs:5:9\n  |\n5 |     let x = 1;\n\n\
             \u{20}  Compiling blink v0.1.0 (C:/p/blink)\n\
             error[E0425]: cannot find value `y` in this scope\n --> src/main.rs:7:5\n\n\
             error: could not compile `blink` (bin \"blink\") due to 1 previous error\n"
                .into(),
        );
        problem.items.insert(ItemId(7));
        let listed = listed(problem);
        let messages: Vec<&str> = listed.iter().map(|p| p.message.as_str()).collect();
        assert_eq!(
            messages,
            [
                "part `XDevKit1`: cargo could not build `C:/p/blink`:",
                "warning: unused variable: `x`\n --> src/main.rs:5:9\n  |\n5 |     let x = 1;",
                "error[E0425]: cannot find value `y` in this scope\n --> src/main.rs:7:5",
                "error: could not compile `blink` (bin \"blink\") due to 1 previous error",
            ]
        );
        assert_eq!(
            listed.iter().map(|p| p.warning).collect::<Vec<_>>(),
            [false, true, false, false]
        );
        assert!(listed.iter().all(|p| p.items.contains(&ItemId(7))));
    }

    /// The messages listed after `warnings`, added one at a time.
    fn grouped(warnings: &[&str]) -> Vec<String> {
        let mut list = Warnings::default();
        let mut problems = Vec::new();
        for w in warnings {
            list.add(&mut problems, w, None);
        }
        assert!(problems.iter().all(|p| p.warning));
        problems.into_iter().map(|p| p.message).collect()
    }

    #[test]
    fn a_chips_unmodeled_registers_are_one_line_for_the_chip() {
        let read = |chip: &str, t: &str, what: &str| {
            format!(
                "{chip}: at t = {t} s, the program read {what} (it reads what was last \
                 written, 0 at first)"
            )
        };
        let rtc = "Low-Power Management (RTC_CNTL) at 0x60008034, which SimF does not model";
        let rtc2 = "Low-Power Management (RTC_CNTL) at 0x6000801c, which SimF does not model";
        let system = "System Registers at 0x600c0014, which SimF does not model";
        let reserved = "the reserved peripheral address 0x600c40ac";
        let wrote = "X1:chip: at t = 3e-5 s, the program wrote 0x5 to SPI0 at 0x600030dc, \
                     which SimF does not model";
        let one = read("X1:chip", "2.91e-5", rtc);
        // One alone stays as it is.
        assert_eq!(grouped(&[&one]), std::slice::from_ref(&one));
        let other = "X1:chip: at t = 1e-3 s, the program set the CPU clock to 7 MHz";
        let messages = grouped(&[
            &one,
            &read("X1:chip", "2.9125e-5", rtc2),
            other,
            &read("X2:chip", "1e-5", system),
            &read("X1:chip", "4.185e-5", system),
            &read("X1:chip", "5.5e-5", reserved),
            wrote,
        ]);
        assert_eq!(
            messages,
            [
                "X1:chip: the program used 5 registers SimF does not model, the first at \
                 t = 2.91e-5 s: Low-Power Management (RTC_CNTL) 2, System Registers 1, \
                 reserved addresses 1, SPI0 1. Each reads what was last written (0 at \
                 first); `simf run` lists each one",
                other,
                &read("X2:chip", "1e-5", system),
            ]
        );
        // Messages emptied since (a rebuild's problems put in its place): the chip's
        // next warning starts its line again, not counted into one no longer shown.
        let mut list = Warnings::default();
        let mut problems = Vec::new();
        list.add(&mut problems, &one, None);
        list.add(&mut problems, &read("X1:chip", "2.9125e-5", rtc2), None);
        problems.clear();
        list.add(&mut problems, &read("X1:chip", "4.185e-5", system), None);
        assert_eq!(
            problems
                .iter()
                .map(|p| p.message.as_str())
                .collect::<Vec<_>>(),
            [read("X1:chip", "4.185e-5", system)]
        );
        // Or the line replaced by another: the same.
        problems[0] = RunProblem::new("something else".into());
        list.add(&mut problems, &read("X1:chip", "5.5e-5", rtc), None);
        assert_eq!(problems.len(), 2);
        assert_eq!(problems[0].message, "something else");
        assert_eq!(problems[1].message, read("X1:chip", "5.5e-5", rtc));
    }

    #[test]
    fn a_header_that_is_missing_is_named() {
        let said = |what: &str| format!("C:/s/blink.ino:1:10: fatal error: {what}");
        let gone = said("Servo.h: No such file or directory\n #include <Servo.h>");
        assert_eq!(missing_header(&gone), Some("Servo.h"));
        let gone = said("fonts/Big.hpp: No such file or directory");
        assert_eq!(missing_header(&gone), Some("fonts/Big.hpp"));
        // No library has them.
        for other in ["table.csv: No such file or directory", "too many errors"] {
            assert_eq!(missing_header(&said(other)), None);
        }
        assert_eq!(
            missing_header("cannot read `a.h`: No such file or directory"),
            None
        );
    }

    #[test]
    fn a_cargo_warning_after_an_error_is_a_problem_of_its_own() {
        let problem = RunProblem::new(
            "part `U1`: cargo could not build `C:/p/blink`:\n\
             error[E0425]: cannot find value `y` in this scope\n --> src/main.rs:7:5\n\
             warning: unused import: `Level`\n --> src/main.rs:2:5\n"
                .into(),
        );
        let listed = listed(problem);
        assert_eq!(
            listed
                .iter()
                .map(|p| (p.message.as_str(), p.warning))
                .collect::<Vec<_>>(),
            [
                ("part `U1`: cargo could not build `C:/p/blink`:", false),
                (
                    "error[E0425]: cannot find value `y` in this scope\n --> src/main.rs:7:5",
                    false
                ),
                (
                    "warning: unused import: `Level`\n --> src/main.rs:2:5",
                    true
                ),
            ]
        );
    }

    fn listed_one(problem: RunProblem) -> RunProblem {
        let mut all = listed(problem);
        assert_eq!(all.len(), 1);
        all.remove(0)
    }
}
