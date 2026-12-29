//! How the window looks: the theme worn, the user's own themes and the files they are
//! kept in, and the other choices of the Appearance panel. No drawing here.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32};

use crate::settings::{Grid, LEAST, Place, SIZES, Settings, write_whole};
use crate::theme::{self, BUILT_IN, BuiltIn, Custom, Fault, Palette, SIMF, built_in};

/// The folder of the user's themes, in the settings folder; and how their ids begin.
const FOLDER: &str = "themes";
/// The most of the user's themes that are read.
const MOST: usize = 200;
/// The most changes of a theme that can be undone.
const UNDOS: usize = 200;

/// How long after a file could not be written it is tried again.
const AGAIN: Duration = Duration::from_secs(2);

/// One of the user's themes.
#[derive(Debug, Clone)]
struct Own {
    /// `themes/<file>.toml`.
    id: String,
    theme: Custom,
    /// Its colours, and those hard to read: they take a while to work out.
    palette: Palette,
    faults: Vec<Fault>,
    /// Whether it differs from its file.
    changed: bool,
    undo: Vec<Custom>,
    redo: Vec<Custom>,
}

/// The window's look. By default SimF's own, kept for this session only.
#[derive(Debug, Default)]
pub struct Appearance {
    /// The settings folder; none: nothing is read or written.
    folder: Option<PathBuf>,
    settings: Settings,
    settings_changed: bool,
    /// `settings.toml` could not be read: it is put aside before it is written.
    settings_unread: bool,
    /// How this window is, for the next one; and as it was read or last written.
    place: Place,
    place_kept: Place,
    /// The interface's size in the last frame.
    zoom: f32,
    /// When something could not be written: it is tried again after [`AGAIN`].
    failed: Option<Instant>,
    own: Vec<Own>,
    /// The theme asked for on the command line: worn in this session until another is
    /// chosen.
    session: Option<String>,
    /// What the context wears.
    worn: Option<(Palette, Palette, bool)>,
    /// The size asked of the context, until it has it.
    size_asked: Option<f32>,
    /// The system's look, when last asked.
    system: Option<egui::Theme>,
    /// A change is being made by a drag: one step of undo.
    dragging: bool,
    /// What went wrong, for the status line.
    message: Option<String>,
    /// The theme files that were not read, and why.
    unread: Vec<String>,
}

impl Own {
    fn new(id: String, theme: Custom, changed: bool) -> Self {
        Self {
            id,
            palette: theme.palette(),
            faults: theme.faults(),
            theme,
            changed,
            undo: Vec::new(),
            redo: Vec::new(),
        }
    }

    /// Changes its colours.
    fn put(&mut self, theme: Custom) {
        self.palette = theme.palette();
        self.faults = theme.faults();
        self.theme = theme;
        self.changed = true;
    }
}

/// A name in `names` or, taken, with a number after it.
fn free_name(name: &str, taken: impl Fn(&str) -> bool) -> String {
    let name = theme::tidy_name(name);
    if !taken(&name) {
        return name;
    }
    (2..)
        .map(|k| format!("{name} {k}"))
        .find(|n| !taken(n))
        .expect("a number is free")
}

/// `name` as a file's name, without its extension: small letters, digits and hyphens.
fn file_name(name: &str) -> String {
    let mut file = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            file.push(c.to_ascii_lowercase());
        } else if !file.is_empty() && !file.ends_with('-') {
            file.push('-');
        }
    }
    let file = file.trim_end_matches('-');
    // (`theme-` first: Windows keeps names such as `con` and `nul` for itself.)
    format!("theme-{}", if file.is_empty() { "mine" } else { file })
}

