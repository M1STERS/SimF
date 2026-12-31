//! The window: menus, the parts list, the schematic, and its netlist.

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use eframe::egui::{self, Key, KeyboardShortcut, Modifiers, RichText};
use simf_components::ComponentDef;
use simf_core::{AnalysisKind, SolverKind};
use simf_netlist::progress::Progress as BuildProgress;
use simf_netlist::{ParseOptions, RunSettings, Simulation, check_parameters};
use simf_schematic::{
    Catalog, Document, Element, Generated, ItemId, PartKind, Point, Problem, Reading, Schematic,
    generate, generate_with_command, pin_reading, relative_paths,
};

use crate::canvas::{self, Scene, View};
use crate::dialog::{Buttons, Pressed};
use crate::editor::{Editor, Tool};
use crate::icons::{self, Icon, Look};
use crate::properties::{CircuitAsk, CircuitView, Properties};
use crate::run::{Job, OpLabel, Outcome, Request, op_labels};
use crate::runner::{
    CommandDialog, DialogAnswer, Origin, RunForAnswer, RunForDialog, RunProblem, TextNetlist,
    parse_problem, run_problem,
};
use crate::said;
use crate::theme;
use crate::waves::{PlotKind, Viewer, Waves};

mod appearance_panel;
mod assist;
mod code_pane;
mod crates_pane;
mod drawer;
mod generator;
mod generator_panel;
mod kicad_pane;
mod lamps;
mod libraries_pane;
mod lights;
mod live_mode;
mod menus;
mod meters;
mod models_pane;
mod network_pane;
mod page_panel;
mod parts_pane;
mod phone_pane;
mod probes;
mod rebuild;
mod report_pane;
mod rust_pane;
mod scope;
mod scope_panel;
mod screens;
mod serial_pane;
mod setup_pane;
mod shafts;
mod sounds;
mod start_page;
mod updates_pane;
mod values;

pub use assist::{FindRust, Servers};
pub use drawer::Drawer;
pub use generator::{GeneratorKey, GeneratorView};
pub use menus::{KEYS, KeyGroup};
pub(crate) use meters::NO_READING;
pub use page_panel::WebPage;
pub(crate) use parts_pane::element_title;
pub(crate) use rebuild::is_cargo;
pub use serial_pane::{Monitor, NOT_IN_TIME as SERIAL_NOT_IN_TIME, SerialPort};

/// How close (in pixels) a probe click must be to a pin's end to take its current.
const PIN_PIXELS: f32 = 8.0;

/// The room (in pixels) the tools with their names need beside a live run's controls and
/// what these say of it: with less, the tools are their icons alone while it goes on.
const TOOLS_AND_RUN: f32 = 1000.0;

/// The room the tools with their names need beside Play: with less (the smallest window), they
/// are their icons alone.
const TOOLS_AND_PLAY: f32 = 660.0;

/// The room that rotate, mirror and delete, which a live run locks, need to be shown.
const LOCKED_TOOLS: f32 = 700.0;

/// The room that panels left large in another window leave the sheet, or the code, in this.
const SHEET: egui::Vec2 = egui::vec2(200.0, 100.0);

/// The widest a panel beside the sheet opens, however wide it was left in another window.
fn beside(ctx: &egui::Context) -> f32 {
    (ctx.content_rect().width() - SHEET.x) / 2.0
}

/// What Export netlist says when the schematic cannot give one.
const MISTAKES_NOT_EXPORTED: &str = "The schematic has mistakes (see Messages): nothing exported";

/// What takes the property pane away, and waits for what is typed there to be entered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AfterTyping {
    /// Play.
    Play,
    /// The Code tab.
    Code,
    /// The Appearance panel, which takes the pane's place.
    Appearance,
}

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
    /// A schematic of KiCad's, chosen in the file dialog.
    ImportKicad,
    /// A copy of the example `EXAMPLES[k]` (saved where the user chooses).
    Example(usize),
    /// Start the installer of the new version, and close the window.
    Install,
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
    /// The analysis line it ran in place of the schematic's (Play's default, Run for…).
    command: Option<String>,
}

/// The last results.
#[derive(Debug)]
struct Results {
    simulation: Simulation,
    /// The circuit they are of: its netlist without the analysis line
    /// ([`Generated::circuit_text`]); none for a text netlist. They are the schematic's
    /// results while it writes the same circuit, whatever was moved or probed since.
    circuit: Option<String>,
    /// The values of its operating point, on the schematic.
    values: Vec<OpLabel>,
    /// The analysis line the run had in place of the schematic's (Run for…), for a
    /// probe's run again.
    command: Option<String>,
    /// Which results they are ([`next_generation`]).
    generation: u64,
}

/// Where on the viewer's axis a value was read.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Where {
    /// The axis value (a time, a swept value).
    at: f64,
    /// Whether it is cursor 1 (else the end of the run).
    cursor: bool,
}

/// The netlist of one state of the document.
#[derive(Debug)]
struct NetlistView {
    revision: u64,
    path: Option<PathBuf>,
    result: Result<Generated, Vec<Problem>>,
    /// Its circuit text ([`Generated::circuit_text`]), when it could be written.
    circuit: Option<String>,
    /// Parameter values out of range or unreadable, as the netlist would refuse them.
    parameters: Vec<Problem>,
}

/// A line of the Messages tab ([`SimfApp::messages`]).
#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    /// What it says, from `warning: ` or `error: ` on.
    pub text: String,
    /// A warning, not an error.
    pub warning: bool,
    /// The parts and wires it is about.
    pub items: BTreeSet<ItemId>,
    /// The run's problem it is ([`SimfApp::problems`]), when that points somewhere: a
    /// line of a netlist open as text, or the simulation command, as well as items.
    problem: Option<usize>,
    /// Whether it is about a line of a program, which Show opens in the Code tab.
    in_code: bool,
    /// Whether it is about a header that was not found, which a library may have.
    no_header: bool,
    /// The vendor's model it says is missing, if SimF knows where it is.
    model: Option<&'static simf_models::KnownModel>,
}

/// A compiler's `line` with its file named without its folder (`blink.ino:5:3: error: …`);
/// any other line as it is.
fn with_short_name(line: &str) -> String {
    line.split_once(": ")
        .filter(|(place, _)| Path::new(place).is_absolute())
        .and_then(|(place, said)| {
            let name = Path::new(place).file_name()?.to_string_lossy();
            Some(format!("{name}: {said}"))
        })
        .unwrap_or_else(|| line.to_string())
}

impl Message {
    /// Whether it has a Show button: it is about something on the sheet, or points at a
    /// line or the simulation command.
    pub fn can_show(&self) -> bool {
        !self.items.is_empty() || self.problem.is_some()
    }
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
    /// The question for the folder of an example's files, while it is open.
    example_asked: Option<start_page::ExampleAsked>,
    /// Whether there is a newer SimF.
    updates: updates_pane::UpdatesPane,
    /// Help › Set up Arduino boards…
    setup: setup_pane::SetupPane,
    rust_setup: rust_pane::RustPane,
    report: report_pane::ReportPane,
    /// The window may close: the question was answered.
    may_close: bool,
    /// Whether SimF's look (colours, fonts) has been put on the window yet.
    themed: bool,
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
    /// Simulate › Advanced analysis…, while it is open.
    dialog: Option<CommandDialog>,
    /// Simulate › Run for…, while it is open.
    run_for: Option<RunForDialog>,
    /// The time Run for… last ran, for the session (not saved in the file).
    run_for_text: Option<String>,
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
    /// The Serial monitor.
    serial: serial_pane::SerialPane,
    /// The Network tab.
    network: network_pane::NetworkPane,
    /// The Phone tab.
    phone_pane: phone_pane::PhonePane,
    /// The page's panel.
    page: page_panel::PagePanel,
    /// Whether the parts list and the property pane were beside the sheet when it was drawn
    /// last.
    panels_shown: bool,
    /// Whether the parts list was beside the sheet when it was drawn last.
    parts_drawn: bool,
    /// The page of the Help menu that is open.
    help: Option<menus::HelpPage>,
    /// It was closed in the last frame.
    help_closed: bool,
    /// How the sheet was shown when a run took their room (its offset and scale).
    view_before: Option<(egui::Vec2, f32)>,
    /// What waits for the property being typed to be entered.
    after_typing: Option<AfterTyping>,
    /// The tab the drawer below the sheet shows.
    drawer: Drawer,
    /// Whether the drawer is open (`None` until the first frame decides).
    drawer_open: Option<bool>,
    /// The parts list's search and open categories.
    parts: parts_pane::PartsPane,
    /// The import of a schematic of KiCad's.
    kicad: kicad_pane::KicadPane,
    /// Whether File › Circuit properties… is open.
    circuit_open: bool,
    /// The firmware files' modification times, for rebuild on save.
    watch: rebuild::Watch,
    /// Whether the operating point's values are written on the schematic.
    show_values: bool,
    /// Each oscilloscope's state that is not saved, and its screen this frame.
    scopes: std::collections::HashMap<ItemId, scope::ScopeUi>,
    /// Each signal generator's panel state that is not saved.
    generators: std::collections::HashMap<ItemId, generator::GeneratorUi>,
    /// The last results' signals through AC coupling, by net, with the results'
    /// generation.
    scope_ac: (u64, std::collections::HashMap<String, Vec<f64>>),
    /// A popped-out scope window to bring to the front this frame.
    focus_viewport: Option<egui::ViewportId>,
    /// Whether the start page is shown in place of the sheet.
    start: bool,
    /// The files opened or saved last.
    recent: crate::recent::RecentFiles,
    /// The examples' schematics, read once, for their pictures.
    pictures: Option<Vec<Schematic>>,
    /// SimF's icon on the start page, once drawn.
    logo: Option<egui::TextureHandle>,
    /// The Code tab.
    code: code_pane::CodePane,
    /// Completion in it.
    assist: assist::Assist,
    /// The Libraries tab under it.
    library_pane: libraries_pane::LibrariesPane,
    /// The models of vendors.
    models: models_pane::ModelsPane,
    /// How arduino-cli is found and run.
    arduino: simf_netlist::arduino::Settings,
    /// How cargo is.
    cargo: simf_netlist::cargo::Settings,
    /// The window's look: its theme and the other choices about it.
    look: crate::appearance::Appearance,
    /// The panel they are made in.
    look_panel: appearance_panel::AppearancePanel,
}

