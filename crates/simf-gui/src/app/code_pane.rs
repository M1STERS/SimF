//! The Code tab: the circuit's programs edited in the window. Circuit and Code share
//! the window's centre; what is not saved in one stays while the other is shown, and
//! every way of leaving the circuit asks about both.

use std::collections::{BTreeMap, HashMap};
use std::ops::Range;
use std::path::{Path, PathBuf};

use eframe::egui::{
    self, CornerRadius, Event, Id, Key, KeyboardShortcut, Modifiers, Pos2, Rect, RichText, Role,
    Sense, Stroke, Vec2, WidgetInfo,
};
use simf_netlist::arduino::is_source;
use simf_schematic::{ItemId, PartKind};

use super::SimfApp;
use super::assist::PopupKey;
use super::rebuild::{SKETCH_FILES, firmware_files, is_cargo};
use crate::code::edit;
use crate::code::file::{CodeFile, Conflict, Disk, Mark, name_of};
use crate::code::find::{self, Options};
use crate::code::highlight::Language;
use crate::code::include;
use crate::code::new_program::Kind;
use crate::code::view::{self, View};
use crate::dialog::{Buttons, Pressed};
use crate::icons::{self, Icon, Look};
use crate::runner::{Place, RunProblem};
use crate::theme;

/// A part's program: what its `firmware` names, when that is source code.
#[derive(Debug, Clone)]
pub(super) struct Program {
    part: ItemId,
    /// The part's name, and what it is ("Arduino Uno").
    name: String,
    title: String,
    /// The sketch's folder, or the Cargo project's.
    pub(super) folder: PathBuf,
    /// What `firmware` names, and the board a sketch is compiled for.
    pub(super) source: PathBuf,
    pub(super) board: String,
    pub(super) cargo: bool,
    /// Whether a sketch is all of its folder, not one file of it.
    pub(super) whole: bool,
    /// Its files, the one it starts in first.
    pub(super) files: Vec<PathBuf>,
}

/// The program shown, by what its libraries are.
pub(super) enum Shown {
    /// A sketch: what its part names, and the board it is compiled for.
    Sketch { source: PathBuf, board: String },
    /// The Cargo project of this folder.
    Project(PathBuf),
}

impl Program {
    /// The file `path` as its tab names it: from the program's folder.
    fn label(&self, path: &Path) -> String {
        match path.strip_prefix(&self.folder) {
            Ok(inside) => inside
                .components()
                .map(|c| c.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/"),
            Err(_) => name_of(path),
        }
    }
}

/// A file open in the editor.
#[derive(Debug)]
struct Open {
    file: CodeFile,
    view: View,
    /// How many of the problems in Messages its marks were read from.
    marked: usize,
    /// Show opened it as a file of no program here (a library's): a run saves it too.
    library: bool,
}

/// The bar under the files' tabs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Bar {
    #[default]
    None,
    Find,
    GoTo,
}

/// Which field of the bar gets the keys in the next frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    What,
    With,
    Line,
}

/// Find, Replace and Go to line.
#[derive(Debug, Default)]
struct Finder {
    bar: Bar,
    what: String,
    with: String,
    options: Options,
    line: String,
    focus: Option<Field>,
    /// The last matches, and what they are of: the text and what was asked.
    found: Vec<Range<usize>>,
    of: Option<(String, String, Options)>,
}

/// The dialog that adds a file to the program.
#[derive(Debug, Default)]
struct NewFile {
    name: String,
    error: Option<String>,
    drawn: bool,
}

/// The dialog that makes a new program for a part.
#[derive(Debug)]
struct NewProgram {
    part: ItemId,
    /// What the part's programs may be, and the one chosen.
    kinds: &'static [Kind],
    kind: Kind,
    name: String,
    error: Option<String>,
    drawn: bool,
}

/// The Code tab's state.
#[derive(Debug, Default)]
pub(super) struct CodePane {
    /// Whether the window shows it, in place of the circuit.
    on: bool,
    programs: Vec<Program>,
    /// The document `programs` was read from: its revision and its folder.
    read: Option<(u64, PathBuf)>,
    /// The part whose program is shown.
    part: Option<ItemId>,
    /// The file shown, and the one last shown of each part.
    shown: Option<PathBuf>,
    last: HashMap<ItemId, PathBuf>,
    /// The files open: each file once, whichever parts run it.
    files: BTreeMap<PathBuf, Open>,
    /// Why a file could not be opened, until it is looked at again.
    failed: BTreeMap<PathBuf, String>,
    finder: Finder,
    adding: Option<NewFile>,
    making: Option<NewProgram>,
    /// A file of no program here that Show opened (a library's): it has a tab while it is
    /// shown.
    outside: Option<PathBuf>,
    /// The problems the files' marks were read from.
    problems: Vec<RunProblem>,
    /// The text gets the keys in the next frame.
    focus: bool,
    /// Keys and letters that wait for the next frame: they came after a key that acts
    /// on what was typed before it.
    waiting: Vec<Event>,
}

/// What a key does to the code that the text field would do otherwise, or not at all.
#[derive(Debug, Clone, Copy)]
enum LineKey {
    Indent,
    Unindent,
    NewLine,
    Comment,
    Undo,
    Redo,
    PageUp,
    PageDown,
    /// Asks for the names that may come next.
    Names,
}

impl LineKey {
    fn of(event: &Event) -> Option<Self> {
        let Event::Key {
            key,
            pressed: true,
            modifiers,
            ..
        } = event
        else {
            return None;
        };
        if modifiers.alt {
            return None;
        }
        match (modifiers.command, key) {
            (false, Key::Tab) if modifiers.shift => Some(Self::Unindent),
            (false, Key::Tab) => Some(Self::Indent),
            (false, Key::Enter) => Some(Self::NewLine),
            (false, Key::PageUp) if !modifiers.shift => Some(Self::PageUp),
            (false, Key::PageDown) if !modifiers.shift => Some(Self::PageDown),
            // With Shift too: on many keyboards `/` needs it.
            (true, Key::Slash) => Some(Self::Comment),
            (true, Key::Z) if modifiers.shift => Some(Self::Redo),
            (true, Key::Z) => Some(Self::Undo),
            (true, Key::Y) => Some(Self::Redo),
            (true, Key::Space) => Some(Self::Names),
            _ => None,
        }
    }
}

/// Whether `event` is a key of the window's (Ctrl+S, F5), which it acts on before the text
/// field reads the frame's letters.
fn is_the_windows(event: &Event) -> bool {
    let Event::Key {
        key,
        pressed: true,
        modifiers,
        ..
    } = event
    else {
        return false;
    };
    let letter = key.name().len() == 1 && !matches!(key, Key::A | Key::C | Key::V | Key::X);
    (modifiers.command && letter) || (Key::F1..=Key::F12).contains(key)
}

/// Whether `event` is one the text field acts on.
fn types(event: &Event) -> bool {
    matches!(
        event,
        Event::Text(_)
            | Event::Paste(_)
            | Event::Cut
            | Event::Copy
            | Event::Ime(_)
            | Event::Key { pressed: true, .. }
    )
}

impl SimfApp {
    // -----------------------------------------------------------------------------
    // What is shown
    // -----------------------------------------------------------------------------

    /// Whether the window shows the Code tab.
    pub fn code_shown(&self) -> bool {
        self.code.on && self.text.is_none() && !self.waves_only && !self.start
    }

