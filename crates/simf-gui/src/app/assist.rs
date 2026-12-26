//! What a language server knows, in the Code tab: the names that may come next at the
//! cursor, in a popup, and what the name under the pointer is. `clangd` starts by itself
//! for a sketch; `rust-analyzer` with a button, because of what it costs.
//!
//! Nothing here waits for a server. Without one the editor is as it was: only
//! rust-analyzer, which is asked for, is said to be missing.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Instant, SystemTime};

use eframe::egui::{
    self, Color32, Event, EventFilter, FontId, Id, Key, Pos2, Rect, RichText, Role, Sense, Stroke,
    Vec2, WidgetInfo,
    text::{LayoutJob, TextFormat, TextWrapping},
};
use simf_netlist::arduino::{Compiler, Flags, Lookup, Processes};
use simf_netlist::cargo;

use super::SimfApp;
use super::code_pane::Program;
use super::rebuild::EVERY;
use crate::code::clangd::{self, Joined};
use crate::code::complete::{self, Call};
use crate::code::highlight::Language;
use crate::code::lsp::{Answer, Item, Kind, Position, Server, Setup, State, uri};
use crate::code::rust_analyzer;
use crate::code::view::Drawn;
use crate::theme;

/// How long the pointer rests on a name before it is explained, in seconds.
const REST: f64 = 0.5;

/// The popup's measures, and how many names it shows at a time.
const WIDTH: f32 = 560.0;
const ROW: f32 = 28.0;
const FOOT: f32 = 28.0;
const PADDING: f32 = 4.0;
const ROWS: usize = 8;

/// The most lines of a name's documentation that are shown.
const LINES: usize = 14;

/// Finds the rust-analyzer of the Cargo project in a folder; else what to do about it.
pub type FindRust = Arc<dyn Fn(&Path) -> Result<Setup, String> + Send + Sync>;

/// The language servers the window may start.
#[derive(Clone)]
pub struct Servers {
    pub clangd: Option<Setup>,
    pub rust: FindRust,
}

impl fmt::Debug for Servers {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Servers").field(&self.clangd).finish()
    }
}

impl Servers {
    /// Those of this computer.
    pub fn system() -> Self {
        let var = |name: &str| std::env::var_os(name);
        Self {
            clangd: clangd::find(var, &Lookup::system(None)).map(clangd::setup),
            rust: Arc::new(move |folder| {
                let cargo = cargo::find(None, var).unwrap_or_else(|_| cargo::PROGRAM.into());
                rust_analyzer::find(var, folder, &cargo, &Processes)
                    .map(|program| rust_analyzer::setup(program, folder))
            }),
        }
    }
}

/// A sketch and the board it is compiled for.
type Sketch = (PathBuf, String);

/// What the flags of a sketch were asked for: with another of it they may be others.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Asked {
    includes: Vec<String>,
    libraries: u64,
}

/// The sketch shown, as the disk had it at the last look.
#[derive(Debug, Default)]
struct Look {
    sketch: Sketch,
    at: Option<Instant>,
    /// When each of its files was written.
    written: Vec<Option<SystemTime>>,
    texts: BTreeMap<PathBuf, String>,
}

/// The flags of the sketches shown, each asked of arduino-cli in the background.
#[derive(Debug, Default)]
struct SketchFlags {
    look: Look,
    /// What each was asked for last, and whether that gave nothing.
    asked: HashMap<Sketch, (Asked, bool)>,
    coming: Option<(Sketch, Receiver<Option<Flags>>)>,
    known: HashMap<Sketch, Flags>,
}

/// The rust-analyzer of a project.
#[derive(Debug)]
enum Rust {
    Finding(Receiver<Result<Setup, String>>),
    On(Box<Server>),
    Failed(String),
}

/// The names offered at the cursor.
#[derive(Debug, Default)]
struct Popup {
    /// Where the name that is being typed starts.
    start: usize,
    /// The question whose answer is awaited or was given.
    asked: u64,
    items: Vec<Item>,
    /// Those that fit what is typed, and the one chosen among them.
    fit: Vec<usize>,
    chosen: usize,
    /// Whether a key chose it, and it is to be in sight.
    moved: bool,
    scroll: bool,
    /// Whether Ctrl+Space opened it.
    by_hand: bool,
    /// Whether new items came.
    came: bool,
    /// Where it is drawn, when it is.
    rect: Option<Rect>,
}

/// The name under the pointer.
#[derive(Debug)]
struct Rest {
    name: Range<usize>,
    since: f64,
    asked: Option<u64>,
    said: String,
}

/// The text as it was in the last frame.
#[derive(Debug, Default)]
struct Seen {
    path: PathBuf,
    text: String,
    cursor: usize,
}

