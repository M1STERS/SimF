//! The window: menus, the parts list, the schematic, and its netlist.

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use eframe::egui::{self, Key, KeyboardShortcut, Modifiers, RichText};
use simf_components::ComponentDef;
use simf_core::{AnalysisKind, SolverKind};
use simf_netlist::{ParseOptions, RunSettings, Simulation, check_parameters};
use simf_schematic::{
    Catalog, Document, Element, Generated, ItemId, PartKind, Point, Problem, Rotation, Schematic,
    generate, relative_paths,
};

use crate::canvas::{self, Scene, View};
use crate::editor::{Editor, Tool};
use crate::properties::Properties;
use crate::run::{Job, OpLabel, Outcome, Probe, Request, nearest, op_labels, probe};
use crate::runner::{
    CommandDialog, DialogAnswer, Origin, RunProblem, TextNetlist, parse_problem, run_problem,
    warning,
};
use crate::waves::{PlotKind, Viewer, Waves};

mod live_mode;
mod rebuild;
mod serial_pane;

pub use serial_pane::SerialPort;

/// How close (in pixels) a probe click must be to a pin's end to take its current.
const PIN_PIXELS: f32 = 8.0;

/// What Export netlist says when the schematic cannot give one.
const MISTAKES_NOT_EXPORTED: &str =
    "The schematic has mistakes (see the netlist pane): nothing exported";

/// What the user asked for that would lose unsaved changes.
#[derive(Debug, Clone, PartialEq)]
enum Leave {
    /// A new, empty schematic.
    New,
    /// Another schematic or netlist (chosen in the file dialog once the question is
    /// answered).
    Open,
    /// This schematic or netlist (a file dropped on the window).
    OpenPath(PathBuf),
    /// Close the window.
    Quit,
}

/// A simulation running.
#[derive(Debug)]
struct Running {
    job: Job,
    /// The schematic it runs and its netlist, or none for a netlist edited as text.
    ran: Option<Ran>,
    /// The document's revision when it started.
    revision: u64,
    /// Its name, for the viewer.
    source: String,
}

/// A schematic as it was when its run started, and the netlist written from it (its
/// line map and nets): what the run's problems and values are placed on, even if the
/// schematic is edited while it runs.
#[derive(Debug)]
struct Ran {
    schematic: Schematic,
    generated: Generated,
}

/// The last results.
#[derive(Debug)]
struct Results {
    simulation: Simulation,
    /// The document's revision they were computed from (none for a text netlist).
    revision: Option<u64>,
    /// The values of its operating point, on the schematic.
    values: Vec<OpLabel>,
}

/// The netlist of one state of the document.
#[derive(Debug)]
struct NetlistView {
    revision: u64,
    path: Option<PathBuf>,
    result: Result<Generated, Vec<Problem>>,
    /// Parameter values out of range or unreadable, as the netlist would refuse them.
    parameters: Vec<Problem>,
}

/// The SimF window.
pub struct SimfApp {
    document: Document,
    /// Library folders after the schematic's own (`--lib`).
    libraries: Vec<PathBuf>,
    catalog: Catalog,
    components: Vec<Arc<ComponentDef>>,
    component_errors: Vec<String>,
    view: View,
    netlist: Option<NetlistView>,
    /// A message for the status line (the last thing that went wrong, or a save).
    status: Option<String>,
    /// An action waiting for "save the changes?".
    leaving: Option<Leave>,
    /// The window may close: the question was answered.
    may_close: bool,
    title: String,
    editor: Editor,
    properties: Properties,
    /// The waveform viewer, once waveforms are open.
    waves: Option<Viewer>,
    /// The window is only the viewer (started with a `.raw` file).
    waves_only: bool,
    /// A netlist open as text, in place of the schematic.
    text: Option<TextNetlist>,
    /// The simulation running, if one.
    running: Option<Running>,
    /// The last results.
    results: Option<Results>,
    /// What the last run (or Run) reported.
    problems: Vec<RunProblem>,
    /// The document's revision the problems' items were found in: they are drawn in
    /// the error color only while it is the same.
    problems_revision: Option<u64>,
    /// The simulation command dialog, while it is open.
    dialog: Option<CommandDialog>,
    /// The solver and threads runs use (for the session; they change no result).
    solver: SolverKind,
    jobs: Option<usize>,
    /// Pins whose currents are recorded (`X1.a`), asked for by probe clicks.
    probes: BTreeSet<String>,
    /// The signal a probe click started a run for, to plot when it ends.
    probe_pending: Option<String>,
    /// Whether the viewer shows the last run's results (not a file opened since).
    waves_from_run: bool,
    /// The live run going on, if one.
    live: Option<Box<live_mode::LiveRun>>,
    /// What live runs are paced by, when not the wall clock (tests).
    live_clock: Option<Arc<dyn crate::run::Clock>>,
    /// The serial terminal of live runs.
    serial: serial_pane::SerialPane,
    /// The firmware files' modification times, for rebuild on save.
    watch: rebuild::Watch,
    /// Whether the operating point's values are written on the schematic.
    show_values: bool,
}

impl std::fmt::Debug for SimfApp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SimfApp")
            .field("path", &self.document.path())
            .field("revision", &self.document.revision())
            .finish_non_exhaustive()
    }
}

impl SimfApp {
    /// The window showing `document`, its components looked up next to its file, then in
    /// `libraries`, then among those shipped with SimF.
    pub fn new(document: Document, libraries: Vec<PathBuf>) -> Self {
        let mut app = Self {
            catalog: Catalog::for_folder(&document.folder(), &libraries),
            document,
            properties: Properties::new(libraries.clone()),
            libraries,
            components: Vec::new(),
            component_errors: Vec::new(),
            view: View::default(),
            netlist: None,
            status: None,
            leaving: None,
            may_close: false,
            title: String::new(),
            editor: Editor::default(),
            waves: None,
            waves_only: false,
            text: None,
            running: None,
            live: None,
            live_clock: None,
            serial: serial_pane::SerialPane::default(),
            watch: rebuild::Watch::default(),
            results: None,
            problems: Vec::new(),
            problems_revision: None,
            dialog: None,
            solver: SolverKind::default(),
            jobs: None,
            probes: BTreeSet::new(),
            probe_pending: None,
            waves_from_run: false,
            show_values: true,
        };
        app.reload_library();
        app
    }

    /// A window with the netlist `netlist` open as text (its file `path`, if any).
    pub fn new_netlist(netlist: TextNetlist, libraries: Vec<PathBuf>) -> Self {
        let mut app = Self::new(Document::default(), libraries);
        app.text = Some(netlist);
        app
    }

    /// A window that is only the waveform viewer, empty until waveforms are opened.
    pub fn new_waves_only(libraries: Vec<PathBuf>) -> Self {
        let mut app = Self::new(Document::default(), libraries);
        app.waves_only = true;
        app
    }

    /// The window for a file given on the command line: a schematic (`.simf`), or
    /// waveforms (`.raw`) in a window that is only the viewer.
    pub fn from_path(path: &Path, libraries: Vec<PathBuf>) -> Result<Self, String> {
        if is_raw(path) {
            let waves = Waves::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
            let mut app = Self::new_waves_only(libraries);
            app.show_waves(waves);
            Ok(app)
        } else if !simf_schematic::is_schematic(path) {
            let netlist =
                TextNetlist::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
            Ok(Self::new_netlist(netlist, libraries))
        } else {
            let document = Document::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
            Ok(Self::new(document, libraries))
        }
    }

    /// The waveform viewer, if waveforms are open.
    pub fn waves(&self) -> Option<&Viewer> {
        self.waves.as_ref()
    }

    /// The waveform viewer, to change what it shows.
    pub fn waves_mut(&mut self) -> Option<&mut Viewer> {
        self.waves.as_mut()
    }

    /// Whether the window is only the viewer.
    pub fn is_waves_only(&self) -> bool {
        self.waves_only
    }

    /// Shows `waves` in the viewer, in place of what it showed.
    pub fn show_waves(&mut self, waves: Waves) {
        self.waves = Some(Viewer::new(waves));
        self.waves_from_run = false;
    }