    /// Shows the Code tab, or the Circuit tab. With one part with a program selected on
    /// the sheet, its program is the one shown.
    pub fn show_code(&mut self, on: bool) {
        self.code.on = on;
        if on {
            let selected = self.document.selection();
            if selected.len() == 1 {
                let part = selected.iter().next().copied();
                self.read_programs();
                if self.code.programs.iter().any(|p| Some(p.part) == part) {
                    self.code.part = part;
                    self.code.shown = None;
                }
            }
            self.settle_code();
            self.code.focus = true;
        }
    }

    /// Shows the program of the part `part` in the Code tab.
    pub(super) fn edit_code(&mut self, part: ItemId) {
        self.code.part = Some(part);
        self.code.shown = None;
        self.code.on = true;
        self.read_programs();
        self.settle_code();
        self.code.focus = true;
    }

    /// The text of the file shown in the Code tab, if one is.
    pub fn code_text(&self) -> Option<&str> {
        self.shown_file().map(|o| o.file.text.as_str())
    }

    /// The bytes selected in it.
    pub fn code_selection(&self) -> Option<Range<usize>> {
        self.shown_file().map(|o| o.file.selection.clone())
    }

    /// The names of the files with changes not saved.
    pub fn unsaved_code(&self) -> Vec<String> {
        self.code
            .files
            .values()
            .filter(|o| o.file.is_dirty())
            .map(|o| o.file.name())
            .collect()
    }

    /// Whether any file has changes not saved.
    pub(super) fn code_dirty(&self) -> bool {
        self.code.files.values().any(|o| o.file.is_dirty())
    }

    /// The lines the last build marked in the file shown, and what is said beside each.
    pub fn code_marks(&self) -> Vec<(usize, String)> {
        let file = self.shown_file().map(|o| &o.file);
        let lines = file.map_or(0, |f| f.text.split('\n').count());
        (1..=lines)
            .filter_map(|line| Some((line, file?.mark(line)?.1.to_string())))
            .collect()
    }

    /// Whether a dialog of the code is open (a new file, a new program): it has the keys.
    pub(super) fn code_asks(&self) -> bool {
        self.code.adding.is_some() || self.code.making.is_some()
    }

    /// The name of the file shown.
    pub(super) fn code_name(&self) -> Option<String> {
        self.code.shown.as_deref().map(name_of)
    }

    /// Where the cursor is in the file shown, for the status line.
    pub(super) fn code_position(&self) -> Option<String> {
        let open = self.shown_file()?;
        let (line, column) = edit::line_column(&open.file.text, open.file.cursor);
        Some(format!("Line {line}, column {column}"))
    }

    /// The file shown, and its path.
    pub(super) fn file_shown(&self) -> Option<(&PathBuf, &CodeFile)> {
        let (path, open) = self.code.files.get_key_value(self.code.shown.as_ref()?)?;
        Some((path, &open.file))
    }

    pub(super) fn file_shown_mut(&mut self) -> Option<&mut CodeFile> {
        Some(&mut self.shown_file_mut()?.file)
    }

    /// The files open, by their paths.
    pub(super) fn files_open(&self) -> impl Iterator<Item = (&PathBuf, &CodeFile)> {
        self.code
            .files
            .iter()
            .map(|(path, open)| (path, &open.file))
    }

    /// The id of the text field of the file shown.
    pub(super) fn code_file_id(&self) -> Option<Id> {
        self.code.shown.as_deref().map(view::id)
    }

    /// Gives the text the keys in the next frame.
    pub(super) fn focus_code(&mut self) {
        self.code.focus = true;
    }

    fn shown_file(&self) -> Option<&Open> {
        self.code.files.get(self.code.shown.as_ref()?)
    }

    fn shown_file_mut(&mut self) -> Option<&mut Open> {
        self.code.files.get_mut(self.code.shown.as_ref()?)
    }

    /// Reads which programs the schematic's parts run, and their files.
    fn read_programs(&mut self) {
        let folder = self.document.folder();
        self.code.read = Some((self.document.revision(), folder.clone()));
        let schematic = self.document.schematic();
        let mut programs: Vec<Program> = Vec::new();
        for f in firmware_files(schematic, &self.catalog, &folder) {
            let cargo = is_cargo(&f.path);
            if !(cargo || is_source(&f.path)) || programs.iter().any(|p| p.part == f.part) {
                continue;
            }
            let title = schematic
                .part(f.part)
                .and_then(|p| match &p.kind {
                    PartKind::Component(c) => self.catalog.component(c).ok(),
                    PartKind::Element(_) => None,
                })
                .map(|d| d.title.clone())
                .unwrap_or_default();
            let folder = if cargo || f.path.is_dir() {
                f.path.clone()
            } else {
                f.path.parent().map(Path::to_path_buf).unwrap_or_default()
            };
            let first = if cargo {
                folder.join("src/main.rs")
            } else if f.path.is_dir() {
                let name = folder.file_name().unwrap_or_default().to_string_lossy();
                folder.join(format!("{name}.ino"))
            } else {
                f.path.clone()
            };
            // A Cargo project's build also depends on its workspace's files and its
            // lock: neither is this program's code.
            let mut files: Vec<PathBuf> = f
                .files
                .into_iter()
                .filter(|p| p.starts_with(&folder) && !p.ends_with("Cargo.lock"))
                .collect();
            files.sort_by_key(|p| (*p != first, !p.ends_with("Cargo.toml"), p.clone()));
            let whole = f.path.is_dir() || f.path.file_stem() == folder.file_name();
            programs.push(Program {
                whole,
                part: f.part,
                name: f.name,
                title,
                folder,
                source: f.path,
                board: f.board,
                cargo,
                files,
            });
        }
        self.code.programs = programs;
    }

    pub(super) fn program(&self) -> Option<&Program> {
        let part = self.code.part?;
        self.code.programs.iter().find(|p| p.part == part)
    }

    /// The program shown in the Code tab, for the Libraries tab.
    pub(super) fn program_shown(&self) -> Option<Shown> {
        let program = self.program().filter(|_| self.code_shown())?;
        Some(if program.cargo {
            Shown::Project(program.folder.clone())
        } else {
            Shown::Sketch {
                source: program.source.clone(),
                board: program.board.clone(),
            }
        })
    }

    /// The text of the file `path`, if it is open here.
    pub(super) fn open_text(&self, path: &Path) -> Option<&str> {
        Some(&self.code.files.get(path)?.file.text)
    }

    /// Whether the file shown takes `#include` lines.
    pub(super) fn can_include(&self) -> bool {
        self.shown_file()
            .is_some_and(|o| o.file.language() == Language::Cpp)
    }

    /// Adds the `#include` lines of the library `name`, `headers`, to the file shown.
    pub(super) fn include_library(&mut self, name: &str, headers: &[String]) {
        let Some(open) = self.shown_file_mut() else {
            return;
        };
        let lines = include::missing(&open.file.text, headers);
        let file = open.file.name();
        self.status = Some(if lines.is_empty() {
            format!("{file} includes {name} already")
        } else {
            open.file.insert_above(&lines);
            format!("Included {name} in {file}")
        });
    }

    /// The files with a tab: the program's, then those with unsaved changes that no
    /// program has any more (its part went, or the file).
    fn code_tabs(&self) -> Vec<PathBuf> {
        let mut tabs = self.program().map(|p| p.files.clone()).unwrap_or_default();
        let known = |path: &PathBuf| self.code.programs.iter().any(|p| p.files.contains(path));
        tabs.extend(self.code.outside.clone().filter(|o| !known(o)));
        tabs.extend(
            self.code
                .files
                .iter()
                .filter(|(path, open)| {
                    open.file.is_dirty() && !known(path) && self.code.outside.as_ref() != Some(path)
                })
                .map(|(path, _)| path.clone()),
        );
        tabs
    }