/// A key of the popup's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PopupKey {
    Up,
    Down,
    Accept,
    Close,
}

impl PopupKey {
    pub(super) fn of(event: &Event) -> Option<Self> {
        let Event::Key {
            key,
            pressed: true,
            modifiers,
            ..
        } = event
        else {
            return None;
        };
        if modifiers.any() {
            return None;
        }
        match key {
            Key::ArrowUp => Some(Self::Up),
            Key::ArrowDown => Some(Self::Down),
            Key::Tab | Key::Enter => Some(Self::Accept),
            Key::Escape => Some(Self::Close),
            _ => None,
        }
    }
}

#[derive(Debug, Default)]
pub(super) struct Assist {
    servers: Option<Servers>,
    clangd: Option<Server>,
    /// Whether it was said that clangd is off.
    off_said: bool,
    flags: SketchFlags,
    /// A sketch's `.ino` files, and the one text they make.
    joined: Option<(Vec<String>, Arc<Joined>)>,
    /// The one rust-analyzer, and the folder of its project.
    rust: Option<(PathBuf, Rust)>,
    popup: Option<Popup>,
    /// The start of the name that Esc closed the popup at: it stays closed for it.
    closed: Option<usize>,
    /// Ctrl+Space was pressed.
    wanted: bool,
    rest: Option<Rest>,
    seen: Seen,
    /// The brackets around the cursor that accepting names wrote: typing the closing one
    /// goes over it.
    calls: Vec<Call>,
}

/// The file shown as its server has it: its URI, and what its text starts after there.
struct Told {
    uri: String,
    /// The joined text of a sketch and the file's number in it.
    joined: Option<(Arc<Joined>, usize)>,
}

impl Told {
    /// The place of the byte `at` of the file's `text`.
    fn position(&self, text: &str, at: usize) -> Option<Position> {
        Some(match &self.joined {
            Some((joined, file)) => Position::of(&joined.text, joined.place(*file, at)?),
            None => Position::of(text, at),
        })
    }
}

fn is_ino(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("ino") || e.eq_ignore_ascii_case("pde"))
}

/// The `.ino` files compiled as one with the program's, its main one first: all of a
/// sketch's folder, or a file that is alone.
fn joined_files(program: &Program) -> Vec<&PathBuf> {
    let files = program.files.iter().filter(|p| is_ino(p));
    files
        .filter(|p| program.whole || **p == program.source)
        .collect()
}

/// The URI of the C++ file that a sketch whose main file is `main` becomes.
fn joined_path(main: &Path) -> PathBuf {
    let mut name = main.as_os_str().to_os_string();
    name.push(".cpp");
    name.into()
}

fn includes(text: &str) -> impl Iterator<Item = String> {
    text.lines()
        .map(str::trim)
        .filter(|l| {
            let word = l.strip_prefix('#').map(str::trim_start);
            word.is_some_and(|w| w.starts_with("include"))
        })
        .map(String::from)
}

impl SimfApp {
    /// Lets the window start `servers` for completion; without this it starts none. Those
    /// that run end.
    pub fn set_servers(&mut self, servers: Servers) {
        self.assist = Assist {
            servers: Some(servers),
            ..Assist::default()
        };
    }

    /// The names offered at the cursor, and the one chosen; empty without the popup.
    pub fn completions(&self) -> (Vec<String>, usize) {
        let popup = self.assist.popup.as_ref().filter(|p| p.rect.is_some());
        popup.map_or((Vec::new(), 0), |p| {
            let label = |&k: &usize| p.items[k].label.clone();
            (p.fit.iter().map(label).collect(), p.chosen)
        })
    }

    /// Where the popup is.
    pub fn completions_rect(&self) -> Option<Rect> {
        self.assist.popup.as_ref()?.rect
    }

    /// Another circuit is opened: its programs' servers end.
    pub(super) fn leave_assist(&mut self) {
        self.assist = Assist {
            servers: self.assist.servers.take(),
            ..Assist::default()
        };
    }

    // -----------------------------------------------------------------------------
    // The servers
    // -----------------------------------------------------------------------------