/// A number no earlier results or live run had: what a scope tells them apart by.
fn next_generation() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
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
            example_asked: None,
            updates: updates_pane::UpdatesPane::default(),
            setup: setup_pane::SetupPane::default(),
            rust_setup: rust_pane::RustPane::default(),
            report: report_pane::ReportPane::default(),
            may_close: false,
            themed: false,
            title: String::new(),
            editor: Editor::default(),
            waves: None,
            waves_only: false,
            text: None,
            running: None,
            live: None,
            live_clock: None,
            serial: serial_pane::SerialPane::default(),
            network: network_pane::NetworkPane::default(),
            phone_pane: phone_pane::PhonePane::default(),
            page: page_panel::PagePanel::default(),
            panels_shown: true,
            parts_drawn: true,
            help: None,
            help_closed: false,
            view_before: None,
            after_typing: None,
            drawer: Drawer::default(),
            drawer_open: None,
            parts: parts_pane::PartsPane::default(),
            kicad: kicad_pane::KicadPane::default(),
            circuit_open: false,
            watch: rebuild::Watch::default(),
            results: None,
            problems: Vec::new(),
            problems_revision: None,
            dialog: None,
            run_for: None,
            run_for_text: None,
            solver: SolverKind::default(),
            jobs: None,
            probes: BTreeSet::new(),
            probe_pending: None,
            waves_from_run: false,
            show_values: true,
            scopes: std::collections::HashMap::new(),
            generators: std::collections::HashMap::new(),
            scope_ac: (0, std::collections::HashMap::new()),
            focus_viewport: None,
            start: false,
            recent: crate::recent::RecentFiles::default(),
            pictures: None,
            logo: None,
            code: code_pane::CodePane::default(),
            assist: assist::Assist::default(),
            library_pane: libraries_pane::LibrariesPane::default(),
            models: models_pane::ModelsPane::default(),
            arduino: simf_netlist::arduino::Settings::default(),
            cargo: simf_netlist::cargo::Settings::default(),
            look: crate::appearance::Appearance::default(),
            look_panel: appearance_panel::AppearancePanel::default(),
        };
        app.reload_library();
        app
    }

    /// Finds and runs arduino-cli as `settings` say, for builds and for libraries (tests
    /// give a stand-in).
    pub fn set_arduino(&mut self, settings: simf_netlist::arduino::Settings) {
        self.arduino = settings;
    }

    /// The same for cargo.
    pub fn set_cargo(&mut self, settings: simf_netlist::cargo::Settings) {
        self.cargo = settings;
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
    /// waveforms (`.raw`, `.simr`) in a window that is only the viewer.
    pub fn from_path(path: &Path, libraries: Vec<PathBuf>) -> Result<Self, String> {
        if is_waves(path) {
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

    /// Shows `waves` in the viewer, in place of what it showed (leaving the start page, to
    /// show it).
    pub fn show_waves(&mut self, waves: Waves) {
        self.waves = Some(Viewer::new(waves));
        self.start = false;
        self.drawer = Drawer::Graphs;
        self.drawer_open = Some(true);
        self.waves_from_run = false;
    }

    /// Opens a `.raw` or `.simr` file in the viewer; what went wrong goes to the status line.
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
        let graphs_shown = self.drawer == Drawer::Graphs && self.drawer_open == Some(true);
        if !self.waves_only && !graphs_shown {
            return false;
        }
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

    /// Whether the values on the schematic are of another circuit than the one it
    /// shows now (an edit changed what the netlist says).
    pub fn values_stale(&self) -> bool {
        self.results.is_some() && !self.results_current()
    }

    /// The pins whose currents runs record (`X1.a`).
    pub fn probed_pins(&self) -> &BTreeSet<String> {
        &self.probes
    }

    /// Whether anything has changes not saved: the document, or the code.
    fn is_dirty(&self) -> bool {
        self.document_dirty() || self.code_dirty()
    }

    /// Whether the document has changes not saved: the schematic's, or the text's.
    fn document_dirty(&self) -> bool {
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
        self.reload_models();
        self.catalog = Catalog::for_folder(&self.document.folder(), &self.libraries);
        self.editor.forget_way();
        let (components, errors) = self.catalog.library().list();
        self.components = components;
        self.component_errors = errors.iter().map(ToString::to_string).collect();
        self.netlist = None;
    }

    fn replace_document(&mut self, document: Document) {
        self.document = document;
        self.kicad.from = None;
        self.text = None;
        self.waves_only = false;
        self.view = View::default();
        self.editor = Editor::default();
        self.properties = Properties::new(self.libraries.clone());
        self.circuit_open = false;
        self.start = false;
        self.code = code_pane::CodePane::default();
        self.library_pane.leave_circuit();
        self.leave_assist();
        // Ids start again in each document: no instrument's panel state carries over.
        self.scopes.clear();
        self.generators.clear();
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
        self.run_for = None;
        self.probes.clear();
        self.probe_pending = None;
        self.serial.forget();
        self.network = network_pane::NetworkPane::default();
        self.phone_pane = phone_pane::PhonePane::default();
        self.page.next_document();
        self.after_typing = None;
        self.view_before = None;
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
            circuit: result.as_ref().ok().map(Generated::circuit_text),
            result,
            parameters,
        });
        // Results that are still the circuit's (a move that renamed no net): their
        // operating point's values go where the parts and wires are now.
        if self.results_current()
            && let Some(Ok(generated)) = self.netlist.as_ref().map(|n| &n.result)
            && let Some(results) = self.results.as_ref().filter(|r| r.circuit.is_some())
            && let Some(op) = operating_point(&results.simulation)
        {
            let values = op_labels(
                self.document.schematic(),
                &self.catalog,
                &generated.connectivity,
                op,
            );
            if let Some(results) = &mut self.results {
                results.values = values;
            }
        }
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
        self.editor.place_text(&mut self.document);
        if self.is_dirty() {
            self.leaving = Some(action);
        } else {
            self.leave(action, ctx);
        }
    }

    fn leave(&mut self, action: Leave, ctx: &egui::Context) {
        match action {
            Leave::New => {
                self.replace_document(Document::default());
                // What it says is of the circuit that went.
                self.status = None;
            }
            Leave::Open => self.open_dialog(),
            Leave::OpenPath(path) => self.open(&path),
            Leave::ImportKicad => self.import_kicad_dialog(),
            Leave::Example(k) => self.ask_example(k),
            Leave::Install => self.install_update(ctx),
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
        let mut dialog = rfd::FileDialog::new().add_filter("Waveforms", &["raw", "simr"]);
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

    /// Files dropped on the window: `.raw` and `.simr` files open in the viewer, and models
    /// (any file, while a dialog asks for one) are added.
    fn dropped_files(&mut self, ctx: &egui::Context) {
        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        for file in dropped {
            let path = file.path().to_path_buf();
            if self.model_dialog_open() || models_pane::is_model(&path) {
                self.offer_model(&path);
            } else if self.keep_import_dialog() {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                self.status = Some(format!(
                    "{name} was not opened: finish or cancel the import first"
                ));
            } else if is_waves(&path) {
                self.open_waves(&path);
            } else {
                self.ask_or(Leave::OpenPath(path), ctx);
            }
        }
    }

    /// Opens the schematic or netlist file `path` (a schematic is a `.simf` file, or one of
    /// KiCad's; any other file is a netlist, opened as text) in place of the current one (unsaved
    /// changes are lost: the caller asks first).
    pub fn open(&mut self, path: &Path) {
        if kicad_pane::is_kicad(path) {
            self.import_kicad(path);
            return;
        }
        if !simf_schematic::is_schematic(path) {
            match TextNetlist::open(path) {
                Ok(netlist) => {
                    self.replace_document(Document::default());
                    self.text = Some(netlist);
                    self.status = None;
                    self.recent.add(path);
                }
                Err(e) => self.status = Some(format!("Cannot open {}: {e}", path.display())),
            }
            return;
        }
        match Document::open(path) {
            Ok(document) => {
                self.replace_document(document);
                self.status = None;
                self.recent.add(path);
            }
            Err(e) => self.status = Some(format!("Cannot open {}: {e}", path.display())),
        }
    }

    /// Saves to the document's file, or asks for one; whether it was saved.
    fn save(&mut self) -> bool {
        self.editor.place_text(&mut self.document);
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
        self.editor.place_text(&mut self.document);
        if self.text.is_some() {
            return self.save_netlist_as();
        }
        let mut dialog = rfd::FileDialog::new()
            .add_filter("SimF schematic", &["simf"])
            .set_file_name("schematic.simf");
        // An imported circuit goes beside KiCad's file, with its name.
        let imported = self.kicad.from.as_ref();
        let imported = imported.map(|p| p.with_extension(simf_schematic::EXTENSION));
        if let Some(path) = self.document.path().or(imported.as_deref()) {
            if let Some(dir) = path.parent() {
                dialog = dialog.set_directory(dir);
            }
            if let Some(name) = path.file_name() {
                dialog = dialog.set_file_name(name.to_string_lossy());
            }
        }
        dialog.save_file().is_some_and(|path| self.save_to(&path))
    }

    /// Saves the schematic, or the netlist open as text, to `path`, which becomes its
    /// file and goes first on the recent list (File → Save as… without its dialog). A
    /// name with no extension gets `.simf`, or `.cir`. Whether it was saved; the status
    /// line says where, or why not.
    pub fn save_to(&mut self, path: &Path) -> bool {
        let mut path = path.to_path_buf();
        if let Some(text) = &mut self.text {
            if path.extension().is_none() {
                path.set_extension("cir");
            }
            return match text.save_as(&path) {
                Ok(()) => {
                    self.status = Some(format!("Saved {}", path.display()));
                    self.recent.add(&path);
                    true
                }
                Err(e) => {
                    self.status = Some(format!("Cannot save {}: {e}", path.display()));
                    false
                }
            };
        }
        if path.extension().is_none() {
            path.set_extension(simf_schematic::EXTENSION);
        }
        let folder_changes = path.parent() != self.document.path().and_then(Path::parent);
        match self.document.save_as(&path) {
            Ok(()) => {
                self.status = Some(format!("Saved {}", path.display()));
                self.recent.add(&path);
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
        let Some(text) = &self.text else {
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
        dialog.save_file().is_some_and(|path| self.save_to(&path))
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

    fn export_image(&mut self, ctx: &egui::Context, white: bool) {
        let stem = self
            .document
            .path()
            .and_then(Path::file_stem)
            .map_or_else(|| "schematic".into(), |s| s.to_string_lossy().into_owned());
        let dialog = rfd::FileDialog::new()
            .add_filter("PNG image", &["png"])
            .add_filter("SVG image, sharp at any size", &["svg"])
            .set_directory(self.document.folder())
            .set_file_name(format!("{stem}.png"));
        if let Some(path) = dialog.save_file() {
            // What it says is in the status line either way.
            let _ = self.export_image_to(ctx, &path, white);
        }
    }

    /// Writes a picture of the whole schematic to `path`, an SVG file if it ends so and a PNG
    /// file otherwise: on white, or in the colours of the window's theme (File → Export image
    /// without its dialog). What it did is also the status line.
    pub fn export_image_to(
        &mut self,
        ctx: &egui::Context,
        path: &Path,
        white: bool,
    ) -> Result<String, String> {
        let schematic = self.document.schematic();
        let picture = if white {
            crate::picture::on_white(schematic, &self.catalog)
        } else {
            crate::picture::picture(schematic, &self.catalog, theme::of(ctx))
        };
        let said = match picture.map(|p| p.save(path)) {
            None => Err("There is nothing on the sheet to export".to_string()),
            Some(Err(e)) => Err(format!("Cannot write {}: {e}", path.display())),
            Some(Ok(())) => Ok(format!("Exported {}", path.display())),
        };
        self.status = Some(match &said {
            Ok(s) | Err(s) => s.clone(),
        });
        said
    }

    /// Writes the schematic's netlist, as the Netlist tab shows it, to `path` (File →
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

    /// Starts simulating what is open as a batch (on its own thread), unless a
    /// simulation is running: the schematic's command (with none, the default
    /// transient), or the netlist open as text. A schematic with mistakes is not
    /// simulated: its mistakes are listed.
    pub fn run(&mut self) {
        self.batch(None);
    }

    /// Simulate › Run for… without its dialog: runs the schematic for `seconds`
    /// (`.tran 0 <seconds>` in place of its command, for this run only) as a batch, as
    /// fast as it can. Not for a netlist open as text, which has its own commands.
    pub fn run_for(&mut self, seconds: f64) {
        if self.text.is_some() || !(seconds.is_finite() && seconds > 0.0) {
            return;
        }
        self.batch(Some(format!(".tran 0 {seconds}")));
    }

    /// A batch run of what is open, with `command` in place of the schematic's.
    fn batch(&mut self, command: Option<String>) {
        if self.running.is_some() || self.waves_only {
            return;
        }
        if self.live.is_some() {
            self.status = Some("Stop the live run first (Esc)".into());
            return;
        }
        if self.text.is_none() && !self.save_before_run() {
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
        let Some((request, ran)) = self.schematic_request(command.as_deref()) else {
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
            // Any signal can be probed after a run.
            all_signals: true,
            ..RunSettings::default()
        }
    }

    /// How arduino-cli and cargo are run for a build that tells `progress` how far it is.
    fn builders(
        &self,
        progress: &BuildProgress,
    ) -> (
        simf_netlist::arduino::Settings,
        simf_netlist::cargo::Settings,
    ) {
        (
            simf_netlist::arduino::Settings {
                progress: progress.clone(),
                ..self.arduino.clone()
            },
            simf_netlist::cargo::Settings {
                progress: progress.clone(),
                ..self.cargo.clone()
            },
        )
    }

    /// What a run of the netlist open as text reads, and its name for the viewer.
    fn text_request(&mut self) -> Option<(Request, String)> {
        let settings = self.settings();
        let (firmware, cargo) = self.builders(&BuildProgress::default());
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
                firmware,
                cargo,
                ..ParseOptions::default()
            },
            settings,
        };
        Some((request, source))
    }

    /// What a run of the schematic reads: its netlist, with the pins probed and the
    /// glowing parts' pins recorded; and the schematic as it is. `command`, when given,
    /// is its analysis line in place of the schematic's, for this run only. A schematic
    /// with mistakes gives none: its mistakes are listed.
    fn schematic_request(&mut self, command: Option<&str>) -> Option<(Request, Ran)> {
        self.run_builds();
        let revision = self.document.revision();
        let settings = self.settings();
        self.refresh_netlist();
        let netlist = self.netlist.as_ref().expect("refreshed");
        let given;
        let result = match command {
            None => &netlist.result,
            Some(command) => {
                given = generate_with_command(
                    self.document.schematic(),
                    &self.catalog,
                    &self.document.fallback_title(),
                    Some(command),
                );
                &given
            }
        };
        let generated = match result {
            Ok(generated) => generated.clone(),
            Err(problems) => {
                self.problems = problems
                    .iter()
                    .map(crate::runner::schematic_problem)
                    .collect();
                self.drawer = Drawer::Messages;
                self.drawer_open = Some(true);
                self.problems_revision = Some(revision);
                self.status = Some("The schematic has mistakes (see Messages): nothing ran".into());
                return None;
            }
        };
        // An ammeter a wire runs through: a loop of 0 V sources no run can solve, said
        // at the meter rather than at its inner parts.
        let shorted = meters::shorted_ammeters(
            self.document.schematic(),
            &self.catalog,
            &generated.connectivity,
        );
        if !shorted.is_empty() {
            self.problems = shorted
                .into_iter()
                .map(|(id, message)| {
                    let mut problem = RunProblem::new(message);
                    problem.items.insert(id);
                    problem
                })
                .collect();
            self.drawer = Drawer::Messages;
            self.drawer_open = Some(true);
            self.problems_revision = Some(revision);
            self.status = Some(format!("Error: {}", self.problems[0].message));
            return None;
        }
        let schematic = self.document.schematic();
        let catalog = &self.catalog;
        let glowing = crate::run::glow_pins(schematic, catalog);
        // The component pins the sheet's current probes are on.
        let probed = schematic.probes.iter().filter_map(|p| {
            match simf_schematic::probe_reading(schematic, catalog, None, p) {
                Reading::Ammeter { request, .. } => Some(request),
                _ => None,
            }
        });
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
            .chain(probed)
            .collect();
        let pin_currents = pin_currents.into_iter().collect();
        let (firmware, cargo) = self.builders(&BuildProgress::default());
        let request = Request {
            text: generated.text.clone(),
            dir: self.document.folder(),
            options: ParseOptions {
                libraries: self.libraries.clone(),
                firmware,
                cargo,
                pin_currents,
                ..ParseOptions::default()
            },
            settings,
        };
        let ran = Ran {
            schematic: schematic.clone(),
            generated,
            command: command.map(str::to_string),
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
        let probe_signals = self.probe_signals();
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
                self.library_pane.built(finished.libraries.clone());
                self.problems.clear();
                let mut list = crate::runner::Warnings::default();
                for w in &finished.simulation.warnings {
                    list.add(&mut self.problems, w, origin.as_ref());
                }
                self.problems_revision = Some(revision);
                let names = origin
                    .as_ref()
                    .map(|o| crate::run::sheet::renamed_parts(o.schematic))
                    .unwrap_or_default();
                let bauds = self.serial_bauds();
                self.serial
                    .after_batch(&finished.simulation, names.clone(), bauds);
                let waves = Waves::from_simulation(&finished.simulation, source);
                match &mut self.waves {
                    Some(viewer) => viewer.replace_waves(waves),
                    None => self.waves = Some(Viewer::new(waves)),
                }
                if let Some(viewer) = &mut self.waves {
                    viewer.name_parts(names);
                    SimfApp::plot_if_empty(viewer, &probe_signals);
                }
                // A run in time shows on the scopes' screens, if there are any.
                let in_time = finished
                    .simulation
                    .runs
                    .first()
                    .and_then(|r| r.datasets.first())
                    .is_some_and(|d| d.analysis == AnalysisKind::Transient);
                self.drawer = if in_time && self.has_scope() {
                    Drawer::Instruments
                } else {
                    Drawer::Graphs
                };
                self.drawer_open = Some(true);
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
                        " ({} warnings: see Messages)",
                        self.problems.len()
                    ));
                }
                self.status = Some(status);
                self.results = Some(Results {
                    simulation: finished.simulation,
                    circuit: ran
                        .as_ref()
                        .filter(|_| self.text.is_none())
                        .map(|r| r.generated.circuit_text()),
                    values,
                    command: ran.as_ref().and_then(|r| r.command.clone()),
                    generation: next_generation(),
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
        self.drawer = Drawer::Messages;
        self.drawer_open = Some(true);
        self.status = Some(format!("Error: {}", self.problems[0].message));
        self.problems_revision = Some(revision);
        self.set_up_what_is_missing(setup_pane::Wanted::Run);
    }

    /// Plots what lies at `at` on the sheet, placing nothing (Alt+click): a wire's
    /// voltage, a pin's current. Says in the status line what it did, or why not.
    pub fn probe_at(&mut self, at: [f32; 2]) {
        self.refresh_netlist();
        let schematic = self.document.schematic();
        let wanted = match self.pin_near(at) {
            Some((part, k, pin)) => pin_reading(schematic.part(part).expect("found"), k, &pin),
            None => match self.net_at(at) {
                Ok(net) if net == "0" => Reading::Ground,
                Ok(net) => Reading::Signal(format!("V({net})")),
                Err(why) => Reading::Nothing(why),
            },
        };
        let signal = match wanted {
            Reading::Signal(signal) => signal,
            Reading::Ground => {
                self.status = Some("That is ground: 0 V".into());
                return;
            }
            Reading::Nothing(why) => {
                self.status = Some(why);
                return;
            }
            Reading::Ammeter { request, signal } => {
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
                        // The run the results came from: Run for… with its length.
                        let command = self.results.as_ref().and_then(|r| r.command.clone());
                        self.batch(command);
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
        // The run names parts by their netlist names: say the names shown.
        let shown = crate::run::sheet::shown_name(signal, self.document.schematic());
        if self.live.is_some() {
            if self.waves.is_some() {
                self.drawer = Drawer::Graphs;
                self.drawer_open = Some(true);
            }
            self.status = Some(match self.waves.as_mut().map(|v| v.add(signal)) {
                Some(Ok(_)) => format!("Plotted {shown}"),
                Some(Err(e)) => format!("Cannot plot {shown}: {e}"),
                None => format!("{shown} shows once the live run has its first points"),
            });
            return;
        }
        let Some(results) = &self.results else {
            self.status = Some(format!(
                "Press Play (F5) and probe while it runs, or Run for… (Shift+F5), to see {shown}"
            ));
            return;
        };
        // An edit may have renamed the nets: the old results could be another net's.
        if !self.results_current() {
            self.status = Some(format!(
                "The schematic changed since the last run: run it again to see {shown}"
            ));
            return;
        }
        if self.waves.is_some() && !self.waves_from_run {
            self.status = Some(format!(
                "The viewer shows a waveform file, not the last run: run again to see {shown}"
            ));
            return;
        }
        if let Some(viewer) = &mut self.waves
            && viewer.plot().kind != PlotKind::OperatingPoint
        {
            self.drawer = Drawer::Graphs;
            self.drawer_open = Some(true);
            self.status = Some(match viewer.add(signal) {
                Ok(_) => format!("Plotted {shown}"),
                Err(e) => format!("Cannot plot {shown}: {e}"),
            });
            return;
        }
        self.status = Some(
            match operating_point(&results.simulation)
                .and_then(|op| crate::run::sheet::value(op, signal))
            {
                Some(v) => format!(
                    "{shown} = {}",
                    crate::waves::scale::engineering(v, unit_of(signal))
                ),
                None => format!("No {shown} in the results"),
            },
        );
    }

    /// The name of the net at `at` on the sheet (a wire's or a label's), or why there
    /// is none.
    fn net_at(&self, at: [f32; 2]) -> Result<String, String> {
        let schematic = self.document.schematic();
        let tolerance = PIN_PIXELS / self.view.scale;
        let Some(id) = simf_schematic::hit_drawn(
            schematic,
            &self.catalog,
            at,
            tolerance,
            self.editor.tag_boxes(),
        ) else {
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

    /// Whether there are results of the schematic as it is now: the circuit that ran is
    /// the one its netlist writes now, line for line but the analysis (or the netlist
    /// is edited as text, whatever its text: it names its nodes itself). Until the
    /// netlist of the document as it is has been written, they are not.
    fn results_current(&self) -> bool {
        self.results.as_ref().is_some_and(|r| {
            r.circuit.as_ref().is_none_or(|ran| {
                self.netlist.as_ref().is_some_and(|n| {
                    n.revision == self.document.revision() && n.circuit.as_ref() == Some(ran)
                })
            })
        })
    }

    /// What the pointer shows over a wire after a run with an axis: its voltage at
    /// cursor 1 of the viewer, or at the end.
    fn hover_value(&self, at: [f32; 2]) -> Option<String> {
        if let Some(live) = &self.live {
            let over = simf_schematic::hit_drawn(
                self.document.schematic(),
                &self.catalog,
                at,
                8.0 / self.view.scale,
                self.editor.tag_boxes(),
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
        let net = self.net_at(at).ok()?;
        let name = format!("V({net})");
        if net == "0" {
            return Some(format!("{name} = 0 V"));
        }
        let (value, x) = self.value_at_cursor(&name)?;
        let plot = self.waves.as_ref()?.plot();
        let where_ = if x.cursor { "cursor 1" } else { "the end" };
        Some(format!(
            "{name} = {} at {} ({where_})",
            crate::waves::scale::engineering(value, "V"),
            crate::waves::scale::engineering(x.at, &plot.axis.unit)
        ))
    }

    /// The value of `name` in the viewer's plot, when it is a transient or a DC sweep:
    /// at cursor 1, or at the end of the first run without one; and where that is.
    /// Whether the viewer shows this circuit's last run is the caller's to check.
    fn value_at_cursor(&self, name: &str) -> Option<(f64, Where)> {
        let viewer = self.waves.as_ref()?;
        let plot = viewer.plot();
        if !matches!(plot.kind, PlotKind::Transient | PlotKind::Sweep) {
            return None;
        }
        let s = plot.signal(name)?;
        let run = plot.runs.first()?;
        let cursor = viewer.cursor_x(0);
        let at = cursor.or_else(|| run.x_range().map(|(_, hi)| hi))?;
        let (table, column) = run.table_of(plot.columns(s).0);
        let value = table.value_entering(column, at)?;
        Some((
            value,
            Where {
                at,
                cursor: cursor.is_some(),
            },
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
            // A `.dc` sweeps a source by its netlist name (`VBAT` for a source named BAT).
            .map(|p| p.netlist_name())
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
                self.run();
            }
            DialogAnswer::Clear => {
                self.dialog = None;
                if !self.document.schematic().command.is_empty() {
                    self.document
                        .change("Simulation command", |s| s.command.clear());
                }
                self.status = Some(if simf_schematic::has_analysis(self.document.schematic()) {
                    "Command cleared: the analysis in the directives is what runs".into()
                } else {
                    format!(
                        "The circuit has no analysis: Play and simf run use {}",
                        simf_schematic::DEFAULT_TRANSIENT
                    )
                });
            }
        }
    }

    /// Opens Simulate › Advanced analysis… on the schematic's command. Not while a run
    /// goes on: its Run would not start.
    pub fn edit_command(&mut self) {
        if self.text.is_none() && !self.waves_only && self.live.is_none() && self.running.is_none()
        {
            self.dialog = Some(CommandDialog::new(&self.document.schematic().command));
        }
    }

    /// Simulate › Advanced analysis…, if open, to fill in (for tests).
    pub fn command_dialog_mut(&mut self) -> Option<&mut CommandDialog> {
        self.dialog.as_mut()
    }

    /// The time Run for… shows first: the last one run this session; else the stop
    /// time of the schematic's `.tran`; else the default transient's.
    fn run_for_first(&self) -> String {
        if let Some(text) = &self.run_for_text {
            return text.clone();
        }
        // (An empty command reads as the transient's fields with their own defaults.)
        let command = &self.document.schematic().command;
        let own = crate::run::Fields::read(command)
            .filter(|f| {
                !command.trim().is_empty()
                    && f.analysis == crate::run::Analysis::Tran
                    && !f.stop.is_empty()
            })
            .map(|f| f.stop);
        own.unwrap_or_else(|| {
            crate::run::Fields::read(simf_schematic::DEFAULT_TRANSIENT)
                .map(|f| f.stop)
                .unwrap_or_default()
        })
    }

    /// Opens Simulate › Run for… (Shift+F5). Not for a netlist open as text.
    pub fn open_run_for(&mut self) {
        if self.text.is_none() && !self.waves_only && self.running.is_none() && self.live.is_none()
        {
            let mut dialog = RunForDialog::new(&self.run_for_first());
            dialog.sine = self.fastest_sine();
            self.run_for = Some(dialog);
        }
    }

    /// Simulate › Run for…, if open, to fill in (for tests).
    pub fn run_for_dialog_mut(&mut self) -> Option<&mut RunForDialog> {
        self.run_for.as_mut()
    }

    /// Run for…, while open.
    fn run_for_dialog(&mut self, ctx: &egui::Context) {
        let Some(dialog) = &mut self.run_for else {
            return;
        };
        match dialog.show(ctx) {
            RunForAnswer::Open => {}
            RunForAnswer::Cancel => self.run_for = None,
            RunForAnswer::Run(seconds) => {
                self.run_for_text = Some(dialog.text.trim().to_string());
                self.run_for = None;
                self.run_for(seconds);
            }
        }
    }

    /// Writes "Save results as…": each analysis of the last results as a `.raw` file
    /// (`out.raw`, or `out.tran.raw`, `out.op.raw`… for several), as `simf run --raw`; or,
    /// to a `.simr` file, everything in that one, as `simf run --simr`.
    pub fn save_results(&mut self, base: &Path) -> Result<Vec<PathBuf>, String> {
        let Some(results) = &self.results else {
            return Err("there are no results to save".into());
        };
        let simulation = &results.simulation;
        let title = self
            .current_path()
            .and_then(Path::file_name)
            .map_or_else(|| "SimF".into(), |n| n.to_string_lossy().into_owned());
        if has_extension(base, "simr") {
            simf_io::write_results_file(&simulation.clone().into_results(title), base)
                .map_err(|e| format!("cannot write {}: {e}", base.display()))?;
            return Ok(vec![base.to_path_buf()]);
        }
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
            .add_filter("SimF results", &["simr"])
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
        if let Some(place) = &problem.place {
            self.show_place(k, place);
            return;
        }
        self.show_items(&problem.items);
        if problem.command {
            self.edit_command();
        }
    }

    // -----------------------------------------------------------------------------
    // Drawing
    // -----------------------------------------------------------------------------

    /// Does `next`, which takes the property pane away: first the field being typed there is
    /// left, which enters its value as the pane is drawn in this frame, and `next` is done in
    /// the next one ([`SimfApp::typed`]). (On the Code tab, a name that could not be used
    /// waits in its field: the pane is shown again.)
    fn once_typed(&mut self, ctx: &egui::Context, next: AfterTyping) {
        let schematic = self.text.is_none() && !self.waves_only;
        if schematic && self.live.is_none() && self.properties.is_typing() {
            self.show_code(false);
            ctx.memory_mut(|m| m.stop_text_input());
            self.after_typing = Some(next);
            ctx.request_repaint();
            return;
        }
        match next {
            AfterTyping::Play => self.play(),
            AfterTyping::Code => self.show_code(true),
            AfterTyping::Appearance => self.show_appearance(true),
        }
    }

    /// Does what waited for a property to be entered. A name that cannot be used stays in its
    /// field: a run would hide it, with what is wrong with it.
    fn typed(&mut self) {
        match self.after_typing.take() {
            Some(AfterTyping::Play) if self.properties.is_typing() => {
                self.status = Some(
                    "Not started: what is typed in the property pane cannot be used. Correct \
                     it, or press Esc in its field"
                        .into(),
                );
            }
            Some(AfterTyping::Appearance) if self.properties.is_typing() => {
                self.status = Some(
                    "Appearance is not opened: what is typed in the property pane cannot be \
                     used. Correct it, or press Esc in its field"
                        .into(),
                );
            }
            Some(AfterTyping::Play) => self.play(),
            Some(AfterTyping::Code) => self.show_code(true),
            Some(AfterTyping::Appearance) => self.show_appearance(true),
            None => {}
        }
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        let pressed = |modifiers: Modifiers, key: Key| {
            ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(modifiers, key)))
        };
        // Read before anything else, so that a panel no longer drawn loses the keys.
        let generator_keys = self.generator_with_keys();
        // A dialog has the keys: none reaches the sheet, the viewer or the run behind it
        // (Escape closes the dialog).
        if self.dialog.is_some()
            || self.run_for.is_some()
            || self.circuit_open
            || self.code_asks()
            || self.libraries_ask()
            || self.model_dialog_open()
            || self.import_dialog_open()
            || self.help.is_some()
        {
            return;
        }
        // A generator's panel that was clicked takes its keys first: Esc then drops what is
        // typed on it rather than stopping a run.
        self.generator_keyboard(ctx, generator_keys);
        let shift_command = Modifiers::COMMAND | Modifiers::SHIFT;
        if pressed(Modifiers::NONE, Key::F1) {
            self.help = Some(menus::HelpPage::Keys);
            return;
        }
        if pressed(Modifiers::COMMAND, Key::Comma) {
            if self.appearance_open() {
                self.show_appearance(false);
            } else {
                self.once_typed(ctx, AfterTyping::Appearance);
            }
        }
        // The start page: only opening a file, or a new one.
        if self.start {
            if pressed(Modifiers::COMMAND, Key::O) {
                self.ask_or(Leave::Open, ctx);
            } else if pressed(Modifiers::COMMAND, Key::N) {
                self.ask_or(Leave::New, ctx);
            }
            return;
        }
        let code = self.code_shown();
        if code {
            self.code_keys(ctx);
        }
        // A netlist edited as text: the text field undoes and redoes its own typing. A
        // live run locks the schematic.
        if self.text.is_none() && self.live.is_none() && !code {
            if pressed(shift_command, Key::Z) || pressed(Modifiers::COMMAND, Key::Y) {
                self.document.redo();
            } else if pressed(Modifiers::COMMAND, Key::Z) {
                self.document.undo();
            }
        }
        if pressed(shift_command, Key::S) {
            self.save_as();
        } else if pressed(Modifiers::COMMAND, Key::S) {
            if code {
                self.save_code();
            } else {
                self.save();
            }
        }
        if pressed(Modifiers::COMMAND, Key::O) {
            self.ask_or(Leave::Open, ctx);
        }
        if pressed(Modifiers::COMMAND, Key::N) {
            self.ask_or(Leave::New, ctx);
        }
        if pressed(Modifiers::SHIFT, Key::F5) {
            self.open_run_for();
        } else if pressed(Modifiers::NONE, Key::F5) {
            self.once_typed(ctx, AfterTyping::Play);
        }
        if self.live.is_some() && pressed(Modifiers::NONE, Key::F6) {
            self.pause_or_resume();
        }
        // Escape stops a run, unless a text field has it. (A date's box has lost the keyboard to
        // the key by now.)
        let typing = self.live.as_ref().is_some_and(|l| l.gesture.is_typing());
        if (self.running.is_some() || self.live.is_some())
            && !ctx.text_edit_focused()
            && !typing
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
        if self.waves_only || self.text.is_some() || code {
            return;
        }
        if !ctx.text_edit_focused() && !self.editor.naming() && pressed(Modifiers::NONE, Key::F) {
            self.view.fit_pending = true;
        }
        if self.live.is_some() {
            return;
        }
        self.editor.keys(ctx, &mut self.document, &self.catalog);
    }

    fn save_question(&mut self, ctx: &egui::Context) {
        let Some(action) = self.leaving.clone() else {
            return;
        };
        let mut unsaved = self.unsaved_code();
        if self.document_dirty() {
            let name = self.current_path().and_then(Path::file_name).map_or_else(
                || "the new schematic".into(),
                |n| n.to_string_lossy().into_owned(),
            );
            unsaved.insert(0, name);
        }
        let name = match unsaved.split_last() {
            Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
            _ => unsaved.concat(),
        };
        let mut answer = None;
        let modal = egui::Modal::new(egui::Id::unique("save changes?")).show(ctx, |ui| {
            ui.set_width(380.0);
            ui.heading(format!("Save the changes to {name}?"));
            ui.label("Without saving, they are lost.");
            let buttons = Buttons::new("Save").other("Don't save", String::new());
            match buttons.show(ui) {
                Some(Pressed::Main) => answer = Some(true),
                Some(Pressed::Other) => answer = Some(false),
                Some(Pressed::Cancel) => self.leaving = None,
                None => {}
            }
        });
        // Escape, or a click beside the question: as Cancel.
        if answer.is_none() && modal.should_close() {
            self.leaving = None;
        }
        match answer {
            Some(true) => {
                if !self.document_dirty() || self.save() {
                    self.leaving = None;
                    // A file that cannot be saved is shown, with why: nothing is left.
                    if self.save_all_code() {
                        self.leave(action, ctx);
                    }
                }
            }
            Some(false) => {
                self.leaving = None;
                self.leave(action, ctx);
            }
            None => {}
        }
    }

    /// The toolbar: the tools and what can be done to the selection on the left (for a
    /// schematic), the command and the run's controls on the right.
    fn toolbar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            if self.text.is_none() {
                self.page_switch(ui);
                // There is not always room for the names, least beside a live run's controls.
                let needed = match self.live {
                    Some(_) => TOOLS_AND_RUN,
                    None => TOOLS_AND_PLAY,
                };
                let words = ui.available_width() >= needed;
                if self.code_shown() {
                    // A live run locks the schematic, not the code.
                    self.code_tools(ui, words);
                } else {
                    let unlocked = self.live.is_none();
                    // In a small window, what a run locks gives its room to what the run says.
                    let all = unlocked || ui.available_width() >= LOCKED_TOOLS;
                    ui.add_enabled_ui(unlocked, |ui| self.tools(ui, words, all));
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                self.run_controls(ui);
            });
        });
    }

    /// The tools (with their names when `words`), then (when `all`) rotate, mirror and
    /// delete, then what is being placed.
    fn tools(&mut self, ui: &mut egui::Ui, words: bool, all: bool) {
        let colors = theme::of(ui.ctx());
        // Text and Junction are shown by their icons alone: they are seldom needed.
        let tools = [
            (Tool::Select, Icon::Select, true, "S"),
            (Tool::Wire, Icon::Wire, true, "W"),
            (Tool::Label, Icon::Label, true, "L"),
            (Tool::Text, Icon::Text, false, "T"),
            (Tool::Ground, Icon::Ground, true, "G"),
            (Tool::Junction, Icon::Junction, false, "J"),
            (Tool::Probe, Icon::Probe, true, "P"),
        ];
        for (tool, icon, labelled, key) in tools {
            let on = std::mem::discriminant(&self.editor.tool) == std::mem::discriminant(&tool);
            let name = tool.name();
            if icons::button(
                ui,
                icon,
                (labelled && words).then_some(name),
                name,
                Look::Quiet,
                on,
            )
            .on_hover_text(format!("{name} ({key}): {}", tool.hint()))
            .clicked()
            {
                self.editor.set_tool(tool);
            }
        }
        if !all {
            return;
        }
        icons::divider(ui);
        if icons::button(ui, Icon::Rotate, None, "Rotate", Look::Quiet, false)
            .on_hover_text("Rotate (R)")
            .clicked()
        {
            self.editor.rotate(&mut self.document, &self.catalog);
        }
        if icons::button(ui, Icon::Mirror, None, "Mirror", Look::Quiet, false)
            .on_hover_text("Mirror (M)")
            .clicked()
        {
            self.editor.mirror(&mut self.document, &self.catalog);
        }
        if icons::button(ui, Icon::Delete, None, "Delete", Look::Quiet, false)
            .on_hover_text("Delete (Del)")
            .clicked()
        {
            self.editor.delete(&mut self.document);
        }
        if let Tool::Place { kind, .. } = &self.editor.tool {
            let what = match kind {
                PartKind::Element(e) => element_title(*e).to_string(),
                PartKind::Component(c) => self
                    .catalog
                    .component(c)
                    .ok()
                    .filter(|d| !d.title.is_empty())
                    .map_or_else(|| c.clone(), |d| d.title.clone()),
            };
            icons::divider(ui);
            ui.label(RichText::new(format!("Placing: {what}")).color(colors.touch));
        }
    }

    /// Play (and, for a netlist open as text, Run); or a run's Stop and progress; or
    /// the live run's controls. Laid out right to left: the last control comes first.
    fn run_controls(&mut self, ui: &mut egui::Ui) {
        if self.live.is_some() {
            self.live_controls_ui(ui);
            return;
        }
        match &self.running {
            None => {
                if icons::button(ui, Icon::Play, Some("Play"), "Play", Look::Primary, false)
                    .on_hover_text(
                        "Run the circuit in real time until Stop; work its parts with the \
                         pointer (F5)",
                    )
                    .clicked()
                {
                    self.once_typed(ui.ctx(), AfterTyping::Play);
                }
                if self.text.is_some()
                    && icons::button(ui, Icon::Run, Some("Run"), "Run", Look::Outlined, false)
                        .on_hover_text("Run the netlist's own commands, as simf run does")
                        .clicked()
                {
                    self.run();
                }
            }
            Some(running) => {
                let stopping = running.job.is_stopping();
                let stop = ui.add_enabled_ui(!stopping, |ui| {
                    icons::button(ui, Icon::Stop, Some("Stop"), "Stop", Look::Outlined, false)
                });
                if stop
                    .inner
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
                // In the room the tools leave: they can be used during this run.
                let room = ui.available_width().min(320.0);
                if room >= 60.0 {
                    ui.add(bar.text(text).desired_width(room));
                }
            }
        }
    }

    /// What the last run reported: click one to see what it is about.
    /// The lines of the Messages tab, in order: the last run's problems, then (for a
    /// schematic) its instruments' settings that cannot be read, its parameters out of
    /// range, and its netlist's warnings or mistakes.
    pub fn messages(&self) -> Vec<Message> {
        let line = |warning: bool, text: &str, items: BTreeSet<ItemId>| Message {
            text: format!("{}: {text}", if warning { "warning" } else { "error" }),
            warning,
            items,
            problem: None,
            in_code: false,
            no_header: false,
            model: None,
        };
        let mut out: Vec<Message> = self
            .problems
            .iter()
            .enumerate()
            .map(|(k, p)| {
                let pointing =
                    !p.items.is_empty() || p.command || p.line.is_some() || p.place.is_some();
                let text = with_short_name(&p.message);
                Message {
                    problem: pointing.then_some(k),
                    in_code: p.place.is_some(),
                    no_header: self.text.is_none()
                        && crate::runner::missing_header(&p.message).is_some(),
                    model: models_pane::missing_model(&p.message),
                    ..line(p.warning, &text, p.items.clone())
                }
            })
            .collect();
        if self.text.is_some() {
            return out;
        }
        for (id, w) in self
            .scope_problems()
            .into_iter()
            .chain(self.monitor_problems())
            .chain(self.network_problems())
        {
            out.push(line(true, &w, [id].into_iter().collect()));
        }
        let Some(netlist) = &self.netlist else {
            return out;
        };
        let of = |p: &Problem| p.item.into_iter().collect::<BTreeSet<ItemId>>();
        for p in &netlist.parameters {
            out.push(line(false, &p.message, of(p)));
        }
        match &netlist.result {
            Ok(generated) => {
                for p in &generated.warnings {
                    out.push(line(true, &p.message, of(p)));
                }
            }
            Err(problems) => {
                for p in problems {
                    out.push(line(false, &p.message, of(p)));
                }
            }
        }
        out
    }

    /// What Show on line `k` of [`SimfApp::messages`] does: selects the parts and wires
    /// the line is about and centres the sheet on them; for a run's problem, also goes
    /// to its line of a netlist open as text, or opens the simulation command.
    pub fn show_message(&mut self, k: usize) {
        let Some(message) = self.messages().into_iter().nth(k) else {
            return;
        };
        match message.problem {
            Some(problem) => self.go_to_problem(problem),
            None => self.show_items(&message.items),
        }
    }

    /// Selects `items` (those still on the sheet) and centres the sheet on them.
    fn show_items(&mut self, items: &BTreeSet<ItemId>) {
        let items: BTreeSet<ItemId> = items
            .iter()
            .copied()
            .filter(|&id| self.document.schematic().contains(id))
            .collect();
        if items.is_empty() {
            return;
        }
        self.show_code(false);
        if let Some(bounds) =
            simf_schematic::bounds(self.document.schematic(), &self.catalog, Some(&items))
        {
            self.view.center_on(bounds);
        }
        self.document.select(items);
    }

    /// The Messages tab's lines, each about a part or a wire with its Show button.
    fn messages_list(&mut self, ui: &mut egui::Ui) -> bool {
        let colors = theme::of(ui.ctx());
        let messages = self.messages();
        let mut clicked = None;
        let mut find = None;
        let mut get = None;
        for (k, m) in messages.iter().enumerate() {
            let color = if m.warning { colors.warn } else { colors.error };
            ui.horizontal_top(|ui| {
                let icon = if m.warning {
                    Icon::Warning
                } else {
                    Icon::Error
                };
                let (square, _) =
                    ui.allocate_exact_size(egui::Vec2::splat(18.0), egui::Sense::hover());
                icons::paint(ui.painter(), square, icon, color);
                if m.can_show()
                    && ui
                        .small_button("Show")
                        .on_hover_text(if m.in_code {
                            "Show the line in the Code tab"
                        } else {
                            "Select what it is about and show it on the sheet"
                        })
                        .clicked()
                {
                    clicked = Some(k);
                }
                if m.no_header
                    && ui
                        .small_button("Find a library")
                        .on_hover_text("Search Arduino's libraries for this header")
                        .clicked()
                {
                    find = m.problem;
                }
                if m.model.is_some()
                    && ui
                        .small_button("Get the model…")
                        .on_hover_text("Where to download it, and adding it to SimF")
                        .clicked()
                {
                    get = m.model;
                }
                // Its lines go beside the button, none under it.
                let (kind, text) = m.text.split_once(": ").unwrap_or(("", &m.text));
                let font = egui::TextStyle::Body.resolve(ui.style());
                let label = ui.add(egui::Label::new(said::job(text, &font, color)).wrap());
                // The kind too, which the icon shows.
                label.widget_info(|| {
                    let text = format!("{kind}: {}", said::plain(text));
                    egui::WidgetInfo::labeled(egui::accesskit::Role::Label, true, text)
                });
            });
        }
        if let Some(k) = clicked {
            self.show_message(k);
        }
        if let Some(k) = find {
            self.find_library(k);
        }
        if let Some(known) = get {
            self.get_model(known);
        }
        !messages.is_empty()
    }

    /// The centre for a netlist open as text: its name, and the text.
    fn text_centre(&mut self, ui: &mut egui::Ui) {
        let name = self.current_path().and_then(Path::file_name).map_or_else(
            || "new netlist".into(),
            |n| n.to_string_lossy().into_owned(),
        );
        let label = ui
            .label(RichText::new(format!("Netlist: {name}")).strong())
            .id;
        if let Some(text) = &mut self.text {
            text.show(ui, label);
        }
    }

    /// File › Circuit properties…: the circuit's title and directives.
    fn circuit_dialog(&mut self, ctx: &egui::Context) {
        if !self.circuit_open {
            return;
        }
        if self.text.is_some() || self.live.is_some() || self.waves_only {
            self.close_circuit_properties();
            return;
        }
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::unique("circuit properties")).show(ctx, |ui| {
            ui.set_width(440.0);
            ui.heading("Circuit properties");
            ui.add_space(4.0);
            self.properties.circuit(ui, &mut self.document);
            close = Buttons::close().show(ui).is_some();
        });
        if close || modal.should_close() {
            self.close_circuit_properties();
        }
    }

    /// Opens File › Circuit properties….
    pub fn open_circuit_properties(&mut self) {
        self.circuit_open = true;
    }

    /// Closes File › Circuit properties…, dropping what was typed and not entered.
    fn close_circuit_properties(&mut self) {
        self.circuit_open = false;
        self.properties.forget_circuit_edits();
    }

    /// Whether File › Circuit properties… is open.
    pub fn circuit_properties_open(&self) -> bool {
        self.circuit_open
    }

    /// Draws the whole window in `ui`.
    pub fn show(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        if !self.themed {
            crate::theme::apply(&ctx);
            self.themed = true;
            // Windows gives a window no keys before it has the focus: Shift+F5 would do
            // nothing until the first click. It may refuse, while another program is in
            // use.
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }
        self.look.dress(&ctx);
        if let Some(message) = self.look.take_message() {
            self.status = Some(message);
        }
        let colors = theme::of(&ctx);
        self.typed();
        // Not while the question waits: Ctrl+Z would change what it asks about.
        if self.leaving.is_none()
            && self.example_asked.is_none()
            && !self.updates_open(&ctx)
            && !self.setup_open()
            && !self.rust_setup_open()
            && !self.report_open()
        {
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
        self.poll_libraries(&ctx);
        self.poll_assist(&ctx);
        // Wakes the window to look at the firmware files even while nothing happens.
        let building = self.is_building();
        ctx.request_repaint_after(if building {
            Duration::from_millis(200)
        } else {
            rebuild::EVERY
        });
        egui::Panel::top("menu").show(ui, |ui| self.menu_bar(ui));
        self.help_page(&ctx);
        self.kicad_dialogs(&ctx);
        self.models_dialog(&ctx);
        self.example_dialog(&ctx);
        self.updates_dialog(&ctx);
        self.setup_dialog(&ctx);
        self.rust_setup_dialog(&ctx);
        self.report_dialog(&ctx);
        if self.start && !self.waves_only {
            self.appearance_panel(ui);
            egui::CentralPanel::default().show(ui, |ui| self.start_page(ui));
            self.save_question(&ctx);
            return;
        }
        if self.waves_only {
            self.appearance_panel(ui);
            self.waves_alone(ui);
            // Closes File › Circuit properties… if it was asked for: there is no circuit.
            self.circuit_dialog(&ctx);
            self.save_question(&ctx);
            return;
        }
        egui::Panel::top("toolbar")
            .frame(
                egui::Frame::new()
                    .fill(colors.chrome)
                    .inner_margin(egui::Margin::symmetric(8, 6)),
            )
            .show(ui, |ui| self.toolbar(ui));
        self.appearance_panel(ui);
        if self.text.is_some() {
            self.drawer_panel(ui);
            egui::CentralPanel::default().show(ui, |ui| self.text_centre(ui));
            self.save_question(&ctx);
            self.editor.frame_end(&ctx);
            return;
        }
        if self.code_shown() {
            self.leave_live_entry();
            // The drawer's panels read the schematic, shown or not.
            self.refresh_netlist();
            self.update_scopes();
            self.drawer_panel(ui);
            egui::CentralPanel::default()
                .frame(egui::Frame::new().fill(colors.sheet))
                .show(ui, |ui| self.code_centre(ui));
            self.windows_and_dialogs(&ctx);
            return;
        }
        // Nothing can be placed or edited during a live run: the sheet has the room of both
        // panels, and the circuit stays where it is on the screen.
        let panels = self.live.is_none();
        let changed = std::mem::replace(&mut self.panels_shown, panels) != panels;
        let beside = beside(&ctx);
        let parts = panels && self.look.place().parts_list;
        let moved = std::mem::replace(&mut self.parts_drawn, parts) != parts;
        if parts {
            let size = self.look.panel_size("parts", 250.0, beside);
            let shown = egui::Panel::left("parts")
                .resizable(true)
                .default_size(size)
                .show(ui, |ui| self.parts_list(ui));
            let width = shown.response.rect.width();
            self.look.panel_drawn(ui, "parts", width);
        }
        // (The Appearance panel is in its place, so that the sheet keeps its room.)
        // Hidden, it stays until what is typed in it is entered or given up: a run would be
        // refused for a name nobody could see.
        let properties = self.look.place().property_pane || self.properties.is_typing();
        if panels && properties && !self.appearance_open() {
            let size = self.look.panel_size("properties", 280.0, beside);
            let shown = egui::Panel::right("properties")
                .resizable(true)
                .default_size(size)
                .show(ui, |ui| {
                    ui.add_space(4.0);
                    // The netlist of the schematic as it is (the sheet may have changed it
                    // last frame), for what the probe reads.
                    self.refresh_netlist();
                    let probe = self.probe_view();
                    let meter = self.meter_view();
                    self.properties
                        .set_scope(self.scope_view().or_else(|| self.generator_property_view()));
                    let file = self.document.path().and_then(|p| p.file_name());
                    self.properties.set_circuit(CircuitView {
                        file: file.map(|f| f.to_string_lossy().into_owned()),
                        can_change: self.live.is_none() && self.running.is_none(),
                    });
                    self.properties.show(
                        ui,
                        &mut self.document,
                        &self.catalog,
                        &mut self.editor,
                        probe.as_ref(),
                        meter.as_ref(),
                    );
                    match self.properties.take_circuit_ask() {
                        Some(CircuitAsk::Properties) => self.open_circuit_properties(),
                        Some(CircuitAsk::Analysis) => self.edit_command(),
                        None => {}
                    }
                    if let Some(signal) = self.properties.take_plot() {
                        self.plot_signal(&signal);
                    }
                    if let Some(id) = self.properties.take_plot_meter() {
                        self.plot_meter(id);
                    }
                    if let Some(id) = self.properties.take_show_scope() {
                        self.show_instrument_panel(id);
                    }
                    if let Some(id) = self.properties.take_edit_code() {
                        self.edit_code(id);
                    }
                    if let Some(id) = self.properties.take_new_program() {
                        self.ask_new_program(id);
                    }
                });
            let width = shown.response.rect.width();
            self.look.panel_drawn(ui, "properties", width);
        }
        // Each scope's screen, once, for its panel in the drawer and its face.
        self.update_scopes();
        self.drawer_panel(ui);
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(colors.sheet))
            .show(ui, |ui| {
                if changed && let Some(before) = self.view.rect {
                    self.panels_moved(before, ui.max_rect(), panels);
                } else if moved && let Some(before) = self.view.rect {
                    // The parts list was hidden or shown: the circuit stays where it is.
                    self.view.offset.x += before.min.x - ui.max_rect().min.x;
                }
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
                let stale = self.values_stale();
                let tags = self.probe_tags();
                let meters = self.meter_faces();
                let scopes = self.scope_faces();
                let generators = self.generator_faces();
                let lamps = self
                    .live
                    .as_ref()
                    .map(|l| lamps::lit(&l.lamps))
                    .unwrap_or_default();
                let lights = self
                    .live
                    .as_ref()
                    .map(|l| lights::lit(&l.lights))
                    .unwrap_or_default();
                let shafts = self
                    .live
                    .as_ref()
                    .map(|l| shafts::faces(&l.shafts))
                    .unwrap_or_default();
                let sounds = self
                    .live
                    .as_ref()
                    .map(|l| sounds::faces(&l.sounds))
                    .unwrap_or_default();
                let screens = self
                    .live
                    .as_ref()
                    .map(|l| screens::faces(&l.screens))
                    .unwrap_or_default();
                let connectivity = netlist.result.as_ref().ok().map(|g| &g.connectivity);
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
                    tags: &tags,
                    meters: &meters,
                    scopes: &scopes,
                    generators: &generators,
                    lamps: &lamps,
                    lights: &lights,
                    shafts: &shafts,
                    sounds: &sounds,
                    screens: &screens,
                    grid: self.look.settings().grid,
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
                if let Some(at) = self.editor.take_place_probe() {
                    self.place_probe_at(at);
                }
                if let Some(id) = self.editor.take_plot_probe() {
                    if self.is_meter(id) {
                        self.plot_meter(id);
                    } else if self.is_scope(id) || self.is_generator(id) {
                        self.show_instrument_panel(id);
                    } else {
                        self.plot_probe(id);
                    }
                }
                // The canvas may have edited the document: read its nets as they are.
                self.refresh_netlist();
                let over = shown.hover.and_then(|at| {
                    simf_schematic::hit_drawn(
                        self.document.schematic(),
                        &self.catalog,
                        at,
                        PIN_PIXELS / self.view.scale,
                        self.editor.tag_boxes(),
                    )
                });
                let over_probe = over.filter(|&id| self.document.schematic().probe(id).is_some());
                if let Some(text) = over_probe.and_then(|id| self.probe_hover(id)) {
                    shown.response.on_hover_text_at_pointer(text);
                } else if let Some(text) = over.and_then(|id| self.meter_hover(id)) {
                    shown.response.on_hover_text_at_pointer(text);
                } else if let Some(text) = over.and_then(|id| self.scope_hover(id)) {
                    shown.response.on_hover_text_at_pointer(text);
                } else if let Some(text) = over.and_then(|id| self.generator_hover(id)) {
                    shown.response.on_hover_text_at_pointer(text);
                } else if let Some(text) = shown.hover.and_then(|at| self.hover_value(at)) {
                    shown.response.on_hover_text_at_pointer(text);
                }
            });

        if let Some(sheet) = self.view.rect {
            self.page_panel(&ctx, sheet);
        }
        self.windows_and_dialogs(&ctx);
        self.page_question(&ctx);
    }

    /// The sheet was at `before` and is at `now`, for the panels beside it went, or came back
    /// (`back`). The circuit stays where it is on the screen; but one moved or zoomed during
    /// the run and seen whole is still seen whole after it.
    fn panels_moved(&mut self, before: egui::Rect, now: egui::Rect, back: bool) {
        let whole = |view: &canvas::View, sheet: egui::Rect| {
            let bounds = canvas::sheet_bounds(self.document.schematic(), &self.catalog);
            bounds.is_some_and(|(low, high)| {
                [low, high].into_iter().all(|p| {
                    let at = egui::vec2(p.x as f32, p.y as f32) * view.scale + view.offset;
                    sheet.contains(sheet.min + at)
                })
            })
        };
        let seen = whole(&self.view, before);
        let as_before = self.view_before == Some((self.view.offset, self.view.scale));
        self.view.offset.x += before.min.x - now.min.x;
        if back {
            self.view_before = None;
            if !as_before && seen && !whole(&self.view, now) {
                self.view.fit_pending = true;
            }
        } else {
            self.view_before = Some((self.view.offset, self.view.scale));
        }
    }

    /// What is drawn over the window's centre, whichever tab it shows.
    fn windows_and_dialogs(&mut self, ctx: &egui::Context) {
        self.scope_windows(ctx);
        self.serial_windows(ctx);
        self.generator_windows(ctx);
        self.command_dialog(ctx);
        self.run_for_dialog(ctx);
        self.circuit_dialog(ctx);
        self.new_program_dialog(ctx);
        self.library_question(ctx);
        self.save_question(ctx);
        self.editor.frame_end(ctx);
    }

    /// The window as a viewer only: the viewer, and a status line.
    fn waves_alone(&mut self, ui: &mut egui::Ui) {
        egui::Panel::bottom("status").show(ui, |ui| {
            let font = egui::TextStyle::Body.resolve(ui.style());
            let text = self.status.as_deref().unwrap_or("Ready");
            ui.label(said::job(text, &font, ui.visuals().text_color()));
        });
        egui::CentralPanel::default().show(ui, |ui| match &mut self.waves {
            Some(viewer) => viewer.show(ui),
            None => {
                ui.centered_and_justified(|ui| {
                    ui.label(
                        "Open a waveform file (.raw, .simr): File > Open waveforms…, or drop it here.",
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

/// Whether `path` names a waveform file (`.raw` or `.simr`, any case).
fn is_waves(path: &Path) -> bool {
    has_extension(path, "raw") || has_extension(path, "simr")
}

/// Whether `path` ends in `.extension`, in any case.
fn has_extension(path: &Path, extension: &str) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case(extension))
}