    /// Opens a `.raw` file in the viewer; what went wrong goes to the status line.
    pub fn open_waves(&mut self, path: &Path) {
        match Waves::open(path) {
            Ok(waves) => {
                self.show_waves(waves);
                self.status = Some(format!("Opened {}", path.display()));
            }
            Err(e) => self.status = Some(format!("Cannot open {}: {e}", path.display())),
        }
    }

    /// The last message for the status line.
    pub fn status(&self) -> Option<&str> {
        self.status.as_deref()
    }

    /// Whether the pointer is over the viewer (by where it was in the last frame).
    fn over_waves(&self, ctx: &egui::Context) -> bool {
        let rect = self.waves.as_ref().and_then(Viewer::rect);
        rect.zip(ctx.pointer_hover_pos())
            .is_some_and(|(r, p)| r.contains(p))
    }

    /// The open document.
    pub fn document(&self) -> &Document {
        &self.document
    }

    /// The open document, to change it (as the panels do).
    pub fn document_mut(&mut self) -> &mut Document {
        &mut self.document
    }

    /// The netlist open as text, if the window shows one in place of a schematic.
    pub fn text_netlist(&self) -> Option<&TextNetlist> {
        self.text.as_ref()
    }

    /// The netlist open as text, to change it.
    pub fn text_netlist_mut(&mut self) -> Option<&mut TextNetlist> {
        self.text.as_mut()
    }

    /// What the last run reported (errors and warnings).
    pub fn problems(&self) -> &[RunProblem] {
        &self.problems
    }

    /// Whether a simulation is running.
    pub fn is_running(&self) -> bool {
        self.running.is_some()
    }

    /// The last results, if a run finished.
    pub fn simulation(&self) -> Option<&Simulation> {
        self.results.as_ref().map(|r| &r.simulation)
    }

    /// The values the last operating point writes on the schematic.
    pub fn values(&self) -> &[OpLabel] {
        self.results.as_ref().map_or(&[], |r| &r.values)
    }

    /// Whether the values on the schematic are from an older version of it.
    pub fn values_stale(&self) -> bool {
        self.results
            .as_ref()
            .is_some_and(|r| r.revision.is_some_and(|v| v != self.document.revision()))
    }

    /// The pins whose currents runs record (`X1.a`).
    pub fn probed_pins(&self) -> &BTreeSet<String> {
        &self.probes
    }

    /// Whether the document has changes not saved: the schematic's, or the text's.
    fn is_dirty(&self) -> bool {
        match &self.text {
            Some(text) => text.is_dirty(),
            None => self.document.is_dirty(),
        }
    }

    /// The tool the sheet's clicks use.
    pub fn tool(&self) -> &Tool {
        &self.editor.tool
    }

    /// Where the canvas was on the screen in the last frame.
    pub fn canvas_rect(&self) -> Option<egui::Rect> {
        self.view.rect
    }

    /// Where the grid point `p` was on the screen in the last frame.
    pub fn screen_point(&self, p: Point) -> Option<egui::Pos2> {
        self.view.screen(p)
    }

    /// The text of the current netlist, or the mistakes that stop it.
    pub fn netlist_text(&mut self) -> Result<String, Vec<String>> {
        self.refresh_netlist();
        match &self.netlist.as_ref().expect("refreshed").result {
            Ok(generated) => Ok(generated.text.clone()),
            Err(problems) => Err(problems.iter().map(|p| p.message.clone()).collect()),
        }
    }

    fn reload_library(&mut self) {
        self.catalog = Catalog::for_folder(&self.document.folder(), &self.libraries);
        let (components, errors) = self.catalog.library().list();
        self.components = components;
        self.component_errors = errors.iter().map(ToString::to_string).collect();
        self.netlist = None;
    }

    fn replace_document(&mut self, document: Document) {
        self.document = document;
        self.text = None;
        self.waves_only = false;
        self.view = View::default();
        self.editor = Editor::default();
        self.properties = Properties::new(self.libraries.clone());
        self.forget_runs();
        self.reload_library();
    }

    /// Forgets what the runs of the document that is going away found (its results
    /// stay in the viewer).
    fn forget_runs(&mut self) {
        if let Some(running) = self.running.take() {
            running.job.stop();
        }
        // Dropped, the live run stops.
        self.live = None;
        self.results = None;
        self.problems.clear();
        self.problems_revision = None;
        self.dialog = None;
        self.probes.clear();
        self.probe_pending = None;
        // Its firmware is no longer watched: the next run's is.
        self.watch = rebuild::Watch::default();
    }

    fn refresh_netlist(&mut self) {
        let revision = self.document.revision();
        let path = self.document.path().map(Path::to_path_buf);
        if self
            .netlist
            .as_ref()
            .is_some_and(|n| n.revision == revision && n.path == path)
        {
            return;
        }
        let schematic = self.document.schematic();
        let result = generate(schematic, &self.catalog, &self.document.fallback_title());
        let mut parameters = Vec::new();
        for part in &schematic.parts {
            let PartKind::Component(name) = &part.kind else {
                continue;
            };
            // A component that cannot be read is the netlist's error.
            let Ok(def) = self.catalog.component(name) else {
                continue;
            };
            let given: Vec<(String, String)> = part
                .parameters
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            for problem in check_parameters(
                &part.name,
                &def,
                &given,
                &schematic.directives,
                &self.document.folder(),
                &self.libraries,
            ) {
                parameters.push(Problem {
                    item: Some(part.id),
                    message: format!("part `{}`: {}", part.name, problem.message),
                });
            }
        }
        self.netlist = Some(NetlistView {
            revision,
            path,
            result,
            parameters,
        });
    }

    fn window_title(&self) -> String {
        if self.waves_only {
            let name = self
                .waves
                .as_ref()
                .map_or("waveforms", |v| v.waves().source.as_str());
            return format!("{name} — SimF");
        }
        let path = match &self.text {
            Some(text) => text.path.as_deref(),
            None => self.document.path(),
        };
        let name = path
            .and_then(Path::file_name)
            .map_or_else(|| "untitled".into(), |n| n.to_string_lossy().into_owned());
        let dirty = if self.is_dirty() { "*" } else { "" };
        format!("{dirty}{name} — SimF")
    }

    // -----------------------------------------------------------------------------
    // File actions
    // -----------------------------------------------------------------------------

    fn ask_or(&mut self, action: Leave, ctx: &egui::Context) {
        if self.is_dirty() {
            self.leaving = Some(action);
        } else {
            self.leave(action, ctx);
        }
    }