    /// Makes what is shown something that exists: a part with a program, one of its
    /// files, open.
    fn settle_code(&mut self) {
        let now = (self.document.revision(), self.document.folder());
        if self.code.read.as_ref() != Some(&now) {
            self.read_programs();
        }
        if self.program().is_none() {
            self.code.part = self.code.programs.first().map(|p| p.part);
        }
        if self.code.outside != self.code.shown {
            self.code.outside = None;
        }
        let programs = &self.code.programs;
        let outside = self.code.outside.as_ref();
        self.code.files.retain(|path, open| {
            open.file.is_dirty()
                || programs.iter().any(|p| p.files.contains(path))
                || outside == Some(path)
        });
        let tabs = self.code_tabs();
        if !self.code.shown.as_ref().is_some_and(|s| tabs.contains(s)) {
            let last = self.code.part.and_then(|p| self.code.last.get(&p));
            self.code.shown = last.filter(|l| tabs.contains(l)).or(tabs.first()).cloned();
        }
        self.open_shown();
        self.mark_code();
    }

    /// Opens the file shown, if it is not open.
    fn open_shown(&mut self) {
        let Some(path) = self.code.shown.clone() else {
            return;
        };
        if let Some(part) = self.code.part {
            self.code.last.insert(part, path.clone());
        }
        if !self.code.files.contains_key(&path) && !self.code.failed.contains_key(&path) {
            match CodeFile::open(&path) {
                Ok(file) => {
                    let open = Open {
                        file,
                        view: View::default(),
                        marked: 0,
                        library: self.code.outside.as_ref() == Some(&path),
                    };
                    self.code.files.insert(path, open);
                }
                Err(e) => {
                    self.code.failed.insert(path, e);
                }
            }
        }
    }

    /// Shows the open file `path`, whichever part runs it.
    fn show_code_file(&mut self, path: PathBuf) {
        let has = |p: &&Program| p.files.contains(&path);
        if !self.program().as_ref().is_some_and(has)
            && let Some(p) = self.code.programs.iter().find(has)
        {
            self.code.part = Some(p.part);
        }
        self.code.shown = Some(path);
    }

    // -----------------------------------------------------------------------------
    // What a build says
    // -----------------------------------------------------------------------------

    /// A build starts, of the files as they are on the disk.
    pub(super) fn code_build_starts(&mut self) {
        for open in self.code.files.values_mut() {
            open.file.build_starts();
        }
    }

    /// Marks the open files' lines that the problems in Messages are about: those of
    /// the last build, until the next clears them. A mark placed is left where its line
    /// went; another board's errors, listed later, add theirs.
    fn mark_code(&mut self) {
        let code = &mut self.code;
        if !self.problems.starts_with(&code.problems) {
            for open in code.files.values_mut() {
                open.file.marks.clear();
                open.marked = 0;
            }
        }
        if self.problems != code.problems {
            code.problems.clone_from(&self.problems);
        }
        for (path, open) in &mut code.files {
            for (k, problem) in code.problems.iter().enumerate().skip(open.marked) {
                let Some(place) = problem.place.as_ref().filter(|p| same_file(&p.file, path))
                else {
                    continue;
                };
                let Some(line) = open.file.built_line(place.line) else {
                    continue;
                };
                open.file.marks.push(Mark {
                    line,
                    problem: k,
                    message: said_beside(problem, place),
                    warning: problem.warning,
                });
            }
            open.marked = code.problems.len();
        }
    }

    /// Shows the line that problem `k` of the last run is about, at `place`, in the Code
    /// tab.
    pub(super) fn show_place(&mut self, k: usize, place: &Place) {
        self.start = false;
        self.read_programs();
        let has = |p: &&Program| p.files.iter().any(|f| same_file(f, &place.file));
        // The program of the part it was built for, when several have the file.
        let items = self.problems.get(k).map(|p| p.items.clone());
        let about = |p: &&Program| items.as_ref().is_some_and(|i| i.contains(&p.part));
        let programs = &self.code.programs;
        let program = programs.iter().filter(has).find(about);
        let known = match program.or_else(|| programs.iter().find(has)) {
            Some(program) => {
                self.code.part = Some(program.part);
                program
                    .files
                    .iter()
                    .find(|f| same_file(f, &place.file))
                    .cloned()
            }
            None => self
                .code
                .files
                .keys()
                .find(|f| same_file(f, &place.file))
                .cloned(),
        };
        let path = known.unwrap_or_else(|| {
            if let Some(p) = programs.iter().find(about) {
                self.code.part = Some(p.part);
            }
            self.code.outside = Some(place.file.clone());
            place.file.clone()
        });
        self.code.shown = Some(path);
        self.code.on = true;
        self.settle_code();
        if let Some(open) = self.shown_file_mut() {
            let marks = &open.file.marks;
            // Where the line went, if it was edited since.
            let line = marks
                .iter()
                .find(|m| m.problem == k)
                .map_or(place.line, |m| m.line);
            let at = edit::position(&open.file.text, line, place.column);
            open.file.select(at..at);
        }
        self.code.focus = true;
    }

    // -----------------------------------------------------------------------------
    // New programs
    // -----------------------------------------------------------------------------

    /// New… of the part `part`: asks for the program's name. It goes beside the
    /// schematic, so one with no file yet is saved first.
    pub(super) fn ask_new_program(&mut self, part: ItemId) {
        if self.document.path().is_none() && !self.save() {
            return;
        }
        let kinds = self
            .document
            .schematic()
            .part(part)
            .and_then(|p| match &p.kind {
                PartKind::Component(c) => self.catalog.component(c).ok(),
                PartKind::Element(_) => None,
            })
            .map_or(&[][..], |def| Kind::of(&def));
        let Some(&kind) = kinds.first() else {
            return;
        };
        let folder = self.document.folder();
        let name = std::iter::once("blink".to_string())
            .chain((2..).map(|n| format!("blink{n}")))
            .find(|name| !folder.join(name).exists())
            .unwrap_or_default();
        self.code.making = Some(NewProgram {
            part,
            kinds,
            kind,
            name,
            error: None,
            drawn: false,
        });
    }