    /// Takes what the servers said, and asks for a sketch's flags when they may be
    /// others.
    pub(super) fn poll_assist(&mut self, ctx: &egui::Context) {
        let Some(servers) = &self.assist.servers else {
            return;
        };
        let now = Instant::now();
        let wake = waker(ctx);
        let mut answers = Vec::new();
        if let Some(server) = &mut self.assist.clangd {
            answers.extend(server.poll(now));
            if let State::Off(why) = server.state()
                && !std::mem::replace(&mut self.assist.off_said, true)
            {
                self.status = Some(format!("No completion in sketches: {why}"));
            }
        }
        if let Some((_, rust)) = &mut self.assist.rust {
            match rust {
                Rust::Finding(coming) => match coming.try_recv() {
                    Ok(Ok(setup)) => *rust = Rust::On(Box::new(Server::new(setup, now, wake))),
                    Ok(Err(why)) => *rust = Rust::Failed(why),
                    Err(TryRecvError::Empty) => {}
                    Err(TryRecvError::Disconnected) => {
                        *rust = Rust::Failed("rust-analyzer could not be looked for".into());
                    }
                },
                Rust::On(server) => {
                    answers.extend(server.poll(now));
                    if let State::Off(why) = server.state() {
                        *rust = Rust::Failed(why.clone());
                    }
                }
                Rust::Failed(_) => {}
            }
        }
        for answer in answers {
            match answer {
                Answer::Items { id, items } => {
                    if let Some(p) = self.assist.popup.as_mut().filter(|p| p.asked == id) {
                        p.items = items;
                        p.came = true;
                    }
                }
                Answer::Hover { id, said } => {
                    if let Some(r) = self.assist.rest.as_mut()
                        && r.asked == Some(id)
                    {
                        r.said = said;
                    }
                }
            }
        }
        if servers.clangd.is_some() {
            self.poll_flags(ctx);
        }
    }

    /// Looks at the sketch shown once a second, and has arduino-cli say how it is compiled
    /// when its libraries may be others. What fails leaves the flags there were.
    fn poll_flags(&mut self, ctx: &egui::Context) {
        let flags = &mut self.assist.flags;
        if let Some((sketch, coming)) = &flags.coming {
            match coming.try_recv() {
                Err(TryRecvError::Empty) => {}
                Ok(Some(found)) => {
                    flags.known.insert(sketch.clone(), found);
                    flags.coming = None;
                }
                _ => {
                    if let Some((_, failed)) = flags.asked.get_mut(sketch) {
                        *failed = true;
                    }
                    flags.coming = None;
                }
            }
        }
        if !self.code_shown() {
            return;
        }
        let Some(program) = self.program().filter(|p| !p.cargo) else {
            return;
        };
        let sketch = (program.source.clone(), program.board.clone());
        let look = &self.assist.flags.look;
        let another = look.sketch != sketch;
        if !another && look.at.is_some_and(|at| at.elapsed() < EVERY) {
            return;
        }
        let time = |p: &PathBuf| std::fs::metadata(p).and_then(|m| m.modified()).ok();
        let written: Vec<_> = program.files.iter().map(time).collect();
        let changed = another || look.at.is_none() || look.written != written;
        let texts = changed.then(|| {
            let read = |p: &PathBuf| {
                let bytes = std::fs::read(p).unwrap_or_default();
                (p.clone(), String::from_utf8_lossy(&bytes).into_owned())
            };
            program.files.iter().map(read).collect()
        });
        let flags = &mut self.assist.flags;
        let look = &mut flags.look;
        look.sketch = sketch.clone();
        look.at = Some(Instant::now());
        look.written = written;
        if let Some(texts) = texts {
            look.texts = texts;
        }
        let asked = Asked {
            includes: look.texts.values().flat_map(|t| includes(t)).collect(),
            libraries: self.library_pane.changes,
        };
        let before = flags.asked.get(&sketch);
        let known = before.is_some_and(|(b, failed)| *b == asked && !(*failed && changed));
        if flags.coming.is_some() || known {
            return;
        }
        flags.asked.insert(sketch.clone(), (asked, false));
        let (send, receive) = channel();
        let (settings, wake) = (self.arduino.clone(), waker(ctx));
        let (source, board) = sketch.clone();
        std::thread::spawn(move || {
            let found = Compiler::new(&settings).and_then(|c| c.flags(&source, &board));
            let _ = send.send(found.ok());
            wake();
        });
        self.assist.flags.coming = Some((sketch, receive));
    }

    /// Gives the server of the file shown its text as it is now.
    fn tell(&mut self, ctx: &egui::Context) -> Option<Told> {
        let mut assist = std::mem::take(&mut self.assist);
        let told = self.tell_server(&mut assist, ctx);
        self.assist = assist;
        told
    }