    fn leave(&mut self, action: Leave, ctx: &egui::Context) {
        match action {
            Leave::New => self.replace_document(Document::default()),
            Leave::Open => self.open_dialog(),
            Leave::OpenPath(path) => self.open(&path),
            Leave::Quit => {
                self.may_close = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    /// The file of what is open: the netlist's, or the schematic's.
    fn current_path(&self) -> Option<&Path> {
        match &self.text {
            Some(text) => text.path.as_deref(),
            None => self.document.path(),
        }
    }

    fn open_dialog(&mut self) {
        let mut dialog = rfd::FileDialog::new()
            .add_filter(
                "Schematics and netlists",
                &["simf", "cir", "net", "sp", "spice"],
            )
            .add_filter("SimF schematic", &["simf"])
            .add_filter("Netlist", &["cir", "net", "sp", "spice"])
            .add_filter("Any file", &["*"]);
        if let Some(dir) = self.current_path().and_then(Path::parent) {
            dialog = dialog.set_directory(dir);
        }
        if let Some(path) = dialog.pick_file() {
            self.open(&path);
        }
    }

    fn open_waves_dialog(&mut self) {
        let mut dialog = rfd::FileDialog::new().add_filter("Waveforms", &["raw"]);
        let folder = self
            .waves
            .as_ref()
            .and_then(|v| v.waves().path.as_deref())
            .or(self.document.path())
            .and_then(Path::parent);
        if let Some(dir) = folder {
            dialog = dialog.set_directory(dir);
        }
        if let Some(path) = dialog.pick_file() {
            self.open_waves(&path);
        }
    }

    /// Files dropped on the window: `.raw` files open in the viewer.
    fn dropped_files(&mut self, ctx: &egui::Context) {
        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        for file in dropped {
            let path = file.path().to_path_buf();
            if is_raw(&path) {
                self.open_waves(&path);
            } else {
                self.ask_or(Leave::OpenPath(path), ctx);
            }
        }
    }

    /// Opens the schematic or netlist file `path` (a schematic is a `.simf` file; any
    /// other file is a netlist, opened as text) in place of the current one (unsaved
    /// changes are lost: the caller asks first).
    pub fn open(&mut self, path: &Path) {
        if !simf_schematic::is_schematic(path) {
            match TextNetlist::open(path) {
                Ok(netlist) => {
                    self.replace_document(Document::default());
                    self.text = Some(netlist);
                    self.status = None;
                }
                Err(e) => self.status = Some(format!("Cannot open {}: {e}", path.display())),
            }
            return;
        }
        match Document::open(path) {
            Ok(document) => {
                self.replace_document(document);
                self.status = None;
            }
            Err(e) => self.status = Some(format!("Cannot open {}: {e}", path.display())),
        }
    }

    /// Saves to the document's file, or asks for one; whether it was saved.
    fn save(&mut self) -> bool {
        if let Some(text) = &mut self.text {
            let Some(path) = text.path.clone() else {
                return self.save_as();
            };
            return match text.save_as(&path) {
                Ok(()) => {
                    self.status = Some(format!("Saved {}", path.display()));
                    true
                }
                Err(e) => {
                    self.status = Some(format!("Cannot save {}: {e}", path.display()));
                    false
                }
            };
        }
        if self.document.path().is_none() {
            return self.save_as();
        }
        match self.document.save() {
            Ok(()) => {
                self.status = Some(format!("Saved {}", self.document.path().unwrap().display()));
                true
            }
            Err(e) => {
                self.status = Some(format!("Cannot save: {e}"));
                false
            }
        }
    }

    fn save_as(&mut self) -> bool {
        if self.text.is_some() {
            return self.save_netlist_as();
        }
        let mut dialog = rfd::FileDialog::new()
            .add_filter("SimF schematic", &["simf"])
            .set_file_name("schematic.simf");
        if let Some(path) = self.document.path() {
            if let Some(dir) = path.parent() {
                dialog = dialog.set_directory(dir);
            }
            if let Some(name) = path.file_name() {
                dialog = dialog.set_file_name(name.to_string_lossy());
            }
        }
        let Some(mut path) = dialog.save_file() else {
            return false;
        };
        if path.extension().is_none() {
            path.set_extension(simf_schematic::EXTENSION);
        }
        let folder_changes = path.parent() != self.document.path().and_then(Path::parent);
        match self.document.save_as(&path) {
            Ok(()) => {
                self.status = Some(format!("Saved {}", path.display()));
                if folder_changes {
                    self.reload_library();
                }
                true
            }
            Err(e) => {
                self.status = Some(format!("Cannot save {}: {e}", path.display()));
                false
            }
        }
    }

    /// Save as, for a netlist open as text.
    fn save_netlist_as(&mut self) -> bool {
        let Some(text) = &mut self.text else {
            return false;
        };
        let mut dialog = rfd::FileDialog::new()
            .add_filter("Netlist", &["cir", "net", "sp", "spice"])
            .set_file_name("netlist.cir");
        if let Some(path) = &text.path {
            if let Some(dir) = path.parent() {
                dialog = dialog.set_directory(dir);
            }
            if let Some(name) = path.file_name() {
                dialog = dialog.set_file_name(name.to_string_lossy());
            }
        }
        let Some(path) = dialog.save_file() else {
            return false;
        };
        match text.save_as(&path) {
            Ok(()) => {
                self.status = Some(format!("Saved {}", path.display()));
                true
            }
            Err(e) => {
                self.status = Some(format!("Cannot save {}: {e}", path.display()));
                false
            }
        }
    }

    fn export_netlist(&mut self) {
        if self.netlist_text().is_err() {
            self.status = Some(MISTAKES_NOT_EXPORTED.into());
            return;
        }
        let stem = self
            .document
            .path()
            .and_then(Path::file_stem)
            .map_or_else(|| "schematic".into(), |s| s.to_string_lossy().into_owned());
        let dialog = rfd::FileDialog::new()
            .add_filter("Netlist", &["cir", "net", "sp"])
            .set_directory(self.document.folder())
            .set_file_name(format!("{stem}.cir"));
        if let Some(path) = dialog.save_file() {
            // What it says is in the status line either way.
            let _ = self.export_netlist_to(&path);
        }
    }

    /// Writes the schematic's netlist, as the netlist pane shows it, to `path` (File →
    /// Export netlist… without its dialog). What it did is also the status line: where
    /// it wrote, and the paths the netlist names relative to the schematic's folder when
    /// `path` is elsewhere. Nothing is written while the schematic has mistakes.
    pub fn export_netlist_to(&mut self, path: &Path) -> Result<String, String> {
        let said = self.write_netlist(path);
        self.status = Some(match &said {
            Ok(s) | Err(s) => s.clone(),
        });
        said
    }

    fn write_netlist(&mut self, path: &Path) -> Result<String, String> {
        let text = self
            .netlist_text()
            .map_err(|_| MISTAKES_NOT_EXPORTED.to_string())?;
        std::fs::write(path, text).map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
        let folder = self.document.folder();
        let same_folder = path.parent().and_then(|p| std::fs::canonicalize(p).ok())
            == std::fs::canonicalize(&folder).ok();
        let relative = relative_paths(self.document.schematic(), &self.catalog, &folder);
        Ok(if same_folder || relative.is_empty() {
            format!("Exported {}", path.display())
        } else {
            format!(
                "Exported {}. It names {} relative to the schematic's folder, which it is not in: \
                 run it from there, or export it next to the schematic.",
                path.display(),
                relative
                    .iter()
                    .map(|p| format!("`{p}`"))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        })
    }

    // -----------------------------------------------------------------------------
    // Running
    // -----------------------------------------------------------------------------

    /// Starts simulating what is open (on its own thread), unless a simulation is
    /// running. A schematic with mistakes is not simulated: its mistakes are listed.
    pub fn run(&mut self) {
        if self.running.is_some() || self.waves_only {
            return;
        }
        if self.live.is_some() {
            self.status = Some("Stop the live run first (Esc)".into());
            return;
        }
        self.problems.clear();
        self.problems_revision = None;
        let revision = self.document.revision();
        if self.text.is_some() {
            let Some((request, source)) = self.text_request() else {
                return;
            };
            self.running = Some(Running {
                job: Job::start(request),
                ran: None,
                revision,
                source,
            });
            self.status = None;
            return;
        }
        let Some((request, ran)) = self.schematic_request() else {
            return;
        };
        self.running = Some(Running {
            job: Job::start(request),
            ran: Some(ran),
            revision,
            source: self.document.fallback_title(),
        });
        self.status = None;
    }

    /// The solver and threads runs use.
    fn settings(&self) -> RunSettings {
        RunSettings {
            solver: self.solver,
            jobs: self.jobs,
            ..RunSettings::default()
        }
    }

    /// What a run of the netlist open as text reads, and its name for the viewer.
    fn text_request(&mut self) -> Option<(Request, String)> {
        let settings = self.settings();
        let text = self.text.as_mut()?;
        text.mark = None;
        let source = text
            .path
            .as_deref()
            .and_then(Path::file_name)
            .map_or_else(|| "netlist".into(), |n| n.to_string_lossy().into_owned());
        let request = Request {
            text: text.text.clone(),
            dir: text.folder(),
            options: ParseOptions {
                libraries: self.libraries.clone(),
                ..ParseOptions::default()
            },
            settings,
        };
        Some((request, source))
    }

    /// What a run of the schematic reads: its netlist, with the pins probed and the
    /// glowing parts' pins recorded; and the schematic as it is. A schematic with
    /// mistakes gives none: its mistakes are listed.
    fn schematic_request(&mut self) -> Option<(Request, Ran)> {
        let revision = self.document.revision();
        let settings = self.settings();
        self.refresh_netlist();
        let netlist = self.netlist.as_ref().expect("refreshed");
        let generated = match &netlist.result {
            Ok(generated) => generated.clone(),
            Err(problems) => {
                self.problems = problems
                    .iter()
                    .map(crate::runner::schematic_problem)
                    .collect();
                self.problems_revision = Some(revision);
                self.status = Some("The schematic has mistakes (see Problems): nothing ran".into());
                return None;
            }
        };
        let schematic = self.document.schematic();
        let catalog = &self.catalog;
        let glowing = crate::run::glow_pins(schematic, catalog);
        let pin_currents: BTreeSet<String> = self
            .probes
            .iter()
            .filter(|p| {
                let Some((name, pin)) = p.split_once('.') else {
                    return false;
                };
                // The part may have been changed or replaced since the probe.
                schematic.part_named(name).is_some_and(|part| {
                    matches!(part.kind, PartKind::Component(_))
                        && catalog
                            .pins(part)
                            .is_ok_and(|pins| pins.iter().any(|q| q.name.eq_ignore_ascii_case(pin)))
                })
            })
            .cloned()
            .chain(glowing)
            .collect();
        let pin_currents = pin_currents.into_iter().collect();
        let request = Request {
            text: generated.text.clone(),
            dir: self.document.folder(),
            options: ParseOptions {
                libraries: self.libraries.clone(),
                pin_currents,
                ..ParseOptions::default()
            },
            settings,
        };
        let ran = Ran {
            schematic: schematic.clone(),
            generated,
        };
        Some((request, ran))
    }

    /// Asks the running simulation, or the live run, to stop.
    pub fn stop(&mut self) {
        if let Some(running) = &self.running {
            running.job.stop();
            self.status = Some("Stopping…".into());
        }
        if let Some(live) = &self.live {
            live.job.stop();
            self.status = Some("Stopping…".into());
        }
    }

    /// Waits for the live run to end after [`SimfApp::stop`] and takes its last points
    /// and its end (for tests and scripts; the window polls instead).
    pub fn wait_for_live(&mut self) {
        let start = std::time::Instant::now();
        while self.live.is_some() && start.elapsed() < Duration::from_secs(60) {
            self.take_live();
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// Waits for the running simulation to end and takes its results (for tests and
    /// scripts; the window polls instead).
    pub fn wait_for_run(&mut self) {
        if let Some(running) = self.running.take() {
            let Running {
                job,
                ran,
                revision,
                source,
            } = running;
            let elapsed = job.elapsed();
            let outcome = job.wait();
            self.finish_run(outcome, ran, revision, &source, elapsed);
        }
    }

    /// Takes the running simulation's outcome once it has one; until then, the window
    /// redraws now and then to show its progress.
    fn poll_run(&mut self, ctx: &egui::Context) {
        let Some(running) = &mut self.running else {
            return;
        };
        let Some(outcome) = running.job.take() else {
            ctx.request_repaint_after(Duration::from_millis(100));
            return;
        };
        let running = self.running.take().expect("checked");
        let elapsed = running.job.elapsed();
        self.finish_run(
            outcome,
            running.ran,
            running.revision,
            &running.source,
            elapsed,
        );
    }

    fn finish_run(
        &mut self,
        outcome: Outcome,
        ran: Option<Ran>,
        revision: u64,
        source: &str,
        elapsed: Duration,
    ) {
        // Problems and values are placed on the schematic that ran, which an edit made
        // during the run (and undone since) has not changed.
        let schematic = match &ran {
            Some(ran) => &ran.schematic,
            None => self.document.schematic(),
        };
        let origin = ran.as_ref().map(|r| Origin {
            schematic,
            generated: &r.generated,
        });
        let pending = self.probe_pending.take();
        let error = match outcome {
            Outcome::Finished(finished) => {
                self.problems = finished
                    .simulation
                    .warnings
                    .iter()
                    .map(|w| warning(w, origin.as_ref()))
                    .collect();
                self.problems_revision = Some(revision);
                let waves = Waves::from_simulation(&finished.simulation, source);
                match &mut self.waves {
                    Some(viewer) => viewer.replace_waves(waves),
                    None => self.waves = Some(Viewer::new(waves)),
                }
                self.waves_from_run = true;
                let values = ran
                    .as_ref()
                    .zip(operating_point(&finished.simulation))
                    .map(|(r, op)| {
                        op_labels(schematic, &self.catalog, &r.generated.connectivity, op)
                    })
                    .unwrap_or_default();
                let mut status = format!("Simulated in {:.2} s", finished.elapsed.as_secs_f64());
                if !self.problems.is_empty() {
                    status.push_str(&format!(
                        " ({} warnings: see Problems)",
                        self.problems.len()
                    ));
                }
                self.status = Some(status);
                self.results = Some(Results {
                    simulation: finished.simulation,
                    revision: self.text.is_none().then_some(revision),
                    values,
                });
                // The run a probe asked for: show what it was for.
                if let Some(signal) = pending {
                    self.plot_signal(&signal);
                }
                return;
            }
            Outcome::Stopped => {
                self.status = Some(format!(
                    "Stopped after {:.1} s: no new results",
                    elapsed.as_secs_f64()
                ));
                return;
            }
            Outcome::Parse(e) => parse_problem(e, origin.as_ref()),
            Outcome::Run(e) => run_problem(&e, origin.as_ref()),
            Outcome::Crashed(message) => crate::runner::crash_problem(&message),
        };
        if let (Some(text), Some(line)) = (&mut self.text, error.line) {
            text.mark_line(line);
        }
        self.problems = crate::runner::listed(error);
        self.status = Some(format!("Error: {}", self.problems[0].message));
        self.problems_revision = Some(revision);
    }

    /// Plots what lies at `at` on the sheet: a wire's voltage, a pin's current. Says in
    /// the status line what it did, or why not.
    pub fn probe_at(&mut self, at: [f32; 2]) {
        self.refresh_netlist();
        let schematic = self.document.schematic();
        let tolerance = PIN_PIXELS / self.view.scale;
        // The pin ends near the click: the nearest; where pins of several parts meet,
        // the pin of the part whose middle (the mean of its pins) is nearest.
        let mut candidates = Vec::new();
        for part in &schematic.parts {
            let Ok(pins) = self.catalog.pins(part) else {
                continue;
            };
            let n = pins.len().max(1) as f32;
            let middle = [
                pins.iter().map(|p| p.at.x as f32).sum::<f32>() / n,
                pins.iter().map(|p| p.at.y as f32).sum::<f32>() / n,
            ];
            let side = (middle[0] - at[0]).hypot(middle[1] - at[1]);
            for (k, pin) in pins.iter().enumerate() {
                let (dx, dy) = (pin.at.x as f32 - at[0], pin.at.y as f32 - at[1]);
                let distance = dx.hypot(dy);
                if distance <= tolerance {
                    candidates.push((distance, side, probe(part, k, &pin.name)));
                }
            }
        }
        let wanted = match nearest(candidates) {
            Some(found) => found,
            None => match self.net_at(at) {
                Ok(net) if net == "0" => {
                    self.status = Some("That is ground: 0 V".into());
                    return;
                }
                Ok(net) => Probe::Signal(format!("V({net})")),
                Err(why) => {
                    self.status = Some(why);
                    return;
                }
            },
        };
        let signal = match wanted {
            Probe::Signal(signal) => signal,
            Probe::Nothing(why) => {
                self.status = Some(why);
                return;
            }
            Probe::Ammeter { request, signal } => {
                if self.live.is_some() {
                    let recorded = self
                        .waves
                        .as_ref()
                        .is_some_and(|v| v.plot().signal(&signal).is_some());
                    if !recorded {
                        self.probes.insert(request);
                        self.status = Some(format!(
                            "{signal} is not recorded in this live run: it will be from the next run"
                        ));
                        return;
                    }
                    self.plot_signal(&signal);
                    return;
                }
                let recorded = self.results.as_ref().is_some_and(|r| {
                    r.simulation.runs[0]
                        .datasets
                        .iter()
                        .any(|d| d.signal(&signal).is_some())
                });
                if !recorded {
                    self.probes.insert(request);
                    if self.results.is_some() && self.running.is_none() {
                        self.run();
                        if self.running.is_some() {
                            self.probe_pending = Some(signal.clone());
                            self.status = Some(format!("Running again to record {signal}"));
                        }
                    } else {
                        self.status = Some(format!("{signal} will be recorded from the next run"));
                    }
                    return;
                }
                signal
            }
        };
        self.plot_signal(&signal);
    }

    /// Adds `signal` to the viewer, or (for an operating point) says its value.
    fn plot_signal(&mut self, signal: &str) {
        if self.live.is_some() {
            self.status = Some(match self.waves.as_mut().map(|v| v.add(signal)) {
                Some(Ok(_)) => format!("Plotted {signal}"),
                Some(Err(e)) => format!("Cannot plot {signal}: {e}"),
                None => format!("{signal} shows once the live run has its first points"),
            });
            return;
        }
        let Some(results) = &self.results else {
            self.status = Some(format!("Run a simulation first (F5) to see {signal}"));
            return;
        };
        // An edit may have renamed the nets: the old results could be another net's.
        if !self.results_current() {
            self.status = Some(format!(
                "The schematic changed since the last run: run it again (F5) to see {signal}"
            ));
            return;
        }
        if self.waves.is_some() && !self.waves_from_run {
            self.status = Some(format!(
                "The viewer shows a waveform file, not the last run: run again (F5) to see \
                 {signal}"
            ));
            return;
        }
        if let Some(viewer) = &mut self.waves
            && viewer.plot().kind != PlotKind::OperatingPoint
        {
            self.status = Some(match viewer.add(signal) {
                Ok(_) => format!("Plotted {signal}"),
                Err(e) => format!("Cannot plot {signal}: {e}"),
            });
            return;
        }
        self.status = Some(
            match operating_point(&results.simulation)
                .and_then(|op| crate::run::sheet::value(op, signal))
            {
                Some(v) => format!(
                    "{signal} = {}",
                    crate::waves::scale::engineering(v, unit_of(signal))
                ),
                None => format!("No {signal} in the results"),
            },
        );
    }

    /// The name of the net at `at` on the sheet (a wire's or a label's), or why there
    /// is none.
    fn net_at(&self, at: [f32; 2]) -> Result<String, String> {
        let schematic = self.document.schematic();
        let tolerance = PIN_PIXELS / self.view.scale;
        let Some(id) = simf_schematic::hit(schematic, &self.catalog, at, tolerance) else {
            return Err("Nothing there: click a wire, or the end of a pin".into());
        };
        let connectivity = match self.netlist.as_ref().map(|n| &n.result) {
            Some(Ok(generated)) => &generated.connectivity,
            _ => return Err("The schematic has mistakes: fix them first".into()),
        };
        if let Some(net) = connectivity.wire_net(id) {
            return Ok(net.name.clone());
        }
        if let Some(label) = schematic.labels.iter().find(|l| l.id == id) {
            return Ok(label.name.clone());
        }
        if schematic.grounds.iter().any(|g| g.id == id) {
            return Ok("0".into());
        }
        Err("Click a wire for its voltage, or the end of a pin for its current".into())
    }

    /// Whether there are results of the schematic as it is now (or of the netlist edited
    /// as text, whatever its text: it names its nodes itself).
    fn results_current(&self) -> bool {
        self.results.as_ref().is_some_and(|r| {
            r.revision
                .is_none_or(|revision| revision == self.document.revision())
        })
    }

    /// What the pointer shows over a wire after a run with an axis: its voltage at
    /// cursor 1 of the viewer, or at the end.
    fn hover_value(&self, at: [f32; 2]) -> Option<String> {
        if let Some(live) = &self.live {
            let over = simf_schematic::hit(
                self.document.schematic(),
                &self.catalog,
                at,
                8.0 / self.view.scale,
            );
            if let Some(text) = over.and_then(|id| live.glow_text(id)) {
                return Some(text);
            }
            let net = self.net_at(at).ok()?;
            let name = format!("V({net})");
            if net == "0" {
                return Some(format!("{name} = 0 V"));
            }
            let value = self.waves.as_ref()?.newest(&name)?;
            return Some(format!(
                "{name} = {} (now)",
                crate::waves::scale::engineering(value, "V")
            ));
        }
        if !self.results_current() || !self.waves_from_run {
            return None;
        }
        let viewer = self.waves.as_ref()?;
        let plot = viewer.plot();
        if !matches!(plot.kind, PlotKind::Transient | PlotKind::Sweep) {
            return None;
        }
        let net = self.net_at(at).ok()?;
        let name = format!("V({net})");
        if net == "0" {
            return Some(format!("{name} = 0 V"));
        }
        let s = plot.signal(&name)?;
        let run = plot.runs.first()?;
        let x = viewer
            .cursor_x(0)
            .or_else(|| run.table.x_range().map(|(_, hi)| hi))?;
        let value = run.table.value_entering(plot.columns(s).0, x)?;
        let where_ = if viewer.cursor_x(0).is_some() {
            "cursor 1"
        } else {
            "the end"
        };
        Some(format!(
            "{name} = {} at {} ({where_})",
            crate::waves::scale::engineering(value, "V"),
            crate::waves::scale::engineering(x, &plot.axis.unit)
        ))
    }

    /// The command dialog, while open.
    fn command_dialog(&mut self, ctx: &egui::Context) {
        let Some(dialog) = &mut self.dialog else {
            return;
        };
        let sources: Vec<String> = self
            .document
            .schematic()
            .parts
            .iter()
            .filter(|p| {
                matches!(
                    p.kind,
                    PartKind::Element(Element::VoltageSource | Element::CurrentSource)
                )
            })
            .map(|p| p.name.clone())
            .collect();
        match dialog.show(ctx, &sources) {
            DialogAnswer::Open => {}
            DialogAnswer::Cancel => self.dialog = None,
            DialogAnswer::Command(command) => {
                self.dialog = None;
                if command != self.document.schematic().command {
                    self.document
                        .change("Simulation command", |s| s.command = command);
                }
            }
        }
    }

    /// Opens the command dialog on the schematic's command.
    pub fn edit_command(&mut self) {
        if self.text.is_none() && !self.waves_only {
            self.dialog = Some(CommandDialog::new(&self.document.schematic().command));
        }
    }

    /// The command dialog, if open, to fill in (for tests).
    pub fn command_dialog_mut(&mut self) -> Option<&mut CommandDialog> {
        self.dialog.as_mut()
    }

    /// Writes "Save results as…": each analysis of the last results as a `.raw` file
    /// (`out.raw`, or `out.tran.raw`, `out.op.raw`… for several), as `simf run --raw`.
    pub fn save_results(&mut self, base: &Path) -> Result<Vec<PathBuf>, String> {
        let Some(results) = &self.results else {
            return Err("there are no results to save".into());
        };
        let simulation = &results.simulation;
        let title = self
            .current_path()
            .and_then(Path::file_name)
            .map_or_else(|| "SimF".into(), |n| n.to_string_lossy().into_owned());
        let analyses = simulation.runs[0].datasets.len();
        let mut written = Vec::new();
        for index in 0..analyses {
            let kind = simulation.runs[0].datasets[index].analysis;
            let target = simf_netlist::output_path(base, kind, analyses);
            let plot =
                simf_netlist::raw_plot(simulation, index, &title).map_err(|e| e.to_string())?;
            simf_io::write_raw_file(&plot, &target)
                .map_err(|e| format!("cannot write {}: {e}", target.display()))?;
            written.push(target);
        }
        Ok(written)
    }

    fn save_results_dialog(&mut self) {
        let stem = self
            .current_path()
            .and_then(Path::file_stem)
            .map_or_else(|| "results".into(), |s| s.to_string_lossy().into_owned());
        let mut dialog = rfd::FileDialog::new()
            .add_filter("Waveforms", &["raw"])
            .set_file_name(format!("{stem}.raw"));
        if let Some(dir) = self.current_path().and_then(Path::parent) {
            dialog = dialog.set_directory(dir);
        }
        let Some(path) = dialog.save_file() else {
            return;
        };
        self.status = Some(match self.save_results(&path) {
            Ok(written) => format!(
                "Saved {}",
                written
                    .iter()
                    .map(|p| p.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Err(e) => format!("Cannot save the results: {e}"),
        });
    }

    /// Acts on a click on problem `k`: selects and shows what it is about, opens the
    /// command dialog, or shows the netlist's line.
    pub fn go_to_problem(&mut self, k: usize) {
        let Some(problem) = self.problems.get(k).cloned() else {
            return;
        };
        if let (Some(text), Some(line)) = (&mut self.text, problem.line) {
            text.mark_line(line);
            return;
        }
        let items: BTreeSet<ItemId> = problem
            .items
            .iter()
            .copied()
            .filter(|&id| self.document.schematic().contains(id))
            .collect();
        if !items.is_empty() {
            if let Some(bounds) =
                simf_schematic::bounds(self.document.schematic(), &self.catalog, Some(&items))
            {
                self.view.center_on(bounds);
            }
            self.document.select(items);
        }
        if problem.command {
            self.edit_command();
        }
    }

    // -----------------------------------------------------------------------------
    // Drawing
    // -----------------------------------------------------------------------------

    fn shortcuts(&mut self, ctx: &egui::Context) {
        let pressed = |modifiers: Modifiers, key: Key| {
            ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(modifiers, key)))
        };
        let shift_command = Modifiers::COMMAND | Modifiers::SHIFT;
        // A netlist edited as text: the text field undoes and redoes its own typing. A
        // live run locks the schematic.
        if self.text.is_none() && self.live.is_none() {
            if pressed(shift_command, Key::Z) || pressed(Modifiers::COMMAND, Key::Y) {
                self.document.redo();
            } else if pressed(Modifiers::COMMAND, Key::Z) {
                self.document.undo();
            }
        }
        if pressed(shift_command, Key::S) {
            self.save_as();
        } else if pressed(Modifiers::COMMAND, Key::S) {
            self.save();
        }
        if pressed(Modifiers::COMMAND, Key::O) {
            self.ask_or(Leave::Open, ctx);
        }
        if pressed(Modifiers::COMMAND, Key::N) {
            self.ask_or(Leave::New, ctx);
        }
        if pressed(Modifiers::SHIFT, Key::F5) {
            self.run_live();
        } else if pressed(Modifiers::NONE, Key::F5) {
            self.run();
        }
        if self.live.is_some() && pressed(Modifiers::NONE, Key::F6) {
            self.pause_or_resume();
        }
        // Escape stops a run, unless a text field or the dialog has it.
        if (self.running.is_some() || self.live.is_some())
            && self.dialog.is_none()
            && !ctx.text_edit_focused()
            && pressed(Modifiers::NONE, Key::Escape)
        {
            self.stop();
        }
        // One-letter keys go to what the pointer is over: the viewer, or the sheet.
        if self.over_waves(ctx) {
            if let Some(viewer) = &mut self.waves {
                viewer.keys(ctx);
            }
            return;
        }
        if self.waves_only || self.text.is_some() {
            return;
        }
        if !ctx.text_edit_focused()
            && !self.editor.naming_label()
            && pressed(Modifiers::NONE, Key::F)
        {
            self.view.fit_pending = true;
        }
        if self.live.is_some() {
            return;
        }
        self.editor.keys(ctx, &mut self.document, &self.catalog);
    }

    fn menu_bar(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("File", |ui| {
                if ui.button("New").clicked() {
                    self.ask_or(Leave::New, &ctx);
                    ui.close();
                }
                if ui
                    .add(egui::Button::new("Open…").shortcut_text("Ctrl+O"))
                    .on_hover_text("A schematic (.simf), or a netlist (.cir, .net, .sp) as text")
                    .clicked()
                {
                    self.ask_or(Leave::Open, &ctx);
                    ui.close();
                }
                if ui.button("Save").clicked() {
                    self.save();
                    ui.close();
                }
                if ui.button("Save as…").clicked() {
                    self.save_as();
                    ui.close();
                }
                ui.separator();
                if ui
                    .add_enabled(self.text.is_none(), egui::Button::new("Export netlist…"))
                    .clicked()
                {
                    self.export_netlist();
                    ui.close();
                }
                ui.separator();
                if ui.button("Open waveforms…").clicked() {
                    self.open_waves_dialog();
                    ui.close();
                }
                if ui
                    .add_enabled(
                        self.waves.is_some() && !self.waves_only,
                        egui::Button::new("Close waveforms"),
                    )
                    .clicked()
                {
                    self.waves = None;
                    ui.close();
                }
                if ui
                    .add_enabled(
                        self.results.is_some(),
                        egui::Button::new("Save results as…"),
                    )
                    .on_hover_text("The last run's results as .raw files, as simf run --raw")
                    .on_disabled_hover_text(
                        "No results to save: run (F5) first. A live run's points are not \
                         saved: the viewer thins them as they come",
                    )
                    .clicked()
                {
                    self.save_results_dialog();
                    ui.close();
                }
                ui.separator();
                if ui.button("Quit").clicked() {
                    self.ask_or(Leave::Quit, &ctx);
                    ui.close();
                }
            });
            ui.menu_button("Edit", |ui| {
                if self.live.is_some() {
                    ui.label(RichText::new("Stop the live run (Esc) to edit").weak());
                    return;
                }
                let undo = self
                    .document
                    .undo_label()
                    .map_or_else(|| "Undo".to_string(), |l| format!("Undo {l}"));
                if ui
                    .add_enabled(
                        self.document.undo_label().is_some(),
                        egui::Button::new(undo),
                    )
                    .clicked()
                {
                    self.document.undo();
                    ui.close();
                }
                let redo = self
                    .document
                    .redo_label()
                    .map_or_else(|| "Redo".to_string(), |l| format!("Redo {l}"));
                if ui
                    .add_enabled(
                        self.document.redo_label().is_some(),
                        egui::Button::new(redo),
                    )
                    .clicked()
                {
                    self.document.redo();
                    ui.close();
                }
                ui.separator();
                let selected = !self.document.selection().is_empty();
                if ui
                    .add_enabled(selected, egui::Button::new("Cut").shortcut_text("Ctrl+X"))
                    .clicked()
                {
                    if let Some(text) = self.editor.cut(&mut self.document) {
                        ctx.copy_text(text);
                    }
                    ui.close();
                }
                if ui
                    .add_enabled(selected, egui::Button::new("Copy").shortcut_text("Ctrl+C"))
                    .clicked()
                {
                    if let Some(text) = self.editor.copy(&self.document) {
                        ctx.copy_text(text);
                    }
                    ui.close();
                }
                if ui
                    .add_enabled(
                        self.editor.can_paste(),
                        egui::Button::new("Paste").shortcut_text("Ctrl+V"),
                    )
                    .clicked()
                {
                    self.editor.paste(&mut self.document, None);
                    ui.close();
                }
                if ui
                    .add_enabled(selected, egui::Button::new("Delete").shortcut_text("Del"))
                    .clicked()
                {
                    self.editor.delete(&mut self.document);
                    ui.close();
                }
                if ui
                    .add(egui::Button::new("Select all").shortcut_text("Ctrl+A"))
                    .clicked()
                {
                    self.editor.select_all(&mut self.document);
                    ui.close();
                }
                ui.separator();
                if ui
                    .add(egui::Button::new("Rotate").shortcut_text("R"))
                    .clicked()
                {
                    self.editor.rotate(&mut self.document, &self.catalog);
                    ui.close();
                }
                if ui
                    .add(egui::Button::new("Mirror").shortcut_text("M"))
                    .clicked()
                {
                    self.editor.mirror(&mut self.document, &self.catalog);
                    ui.close();
                }
            });
            ui.menu_button("Simulate", |ui| {
                let can_run = !self.waves_only && self.running.is_none() && self.live.is_none();
                if ui
                    .add_enabled(can_run, egui::Button::new("Run").shortcut_text("F5"))
                    .clicked()
                {
                    self.run();
                    ui.close();
                }
                if ui
                    .add_enabled(
                        can_run,
                        egui::Button::new("Run live").shortcut_text("Shift+F5"),
                    )
                    .on_hover_text(
                        "Open-ended, kept to real time; its parts are worked by the pointer",
                    )
                    .clicked()
                {
                    self.run_live();
                    ui.close();
                }
                let paused = self
                    .live_status()
                    .is_some_and(|s| s.state == crate::run::State::Paused);
                if ui
                    .add_enabled(
                        self.live.is_some(),
                        egui::Button::new(if paused { "Resume" } else { "Pause" })
                            .shortcut_text("F6"),
                    )
                    .clicked()
                {
                    self.pause_or_resume();
                    ui.close();
                }
                if ui
                    .add_enabled(
                        self.running.is_some() || self.live.is_some(),
                        egui::Button::new("Stop").shortcut_text("Esc"),
                    )
                    .clicked()
                {
                    self.stop();
                    ui.close();
                }
                ui.separator();
                if ui
                    .add_enabled(
                        self.text.is_none() && !self.waves_only && self.live.is_none(),
                        egui::Button::new("Simulation command…"),
                    )
                    .clicked()
                {
                    self.edit_command();
                    ui.close();
                }
                ui.menu_button("Linear solver", |ui| {
                    for (kind, name) in [
                        (SolverKind::Auto, "Automatic"),
                        (SolverKind::Dense, "Dense"),
                        (SolverKind::Sparse, "Sparse"),
                    ] {
                        ui.radio_value(&mut self.solver, kind, name);
                    }
                    ui.label(RichText::new("It changes the speed, not the results").weak());
                });
                ui.menu_button("Threads for .step", |ui| {
                    ui.radio_value(&mut self.jobs, None, "One per core");
                    ui.radio_value(&mut self.jobs, Some(1), "One");
                    ui.label(RichText::new("The results are the same with any number").weak());
                });
            });
            ui.menu_button("View", |ui| {
                ui.checkbox(&mut self.show_values, "Operating point values");
                if ui
                    .add(egui::Button::new("Fit the schematic").shortcut_text("F"))
                    .clicked()
                {
                    self.view.fit_pending = true;
                    ui.close();
                }
                if ui.button("Reload the component library").clicked() {
                    self.catalog.refresh();
                    self.reload_library();
                    ui.close();
                }
            });
        });
    }

    fn parts_list(&mut self, ui: &mut egui::Ui) {
        ui.heading("Parts");
        egui::ScrollArea::vertical().show(ui, |ui| {
            egui::CollapsingHeader::new("SPICE elements")
                .default_open(true)
                .show(ui, |ui| {
                    for e in Element::ALL {
                        let kind = PartKind::Element(e);
                        let chosen =
                            matches!(&self.editor.tool, Tool::Place { kind: k, .. } if *k == kind);
                        if ui
                            .selectable_label(
                                chosen,
                                format!("{}  {}", e.letter(), e.description()),
                            )
                            .on_hover_text(format!(
                                "pins: {}\nclick, then click on the sheet to place",
                                e.pins().join(", ")
                            ))
                            .clicked()
                        {
                            self.editor.set_tool(Tool::Place {
                                kind,
                                rotation: Rotation::R0,
                                mirror: false,
                            });
                        }
                    }
                });
            egui::CollapsingHeader::new("Components")
                .default_open(true)
                .show(ui, |ui| {
                    for c in &self.components {
                        let kind = PartKind::Component(c.name.clone());
                        let chosen =
                            matches!(&self.editor.tool, Tool::Place { kind: k, .. } if *k == kind);
                        if ui
                            .selectable_label(chosen, RichText::new(&c.name).strong())
                            .on_hover_text(format!(
                                "{}\npins: {}\nfrom: {}\nclick, then click on the sheet to place",
                                c.description,
                                c.pins.join(", "),
                                c.file
                            ))
                            .clicked()
                        {
                            self.editor.set_tool(Tool::Place {
                                kind,
                                rotation: Rotation::R0,
                                mirror: false,
                            });
                        }
                        if !c.description.is_empty() {
                            ui.label(RichText::new(&c.description).small().weak());
                        }
                    }
                    for e in &self.component_errors {
                        ui.colored_label(ui.visuals().error_fg_color, e);
                    }
                });
        });
    }

    fn netlist_pane(&mut self, ui: &mut egui::Ui) {
        self.refresh_netlist();
        let serial = ui
            .horizontal(|ui| {
                let serial = self.bottom_tabs(ui);
                ui.separator();
                ui.label(RichText::new(self.editor.tool.hint()).weak());
                if let Some(status) = self.editor.message.as_ref().or(self.status.as_ref()) {
                    ui.separator();
                    ui.label(status);
                }
                serial
            })
            .inner;
        if serial {
            self.serial_ui(ui);
            return;
        }
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if !self.problems.is_empty() {
                    ui.strong("Problems");
                    self.problems_list(ui);
                    ui.separator();
                }
                let netlist = self.netlist.as_ref().expect("refreshed");
                for p in &netlist.parameters {
                    ui.colored_label(ui.visuals().error_fg_color, format!("error: {p}"));
                }
                match &netlist.result {
                    Ok(generated) => {
                        for w in &generated.warnings {
                            ui.colored_label(ui.visuals().warn_fg_color, format!("warning: {w}"));
                        }
                        // While live: what runs, with the boards' USB-serial lines.
                        let text = self.live.as_ref().map_or(&generated.text, |l| &l.text);
                        ui.label(RichText::new(text).monospace());
                    }
                    Err(problems) => {
                        for p in problems {
                            ui.colored_label(ui.visuals().error_fg_color, format!("error: {p}"));
                        }
                    }
                }
            });
    }

    fn save_question(&mut self, ctx: &egui::Context) {
        let Some(action) = self.leaving.clone() else {
            return;
        };
        let name = self.current_path().and_then(Path::file_name).map_or_else(
            || "the new schematic".into(),
            |n| n.to_string_lossy().into_owned(),
        );
        let mut answer = None;
        let modal = egui::Modal::new(egui::Id::unique("save changes?")).show(ctx, |ui| {
            ui.label(format!("Save the changes to {name}?"));
            ui.horizontal(|ui| {
                if ui.button("Save").clicked() {
                    answer = Some(true);
                }
                if ui.button("Don't save").clicked() {
                    answer = Some(false);
                }
                if ui.button("Cancel").clicked() {
                    self.leaving = None;
                }
            });
        });
        // Escape, or a click beside the question: as Cancel.
        if answer.is_none() && modal.should_close() {
            self.leaving = None;
        }
        match answer {
            Some(true) => {
                if self.save() {
                    self.leaving = None;
                    self.leave(action, ctx);
                }
            }
            Some(false) => {
                self.leaving = None;
                self.leave(action, ctx);
            }
            None => {}
        }
    }

    /// The tools, and what can be done to the selection.
    fn toolbar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            if self.live.is_some() {
                // The schematic is locked: only the live run's own controls.
                ui.label(RichText::new("Live run: the schematic is locked").weak());
                ui.separator();
                self.live_controls_ui(ui);
                return;
            }
            let tools = [
                (Tool::Select, "S"),
                (Tool::Wire, "W"),
                (Tool::Label, "L"),
                (Tool::Ground, "G"),
                (Tool::Junction, "J"),
                (Tool::Probe, "P"),
            ];
            for (tool, key) in tools {
                let on = std::mem::discriminant(&self.editor.tool) == std::mem::discriminant(&tool);
                if ui
                    .selectable_label(on, tool.name())
                    .on_hover_text(format!("{} ({key})", tool.hint()))
                    .clicked()
                {
                    self.editor.set_tool(tool);
                }
            }
            if let Tool::Place { kind, .. } = &self.editor.tool {
                let what = match kind {
                    PartKind::Element(e) => e.description().to_string(),
                    PartKind::Component(c) => c.clone(),
                };
                ui.label(RichText::new(format!("Placing: {what}")).strong());
            }
            ui.separator();
            if ui.button("Rotate").on_hover_text("R").clicked() {
                self.editor.rotate(&mut self.document, &self.catalog);
            }
            if ui.button("Mirror").on_hover_text("M").clicked() {
                self.editor.mirror(&mut self.document, &self.catalog);
            }
            if ui.button("Delete").on_hover_text("Del").clicked() {
                self.editor.delete(&mut self.document);
            }
            ui.separator();
            let command = self.document.schematic().command.trim().to_string();
            let shown = if command.is_empty() {
                "Set the command…".to_string()
            } else {
                command
            };
            if ui
                .button(RichText::new(shown).monospace())
                .on_hover_text("The simulation command: click to change it")
                .clicked()
            {
                self.edit_command();
            }
            self.run_controls(ui);
            if self.running.is_none() {
                self.live_controls_ui(ui);
            }
        });
    }

    /// Run or Stop, and the progress of the run.
    fn run_controls(&mut self, ui: &mut egui::Ui) {
        match &self.running {
            None => {
                if ui.button("Run").on_hover_text("Simulate (F5)").clicked() {
                    self.run();
                }
            }
            Some(running) => {
                let stopping = running.job.is_stopping();
                if ui
                    .add_enabled(!stopping, egui::Button::new("Stop"))
                    .on_hover_text("Stop the simulation (Esc)")
                    .clicked()
                {
                    self.stop();
                    return;
                }
                let progress = running.job.progress();
                let text = format!(
                    "{}, {:.1} s",
                    progress.text,
                    running.job.elapsed().as_secs_f64()
                );
                let bar = match progress.fraction {
                    Some(f) => egui::ProgressBar::new(f as f32),
                    None => egui::ProgressBar::new(0.0).animate(true),
                };
                ui.add(bar.text(text).desired_width(320.0));
            }
        }
    }

    /// What the last run reported: click one to see what it is about.
    fn problems_list(&mut self, ui: &mut egui::Ui) {
        let mut clicked = None;
        for (k, p) in self.problems.iter().enumerate() {
            let (color, kind) = if p.warning {
                (ui.visuals().warn_fg_color, "warning")
            } else {
                (ui.visuals().error_fg_color, "error")
            };
            let pointing = !p.items.is_empty() || p.command || p.line.is_some();
            let text = RichText::new(format!("{kind}: {}", p.message)).color(color);
            if pointing {
                if ui
                    .link(text)
                    .on_hover_text("Show what it is about")
                    .clicked()
                {
                    clicked = Some(k);
                }
            } else {
                ui.label(text);
            }
        }
        if let Some(k) = clicked {
            self.go_to_problem(k);
        }
    }

    /// The bottom pane of a netlist open as text: the status and the problems.
    fn text_pane(&mut self, ui: &mut egui::Ui) {
        let serial = ui
            .horizontal(|ui| {
                let serial = self.bottom_tabs(ui);
                if let Some(status) = &self.status {
                    ui.separator();
                    ui.label(status);
                }
                serial
            })
            .inner;
        if serial {
            self.serial_ui(ui);
            return;
        }
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| self.problems_list(ui));
    }

    /// The centre for a netlist open as text: the run controls and the text.
    fn text_centre(&mut self, ui: &mut egui::Ui) {
        let label = ui.horizontal(|ui| {
            let name = self.current_path().and_then(Path::file_name).map_or_else(
                || "new netlist".into(),
                |n| n.to_string_lossy().into_owned(),
            );
            let label = ui.label(RichText::new(format!("Netlist: {name}")).strong());
            ui.separator();
            self.run_controls(ui);
            if self.running.is_none() {
                self.live_controls_ui(ui);
            }
            label.id
        });
        if let Some(text) = &mut self.text {
            text.show(ui, label.inner);
        }
    }

    /// Draws the whole window in `ui`.
    pub fn show(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        // Not while the question waits: Ctrl+Z would change what it asks about.
        if self.leaving.is_none() {
            self.shortcuts(&ctx);
        }

        let title = self.window_title();
        if title != self.title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }

        self.dropped_files(&ctx);
        self.poll_run(&ctx);
        self.poll_live(&ctx);
        self.poll_firmware();
        // Wakes the window to look at the firmware files even while nothing happens.
        ctx.request_repaint_after(rebuild::EVERY);
        egui::Panel::top("menu").show(ui, |ui| self.menu_bar(ui));
        if self.waves_only {
            self.waves_alone(ui);
            self.save_question(&ctx);
            return;
        }
        if self.text.is_some() {
            egui::Panel::bottom("netlist")
                .resizable(true)
                .default_size(140.0)
                .show(ui, |ui| self.text_pane(ui));
            egui::CentralPanel::default().show(ui, |ui| {
                self.waves_split(ui);
                self.text_centre(ui);
            });
            self.save_question(&ctx);
            self.editor.frame_end(&ctx);
            return;
        }
        egui::Panel::left("parts")
            .resizable(true)
            .default_size(240.0)
            .show(ui, |ui| {
                let unlocked = self.live.is_none();
                ui.add_enabled_ui(unlocked, |ui| self.parts_list(ui));
            });
        egui::Panel::right("properties")
            .resizable(true)
            .default_size(280.0)
            .show(ui, |ui| {
                if self.live.is_some() {
                    ui.label(
                        RichText::new("A live run is going on: stop it (Esc) to edit.").weak(),
                    );
                }
                let unlocked = self.live.is_none();
                ui.add_enabled_ui(unlocked, |ui| {
                    self.properties
                        .show(ui, &mut self.document, &self.catalog, &mut self.editor);
                });
            });
        egui::Panel::bottom("netlist")
            .resizable(true)
            .default_size(200.0)
            .show(ui, |ui| self.netlist_pane(ui));
        egui::CentralPanel::default().show(ui, |ui| {
            self.waves_split(ui);
            self.toolbar(ui);
            self.refresh_netlist();
            let netlist = self.netlist.as_ref().expect("refreshed");
            let mut faulty: HashSet<ItemId> = match &netlist.result {
                Ok(_) => HashSet::new(),
                Err(problems) => problems.iter().filter_map(|p| p.item).collect(),
            };
            faulty.extend(netlist.parameters.iter().filter_map(|p| p.item));
            // What the last run's errors name, while the schematic is as it was.
            if self.problems_revision == Some(self.document.revision()) {
                faulty.extend(
                    self.problems
                        .iter()
                        .filter(|p| !p.warning)
                        .flat_map(|p| p.items.iter().copied()),
                );
            }
            let connectivity = netlist.result.as_ref().ok().map(|g| &g.connectivity);
            let stale = self.values_stale();
            let values = match &self.results {
                Some(r) if self.show_values => r.values.as_slice(),
                _ => &[],
            };
            let scene = Scene {
                catalog: &self.catalog,
                connectivity,
                faulty: &faulty,
                values,
                stale,
            };
            let live_scene = self.live_scene();
            let live = match (&live_scene, &mut self.live) {
                (Some((controls, glows)), Some(live)) => {
                    Some((canvas::LiveScene { controls, glows }, &mut live.gesture))
                }
                _ => None,
            };
            let shown = canvas::show(
                ui,
                &mut self.document,
                &mut self.view,
                &mut self.editor,
                &scene,
                live,
            );
            self.live_actions(shown.actions);
            if let Some(at) = self.editor.take_probe() {
                self.probe_at(at);
            }
            if let Some(text) = shown.hover.and_then(|at| self.hover_value(at)) {
                shown.response.on_hover_text_at_pointer(text);
            }
        });

        self.command_dialog(&ctx);
        self.save_question(&ctx);
        self.editor.frame_end(&ctx);
    }

    /// The viewer, below the rest of the centre, once there are waveforms.
    fn waves_split(&mut self, ui: &mut egui::Ui) {
        if let Some(viewer) = &mut self.waves {
            let height = ui.available_height();
            egui::Panel::bottom("waves")
                .resizable(true)
                .default_size(height * 0.45)
                .size_range(120.0..=(height - 80.0).max(120.0))
                .show(ui, |ui| viewer.show(ui));
        }
    }

    /// The window as a viewer only: the viewer, and a status line.
    fn waves_alone(&mut self, ui: &mut egui::Ui) {
        egui::Panel::bottom("status").show(ui, |ui| {
            ui.label(self.status.as_deref().unwrap_or("Ready"));
        });
        egui::CentralPanel::default().show(ui, |ui| match &mut self.waves {
            Some(viewer) => viewer.show(ui),
            None => {
                ui.centered_and_justified(|ui| {
                    ui.label(
                        "Open a waveform file (.raw): File > Open waveforms…, or drop it here.",
                    );
                });
            }
        });
    }
}

impl eframe::App for SimfApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if ctx.input(|i| i.viewport().close_requested()) && !self.may_close && self.is_dirty() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.leaving = Some(Leave::Quit);
        }
        self.show(ui);
    }
}

/// The first operating point of a simulation's first run, if it has one.
fn operating_point(simulation: &Simulation) -> Option<&simf_core::Dataset> {
    simulation
        .runs
        .first()?
        .datasets
        .iter()
        .find(|d| d.analysis == AnalysisKind::OperatingPoint)
}

/// The unit of a signal by its name: volts for `V(…)`, amperes for currents.
fn unit_of(signal: &str) -> &'static str {
    if signal.len() > 1 && signal[..2].eq_ignore_ascii_case("v(") {
        "V"
    } else {
        "A"
    }
}

/// Whether `path` names a waveform file (`.raw`, any case).
fn is_raw(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("raw"))
}