    /// The dialog of New….
    pub(super) fn new_program_dialog(&mut self, ctx: &egui::Context) {
        let colors = theme::of(ctx);
        let Some(mut making) = self.code.making.take() else {
            return;
        };
        let schematic = self.document.schematic();
        let Some(part) = schematic.part(making.part).map(|p| p.name.clone()) else {
            return;
        };
        let folder = self.document.folder();
        let (mut create, mut cancel) = (false, false);
        let modal = egui::Modal::new(Id::unique("new program")).show(ctx, |ui| {
            ui.set_width(420.0);
            ui.heading(format!("New program for {part}"));
            ui.add_space(4.0);
            if making.kinds.len() > 1 {
                ui.horizontal(|ui| {
                    for kind in making.kinds {
                        let choice = ui.radio_value(&mut making.kind, *kind, kind.name());
                        // The keyboard goes back to the name.
                        making.drawn &= !choice.clicked();
                    }
                });
                ui.add_space(4.0);
            }
            ui.label(making.kind.about());
            ui.add_space(4.0);
            ui.label(RichText::new("Name").strong());
            let name = field(ui, &mut making.name, "The program's name", f32::INFINITY);
            if !std::mem::replace(&mut making.drawn, true) {
                select_all(ui, name.id, &making.name);
                name.request_focus();
            }
            if name.changed() {
                making.error = None;
            }
            let wanted = making.name.trim();
            let refused = making.kind.refuses(wanted).filter(|_| !wanted.is_empty());
            match making.error.clone().or(refused) {
                Some(error) => ui.label(RichText::new(error).color(colors.error)),
                None => {
                    let made = Path::new(&making.kind.firmware(wanted))
                        .components()
                        .collect::<PathBuf>();
                    let said = format!("Creates {} in {}", made.display(), folder.display());
                    ui.label(RichText::new(said).color(colors.weak))
                }
            };
            let choice = Buttons::new("Create and edit").show(ui);
            create = choice == Some(Pressed::Main);
            cancel = choice == Some(Pressed::Cancel);
        });
        if cancel || (!create && modal.should_close()) {
            return;
        }
        if create {
            let name = making.name.trim().to_string();
            match making.kind.create(&folder, &name) {
                Ok(()) => {
                    let firmware = making.kind.firmware(&name);
                    self.document.change("New program", |s| {
                        if let Some(p) = s.part_mut(making.part) {
                            p.parameters
                                .retain(|k, _| !k.eq_ignore_ascii_case("firmware"));
                            p.parameters.insert("firmware".into(), firmware);
                        }
                    });
                    self.status = Some(format!("Made {name} for {part}"));
                    self.edit_code(making.part);
                    ctx.request_repaint();
                    return;
                }
                Err(e) => {
                    making.error = Some(e);
                    // The field again: the name is to be put right.
                    making.drawn = false;
                }
            }
        }
        self.code.making = Some(making);
    }

    // -----------------------------------------------------------------------------
    // The disk
    // -----------------------------------------------------------------------------

    /// Looks whether another program changed the files open here (the window does it
    /// once a second): one without changes of its own is read again, one with changes
    /// asks.
    pub fn check_code(&mut self) {
        if self.code.files.is_empty() && !self.code.on {
            return;
        }
        let mut reloaded = None;
        self.code.files.retain(|_, open| {
            let found = open.file.check_disk();
            if found == Disk::Reloaded {
                reloaded = Some(open.file.name());
            }
            found != Disk::Gone
        });
        if let Some(name) = reloaded {
            self.status = Some(format!("{name} was changed by another program: read again"));
        }
        self.code.failed.clear();
        self.read_programs();
        self.settle_code();
    }

    /// Saves the file shown; a run or a build of it starts, as for any saved firmware.
    pub(super) fn save_code(&mut self) {
        let Some(open) = self.shown_file_mut() else {
            return;
        };
        let name = open.file.name();
        if !open.file.is_dirty() {
            self.status = Some(format!("{name} has no changes to save"));
            return;
        }
        let path = open.file.path().to_path_buf();
        match self.save_file(&path) {
            Ok(()) => {
                self.status = Some(if self.libraries_changing() {
                    format!("Saved {name}: it is built when the Libraries tab's command ends")
                } else {
                    format!("Saved {name}")
                });
                self.check_firmware();
            }
            Err(e) => self.status = Some(e),
        }
    }

    /// Saves the open file `path`, unless cargo is editing it; why not.
    fn save_file(&mut self, path: &Path) -> Result<(), String> {
        let open = self.code.files.get_mut(path).expect("an open file");
        if self.library_pane.crates.edits.as_deref() == Some(path) {
            let name = open.file.name();
            return Err(format!(
                "cargo is editing {name}: save it when that is done"
            ));
        }
        open.file.save()
    }

    /// Saves every file with changes. One that cannot be is shown, with why; whether
    /// all were.
    pub(super) fn save_all_code(&mut self) -> bool {
        self.save_files(|_| true)
    }

    /// Saves what a run is about to build: the changed files of the circuit's programs,
    /// and those of a library that Show opened. Not a file whose part went. Whether all
    /// were.
    pub(super) fn save_before_run(&mut self) -> bool {
        if !self.code_dirty() {
            return true;
        }
        self.read_programs();
        let mut run: Vec<PathBuf> = self
            .code
            .programs
            .iter()
            .flat_map(|p| p.files.iter().cloned())
            .collect();
        let libraries = self.code.files.iter().filter(|(_, open)| open.library);
        run.extend(libraries.map(|(path, _)| path.clone()));
        self.save_files(|path| run.iter().any(|p| p == path))
    }

    /// Saves the files with changes that are `wanted`; the first that cannot be is
    /// shown, with why. Whether all were.
    pub(super) fn save_files(&mut self, wanted: impl Fn(&Path) -> bool) -> bool {
        let dirty: Vec<PathBuf> = self
            .code
            .files
            .iter()
            .filter(|(p, o)| o.file.is_dirty() && wanted(p))
            .map(|(p, _)| p.clone())
            .collect();
        for path in dirty {
            if let Err(e) = self.save_file(&path) {
                self.status = Some(e);
                self.start = false;
                self.code.on = true;
                self.show_code_file(path);
                return false;
            }
        }
        true
    }

    /// Opens the file shown in the system's editor for it.
    fn open_code_outside(&mut self) {
        if let Some(path) = &self.code.shown
            && let Err(e) = crate::properties::open_in_editor(path)
        {
            self.status = Some(e);
        }
    }

    // -----------------------------------------------------------------------------
    // Keys
    // -----------------------------------------------------------------------------

