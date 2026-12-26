//! The Libraries tab of the drawer, under the code: for a sketch, the libraries it uses and
//! those installed, a search of Arduino's index, and the one chosen there. arduino-cli
//! does the work, in the background, a command at a time. (For a Cargo project, its
//! crates: `crates_pane.rs`.)

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, SystemTime};

use eframe::egui::{
    self, CornerRadius, FontId, Id, Key, Pos2, RichText, Role, Sense, Vec2, WidgetInfo,
};
use simf_netlist::arduino::{Found, Installed, Libraries, Need, Used, runs_on};

use super::code_pane::Shown;
use super::crates_pane::CratesPane;
use super::{Drawer, SimfApp};
use crate::dialog::{Buttons, Pressed};
use crate::runner::missing_header;
use crate::theme::{self, Palette};

/// What a command found, put in the window.
type Answer = Box<dyn FnOnce(&mut SimfApp) + Send>;

/// What a command is for: a newer one of the same kind takes the place of one that waits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    /// What is installed.
    List,
    Search,
    /// What is chosen, in full.
    Details,
    /// What the change that a question is about brings.
    Question,
    /// Installs, removes or updates: one at a time, the buttons off meanwhile.
    Change,
}

type Job = Box<dyn FnOnce() -> Answer + Send>;

/// What a command that failed said.
#[derive(Debug, Clone)]
struct Failed {
    kind: Kind,
    /// The Cargo project it was for; `None` for arduino-cli's.
    project: Option<PathBuf>,
    said: String,
}

/// The commands of the tab: one runs, on its own thread; the others wait.
#[derive(Default)]
pub(super) struct Jobs {
    waiting: VecDeque<(Kind, Job)>,
    running: Option<(Kind, Receiver<Answer>)>,
}

impl std::fmt::Debug for Jobs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let waiting: Vec<Kind> = self.waiting.iter().map(|j| j.0).collect();
        let running = self.running.as_ref().map(|r| r.0);
        f.debug_tuple("Jobs")
            .field(&running)
            .field(&waiting)
            .finish()
    }
}

impl Jobs {
    pub(super) fn add(&mut self, kind: Kind, job: Job) {
        self.waiting.retain(|(k, _)| *k != kind);
        self.waiting.push_back((kind, job));
        self.start();
    }

    fn start(&mut self) {
        if self.running.is_none()
            && let Some((kind, job)) = self.waiting.pop_front()
        {
            let (send, receive) = channel();
            std::thread::spawn(move || send.send(job()));
            self.running = Some((kind, receive));
        }
    }

    /// The answer of the one that ran, once it has it; the next one starts.
    fn take(&mut self) -> Option<Answer> {
        let answer = match self.running.as_ref()?.1.try_recv() {
            Ok(answer) => Some(answer),
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => None,
        };
        self.running = None;
        self.start();
        answer
    }

    /// Another circuit is opened: of what waits, only what changes something is done.
    fn keep_changes(&mut self) {
        self.waiting.retain(|(k, _)| *k == Kind::Change);
    }

    fn any(&self) -> bool {
        self.running.is_some()
    }

    pub(super) fn has(&self, kind: Kind) -> bool {
        self.running.as_ref().is_some_and(|r| r.0 == kind)
            || self.waiting.iter().any(|j| j.0 == kind)
    }
}

/// A version of a library, with what it brings once that is known.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Choice {
    name: String,
    version: String,
    needs: Option<Vec<Need>>,
}

/// A question about a change that other sketches will see.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Asked {
    Remove(String),
    /// Another version of one installed, in place of `from`.
    Change {
        from: String,
        to: Choice,
    },
}