    fn tell_server(&self, assist: &mut Assist, ctx: &egui::Context) -> Option<Told> {
        let setup = assist.servers.as_ref()?.clangd.clone();
        let program = self.program()?;
        let (path, open) = self.file_shown()?;
        let absolute = |path: &Path| std::path::absolute(path).unwrap_or_else(|_| path.into());
        if program.cargo {
            if open.language() != Language::Rust {
                return None;
            }
            let folder = &program.folder;
            // Every file open, for what one says of another before it is saved.
            let mut texts = Vec::new();
            for (path, file) in self.files_open() {
                if file.language() == Language::Rust {
                    texts.push((uri(&absolute(path)), file.text.as_str()));
                }
            }
            let shown = uri(&absolute(path));
            let (project, Rust::On(server)) = assist.rust.as_mut()? else {
                return None;
            };
            if project != folder {
                return None;
            }
            server.keep(|uri| texts.iter().any(|(u, _)| u == uri));
            for (uri, text) in texts {
                server.show(&uri, "rust", text);
            }
            return Some(Told {
                uri: shown,
                joined: None,
            });
        }
        if open.language() != Language::Cpp {
            return None;
        }
        let sketch = (program.source.clone(), program.board.clone());
        let flags = assist.flags.known.get(&sketch)?;
        let inos = joined_files(program);
        let main = joined_path(&absolute(inos.first().unwrap_or(&&program.source)));
        let mut files: Vec<PathBuf> = vec![main.clone()];
        let others = program.files.iter().chain([path]).filter(|p| !is_ino(p));
        files.extend(others.map(|p| absolute(p)));
        let settings = clangd::settings(files.iter().map(PathBuf::as_path), flags);
        let told = if is_ino(path) {
            let file = inos.iter().position(|p| *p == path)?;
            let texts: Vec<&str> = inos
                .iter()
                .map(|p| {
                    let unopened = || assist.flags.look.texts.get(*p).map(String::as_str);
                    self.open_text(p).or_else(unopened).unwrap_or_default()
                })
                .collect();
            if !assist.joined.as_ref().is_some_and(|(of, _)| *of == texts) {
                let of = texts.iter().map(ToString::to_string).collect();
                assist.joined = Some((of, Arc::new(Joined::new(&texts))));
            }
            let joined = assist.joined.as_ref().map(|(_, joined)| joined.clone())?;
            Told {
                uri: uri(&main),
                joined: Some((joined, file)),
            }
        } else {
            Told {
                uri: uri(&absolute(path)),
                joined: None,
            }
        };
        let c = path.extension().is_some_and(|e| e == "c");
        let text = open.text.as_str();
        let setup = setup?;
        let server = assist
            .clangd
            .get_or_insert_with(|| Server::new(setup, Instant::now(), waker(ctx)));
        if matches!(server.state(), State::Off(_)) {
            return None;
        }
        server.set(settings);
        let text = told.joined.as_ref().map_or(text, |(j, _)| j.text.as_str());
        server.show(&told.uri, if c { "c" } else { "cpp" }, text);
        Some(told)
    }

    fn server(&mut self) -> Option<&mut Server> {
        if self.program()?.cargo {
            match self.assist.rust.as_mut()? {
                (_, Rust::On(server)) => Some(server),
                _ => None,
            }
        } else {
            self.assist.clangd.as_mut()
        }
    }

    // -----------------------------------------------------------------------------
    // Keys
    // -----------------------------------------------------------------------------

    /// Whether names are offered: the popup has its keys.
    pub(super) fn offers_names(&self) -> bool {
        self.completions_rect().is_some()
    }

    /// Ctrl+Space.
    pub(super) fn want_names(&mut self) {
        self.assist.wanted = true;
    }

    pub(super) fn popup_key(&mut self, key: PopupKey) {
        let Some(popup) = &mut self.assist.popup else {
            return;
        };
        let last = popup.fit.len().saturating_sub(1);
        match key {
            PopupKey::Up | PopupKey::Down => {
                let (chosen, down) = (popup.chosen, key == PopupKey::Down);
                popup.chosen = match chosen {
                    k if down && k >= last => 0,
                    k if down => k + 1,
                    0 => last,
                    k => k - 1,
                };
                popup.moved = true;
                popup.scroll = true;
            }
            PopupKey::Accept => self.accept_name(),
            PopupKey::Close => {
                self.assist.closed = Some(popup.start);
                self.assist.popup = None;
            }
        }
    }

    fn accept_name(&mut self) {
        let Some(popup) = self.assist.popup.take() else {
            return;
        };
        let item = popup.fit.get(popup.chosen).map(|&k| &popup.items[k]);
        if let (Some(item), Some(file)) = (item, self.file_shown_mut()) {
            let (done, call) = complete::accept(&file.text, file.cursor, item);
            file.change(done.text, done.selection);
            self.assist.calls.extend(call);
        }
    }

    /// Whether the letter `typed` may be a bracket to go over.
    pub(super) fn may_close(&self, typed: &str) -> bool {
        !self.assist.calls.is_empty() && matches!(typed, ")" | "]" | ">")
    }