    /// The Code tab's keys, before the rest of the window's.
    pub(super) fn code_keys(&mut self, ctx: &egui::Context) {
        if !self.code.waiting.is_empty() {
            let waited = std::mem::take(&mut self.code.waiting);
            ctx.input_mut(|i| {
                i.events.splice(0..0, waited);
            });
        }
        let pressed = |modifiers: Modifiers, key: Key| {
            ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(modifiers, key)))
        };
        let had_focus = self.shown_file().is_some_and(|o| o.view.had_focus());
        // Escape closes the popup (`line_keys` does it, but not while the pointer is
        // pressed on the popup: the text has no keys then). With no popup it closes the
        // bar; with neither it takes the cursor out of the code (egui has done
        // it); only the next one stops a run.
        let text_has_keys = self
            .code_file_id()
            .is_some_and(|id| ctx.memory(|m| m.has_focus(id)));
        if self.offers_names() && !text_has_keys && pressed(Modifiers::NONE, Key::Escape) {
            self.popup_key(PopupKey::Close);
            self.code.focus = true;
        }
        if !self.offers_names()
            && (had_focus || self.code.finder.bar != Bar::None)
            && pressed(Modifiers::NONE, Key::Escape)
            && self.code.finder.bar != Bar::None
        {
            self.close_bar();
        }
        if pressed(Modifiers::COMMAND, Key::F) {
            self.open_find(Field::What);
        }
        if pressed(Modifiers::COMMAND, Key::H) {
            self.open_find(Field::With);
        }
        if pressed(Modifiers::COMMAND, Key::G) {
            self.open_go_to();
        }
        if pressed(Modifiers::SHIFT, Key::F3) {
            self.go_to_match(false);
        } else if pressed(Modifiers::NONE, Key::F3) {
            self.go_to_match(true);
        }
        let Some(path) = self.code.shown.clone() else {
            return;
        };
        if ctx.memory(|m| m.has_focus(view::id(&path))) {
            self.line_keys(ctx);
        } else if !ctx.text_edit_focused() {
            // The cursor is nowhere: undo is still the code's, never that of a sheet
            // out of sight. Another field with the cursor undoes its own typing.
            let shift = Modifiers::COMMAND | Modifiers::SHIFT;
            if pressed(shift, Key::Z) || pressed(Modifiers::COMMAND, Key::Y) {
                self.line_key(LineKey::Redo);
            } else if pressed(Modifiers::COMMAND, Key::Z) {
                self.line_key(LineKey::Undo);
            }
        }
    }

    /// The keys the text field must not see, each acting on the text as the letters
    /// typed before it left it. The field reads a frame's letters after this: a key
    /// that comes after a letter waits for the next frame, with all that follows it.
    fn line_keys(&mut self, ctx: &egui::Context) {
        let events = ctx.input_mut(|i| std::mem::take(&mut i.events));
        let one_character_lines = self
            .shown_file()
            .is_some_and(|o| o.file.one_character_lines());
        let mut kept = Vec::with_capacity(events.len());
        let mut typed = false;
        for mut event in events {
            if !self.code.waiting.is_empty() && types(&event) {
                self.code.waiting.push(event);
                continue;
            }
            // The popup's keys are not the text's while it is there.
            let popup = PopupKey::of(&event).filter(|_| self.offers_names());
            if let Some(key) = popup {
                if typed {
                    self.code.waiting.push(event);
                } else {
                    self.popup_key(key);
                }
                continue;
            }
            // Nor is a bracket that is there already.
            if let Event::Text(text) = &event
                && self.may_close(text)
            {
                if typed {
                    self.code.waiting.push(event);
                    continue;
                }
                if self.close_call(text) {
                    continue;
                }
            }
            match LineKey::of(&event) {
                _ if typed && is_the_windows(&event) => self.code.waiting.push(event),
                Some(_) if typed => self.code.waiting.push(event),
                Some(key) => self.line_key(key),
                None => {
                    if let Event::Paste(text) = &mut event
                        && one_character_lines
                    {
                        *text = text.replace("\r\n", "\n");
                    }
                    typed |= types(&event);
                    kept.push(event);
                }
            }
        }
        ctx.input_mut(|i| i.events = kept);
        if !self.code.waiting.is_empty() {
            ctx.request_repaint();
        }
    }

    fn line_key(&mut self, key: LineKey) {
        if matches!(key, LineKey::Names) {
            self.want_names();
            return;
        }
        let Some(open) = self.shown_file_mut() else {
            return;
        };
        // A page less a line, which stays in sight.
        let page = open.view.page as isize - 1;
        let cursor = open.file.cursor;
        let file = &mut open.file;
        let (text, selection) = (&file.text, file.selection.clone());
        let unit = || edit::indent_unit(text, file.language());
        let edited = match key {
            LineKey::Indent => Some(edit::indent(text, selection, &unit())),
            LineKey::Unindent => edit::unindent(text, selection, &unit()),
            LineKey::NewLine => Some(edit::new_line(text, selection)),
            LineKey::Comment => edit::toggle_comment(text, selection, file.language()),
            LineKey::Undo => {
                file.undo();
                None
            }
            LineKey::Redo => {
                file.redo();
                None
            }
            LineKey::PageUp | LineKey::PageDown => {
                let down = matches!(key, LineKey::PageDown);
                let at = edit::lines_away(text, cursor, if down { page } else { -page });
                file.select(at..at);
                None
            }
            LineKey::Names => None,
        };
        if let Some(edited) = edited {
            file.change(edited.text, edited.selection);
        }
    }

    // -----------------------------------------------------------------------------
    // Find, Replace, Go to line
    // -----------------------------------------------------------------------------

    fn open_find(&mut self, field: Field) {
        // What is selected on one line is what to look for.
        let selected = self
            .shown_file()
            .map(|o| o.file.text[o.file.selection.clone()].to_string())
            .filter(|s| !s.is_empty() && !s.contains('\n'));
        let finder = &mut self.code.finder;
        if finder.bar != Bar::Find
            && let Some(selected) = selected
        {
            finder.what = selected;
        }
        finder.bar = Bar::Find;
        finder.focus = Some(field);
    }

    fn open_go_to(&mut self) {
        let finder = &mut self.code.finder;
        finder.bar = Bar::GoTo;
        finder.line.clear();
        finder.focus = Some(Field::Line);
    }

    fn close_bar(&mut self) {
        self.code.finder.bar = Bar::None;
        self.code.focus = true;
    }

    /// Looks for the matches again if the text or what is asked is another; whether
    /// what is asked is.
    fn find_matches(&mut self) -> bool {
        let finder = &mut self.code.finder;
        let shown = self.code.shown.as_ref();
        let Some(open) = shown.and_then(|s| self.code.files.get(s)) else {
            finder.found.clear();
            finder.of = None;
            return false;
        };
        let text = &open.file.text;
        let asked = |of: &(String, String, Options)| of.1 == finder.what && of.2 == finder.options;
        let same = finder.of.as_ref().is_some_and(asked);
        if same && finder.of.as_ref().is_some_and(|of| of.0 == *text) {
            return false;
        }
        finder.found = find::matches(text, &finder.what, finder.options);
        finder.of = Some((text.clone(), finder.what.clone(), finder.options));
        !same
    }

    /// Selects the next match, or the one before.
    fn go_to_match(&mut self, forward: bool) {
        self.find_matches();
        let found = std::mem::take(&mut self.code.finder.found);
        if let Some(open) = self.shown_file_mut() {
            let at = &open.file.selection;
            let k = if forward {
                find::next(&found, at.end)
            } else {
                find::previous(&found, at.start)
            };
            if let Some(k) = k {
                open.file.select(found[k].clone());
            }
        }
        self.code.finder.found = found;
    }

    /// Replaces the match selected and goes to the next; without one selected, goes to
    /// the next.
    fn replace_match(&mut self) {
        self.find_matches();
        let with = self.code.finder.with.clone();
        let found = std::mem::take(&mut self.code.finder.found);
        if let Some(open) = self.shown_file_mut() {
            let at = open.file.selection.clone();
            if found.contains(&at) {
                let mut text = open.file.text.clone();
                let end = at.start + with.len();
                text.replace_range(at, &with);
                open.file.change(text, end..end);
            }
        }
        self.code.finder.found = found;
        self.go_to_match(true);
    }

    fn replace_all_matches(&mut self) {
        let finder = &self.code.finder;
        let (what, with, options) = (finder.what.clone(), finder.with.clone(), finder.options);
        let Some(open) = self.shown_file_mut() else {
            return;
        };
        if let Some((text, count)) = find::replace_all(&open.file.text, &what, &with, options) {
            let mut at = open.file.selection.start.min(text.len());
            while !text.is_char_boundary(at) {
                at -= 1;
            }
            open.file.change(text, at..at);
            let s = if count == 1 { "" } else { "es" };
            self.status = Some(format!("Replaced {count} match{s} of `{what}`"));
        }
    }

    fn go_to_line(&mut self) {
        let line = self.code.finder.line.trim().parse::<usize>();
        if let (Ok(line), Some(open)) = (line, self.shown_file_mut()) {
            let at = edit::line_start(&open.file.text, line);
            open.file.select(at..at);
            self.close_bar();
        }
    }

    // -----------------------------------------------------------------------------
    // Drawing
    // -----------------------------------------------------------------------------

    /// The tabs of the window's centre, at the left of the toolbar.
    pub(super) fn page_switch(&mut self, ui: &mut egui::Ui) {
        let colors = theme::of(ui.ctx());
        let on = self.code_shown();
        let mut chosen = None;
        egui::Frame::new()
            .fill(colors.sheet)
            .stroke(Stroke::new(1.0, colors.field_line))
            .corner_radius(8)
            .inner_margin(3)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                for (name, code, hint) in [
                    ("Circuit", false, "The schematic"),
                    ("Code", true, "The programs its boards run"),
                ] {
                    if segment(ui, name, on == code).on_hover_text(hint).clicked() {
                        chosen = Some(code);
                    }
                }
            });
        icons::divider(ui);
        if let Some(code) = chosen.filter(|c| *c != on) {
            if code {
                self.once_typed(ui.ctx(), super::AfterTyping::Code);
            } else {
                self.show_code(false);
            }
        }
    }

    /// The Code tab's tools, in the toolbar, with their names when `words`.
    pub(super) fn code_tools(&mut self, ui: &mut egui::Ui, words: bool) {
        let file = self.shown_file().map(|o| &o.file);
        let (undo, redo) = file.map_or((false, false), |f| (f.can_undo(), f.can_redo()));
        let some = file.is_some();
        let named = self.code.shown.is_some();
        let finding = self.code.finder.bar == Bar::Find;
        let mut tool = |icon, name: &str, enabled: bool, chosen: bool, hint: &str| {
            ui.add_enabled_ui(enabled, |ui| {
                icons::button(ui, icon, words.then_some(name), name, Look::Quiet, chosen)
            })
            .inner
            .on_hover_text(hint)
            .clicked()
        };
        if tool(
            Icon::Undo,
            "Undo",
            undo,
            false,
            "Undo in this file (Ctrl+Z)",
        ) {
            self.line_key(LineKey::Undo);
            self.code.focus = true;
        }
        if tool(
            Icon::Redo,
            "Redo",
            redo,
            false,
            "Redo in this file (Ctrl+Y)",
        ) {
            self.line_key(LineKey::Redo);
            self.code.focus = true;
        }
        let hint = "Find and replace in this file (Ctrl+F, Ctrl+H)";
        if tool(Icon::Search, "Find", some, finding, hint) {
            if finding {
                self.close_bar();
            } else {
                self.open_find(Field::What);
            }
        }
        let hint = "Make the selected lines comments, or code again (Ctrl+/)";
        if tool(Icon::Comment, "Comment", some, false, hint) {
            self.line_key(LineKey::Comment);
            self.code.focus = true;
        }
        let hint = "Open this file in the system's editor for it";
        if tool(Icon::OpenOutside, "Open outside", named, false, hint) {
            self.open_code_outside();
        }
    }

    /// The Edit menu while the Code tab is shown.
    pub(super) fn code_menu(&mut self, ui: &mut egui::Ui) {
        let file = self.shown_file().map(|o| &o.file);
        let (undo, redo) = file.map_or((false, false), |f| (f.can_undo(), f.can_redo()));
        let some = file.is_some();
        let mut item = |name: &str, keys: &str, enabled: bool| {
            let clicked = ui
                .add_enabled(enabled, egui::Button::new(name).shortcut_text(keys))
                .clicked();
            if clicked {
                ui.close();
            }
            clicked
        };
        for (name, keys, enabled, key) in [
            ("Undo", "Ctrl+Z", undo, LineKey::Undo),
            ("Redo", "Ctrl+Y", redo, LineKey::Redo),
            ("Comment", "Ctrl+/", some, LineKey::Comment),
        ] {
            if item(name, keys, enabled) {
                self.line_key(key);
                self.code.focus = true;
            }
        }
        if item("Find…", "Ctrl+F", some) {
            self.open_find(Field::What);
        }
        if item("Replace…", "Ctrl+H", some) {
            self.open_find(Field::With);
        }
        if item("Go to line…", "Ctrl+G", some) {
            self.open_go_to();
        }
    }

    /// The Code tab: the chip, its files, the bars, the text.
    pub(super) fn code_centre(&mut self, ui: &mut egui::Ui) {
        let colors = theme::of(ui.ctx());
        self.settle_code();
        let row = |fill, x: i8, y: i8| {
            egui::Frame::new()
                .fill(fill)
                .inner_margin(egui::Margin::symmetric(x, y))
        };
        if !self.code.programs.is_empty() || self.code.shown.is_some() {
            egui::Panel::top("code files")
                .frame(row(colors.chrome, 8, 0))
                .show(ui, |ui| self.code_files(ui));
        }
        if let Some(why) = self.completion_error() {
            egui::Panel::top("code completion")
                .frame(row(colors.raised, 10, 6))
                .show(ui, |ui| ui.label(RichText::new(why).color(colors.warn)));
        }
        self.conflict_bar(ui, row(colors.raised, 10, 6));
        if self.shown_file().is_some() && self.code.finder.bar != Bar::None {
            egui::Panel::top("code bar")
                .frame(row(colors.raised, 10, 6))
                .show(ui, |ui| match self.code.finder.bar {
                    Bar::Find => self.find_bar(ui),
                    _ => self.go_to_bar(ui),
                });
        }
        if self.shown_file().is_some_and(|o| o.view.is_long()) {
            egui::Panel::top("code long")
                .frame(row(colors.chrome, 10, 4))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new("Shown without colours: it has more than 5,000 lines")
                            .color(colors.weak),
                    );
                });
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(colors.sheet))
            .show(ui, |ui| self.code_text_ui(ui));
        self.new_file_dialog(ui.ctx());
    }

    fn code_text_ui(&mut self, ui: &mut egui::Ui) {
        let colors = theme::of(ui.ctx());
        let finding = self.code.finder.bar == Bar::Find;
        if finding && self.find_matches() {
            // Another thing to find: its first match from the cursor on.
            let found = std::mem::take(&mut self.code.finder.found);
            if let Some(open) = self.shown_file_mut()
                && let Some(k) = find::next(&found, open.file.selection.start)
            {
                open.file.select(found[k].clone());
            }
            self.code.finder.found = found;
        }
        let focus = std::mem::take(&mut self.code.focus);
        let shown = self.code.shown.clone();
        if let Some(open) = shown.as_ref().and_then(|s| self.code.files.get_mut(s)) {
            let found: &[Range<usize>] = if finding {
                &self.code.finder.found
            } else {
                &[]
            };
            let drawn = open.view.show(ui, &mut open.file, found, focus);
            self.assist_ui(ui, &drawn);
            return;
        }
        let why = match shown.and_then(|s| self.code.failed.get(&s)) {
            Some(failed) => failed.as_str(),
            None => {
                "This circuit has no program to edit. Place a board, then make one with \
                 New… in its properties, or choose a sketch or Cargo project with Browse… \
                 or Folder…."
            }
        };
        ui.centered_and_justified(|ui| ui.label(RichText::new(why).color(colors.weak)));
    }

    /// The chip whose program is shown, then a tab for each of its files.
    fn code_files(&mut self, ui: &mut egui::Ui) {
        let colors = theme::of(ui.ctx());
        ui.set_height(40.0);
        ui.horizontal_centered(|ui| {
            let mut part = self.code.part;
            if let Some(program) = self.program() {
                let mut name = egui::text::LayoutJob::default();
                // The space is in the text too, for a screen reader.
                let title = format!(" {}", program.title);
                for (text, space, font, color) in [
                    (&program.name, 0.0, theme::bold_font(14.5), colors.text),
                    (&title, 2.0, egui::FontId::proportional(14.5), colors.weak),
                ] {
                    name.append(text, space, egui::TextFormat::simple(font, color));
                }
                egui::ComboBox::from_id_salt("code program")
                    .selected_text(name)
                    .width(0.0)
                    .show_ui(ui, |ui| {
                        for p in &self.code.programs {
                            let name = format!("{} {}", p.name, p.title);
                            ui.selectable_value(&mut part, Some(p.part), name);
                        }
                    })
                    .response
                    .on_hover_text("The board whose program is shown");
            }
            if part != self.code.part {
                self.code.part = part;
                self.code.shown = None;
                self.settle_code();
                self.code.focus = true;
            }
            let tabs: Vec<(PathBuf, String, bool)> = self
                .code_tabs()
                .into_iter()
                .map(|path| {
                    let label = self
                        .program()
                        .map_or_else(|| name_of(&path), |p| p.label(&path));
                    let open = self.code.files.get(&path);
                    let dirty = open.is_some_and(|o| o.file.is_dirty());
                    (path, label, dirty)
                })
                .collect();
            self.completion_offer(ui, |app, ui| app.tabs_ui(ui, tabs));
        });
    }

    /// The tabs of the files `tabs` (each with its name and whether it has changes not
    /// saved), and the + after them.
    fn tabs_ui(&mut self, ui: &mut egui::Ui, tabs: Vec<(PathBuf, String, bool)>) {
        let can_add = self.program().is_some();
        egui::ScrollArea::horizontal().show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            for (path, label, dirty) in tabs {
                let on = self.code.shown.as_ref() == Some(&path);
                let tab = file_tab(ui, &label, on, dirty);
                if tab.on_hover_text(path.display().to_string()).clicked() {
                    self.code.shown = Some(path);
                    self.settle_code();
                    self.code.focus = true;
                }
            }
            ui.add_space(8.0);
            if can_add {
                let add = egui::Button::new(RichText::new("+").size(18.0)).frame(false);
                let add = ui.add(add).on_hover_text("Add a file to this program");
                add.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Add a file"));
                if add.clicked() {
                    self.code.adding = Some(NewFile::default());
                }
            }
        });
    }

    /// What another program did to the file shown, and what to do about it.
    fn conflict_bar(&mut self, ui: &mut egui::Ui, frame: egui::Frame) {
        let colors = theme::of(ui.ctx());
        let Some((name, conflict)) = self
            .shown_file()
            .and_then(|o| Some((o.file.name(), o.file.conflict()?)))
        else {
            return;
        };
        let (said, other, hint) = match conflict {
            Conflict::Changed => (
                format!("Another program changed {name}, which has changes not saved here."),
                "Reload",
                "Take the file as it is on the disk (Undo brings yours back)",
            ),
            Conflict::Deleted => (
                format!("Another program deleted {name}, which has changes not saved here."),
                "Discard",
                "Let it go, with the changes made here",
            ),
        };
        egui::Panel::top("code conflict")
            .frame(frame)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(said).color(colors.warn));
                    if ui.button(other).on_hover_text(hint).clicked() {
                        self.take_the_disks();
                    }
                    if ui
                        .button("Keep mine")
                        .on_hover_text("Keep this text: the next save writes it")
                        .clicked()
                        && let Some(open) = self.shown_file_mut()
                    {
                        open.file.keep_mine();
                    }
                });
            });
    }

    /// The answer Reload, or Discard for a file that is gone.
    fn take_the_disks(&mut self) {
        let Some(open) = self.shown_file_mut() else {
            return;
        };
        if open.file.conflict() == Some(Conflict::Changed) {
            if let Err(e) = open.file.reload() {
                self.status = Some(e);
            }
        } else if let Some(path) = self.code.shown.take() {
            self.code.files.remove(&path);
            self.read_programs();
            self.settle_code();
        }
    }

    fn find_bar(&mut self, ui: &mut egui::Ui) {
        let colors = theme::of(ui.ctx());
        self.find_matches();
        let count = self.code.finder.found.len();
        let at = self.code_selection();
        let current = at.and_then(|at| self.code.finder.found.iter().position(|m| *m == at));
        let finder = &mut self.code.finder;
        let said = match (current, count) {
            _ if finder.what.is_empty() => String::new(),
            (_, 0) => "No matches".into(),
            (Some(k), n) => format!("{} of {n}", k + 1),
            (None, 1) => "1 match".into(),
            (None, n) => format!("{n} matches"),
        };
        let mut go = None;
        let mut replace = None;
        let mut close = false;
        ui.horizontal(|ui| {
            ui.label(RichText::new("Find").color(colors.weak));
            let what = field(ui, &mut finder.what, "Text to find", 190.0);
            if take(&mut finder.focus, Field::What) {
                select_all(ui, what.id, &finder.what);
                what.request_focus();
            }
            // Enter goes on without leaving the field.
            if what.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                go = Some(!ui.input(|i| i.modifiers.shift));
                what.request_focus();
            }
            ui.add_sized(
                [84.0, 20.0],
                egui::Label::new(RichText::new(said).color(colors.weak)),
            );
            for (icon, name, hint, forward) in [
                (Icon::Up, "Previous match", "Previous (Shift+F3)", false),
                (Icon::Open, "Next match", "Next (F3)", true),
            ] {
                let button = ui.add_enabled_ui(count > 0, |ui| icons::small(ui, icon, name));
                if button.inner.on_hover_text(hint).clicked() {
                    go = Some(forward);
                }
            }
            for (on, name, hint) in [
                (
                    &mut finder.options.case,
                    "Aa",
                    "Capitals and small letters differ",
                ),
                (
                    &mut finder.options.word,
                    "Whole word",
                    "Not inside a longer name",
                ),
            ] {
                if ui
                    .add(egui::Button::new(name).selected(*on))
                    .on_hover_text(hint)
                    .clicked()
                {
                    *on = !*on;
                }
            }
            ui.add_space(12.0);
            ui.label(RichText::new("Replace with").color(colors.weak));
            let with = field(ui, &mut finder.with, "Replacement", 190.0);
            if take(&mut finder.focus, Field::With) {
                select_all(ui, with.id, &finder.with);
                with.request_focus();
            }
            if with.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                replace = Some(false);
                with.request_focus();
            }
            for (name, all) in [("Replace", false), ("Replace all", true)] {
                if ui.add_enabled(count > 0, egui::Button::new(name)).clicked() {
                    replace = Some(all);
                }
            }
            close = close_button(ui);
        });
        if let Some(forward) = go {
            self.go_to_match(forward);
        }
        match replace {
            Some(true) => self.replace_all_matches(),
            Some(false) => self.replace_match(),
            None => {}
        }
        if close {
            self.close_bar();
        }
    }

    fn go_to_bar(&mut self, ui: &mut egui::Ui) {
        let colors = theme::of(ui.ctx());
        let lines = self
            .code_text()
            .map_or(1, |t| t.bytes().filter(|&b| b == b'\n').count() + 1);
        let finder = &mut self.code.finder;
        let mut go = false;
        let mut close = false;
        ui.horizontal(|ui| {
            ui.label(RichText::new("Go to line").color(colors.weak));
            let line = field(ui, &mut finder.line, "Line number", 80.0);
            if take(&mut finder.focus, Field::Line) {
                line.request_focus();
            }
            ui.label(RichText::new(format!("of {lines}")).color(colors.weak));
            go = line.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            go |= ui.button("Go").clicked();
            close = close_button(ui);
        });
        if go {
            self.go_to_line();
        }
        if close {
            self.close_bar();
        }
    }

    /// The dialog that adds a file to the program shown.
    fn new_file_dialog(&mut self, ctx: &egui::Context) {
        let colors = theme::of(ctx);
        let Some(mut adding) = self.code.adding.take() else {
            return;
        };
        let Some(program) = self.program().cloned() else {
            return;
        };
        let folder = if program.cargo {
            program.folder.join("src")
        } else {
            program.folder.clone()
        };
        let (mut add, mut cancel) = (false, false);
        let modal = egui::Modal::new(Id::unique("add a file")).show(ctx, |ui| {
            ui.set_width(380.0);
            ui.heading("Add a file");
            ui.label(
                RichText::new(if program.cargo {
                    "Such as sensor.rs: it goes in src, and a `mod sensor;` in main.rs uses it."
                } else {
                    "Such as pins.h, motor.cpp or a second .ino: it goes in the sketch's folder."
                })
                .color(colors.weak),
            );
            let name = field(ui, &mut adding.name, "Its name", 380.0);
            if !std::mem::replace(&mut adding.drawn, true) {
                name.request_focus();
            }
            if let Some(error) = &adding.error {
                ui.label(RichText::new(error).color(colors.error));
            }
            let choice = Buttons::new("Add").show(ui);
            add = choice == Some(Pressed::Main);
            cancel = choice == Some(Pressed::Cancel);
        });
        if cancel || (!add && modal.should_close()) {
            return;
        }
        if add {
            match new_file(&folder, adding.name.trim(), program.cargo) {
                Ok(path) => {
                    self.status = Some(format!("Added {}", name_of(&path)));
                    self.code.failed.remove(&path);
                    self.read_programs();
                    self.code.shown = Some(path);
                    self.settle_code();
                    self.code.focus = true;
                    ctx.request_repaint();
                    return;
                }
                Err(e) => {
                    adding.error = Some(e);
                    // The field again: the name is to be put right.
                    adding.drawn = false;
                }
            }
        }
        self.code.adding = Some(adding);
    }
}