/// The Libraries tab's state.
#[derive(Debug, Default)]
pub(super) struct LibrariesPane {
    pub(super) jobs: Jobs,
    /// The circuits opened before this one: what was asked under another is not told here.
    circuit: u64,
    /// The changes of the installed libraries that ended.
    pub(super) changes: u64,
    /// Whether the lists were asked for, and the frame that last drew them.
    listed: bool,
    drawn: u64,
    /// `None` until it is known.
    installed: Option<Vec<Installed>>,
    /// When the index was last downloaded.
    index: Option<SystemTime>,
    query: String,
    /// What was found, and for what.
    found: Option<(String, Vec<Found>)>,
    /// The library chosen among them, and the version.
    chosen: Option<(Found, Choice)>,
    asked: Option<Asked>,
    error: Option<Failed>,
    /// What the last build of each sketch used, by its source.
    used: Vec<(PathBuf, Vec<Used>)>,
    /// The tab under a Cargo project.
    pub(super) crates: CratesPane,
}

impl LibrariesPane {
    /// The builds of `sketches` (each its source) used these libraries.
    pub(super) fn built(&mut self, sketches: Vec<(PathBuf, Vec<Used>)>) {
        for (source, used) in sketches {
            self.used.retain(|(s, _)| *s != source);
            self.used.push((source, used));
        }
    }

    /// What went wrong under `project`, or under the sketches.
    pub(super) fn error_of(&self, project: Option<&Path>) -> Option<&str> {
        let error = self.error.as_ref()?;
        (error.project.as_deref() == project).then_some(&error.said)
    }

    /// Another circuit is opened: only the changes asked for go on.
    pub(super) fn leave_circuit(&mut self) {
        let mut jobs = std::mem::take(&mut self.jobs);
        jobs.keep_changes();
        let edits = self.crates.edits.take();
        *self = Self {
            jobs,
            circuit: self.circuit + 1,
            changes: self.changes,
            ..Self::default()
        };
        self.crates.edits = edits;
    }

    /// The version installed of the library `name`.
    fn version_of(&self, name: &str) -> Option<&str> {
        let one = self.installed.iter().flatten().find(|i| i.name == name)?;
        Some(&one.version)
    }
}

impl SimfApp {
    /// Whether a command of the Libraries tab goes on, or waits.
    pub fn libraries_busy(&self) -> bool {
        self.library_pane.jobs.any()
    }

    /// Whether a command that installs, removes or adds something goes on, or waits.
    pub(super) fn libraries_changing(&self) -> bool {
        self.library_pane.jobs.has(Kind::Change)
    }

    /// Whether the tab asks a question: it has the keys.
    pub(super) fn libraries_ask(&self) -> bool {
        self.library_pane.asked.is_some()
    }

    /// Takes what the commands found.
    pub(super) fn poll_libraries(&mut self, ctx: &egui::Context) {
        while let Some(answer) = self.library_pane.jobs.take() {
            answer(self);
        }
        if self.library_pane.jobs.any() {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
    }

    // -----------------------------------------------------------------------------
    // Commands
    // -----------------------------------------------------------------------------

    /// Runs `ask` with arduino-cli in the background, then `done` with what it gave; what
    /// went wrong is shown, in arduino-cli's words.
    fn library_command<T: Send + 'static>(
        &mut self,
        kind: Kind,
        ask: impl FnOnce(&Libraries) -> Result<T, simf_netlist::arduino::CompileError> + Send + 'static,
        done: impl FnOnce(&mut SimfApp, T) + Send + 'static,
    ) {
        let settings = self.arduino.clone();
        self.library_job(
            kind,
            None,
            move || {
                Libraries::new(&settings)
                    .and_then(|l| ask(&l))
                    .map_err(|e| e.to_string())
            },
            done,
        );
    }