    /// Puts the cursor after the bracket `typed` if it is before one that accepting a name
    /// wrote.
    pub(super) fn close_call(&mut self, typed: &str) -> bool {
        let calls = std::mem::take(&mut self.assist.calls);
        let mut over = false;
        if let (Some(file), Some(bracket)) = (self.file_shown_mut(), typed.chars().next()) {
            let at = file.cursor;
            let closes = |c: &Call| c.closes(&file.text, file.language(), at, bracket);
            over = file.selection.is_empty() && calls.iter().any(closes);
            if over {
                let at = at + typed.len();
                file.select(at..at);
            }
        }
        self.assist.calls = calls;
        over
    }

    // -----------------------------------------------------------------------------
    // The popup and the explanation
    // -----------------------------------------------------------------------------

    /// Follows what was typed in this frame, and draws what is known over the text,
    /// `drawn`.
    pub(super) fn assist_ui(&mut self, ui: &mut egui::Ui, drawn: &Drawn) {
        let told = self.tell(ui.ctx());
        let Some((path, file)) = self.file_shown() else {
            return;
        };
        let (Some(told), true) = (told, self.assist.servers.is_some()) else {
            self.assist.popup = None;
            self.assist.rest = None;
            self.assist.wanted = false;
            self.assist.calls.clear();
            return;
        };
        let (path, text, cursor) = (path.clone(), file.text.clone(), file.cursor);
        let language = file.language();
        let selected = !file.selection.is_empty();
        let assist = &mut self.assist;
        let another = assist.seen.path != path;
        let changed = another || assist.seen.text != text;
        let moved = assist.seen.cursor != cursor;
        if another {
            assist.popup = None;
            assist.rest = None;
            assist.closed = None;
            assist.calls.clear();
        }
        assist.calls.retain(|c| c.holds(&text, cursor));
        self.follow_typing(ui, drawn, &told, &text, language, (cursor, selected), {
            (changed && !another, moved)
        });
        if changed {
            self.assist.rest = None;
        }
        if changed || moved {
            self.assist.seen = Seen { path, text, cursor };
        }
        self.popup_ui(ui, drawn);
        self.rest_ui(ui, drawn, &told, language);
    }

    /// Opens the popup, asks for its names, or closes it.
    #[expect(clippy::too_many_arguments, reason = "the state of one frame")]
    fn follow_typing(
        &mut self,
        ui: &egui::Ui,
        drawn: &Drawn,
        told: &Told,
        text: &str,
        language: Language,
        (cursor, selected): (usize, bool),
        (changed, moved): (bool, bool),
    ) {
        let assist = &mut self.assist;
        let wanted = std::mem::take(&mut assist.wanted);
        let name = complete::typed(text, cursor);
        let opens = || complete::opens(text, language, cursor);
        // A press on the popup takes the keys from the text: they come back after it.
        let (pressed, released) = ui.input(|i| (i.pointer.any_down(), i.pointer.any_released()));
        let over = |p: &Popup| {
            let pointer = ui.input(|i| i.pointer.latest_pos());
            (pressed || released)
                && pointer.is_some_and(|at| p.rect.is_some_and(|r| r.contains(at)))
        };
        let mut back = false;
        if let Some(p) = &assist.popup {
            let left = !drawn.focused && !over(p);
            let elsewhere = p.start != name.start || (moved && !changed);
            let nothing = changed && name.is_empty() && !p.by_hand && !opens();
            back = !drawn.focused && released;
            if left || selected || elsewhere || nothing {
                assist.popup = None;
                back = false;
            }
        }
        if back {
            self.focus_code();
        }
        let assist = &mut self.assist;
        if changed && name.is_empty() {
            assist.closed = None;
        }
        let letter = changed
            && drawn.focused
            && ui.input(|i| {
                let typed =
                    |e: &Event| matches!(e, Event::Text(_) | Event::Ime(egui::ImeEvent::Commit(_)));
                i.events.iter().any(typed)
            });
        let open = wanted || (letter && assist.closed != Some(name.start) && opens());
        let ask = match &mut assist.popup {
            Some(p) => {
                p.by_hand |= wanted;
                changed || wanted
            }
            None if open && !selected => {
                assist.popup = Some(Popup {
                    start: name.start,
                    by_hand: wanted,
                    ..Popup::default()
                });
                true
            }
            None => false,
        };
        if ask {
            let at = told.position(text, cursor);
            let asked = at.and_then(|at| {
                let server = self.server()?;
                Some(server.ask(Kind::Completion, &told.uri, at))
            });
            let Some(asked) = asked else {
                self.assist.popup = None;
                return;
            };
            if let Some(p) = &mut self.assist.popup {
                p.asked = asked;
            }
        }
        let Some(p) = &mut self.assist.popup else {
            return;
        };
        let came = std::mem::take(&mut p.came);
        if came || changed {
            let before = p.fit.get(p.chosen).and_then(|&k| p.items.get(k)).cloned();
            p.fit = complete::fitting(&p.items, &text[name]);
            // What a key chose stays chosen when the answer comes again.
            let same = |&k: &usize| Some(&p.items[k]) == before.as_ref();
            let kept = p.fit.iter().position(same).filter(|_| p.moved && !changed);
            p.chosen = kept.unwrap_or(0);
            p.moved = kept.is_some();
            p.scroll = true;
        }
    }