/// Reads the theme file at `path`.
fn read(path: &Path) -> Result<(Custom, Vec<String>), String> {
    use std::io::Read;
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    file.take(theme::LARGEST_FILE + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > theme::LARGEST_FILE {
        return Err("it is too large to be a theme".into());
    }
    let text = String::from_utf8(bytes).map_err(|_| "it is not a text file".to_string())?;
    theme::read_file(&text)
}

impl Appearance {
    /// The look kept in the settings folder `folder`.
    pub fn in_folder(folder: &Path) -> Self {
        let file = folder.join("settings.toml");
        let (settings, unread) = Settings::load(&file);
        let place = Place::load(&file);
        let mut look = Self {
            folder: Some(folder.to_path_buf()),
            settings,
            place: place.clone(),
            place_kept: place,
            settings_unread: unread.is_some(),
            ..Self::default()
        };
        if let Some(why) = unread {
            let why = why.lines().next().unwrap_or_default();
            look.unread.push(format!(
                "settings.toml was not read: {why}. It is renamed, not lost, when you next \
                 choose something here"
            ));
            look.message = Some(format!(
                "SimF's own look is shown: {} cannot be read ({why})",
                file.display()
            ));
        }
        let mut files: Vec<PathBuf> = std::fs::read_dir(folder.join(FOLDER))
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .filter(|p| {
                p.extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("toml"))
            })
            .collect();
        files.sort();
        if files.len() > MOST {
            look.unread.push(format!(
                "only the first {MOST} of {} theme files were read",
                files.len()
            ));
            files.truncate(MOST);
        }
        for path in files {
            let Some(file) = path.file_name().and_then(|n| n.to_str()) else {
                look.unread.push(format!(
                    "{} was not read: SimF cannot write such a name",
                    path.display()
                ));
                continue;
            };
            match read(&path) {
                Ok((mut theme, notes)) => {
                    theme.name = look.free(&theme.name, None);
                    let id = format!("{FOLDER}/{file}");
                    look.own.push(Own::new(id, theme, false));
                    look.unread
                        .extend(notes.into_iter().map(|n| format!("{file}: {n}")));
                }
                Err(e) => look.unread.push(format!("{file} was not read: {e}")),
            }
        }
        look.sort();
        look.size_asked = Some(look.settings.size);
        if look.palette_of(look.chosen()).is_none() {
            let chosen = look.chosen().to_string();
            if !folder.join(&chosen).exists() {
                look.unread
                    .push(format!("{chosen} is not there: it was the theme chosen"));
            }
            look.message = Some(format!(
                "The theme chosen ({}) cannot be read: SimF's own is shown. View > \
                 Appearance… says why",
                look.chosen()
            ));
        }
        look
    }

    /// The look kept in the user's settings folder, or one for this session only if
    /// there is none.
    pub fn for_user() -> Self {
        crate::recent::settings_folder().map_or_else(Self::default, |f| Self::in_folder(&f))
    }

    /// Wears the theme called `name` (or with the id `name`) in this session, whatever
    /// the settings say. An error lists the themes there are.
    pub fn wear_for_session(&mut self, name: &str) -> Result<(), String> {
        let found = self
            .themes()
            .into_iter()
            .find(|(id, title)| id.eq_ignore_ascii_case(name) || title.eq_ignore_ascii_case(name));
        match found {
            Some((id, _)) => {
                self.session = Some(id);
                self.message = None;
                Ok(())
            }
            None => {
                let names: Vec<String> = self
                    .themes()
                    .into_iter()
                    .map(|(id, title)| match built_in(&id) {
                        Some(_) => id,
                        None => format!("\"{title}\""),
                    })
                    .collect();
                Err(format!(
                    "there is no theme \"{name}\"; there are: {}",
                    names.join(", ")
                ))
            }
        }
    }

    /// Every theme, as (id, name): SimF's, then the user's by name.
    pub fn themes(&self) -> Vec<(String, String)> {
        let shipped = BUILT_IN.iter().map(|b| (b.id.into(), b.name.into()));
        let own = self
            .own
            .iter()
            .map(|o| (o.id.clone(), o.theme.name.clone()));
        shipped.chain(own).collect()
    }

    fn sort(&mut self) {
        self.own.sort_by_key(|o| o.theme.name.to_lowercase());
    }

    fn own(&self, id: &str) -> Option<&Own> {
        self.own.iter().find(|o| o.id == id)
    }

    fn own_mut(&mut self, id: &str) -> Option<&mut Own> {
        self.own.iter_mut().find(|o| o.id == id)
    }

    /// The colours of the theme `id`, if there is one.
    pub fn palette_of(&self, id: &str) -> Option<Palette> {
        built_in(id)
            .map(|b| b.palette)
            .or_else(|| self.own(id).map(|o| o.palette))
    }

    /// The id of the theme the user chose, for now.
    fn chosen(&self) -> &str {
        if let Some(id) = &self.session {
            id
        } else if !self.settings.as_system {
            &self.settings.theme
        } else if self.system == Some(egui::Theme::Light) {
            &self.settings.light
        } else {
            &self.settings.dark
        }
    }

    /// The id of the theme worn: the one chosen, or SimF's own if it is not there.
    pub fn current(&self) -> &str {
        let chosen = self.chosen();
        if built_in(chosen).is_some() || self.own(chosen).is_some() {
            chosen
        } else {
            BUILT_IN[0].id
        }
    }

    /// The theme worn, if it is one of the user's.
    pub fn current_own(&self) -> Option<&Custom> {
        self.own(self.current()).map(|o| &o.theme)
    }

    /// The theme of SimF's that is worn, or that the one worn started from: its colours
    /// can always be read.
    pub fn base(&self) -> &'static BuiltIn {
        built_in(self.current())
            .or_else(|| self.current_own().map(Custom::base))
            .unwrap_or(&BUILT_IN[0])
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// The theme files that were not read, or not wholly, and why.
    pub fn unread(&self) -> &[String] {
        &self.unread
    }

    /// Whether SimF was started with a theme for this session.
    pub fn is_for_session(&self) -> bool {
        self.session.is_some()
    }

    /// What went wrong since it was last asked.
    pub fn take_message(&mut self) -> Option<String> {
        self.message.take()
    }

    /// Changes a setting.
    fn change(&mut self, change: impl FnOnce(&mut Settings)) {
        let before = self.settings.clone();
        change(&mut self.settings);
        self.settings_changed |= self.settings != before;
    }

    /// Wears the theme `id` from now on. While the look follows the system's, `id` is the
    /// theme for what the system's is now.
    pub fn choose(&mut self, id: &str) {
        if self.palette_of(id).is_none() {
            return;
        }
        self.session = None;
        let light = self.system == Some(egui::Theme::Light);
        let id = id.to_string();
        self.change(|s| {
            *match (s.as_system, light) {
                (false, _) => &mut s.theme,
                (true, true) => &mut s.light,
                (true, false) => &mut s.dark,
            } = id;
        });
    }

    /// Whether the look follows the system's now.
    pub fn follows_system(&self) -> bool {
        self.settings.as_system && self.session.is_none()
    }

    pub fn follow_system(&mut self, on: bool) {
        // What is on the screen stays, once the look follows the system's no more.
        let current = self.follows_system().then(|| self.current().to_string());
        self.session = None;
        self.change(|s| {
            if let (false, Some(current)) = (on, current) {
                s.theme = current;
            }
            s.as_system = on;
        });
    }

    pub fn set_grid(&mut self, grid: Grid) {
        self.change(|s| s.grid = grid);
    }

    pub fn set_screens_as_theme(&mut self, on: bool) {
        self.change(|s| s.screens_as_theme = on);
    }

    /// The interface's size, rounded to whole percents within [`SIZES`].
    pub fn set_size(&mut self, size: f32) {
        let size = (size.clamp(*SIZES.start(), *SIZES.end()) * 100.0).round() / 100.0;
        self.change(|s| s.size = size);
        self.size_asked = Some(size);
    }

    /// `name`, with a number if another theme than `but` has it.
    fn free(&self, name: &str, but: Option<&str>) -> String {
        let themes = self.themes();
        free_name(name, |n| {
            themes
                .iter()
                .any(|(id, title)| Some(id.as_str()) != but && title.eq_ignore_ascii_case(n))
        })
    }

    /// Keeps `theme` as a new theme of the user's, and wears it.
    fn add(&mut self, mut theme: Custom) {
        theme.name = self.free(&theme.name, None);
        let file = file_name(&theme.name);
        let exists = |file: &str| {
            let id = format!("{FOLDER}/{file}.toml");
            let on_disk = self.folder.as_ref().is_some_and(|f| f.join(&id).exists());
            on_disk || self.own(&id).is_some()
        };
        let file = std::iter::once(file.clone())
            .chain((2..).map(|k| format!("{file}-{k}")))
            .find(|f| !exists(f))
            .expect("a number is free");
        let id = format!("{FOLDER}/{file}.toml");
        self.own.push(Own::new(id.clone(), theme, true));
        self.sort();
        self.choose(&id);
    }

    /// Makes a copy of the theme worn, for the user to change, and wears it.
    pub fn copy(&mut self) {
        let copy = match self.current_own() {
            Some(theme) => theme.named(&format!("{} copy", theme.name)),
            None => Custom::new(&format!("My {}", self.base().name), self.base()),
        };
        self.add(copy);
    }

    /// Calls the theme worn `name`, if it is the user's.
    pub fn rename(&mut self, name: &str) {
        let id = self.current().to_string();
        let name = self.free(name, Some(&id));
        if let Some(own) = self.own_mut(&id)
            && own.theme.name != name
        {
            own.theme.name = name;
            own.changed = true;
            self.sort();
        }
    }

    /// Deletes the theme worn and its file, if it is the user's; the one it started from
    /// is worn in its place.
    pub fn delete(&mut self) {
        let id = self.current().to_string();
        let Some(own) = self.own(&id) else { return };
        let base = own.theme.base().id;
        let path = self.folder.as_ref().map(|f| f.join(&id));
        if let Some(path) = path.filter(|p| p.exists())
            && let Err(e) = std::fs::remove_file(&path)
        {
            self.message = Some(format!("{} was not deleted: {e}", path.display()));
            return;
        }
        self.own.retain(|o| o.id != id);
        self.choose(base);
        // Nor worn with the other look of the system's.
        self.change(|s| {
            for (slot, own) in [
                (&mut s.theme, "simf"),
                (&mut s.light, "simf-light"),
                (&mut s.dark, "simf"),
            ] {
                if *slot == id {
                    *slot = own.into();
                }
            }
        });
    }

    /// Writes the theme worn to `path`, to give to someone.
    pub fn export(&mut self, path: &Path) {
        let theme = match self.current_own() {
            Some(theme) => theme.clone(),
            None => Custom::new(self.base().name, self.base()),
        };
        self.message = Some(match write_whole(path, &theme::write_file(&theme)) {
            Ok(()) => format!("Exported the theme to {}", path.display()),
            Err(e) => format!("{} was not written: {e}", path.display()),
        });
    }

    /// Reads the theme at `path` as a new one of the user's, and wears it.
    pub fn import(&mut self, path: &Path) {
        let file = path.file_name().unwrap_or_default().to_string_lossy();
        self.message = Some(match read(path) {
            Ok((theme, notes)) => {
                self.add(theme);
                let name = self.current_own().map_or("", |t| &t.name);
                let mut said = format!("Imported the theme \u{201c}{name}\u{201d}");
                for note in notes {
                    said += &format!("; {note}");
                }
                said
            }
            Err(e) => format!("{file} was not imported: {e}"),
        });
    }

    /// Changes the theme worn, if it is the user's: one step of undo, or part of one while
    /// something is dragged.
    fn edit(&mut self, change: impl FnOnce(&mut Custom)) {
        let id = self.current().to_string();
        let dragging = self.dragging;
        let Some(own) = self.own_mut(&id) else { return };
        let before = own.theme.clone();
        let mut theme = before.clone();
        change(&mut theme);
        if theme == before {
            return;
        }
        own.put(theme);
        if !dragging {
            own.undo.push(before);
            if own.undo.len() > UNDOS {
                own.undo.remove(0);
            }
        }
        own.redo.clear();
        self.dragging = true;
    }

    /// Sets the colour `key` of the theme worn.
    pub fn set_color(&mut self, key: &str, color: Color32) {
        self.edit(|t| t.set(key, color));
    }

    /// Lets the colour `key` of the theme worn follow from the others again.
    pub fn unset_color(&mut self, key: &str) {
        self.edit(|t| t.unset(key));
    }

    /// Lets every colour of the theme worn be again as in the one it started from.
    pub fn reset_colors(&mut self) {
        self.edit(Custom::reset);
    }

    /// The colours of the theme worn that are hard to read.
    pub fn faults(&self) -> Vec<Fault> {
        self.own(self.current())
            .map(|o| o.faults.clone())
            .unwrap_or_default()
    }

    /// Makes the colour `key` readable by its lightness.
    pub fn fix(&mut self, key: &'static str) {
        let mut stuck = Vec::new();
        self.edit(|t| {
            if !t.fix(key) {
                stuck.push(key);
            }
        });
        self.say_stuck(&stuck);
    }

    /// Makes every colour readable that a lightness makes so: one step of undo.
    pub fn fix_all(&mut self) {
        let mut stuck = Vec::new();
        self.edit(|t| stuck = t.fix_all());
        self.say_stuck(&stuck);
    }

    fn say_stuck(&mut self, stuck: &[&str]) {
        if let [first, ..] = *stuck {
            let title = theme::ROLES.iter().find(|r| r.key == first);
            self.message = Some(format!(
                "No lightness of \u{201c}{}\u{201d} is easy to read everywhere: the sheet, the \
                 panels and the buttons are too different from each other",
                title.map_or(first, |r| r.title)
            ));
        }
    }

    pub fn can_undo(&self) -> bool {
        self.own(self.current()).is_some_and(|o| !o.undo.is_empty())
    }

    pub fn can_redo(&self) -> bool {
        self.own(self.current()).is_some_and(|o| !o.redo.is_empty())
    }

    /// Takes back the last change of the theme worn (its name stays).
    pub fn undo(&mut self) {
        self.step(|own| (&mut own.undo, &mut own.redo));
    }

    /// Makes it again.
    pub fn redo(&mut self) {
        self.step(|own| (&mut own.redo, &mut own.undo));
    }

    fn step(&mut self, lists: fn(&mut Own) -> (&mut Vec<Custom>, &mut Vec<Custom>)) {
        let id = self.current().to_string();
        let Some(own) = self.own_mut(&id) else { return };
        let now = own.theme.clone();
        let (from, to) = lists(own);
        if let Some(then) = from.pop() {
            to.push(now.clone());
            own.put(then.named(&now.name));
            self.dragging = false;
        }
    }

    /// The palette worn and that of the instruments' screens.
    fn palettes(&self) -> (Palette, Palette) {
        let window = self.palette_of(self.current()).unwrap_or(SIMF);
        let screen = if self.settings.screens_as_theme || !theme::is_light(window.sheet) {
            window
        } else {
            SIMF
        };
        (window, screen)
    }

    /// Each frame: puts the look on `ctx` where it has changed, takes up a size set with
    /// Ctrl +, and keeps the choices in their files once the pointer is up.
    pub fn dress(&mut self, ctx: &egui::Context) {
        self.system = ctx.system_theme();
        let (window, screen) = self.palettes();
        let as_system = self.follows_system();
        if self.worn != Some((window, screen, as_system)) {
            theme::wear(ctx, window, screen, as_system);
            self.worn = Some((window, screen, as_system));
            ctx.request_repaint();
        }
        self.follow_size(ctx);
        self.follow_window(ctx);
        if !ctx.input(|i| i.pointer.any_down()) {
            self.dragging = false;
            self.keep();
        }
    }

    fn follow_size(&mut self, ctx: &egui::Context) {
        let has = ctx.zoom_factor();
        match self.size_asked {
            // Taken up at the context's next frame.
            Some(asked) if has != asked => ctx.set_zoom_factor(asked),
            Some(_) => self.size_asked = None,
            None if has != self.settings.size => self.set_size(has),
            None => {}
        }
    }

    /// How this window is, for the next one.
    pub fn place(&self) -> &Place {
        &self.place
    }

    pub fn place_mut(&mut self) -> &mut Place {
        &mut self.place
    }

    /// The window to open: as the last one was left. Where on the screens is the system's
    /// choice, so it is never on one that is no longer there; and eframe makes it no
    /// larger than the largest.
    pub fn viewport(&self) -> egui::ViewportBuilder {
        egui::ViewportBuilder::default()
            .with_inner_size(self.place.size.unwrap_or([1200.0, 800.0]))
            .with_min_inner_size(LEAST)
            .with_maximized(self.place.maximized)
    }

    /// Notes the window's size, unless it is one it was only given for a while: that of
    /// the whole screen, or none while it is minimized.
    fn follow_window(&mut self, ctx: &egui::Context) {
        let zoom = ctx.zoom_factor();
        // (In a frame that changes it, the window's size is still in the old points.)
        if std::mem::replace(&mut self.zoom, zoom) != zoom {
            return;
        }
        let window = ctx.input(|i| i.viewport().clone());
        if window.minimized == Some(true) || window.fullscreen == Some(true) {
            return;
        }
        let Some(maximized) = window.maximized else {
            return;
        };
        self.place.maximized = maximized;
        if !maximized {
            // (Wayland tells no window where it is, so there is no rectangle there.)
            let inside = window.inner_rect.unwrap_or_else(|| ctx.content_rect());
            let size = (inside.size() * zoom).round();
            if size.x >= LEAST[0] && size.y >= LEAST[1] {
                self.place.size = Some(size.into());
            }
        }
    }

    /// The size to open the panel `name` with: as it was left, up to `most`; `first` if it
    /// was never dragged.
    pub fn panel_size(&self, name: &str, first: f32, most: f32) -> f32 {
        let kept = self.place.panels.get(name);
        kept.map_or(first, |size| size.min(most.max(0.0)))
    }

    /// Notes that the panel `name`, just drawn in `ui`, is `size` wide or high, if its edge
    /// is being dragged.
    pub fn panel_drawn(&mut self, ui: &egui::Ui, name: &str, size: f32) {
        // (The name egui gives a panel's edge.)
        let edge = ui.scope_id().with(name).with("__resize");
        let dragged = ui.read_response(edge);
        if dragged.is_some_and(|r| r.dragged() || r.drag_stopped()) {
            self.place.panels.insert(name.into(), size.round());
        }
    }

    /// As the window closes: writes all there is to keep, how it was left too.
    pub fn keep_all(&mut self) {
        self.failed = None;
        self.keep();
        // No status line is left to say it in.
        if self.failed.is_some()
            && let Some(message) = &self.message
        {
            crate::notice::say(&format!("warning: {message}"), true);
        }
        let Some(folder) = &self.folder else {
            return;
        };
        // (Only then: two windows would write over each other's at every drag.)
        if self.place != self.place_kept {
            let file = folder.join("settings.toml");
            match self.place.save(&file) {
                Ok(()) => self.place_kept = self.place.clone(),
                Err(e) => crate::notice::say(
                    &format!("warning: the window's size and panels are not kept: {e}"),
                    true,
                ),
            }
        }
    }

    /// Writes what has changed to its files. What cannot be written stays to be written:
    /// it is said once, and tried again.
    pub fn keep(&mut self) {
        let Some(folder) = self.folder.clone() else {
            return;
        };
        let changed = self.settings_changed || self.own.iter().any(|o| o.changed);
        if !changed || self.failed.is_some_and(|at| at.elapsed() < AGAIN) {
            return;
        }
        let mut wrong = None;
        if self.settings_changed {
            let file = folder.join("settings.toml");
            match self.settings.save(&file, self.settings_unread) {
                Ok(()) => (self.settings_changed, self.settings_unread) = (false, false),
                Err(e) => wrong = Some(format!("The window's look is not kept: {e}")),
            }
        }
        for own in self.own.iter_mut().filter(|o| o.changed) {
            match write_whole(&folder.join(&own.id), &theme::write_file(&own.theme)) {
                Ok(()) => own.changed = false,
                Err(e) => {
                    wrong = Some(format!(
                        "The theme \u{201c}{}\u{201d} is not kept: {e}",
                        own.theme.name
                    ));
                }
            }
        }
        if wrong.is_some() && self.failed.is_none() {
            self.message = wrong.clone();
        }
        self.failed = wrong.map(|_| Instant::now());
    }
}