    /// Runs `ask`, for the Cargo project in `project` if it is for one, in the background,
    /// then `done` with what it gave; what went wrong is shown.
    pub(super) fn library_job<T: Send + 'static>(
        &mut self,
        kind: Kind,
        project: Option<&Path>,
        ask: impl FnOnce() -> Result<T, String> + Send + 'static,
        done: impl FnOnce(&mut SimfApp, T) + Send + 'static,
    ) {
        let pane = &mut self.library_pane;
        // What went wrong before is of no more use, once something else is asked for.
        if kind != Kind::List {
            pane.error = None;
        }
        let circuit = pane.circuit;
        let project = project.map(Path::to_path_buf);
        let job = move || -> Answer {
            let given = ask();
            Box::new(move |app| {
                let pane = &mut app.library_pane;
                if kind == Kind::Change {
                    pane.crates.edits = None;
                    pane.changes += 1;
                    // One that failed may have done some of it.
                    pane.listed = false;
                }
                if pane.circuit != circuit {
                    return;
                }
                match given {
                    Ok(given) => {
                        pane.error.take_if(|e| e.kind == kind);
                        done(app, given);
                    }
                    Err(said) => {
                        let first = said.lines().next().unwrap_or("");
                        app.status = Some(format!("Error: {first}"));
                        app.library_pane.error = Some(Failed {
                            kind,
                            project,
                            said,
                        });
                    }
                }
            })
        };
        self.library_pane.jobs.add(kind, Box::new(job));
    }

    /// Reads what is installed, and the index's date.
    fn list_libraries(&mut self) {
        self.library_pane.listed = true;
        self.library_command(
            Kind::List,
            |l| Ok((l.installed()?, l.index_date())),
            |app, (installed, index)| {
                app.library_pane.installed = Some(installed);
                app.library_pane.index = index;
            },
        );
    }

    /// Looks for what is typed.
    fn search_libraries(&mut self) {
        let query = self.library_pane.query.trim().to_string();
        // An empty one would give the whole index, more than ten thousand.
        if query.is_empty() {
            return;
        }
        let asked = query.clone();
        self.library_command(
            Kind::Search,
            move |l| l.search(&asked),
            |app, found| {
                app.library_pane.found = Some((query, found));
            },
        );
    }

    /// Asks what version `version` of `name` brings, for whichever of the library chosen
    /// and the question open is about it then.
    fn ask_needs(&mut self, kind: Kind, name: &str, version: &str) {
        let (name, version) = (name.to_string(), version.to_string());
        let asked = (name.clone(), version.clone());
        self.library_command(
            kind,
            move |l| l.needs(&asked.0, &asked.1),
            move |app, needs| {
                let pane = &mut app.library_pane;
                let chosen = pane.chosen.as_mut().map(|(_, choice)| choice);
                let changed = match &mut pane.asked {
                    Some(Asked::Change { to, .. }) => Some(to),
                    _ => None,
                };
                for choice in [chosen, changed].into_iter().flatten() {
                    if (&choice.name, &choice.version) == (&name, &version) {
                        choice.needs = Some(needs.clone());
                    }
                }
            },
        );
    }

    fn choose_library(&mut self, found: Found, version: String) {
        self.ask_needs(Kind::Details, &found.name, &version);
        let choice = Choice {
            name: found.name.clone(),
            version,
            needs: None,
        };
        self.library_pane.chosen = Some((found, choice));
    }

    /// Runs a change, `doing` it now and `did` it after, and reads the lists again.
    fn change_libraries(
        &mut self,
        doing: String,
        did: String,
        change: impl FnOnce(&Libraries) -> Result<(), simf_netlist::arduino::CompileError>
        + Send
        + 'static,
    ) {
        self.status = Some(doing);
        self.library_command(Kind::Change, change, move |app, ()| {
            app.status = Some(did);
            // What the one chosen brings may be another now.
            if let Some((found, choice)) = app.library_pane.chosen.take() {
                app.choose_library(found, choice.version);
            }
        });
    }

    fn install_library(&mut self, name: String, version: String) {
        self.change_libraries(
            format!("Installing {name} {version}…"),
            format!("Installed {name} {version}"),
            move |l| l.install(&name, &version),
        );
    }

    fn update_library_index(&mut self) {
        self.library_pane.chosen = None;
        self.status = Some("Updating the list of libraries…".into());
        self.library_command(
            Kind::Change,
            |l| l.update_index(),
            |app, ()| {
                app.status = Some("Updated the list of libraries".into());
                if app.library_pane.found.is_some() {
                    app.search_libraries();
                }
            },
        );
    }

    /// Shows the libraries that may have the header that problem `k` of the last run did
    /// not find, under the program it is about.
    pub(super) fn find_library(&mut self, k: usize) {
        let Some(problem) = self.problems.get(k) else {
            return;
        };
        let Some(header) = missing_header(&problem.message) else {
            return;
        };
        let stem = Path::new(header).file_stem().unwrap_or_default();
        self.library_pane.query = stem.to_string_lossy().into_owned();
        let part = problem.items.iter().next().copied();
        match part {
            Some(part) => self.edit_code(part),
            None => self.show_code(true),
        }
        self.show_drawer(Drawer::Libraries);
        self.search_libraries();
    }

    // -----------------------------------------------------------------------------
    // Drawing
    // -----------------------------------------------------------------------------

    /// The tab: the sketch's libraries, the search, the one chosen.
    pub(super) fn libraries_ui(&mut self, ui: &mut egui::Ui) {
        let (source, board) = match self.program_shown() {
            Some(Shown::Sketch { source, board }) => (source, board),
            Some(Shown::Project(folder)) => return self.crates_ui(ui, &folder),
            None => return,
        };
        // Again when the tab is opened, or the window is come back to: the Arduino IDE
        // changes the same folder.
        let frame = ui.ctx().cumulative_frame_nr();
        let opened = frame > self.library_pane.drawn + 1;
        self.library_pane.drawn = frame;
        let back = |e: &egui::Event| matches!(e, egui::Event::WindowFocused(true));
        let back = ui.input(|i| i.events.iter().any(back));
        if !self.library_pane.listed || opened || back {
            self.list_libraries();
        }
        let width = ui.available_width();
        egui::Panel::left("libraries installed")
            .resizable(false)
            .exact_size((width * 0.36).min(460.0))
            .frame(column(4))
            .show(ui, |ui| self.installed_ui(ui, &source, &board));
        egui::Panel::right("libraries chosen")
            .resizable(false)
            .exact_size((width * 0.28).min(380.0))
            .frame(column(12))
            .show(ui, |ui| self.chosen_ui(ui, &board));
        egui::CentralPanel::default()
            .frame(column(12))
            .show(ui, |ui| self.search_ui(ui, &board));
    }

    /// What the last build used, and what is installed.
    fn installed_ui(&mut self, ui: &mut egui::Ui, source: &Path, board: &str) {
        let free = !self.library_pane.jobs.has(Kind::Change);
        let can_include = self.can_include();
        let pane = &self.library_pane;
        let mut include = None;
        let mut asked = None;
        egui::ScrollArea::vertical()
            .id_salt("libraries installed")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                heading(ui, "Used by this sketch");
                match pane.used.iter().find(|(s, _)| s == source) {
                    None => weak(ui, "Known after a build."),
                    Some((_, used)) if used.is_empty() => weak(ui, "None."),
                    Some((_, used)) => {
                        for u in used {
                            let with = if u.with_board {
                                ", comes with the board"
                            } else {
                                ""
                            };
                            let name = named(
                                &theme::of(ui.ctx()),
                                &u.name,
                                &format!("{}{with}", u.version),
                                true,
                            );
                            row(ui, name, |_| {});
                        }
                    }
                }
                ui.add_space(8.0);
                heading(ui, "Installed");
                match &pane.installed {
                    None if pane.jobs.has(Kind::List) => weak(ui, "Reading…"),
                    None => weak(ui, "Not known."),
                    Some(installed) if installed.is_empty() => weak(ui, "None."),
                    Some(_) => {}
                }
                for i in pane.installed.iter().flatten() {
                    let fits = runs_on(&i.architectures, board);
                    row(
                        ui,
                        named(&theme::of(ui.ctx()), &i.name, &i.version, fits),
                        |ui| {
                            if i.can_remove
                                && act(ui, free, "Remove", &format!("Remove {}", i.name)).clicked()
                            {
                                asked = Some(Asked::Remove(i.name.clone()));
                            }
                            let can = can_include && !i.includes.is_empty();
                            let hint = "Add its #include lines to the file shown";
                            if act(ui, can, "Include", &format!("Include {}", i.name))
                                .on_hover_text(hint)
                                .clicked()
                            {
                                include = Some((i.name.clone(), i.includes.clone()));
                            }
                            if let Some(newer) = i.newer.as_ref().filter(|_| i.can_remove)
                                && act(
                                    ui,
                                    free,
                                    &format!("Update to {newer}"),
                                    &format!("Update {} to {newer}", i.name),
                                )
                                .clicked()
                            {
                                asked = Some(Asked::Change {
                                    from: i.version.clone(),
                                    to: Choice {
                                        name: i.name.clone(),
                                        version: newer.clone(),
                                        needs: None,
                                    },
                                });
                            }
                        },
                    );
                }
            });
        if let Some((name, headers)) = include {
            self.include_library(&name, &headers);
        }
        if let Some(asked) = asked {
            self.ask_library(asked);
        }
    }

    /// The search, and what it found.
    fn search_ui(&mut self, ui: &mut egui::Ui, board: &str) {
        let hint = "Search Arduino's libraries";
        if search_field(ui, &mut self.library_pane.query, "Search libraries", hint) {
            self.search_libraries();
        }
        let pane = &self.library_pane;
        let Some((query, found)) = &pane.found else {
            if pane.jobs.has(Kind::Search) {
                weak(ui, "Searching…");
            }
            return;
        };
        if found.is_empty() {
            weak(ui, &format!("No library matches `{query}`."));
            return;
        }
        let rows: Vec<Row<'_>> = found
            .iter()
            .map(|f| Row {
                name: &f.name,
                aside: &f.author,
                about: &f.sentence,
                fits: runs_on(&f.architectures, board),
            })
            .collect();
        let chosen = pane.chosen.as_ref().map(|(f, _)| f.name.as_str());
        if let Some(k) = results(ui, &rows, chosen) {
            let found = found[k].clone();
            let version = found.versions.first().cloned().unwrap_or_default();
            self.choose_library(found, version);
        }
    }

    /// The library chosen, and what installing it does.
    fn chosen_ui(&mut self, ui: &mut egui::Ui, board: &str) {
        let colors = theme::of(ui.ctx());
        let free = !self.library_pane.jobs.has(Kind::Change);
        let pane = &self.library_pane;
        let mut version = None;
        let mut install = None;
        let mut update = false;
        // The index at the foot, the rest above it.
        egui::Panel::bottom("libraries index")
            .frame(egui::Frame::new())
            .show_separator_line(false)
            .show(ui, |ui| {
                ui.add_space(4.0);
                weak(
                    ui,
                    "They go to your Arduino libraries folder, shared with the Arduino IDE.",
                );
                ui.horizontal(|ui| {
                    if let Some(index) = pane.index {
                        weak(ui, &format!("List of {}", date(index)));
                    }
                    update = act(ui, free, "Update the list", "Update the list")
                        .on_hover_text("Download Arduino's list of libraries again")
                        .clicked();
                });
            });
        egui::ScrollArea::vertical()
            .id_salt("libraries chosen")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                error_ui(ui, pane.error_of(None));
                let Some((found, choice)) = &pane.chosen else {
                    weak(ui, "Search, then choose a library to see what it is for.");
                    return;
                };
                ui.label(RichText::new(&found.name).font(theme::bold_font(17.0)));
                ui.label(format!("By {}. {}", found.author, found.sentence));
                if !runs_on(&found.architectures, board) {
                    let made_for = found.architectures.join(", ");
                    let said = format!("Not made for this board: it says {made_for}.");
                    ui.label(RichText::new(said).color(colors.warn));
                }
                if let Some(brings) = choice.needs.as_deref().and_then(brings) {
                    weak(ui, &brings);
                }
                let have = pane.version_of(&found.name);
                ui.horizontal_wrapped(|ui| {
                    let mut picked = choice.version.clone();
                    egui::ComboBox::from_id_salt("library version")
                        .selected_text(&picked)
                        .width(90.0)
                        .show_ui(ui, |ui| {
                            for v in &found.versions {
                                ui.selectable_value(&mut picked, v.clone(), v);
                            }
                        })
                        .response
                        .on_hover_text("The version to install");
                    if picked != choice.version {
                        version = Some((found.clone(), picked));
                    }
                    if have == Some(choice.version.as_str()) {
                        weak(ui, "Installed");
                        return;
                    }
                    // Not before what it brings is known, and shown.
                    let can = free && choice.needs.is_some();
                    let button = theme::main_button(&colors, "Install");
                    if ui.add_enabled(can, button).clicked() {
                        install = Some((choice.clone(), have.map(str::to_string)));
                    }
                });
            });
        if let Some((found, version)) = version {
            self.choose_library(found, version);
        }
        match install {
            Some((to, Some(from))) => self.ask_library(Asked::Change { from, to }),
            Some((to, None)) => self.install_library(to.name, to.version),
            None => {}
        }
        if update {
            self.update_library_index();
        }
    }

    fn ask_library(&mut self, asked: Asked) {
        if let Asked::Change { to, .. } = &asked
            && to.needs.is_none()
        {
            self.ask_needs(Kind::Question, &to.name.clone(), &to.version.clone());
        }
        self.library_pane.asked = Some(asked);
    }

    /// The question before a change that other sketches will see. It has the window's keys,
    /// so it is drawn whatever the drawer shows.
    pub(super) fn library_question(&mut self, ctx: &egui::Context) {
        let Some(asked) = self.library_pane.asked.clone() else {
            return;
        };
        let (mut go, mut cancel) = (false, false);
        let modal = egui::Modal::new(Id::unique("library question")).show(ctx, |ui| {
            ui.set_width(420.0);
            let (name, can) = match &asked {
                Asked::Remove(name) => {
                    ui.heading(format!("Remove {name}?"));
                    ui.label(
                        "Your other sketches may use it: they will not build without it. The \
                         libraries it brought stay installed.",
                    );
                    ("Remove", true)
                }
                Asked::Change { from, to } => {
                    ui.heading(format!("{} {from} to {}?", to.name, to.version));
                    ui.label("Your other sketches will use it too.");
                    match &to.needs {
                        Some(needs) => {
                            if let Some(brings) = brings(needs) {
                                ui.label(brings);
                            }
                        }
                        None => {
                            // Why it cannot be told, if it was asked and refused.
                            let error = self.library_pane.error_of(None);
                            match error.filter(|_| !self.library_pane.jobs.has(Kind::Question)) {
                                Some(error) => error_ui(ui, Some(error)),
                                None => weak(ui, "Asking what it needs…"),
                            }
                        }
                    }
                    ("Update", to.needs.is_some())
                }
            };
            let choice = Buttons::new(name).can(can).show(ui);
            go = choice == Some(Pressed::Main);
            cancel = choice == Some(Pressed::Cancel);
        });
        if go {
            self.library_pane.asked = None;
            match asked {
                Asked::Remove(name) => self.change_libraries(
                    format!("Removing {name}…"),
                    format!("Removed {name}"),
                    move |l| l.uninstall(&name),
                ),
                Asked::Change { to, .. } => self.install_library(to.name, to.version),
            }
        } else if cancel || modal.should_close() {
            self.library_pane.asked = None;
        }
    }
}