    fn popup_ui(&mut self, ui: &egui::Ui, drawn: &Drawn) {
        let colors = theme::of(ui.ctx());
        let Some(popup) = &mut self.assist.popup else {
            return;
        };
        let text = &self.assist.seen.text;
        let line = drawn.place(text, popup.start);
        if popup.fit.is_empty() || !drawn.clip.intersects(line) {
            popup.rect = None;
            return;
        }
        let ctx = ui.ctx();
        let screen = ctx.content_rect();
        let rows = popup.fit.len().min(ROWS) as f32 * ROW;
        let width = WIDTH.min(screen.width() - 8.0);
        let size = Vec2::new(width, rows + FOOT + 2.0 * PADDING);
        let at = beside(line, size, screen);
        popup.rect = Some(Rect::from_min_size(at, size));
        let typed = &text[popup.start..self.assist.seen.cursor];
        let scroll = std::mem::take(&mut popup.scroll);
        let mut clicked = None;
        egui::Area::new(Id::unique("completion"))
            .order(egui::Order::Foreground)
            .fixed_pos(at)
            .show(ctx, |ui| {
                ui.set_min_size(size);
                panel(ui, Rect::from_min_size(at, size));
                let list = Rect::from_min_size(
                    at + Vec2::splat(PADDING),
                    Vec2::new(width - 2.0 * PADDING, rows),
                );
                let mut inside = ui.new_child(egui::UiBuilder::new().max_rect(list));
                inside.spacing_mut().item_spacing = Vec2::ZERO;
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(&mut inside, |ui| {
                        for (row, &k) in popup.fit.iter().enumerate() {
                            let chosen = row == popup.chosen;
                            let response = name_row(ui, &popup.items[k], typed, chosen);
                            if chosen && scroll {
                                response.scroll_to_me(None);
                            }
                            if response.clicked() {
                                clicked = Some(row);
                            }
                        }
                    });
                let top = list.bottom() + PADDING;
                let ends = at.x + 1.0..=at.x + width - 1.0;
                ui.painter()
                    .hline(ends, top, Stroke::new(1.0, colors.field_line));
                ui.painter().text(
                    Pos2::new(at.x + 12.0, top + (FOOT - PADDING) / 2.0 + 2.0),
                    egui::Align2::LEFT_CENTER,
                    "Tab or Enter accepts, Esc closes",
                    FontId::proportional(13.0),
                    colors.weak,
                );
            });
        // Esc is the popup's: egui would take the keys from the text.
        if let Some(path) = &self.code_file_id() {
            let filter = EventFilter {
                tab: true,
                horizontal_arrows: true,
                vertical_arrows: true,
                escape: true,
            };
            ctx.memory_mut(|m| m.set_focus_lock_filter(*path, filter));
        }
        if let Some(row) = clicked {
            if let Some(p) = &mut self.assist.popup {
                p.chosen = row;
            }
            self.accept_name();
            self.focus_code();
            ctx.request_repaint();
        }
    }