/// Whether the paths `a` and `b` are the same file: a compiler may write one its own way.
fn same_file(a: &Path, b: &Path) -> bool {
    a == b
        || (a.file_name().map(|n| n.to_ascii_lowercase())
            == b.file_name().map(|n| n.to_ascii_lowercase())
            && std::fs::canonicalize(a)
                .is_ok_and(|a| std::fs::canonicalize(b).is_ok_and(|b| a == b)))
}

/// What `problem`, at `place`, says, short enough to stand beside its line; `None` for a
/// note, which only adds to another.
fn said_beside(problem: &RunProblem, place: &Place) -> Option<String> {
    let first = problem.message.lines().next()?.trim();
    let said = match first.strip_prefix(&*place.file.to_string_lossy()) {
        // gcc's: `file:5:3: error: what`, or `file:5: what`.
        Some(rest) => rest.trim_start_matches(|c: char| c == ':' || c.is_ascii_digit() || c == ' '),
        // rustc's: `error[E0425]: what`.
        None => first,
    };
    if said.starts_with("note: ") {
        return None;
    }
    let kinds = ["fatal error", "error", "warning"];
    let what = said.split_once(": ").filter(|(kind, _)| {
        let kind = kind.split('[').next().unwrap_or_default();
        kinds.contains(&kind)
    });
    Some(what.map_or(said, |(_, what)| what).to_string())
}