/// What a library that needs `needs` brings, in a sentence; `None` if nothing changes.
fn brings(needs: &[Need]) -> Option<String> {
    let new: Vec<&str> = needs
        .iter()
        .filter(|n| n.installed.is_none())
        .map(|n| n.name.as_str())
        .collect();
    let changed: Vec<String> = needs
        .iter()
        .filter_map(|n| {
            let from = n.installed.as_ref().filter(|v| **v != n.version)?;
            Some(format!("{} from {from} to {}", n.name, n.version))
        })
        .collect();
    let new = (!new.is_empty()).then(|| format!("installs {}, which it needs", and(&new)));
    let changed = (!changed.is_empty())
        .then(|| format!("changes {}, for your other sketches too", and(&changed)));
    match (new, changed) {
        (None, None) => None,
        (Some(one), None) | (None, Some(one)) => Some(format!("Also {one}.")),
        (Some(new), Some(changed)) => Some(format!("Also {new}, and {changed}.")),
    }
}

/// `a`, `a and b`, `a, b and c`.
fn and<T: AsRef<str>>(names: &[T]) -> String {
    let names: Vec<&str> = names.iter().map(AsRef::as_ref).collect();
    match names.as_slice() {
        [] => String::new(),
        [one] => one.to_string(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// The day of `time` (UTC), as `2026-11-24`.
fn date(time: SystemTime) -> String {
    let since = time.duration_since(SystemTime::UNIX_EPOCH);
    let days = since.map_or(0, |d| d.as_secs() / 86_400) as i64;
    // From days to a date of the Gregorian calendar, by eras of 400 years that start in
    // March (Howard Hinnant's `civil_from_days`).
    let z = days + 719_468;
    let (era, day) = (z / 146_097, z % 146_097);
    let year = (day - day / 1_460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let d = day - (153 * month + 2) / 5 + 1;
    let m = if month < 10 { month + 3 } else { month - 9 };
    let y = year + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

// ---------------------------------------------------------------------------------
// The tab's pieces, for sketches and for Cargo projects
// ---------------------------------------------------------------------------------

/// A search's result as its row shows it.
pub(super) struct Row<'a> {
    pub(super) name: &'a str,
    /// Its author, or its version.
    pub(super) aside: &'a str,
    pub(super) about: &'a str,
    /// Whether it says it runs on the board.
    pub(super) fits: bool,
}

const NOT_FOR_IT: &str = ", not made for this board";

/// A column of the tab, `x` from its sides.
pub(super) fn column(x: i8) -> egui::Frame {
    egui::Frame::new().inner_margin(egui::Margin::symmetric(x, 4))
}

pub(super) fn heading(ui: &mut egui::Ui, text: &str) {
    let colors = theme::of(ui.ctx());
    ui.label(
        RichText::new(text)
            .font(theme::bold_font(14.5))
            .color(colors.weak),
    );
}

pub(super) fn weak(ui: &mut egui::Ui, text: &str) {
    let colors = theme::of(ui.ctx());
    ui.label(RichText::new(text).color(colors.weak));
}

/// What went wrong, if anything did.
pub(super) fn error_ui(ui: &mut egui::Ui, error: Option<&str>) {
    let colors = theme::of(ui.ctx());
    if let Some(error) = error {
        ui.label(RichText::new(error).color(colors.error));
    }
}

/// A name and its version, on one line; one not made for the board says so.
pub(super) fn named(
    colors: &Palette,
    name: &str,
    version: &str,
    fits: bool,
) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    let not = if fits { "" } else { NOT_FOR_IT };
    for (text, color) in [
        (format!("{name} "), colors.text),
        (version.to_string(), colors.weak),
        (not.to_string(), colors.warn),
    ] {
        let format = egui::TextFormat::simple(FontId::proportional(14.5), color);
        job.append(&text, 0.0, format);
    }
    job
}

/// A row of a list: `name`, cut short to the room that `buttons`, at its right, leave.
pub(super) fn row(
    ui: &mut egui::Ui,
    name: egui::text::LayoutJob,
    buttons: impl FnOnce(&mut egui::Ui),
) {
    ui.allocate_ui_with_layout(
        Vec2::new(ui.available_width(), 32.0),
        egui::Layout::right_to_left(egui::Align::Center),
        |ui| {
            buttons(ui);
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add(egui::Label::new(name).truncate());
            });
        },
    );
}

/// A small button that shows `text` and says `name`, which tells what it acts on.
pub(super) fn act(ui: &mut egui::Ui, enabled: bool, text: &str, name: &str) -> egui::Response {
    let button = ui.add_enabled(enabled, egui::Button::new(text));
    button.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, name));
    button
}