    /// Explains the name that the pointer rests on.
    fn rest_ui(&mut self, ui: &egui::Ui, drawn: &Drawn, told: &Told, language: Language) {
        let colors = theme::of(ui.ctx());
        let text = &self.assist.seen.text;
        let name = drawn
            .under(text)
            .filter(|_| !self.offers_names())
            .and_then(|at| complete::name_at(text, at))
            .filter(|name| {
                let (start, end) = (drawn.place(text, name.start), drawn.place(text, name.end));
                drawn
                    .pointer
                    .is_some_and(|p| (start.left()..=end.left()).contains(&p.x))
            });
        let Some(name) = name else {
            self.assist.rest = None;
            return;
        };
        let now = ui.input(|i| i.time);
        if self.assist.rest.as_ref().is_none_or(|r| r.name != name) {
            self.assist.rest = Some(Rest {
                name: name.clone(),
                since: now,
                asked: None,
                said: String::new(),
            });
        }
        let rest = self.assist.rest.as_ref().expect("made");
        let left = rest.since + REST - now;
        if left > 0.0 {
            let left = std::time::Duration::from_secs_f64(left);
            ui.ctx().request_repaint_after(left);
            return;
        }
        if rest.asked.is_none() {
            let text = &self.assist.seen.text;
            let at = complete::is_code(text, language, name.start)
                .then(|| told.position(text, name.start))
                .flatten();
            let asked = at.and_then(|at| {
                let server = self.server()?;
                Some(server.ask(Kind::Hover, &told.uri, at))
            });
            if let Some(rest) = &mut self.assist.rest {
                // What is not code is asked about once too: there is nothing to say.
                rest.asked = Some(asked.unwrap_or(0));
            }
            return;
        }
        if rest.said.is_empty() {
            return;
        }
        let ctx = ui.ctx();
        let screen = ctx.content_rect();
        let mut lines: Vec<&str> = rest.said.lines().take(LINES).collect();
        if rest.said.lines().nth(LINES).is_some() {
            lines.push("…");
        }
        let said = lines.join("\n");
        let width = WIDTH.min(screen.width() - 8.0);
        let galley = ui.painter().layout(
            said.clone(),
            FontId::proportional(13.5),
            colors.text,
            width - 24.0,
        );
        let size = galley.size() + Vec2::new(24.0, 16.0);
        let line = drawn.place(&self.assist.seen.text, name.start);
        let at = beside(line, size, screen);
        egui::Area::new(Id::unique("explanation"))
            .order(egui::Order::Tooltip)
            .interactable(false)
            .fixed_pos(at)
            .show(ctx, |ui| {
                let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
                response.widget_info(|| WidgetInfo::labeled(Role::Label, true, &said));
                panel(ui, rect);
                let at = rect.min + Vec2::new(12.0, 8.0);
                ui.painter().galley(at, galley, colors.text);
            });
    }

    // -----------------------------------------------------------------------------
    // Start completion
    // -----------------------------------------------------------------------------

    /// At the right of the files' tabs of a Cargo project, `room` wide at most: what
    /// rust-analyzer costs and the button that starts it, or that it is not ready yet.
    /// Gives the room that is left.
    pub(super) fn completion_offer(
        &mut self,
        ui: &mut egui::Ui,
        tabs: impl FnOnce(&mut Self, &mut egui::Ui),
    ) {
        let colors = theme::of(ui.ctx());
        let project = self.program().filter(|p| p.cargo).map(|p| p.folder.clone());
        let Some(project) = project.filter(|_| self.assist.servers.is_some()) else {
            tabs(self, ui);
            return;
        };
        let rust = self
            .assist
            .rust
            .as_ref()
            .filter(|(folder, _)| *folder == project);
        let (said, start) = match rust {
            None | Some((_, Rust::Failed(_))) => (
                "Rust completion uses about 2 GB of memory and starts slowly.",
                true,
            ),
            Some((_, Rust::On(server))) if *server.state() == State::Ready => {
                tabs(self, ui);
                return;
            }
            Some(_) => ("rust-analyzer is reading the project…", false),
        };
        let font = FontId::proportional(13.5);
        let words = ui
            .painter()
            .layout_no_wrap(said.into(), font.clone(), colors.weak)
            .size()
            .x;
        let button = if start { 160.0 } else { 0.0 };
        // The tabs come first: in a narrow window the button alone says it.
        let whole = ui.available_width() - words - button - 40.0 >= 200.0;
        let used = button + if whole { words + 40.0 } else { 16.0 };
        let mut left = ui.available_rect_before_wrap();
        let right = left
            .split_left_right_at_x((left.right() - used).max(left.left()))
            .1;
        left.max.x = right.left();
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(left)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
            |ui| tabs(self, ui),
        );
        let mut clicked = false;
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(right)
                .layout(egui::Layout::right_to_left(egui::Align::Center)),
            |ui| {
                if start {
                    let button =
                        egui::Button::new(RichText::new("Start completion").color(colors.touch))
                            .fill(Color32::TRANSPARENT)
                            .stroke(Stroke::new(1.0, colors.touch))
                            .min_size(Vec2::new(0.0, ROW));
                    clicked = ui.add(button).on_hover_text(said).clicked();
                    ui.add_space(4.0);
                }
                if whole {
                    ui.label(RichText::new(said).font(font).color(colors.weak));
                }
            },
        );
        if clicked {
            self.start_completion(ui.ctx(), project);
        }
    }

    /// Starts the rust-analyzer of the project in `folder`; that of another ends.
    fn start_completion(&mut self, ctx: &egui::Context, folder: PathBuf) {
        let Some(servers) = &self.assist.servers else {
            return;
        };
        let (find, wake) = (servers.rust.clone(), waker(ctx));
        let (send, receive) = channel();
        let project = folder.clone();
        std::thread::spawn(move || {
            let _ = send.send(find(&project));
            wake();
        });
        self.assist.rust = Some((folder, Rust::Finding(receive)));
        self.focus_code();
    }

    /// Why completion does not go on in the Cargo project shown.
    pub(super) fn completion_error(&self) -> Option<&str> {
        let program = self.program()?;
        match self.assist.rust.as_ref()? {
            (folder, Rust::Failed(why)) if *folder == program.folder => Some(why),
            _ => None,
        }
    }
}