/// Makes the empty file `name` in `folder`, a source file of a sketch or of a Cargo
/// project (`cargo`); never over one that is there.
fn new_file(folder: &Path, name: &str, cargo: bool) -> Result<PathBuf, String> {
    let kinds: &[&str] = if cargo { &["rs"] } else { &SKETCH_FILES };
    let plain = !name.is_empty()
        && !name.starts_with('.')
        && !name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|']);
    if !plain {
        return Err("Write a file's name, such as ".to_string()
            + if cargo { "sensor.rs" } else { "pins.h" });
    }
    let path = folder.join(name);
    let kind = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    if !kinds.contains(&kind.to_ascii_lowercase().as_str()) {
        return Err(format!("Its name must end in .{}", kinds.join(", .")));
    }
    match std::fs::File::create_new(&path) {
        Ok(_) => Ok(path),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            Err(format!("`{name}` is already there"))
        }
        Err(e) => Err(format!("Cannot make `{name}`: {e}")),
    }
}

/// A one-line field that reports `name`.
fn field(ui: &mut egui::Ui, text: &mut String, name: &str, width: f32) -> egui::Response {
    let response = ui.add(egui::TextEdit::singleline(text).desired_width(width));
    ui.ctx()
        .accesskit_node_builder(response.id, |node| node.set_label(name));
    response
}