/// The search field `name` and its button; whether to search for `query` now.
pub(super) fn search_field(ui: &mut egui::Ui, query: &mut String, name: &str, hint: &str) -> bool {
    ui.allocate_ui_with_layout(
        Vec2::new(ui.available_width(), 32.0),
        egui::Layout::right_to_left(egui::Align::Center),
        |ui| {
            let button = ui.button("Search").clicked();
            let field = ui.add(
                egui::TextEdit::singleline(query)
                    .hint_text(hint)
                    .desired_width(f32::INFINITY),
            );
            ui.ctx()
                .accesskit_node_builder(field.id, |node| node.set_label(name));
            button || (field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)))
        },
    )
    .inner
}

/// How high a search's result is.
const RESULT: f32 = 46.0;

/// The results `rows` of a search, `chosen` among them; the one clicked.
pub(super) fn results(ui: &mut egui::Ui, rows: &[Row<'_>], chosen: Option<&str>) -> Option<usize> {
    let colors = theme::of(ui.ctx());
    let mut clicked = None;
    egui::ScrollArea::vertical()
        .id_salt("libraries found")
        .auto_shrink([false, false])
        // Only those in sight: a search may find thousands.
        .show_rows(ui, RESULT, rows.len(), |ui, shown| {
            for k in shown {
                let row = &rows[k];
                let on = chosen == Some(row.name);
                let size = Vec2::new(ui.available_width(), RESULT);
                let (rect, response) = ui.allocate_exact_size(size, Sense::click());
                let not = if row.fits { "" } else { NOT_FOR_IT };
                let said = format!("{}, {}{not}", row.name, row.aside);
                response.widget_info(|| WidgetInfo::selected(Role::Button, true, on, &said));
                let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
                let fill = if on {
                    colors.touch_tint
                } else if response.hovered() {
                    colors.raised
                } else {
                    egui::Color32::TRANSPARENT
                };
                painter.rect_filled(rect, CornerRadius::same(6), fill);
                let mut first = egui::text::LayoutJob::default();
                for (text, font, color) in [
                    (row.name, theme::bold_font(14.5), colors.text),
                    (" ", FontId::proportional(14.5), colors.weak),
                    (row.aside, FontId::proportional(14.5), colors.weak),
                    (not, FontId::proportional(14.5), colors.warn),
                ] {
                    first.append(text, 0.0, egui::TextFormat::simple(font, color));
                }
                let first = painter.layout_job(first);
                let at = Pos2::new(rect.left() + 10.0, rect.top() + 4.0);
                let below = Pos2::new(at.x, at.y + first.size().y + 1.0);
                painter.galley(at, first, colors.text);
                let mut about = egui::text::LayoutJob::simple(
                    row.about.to_string(),
                    FontId::proportional(13.5),
                    colors.weak,
                    rect.width() - 20.0,
                );
                about.wrap.max_rows = 1;
                painter.galley(below, painter.layout_job(about), colors.weak);
                if response.has_focus() {
                    let stroke = egui::Stroke::new(2.0, colors.told);
                    let inside = egui::StrokeKind::Inside;
                    painter.rect_stroke(rect, CornerRadius::same(6), stroke, inside);
                }
                if response.clicked() {
                    clicked = Some(k);
                }
            }
        });
    clicked
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_date_is_a_day_of_the_calendar() {
        let day = |seconds| date(SystemTime::UNIX_EPOCH + Duration::from_secs(seconds));
        assert_eq!(day(0), "1970-01-01");
        assert_eq!(day(951_782_400), "2000-02-29");
        assert_eq!(day(951_868_799), "2000-02-29");
        assert_eq!(day(951_868_800), "2000-03-01");
        assert_eq!(day(1_798_761_599), "2026-12-31");
        assert_eq!(day(1_798_761_600), "2027-01-01");
    }

    #[test]
    fn what_a_library_brings_is_a_sentence() {
        let need = |name: &str, version: &str, installed: Option<&str>| Need {
            name: name.into(),
            version: version.into(),
            installed: installed.map(str::to_string),
        };
        assert_eq!(brings(&[]), None);
        assert_eq!(brings(&[need("A", "1", Some("1"))]), None);
        let all = [
            need("A", "1", None),
            need("B", "1", None),
            need("C", "1", None),
        ];
        assert_eq!(
            brings(&all).as_deref(),
            Some("Also installs A, B and C, which it needs.")
        );
        assert_eq!(
            brings(&[need("A", "2", Some("1"))]).as_deref(),
            Some("Also changes A from 1 to 2, for your other sketches too.")
        );
    }
}