/// What a server calls when it said something: the window draws again.
fn waker(ctx: &egui::Context) -> Arc<dyn Fn() + Send + Sync> {
    let ctx = ctx.clone();
    Arc::new(move || ctx.request_repaint())
}

/// Where a box of the size `size` goes for the line `line` of the text: under it, or over
/// it with no room there, and inside of `screen`.
fn beside(line: Rect, size: Vec2, screen: Rect) -> Pos2 {
    let under = line.bottom() + 1.0;
    let over = line.top() - 1.0 - size.y;
    let y = if under + size.y <= screen.bottom() || over < screen.top() {
        under.min(screen.bottom() - size.y).max(screen.top())
    } else {
        over
    };
    let x = line.left().min(screen.right() - 4.0 - size.x);
    Pos2::new(x.max(screen.left()), y)
}

/// The box the popup and an explanation are drawn on.
fn panel(ui: &egui::Ui, rect: Rect) {
    let colors = theme::of(ui.ctx());
    ui.painter().rect(
        rect,
        8.0,
        colors.raised,
        Stroke::new(1.0, colors.field_line),
        egui::StrokeKind::Inside,
    );
}

/// One name of the popup: what is typed of it stands out, and its type is at the right.
fn name_row(ui: &mut egui::Ui, item: &Item, typed: &str, chosen: bool) -> egui::Response {
    let colors = theme::of(ui.ctx());
    let size = Vec2::new(ui.available_width(), ROW);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| WidgetInfo::selected(Role::Button, true, chosen, &item.label));
    if !ui.is_rect_visible(rect) {
        return response;
    }
    if chosen || response.hovered() {
        let fill = if chosen {
            colors.touch_tint
        } else {
            colors.raised_hover
        };
        ui.painter().rect_filled(rect, 5.0, fill);
    }
    let one_line = |width: f32, pieces: &[(&str, FontId, Color32)]| {
        let mut job = LayoutJob {
            wrap: TextWrapping::truncate_at_width(width),
            ..LayoutJob::default()
        };
        for (text, font, color) in pieces {
            job.append(text, 0.0, TextFormat::simple(font.clone(), *color));
        }
        ui.fonts_mut(|f| f.layout_job(job))
    };
    let mono = || FontId::monospace(14.0);
    let kind = one_line(
        size.x * 0.4,
        &[(&item.detail, FontId::monospace(13.0), colors.weak)],
    );
    let label = &item.label;
    let hit = complete::hit(label, typed).unwrap_or(0..0);
    let name = one_line(
        size.x - kind.size().x - 32.0,
        &[
            (&label[..hit.start], mono(), colors.text),
            (&label[hit.clone()], mono(), colors.touch),
            (&label[hit.end..], mono(), colors.text),
        ],
    );
    let middle = |height: f32| rect.center().y - height / 2.0;
    let at = Pos2::new(rect.left() + 8.0, middle(name.size().y));
    // There is no bold monospace: the typed part is drawn twice, half a point apart.
    let typed_end = hit.end;
    let twice = one_line(size.x, &[(&label[..typed_end], mono(), colors.touch)]);
    let painter = ui.painter();
    painter.galley(at, name, colors.text);
    if hit.start == 0 && !hit.is_empty() {
        painter.galley(at + Vec2::new(0.5, 0.0), twice, colors.touch);
    }
    let left = rect.right() - 8.0 - kind.size().x;
    painter.galley(Pos2::new(left, middle(kind.size().y)), kind, colors.weak);
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_box_goes_under_its_line_or_over_it_inside_the_window() {
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 700.0));
        let size = Vec2::new(560.0, 200.0);
        let line = |x: f32, y: f32| Rect::from_min_size(Pos2::new(x, y), Vec2::new(0.0, 22.0));
        let at = |x, y| beside(line(x, y), size, screen);
        assert_eq!(at(100.0, 100.0), Pos2::new(100.0, 123.0));
        assert_eq!(at(100.0, 477.0), Pos2::new(100.0, 500.0));
        assert_eq!(at(100.0, 478.0), Pos2::new(100.0, 277.0));
        assert_eq!(at(900.0, 100.0), Pos2::new(436.0, 123.0));
        // Neither has room: it stays inside.
        let low = Rect::from_min_size(Pos2::ZERO, Vec2::new(300.0, 220.0));
        assert_eq!(beside(line(50.0, 100.0), size, low), Pos2::new(0.0, 20.0));
    }
}