/// Whether `wanted` is `field`, which is then no longer wanted.
fn take(wanted: &mut Option<Field>, field: Field) -> bool {
    let is = *wanted == Some(field);
    if is {
        *wanted = None;
    }
    is
}

/// Selects all of `text` in the field `id`, so that typing replaces it.
fn select_all(ui: &egui::Ui, id: Id, text: &str) {
    let mut state = egui::text_edit::TextEditState::load(ui.ctx(), id).unwrap_or_default();
    let all = egui::text::CCursorRange::select_all_str(text);
    state.cursor.set_char_range(Some(all));
    state.store(ui.ctx(), id);
}

/// The × at the right of a bar.
fn close_button(ui: &mut egui::Ui) -> bool {
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        let close = ui
            .add(egui::Button::new("×").frame(false))
            .on_hover_text("Close (Esc)");
        close.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Close the bar"));
        close.clicked()
    })
    .inner
}

/// One half of the Circuit | Code switch.
fn segment(ui: &mut egui::Ui, name: &str, on: bool) -> egui::Response {
    let colors = theme::of(ui.ctx());
    let color = if on { colors.touch } else { colors.text };
    let font = theme::bold_font(14.5);
    let galley = ui.painter().layout_no_wrap(name.into(), font, color);
    let size = Vec2::new(galley.size().x + 28.0, 30.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| WidgetInfo::selected(Role::Button, true, on, name));
    let fill = if on {
        colors.touch_tint
    } else if response.hovered() {
        colors.raised_hover
    } else {
        egui::Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, CornerRadius::same(6), fill);
    focus_ring(ui, rect, &response);
    ui.painter()
        .galley(rect.center() - galley.size() / 2.0, galley, color);
    response
}

/// A file's tab: on the sheet's colour and underlined when shown, with a dot while it
/// has changes not saved.
fn file_tab(ui: &mut egui::Ui, name: &str, on: bool, dirty: bool) -> egui::Response {
    let colors = theme::of(ui.ctx());
    let color = if on { colors.text } else { colors.weak };
    let font = egui::FontId::proportional(14.5);
    let galley = ui.painter().layout_no_wrap(name.into(), font, color);
    let dot = if dirty { 14.0 } else { 0.0 };
    let size = Vec2::new(galley.size().x + 28.0 + dot, 40.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| {
        let said = if dirty {
            format!("{name} (not saved)")
        } else {
            name.to_string()
        };
        WidgetInfo::selected(Role::Button, true, on, said)
    });
    let painter = ui.painter();
    if on {
        painter.rect_filled(rect, 0.0, colors.sheet);
        let line = Rect::from_min_max(Pos2::new(rect.left(), rect.bottom() - 2.0), rect.max);
        painter.rect_filled(line, 0.0, colors.touch);
    } else if response.hovered() {
        painter.rect_filled(rect, 0.0, colors.raised);
    }
    let at = Pos2::new(rect.left() + 14.0, rect.center().y - galley.size().y / 2.0);
    let end = at.x + galley.size().x;
    painter.galley(at, galley, color);
    if dirty {
        painter.circle_filled(Pos2::new(end + 11.0, rect.center().y), 3.5, colors.touch);
    }
    focus_ring(ui, rect.shrink(2.0), &response);
    response
}

/// Shows that the keyboard is on `response`.
fn focus_ring(ui: &egui::Ui, rect: Rect, response: &egui::Response) {
    let colors = theme::of(ui.ctx());
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect,
            CornerRadius::same(6),
            Stroke::new(2.0, colors.told),
            egui::StrokeKind::Inside,
        );
    }
}
