//! Help › Check for updates…: whether there is a newer SimF, what changed in it, and the
//! choice between updating, keeping this version and skipping that one. If the user said yes to
//! it, SimF also looks once a day by itself, and says something only when there is one.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use eframe::egui::{self, Id, RichText};

use super::{Leave, SimfApp};
use crate::dialog::{Buttons, Pressed};
use crate::said;
use crate::settings::UpdateChoices;
use crate::theme;
use crate::updates::{self, Download, Release, Source, Version, Work};

/// What SimF is doing about updates, or says of them.
#[derive(Debug, Default)]
enum State {
    #[default]
    Nothing,
    /// It asks for the releases; whether the user is waiting, or it looks by itself.
    Asking(Work<Vec<Release>>, bool),
    /// There is no newer one.
    Newest,
    /// These are newer, the newest first; whether it found them by itself.
    Newer(Vec<Release>, bool),
    /// The first one's installer is on its way.
    Fetching(Vec<Release>, Download),
    /// It is here, and is the one that was published.
    Ready(Version, Download),
    /// What went wrong, and the release it was about.
    Failed(String, Option<Version>),
}

#[derive(Debug)]
pub(super) struct UpdatesPane {
    source: Source,
    own: Version,
    /// Whether this SimF was installed, so that an installer can replace it.
    installed: bool,
    /// Starts the installer.
    install: fn(&Path) -> std::io::Result<()>,
    /// The settings file, if there is one, and what it says.
    settings: Option<PathBuf>,
    choices: UpdateChoices,
    state: State,
    /// Its window was open at the last look: one that opened by itself stays.
    shown: bool,
}

impl Default for UpdatesPane {
    fn default() -> Self {
        Self {
            source: Source::github(),
            own: Version::own(),
            installed: updates::is_installed(),
            install: updates::install,
            settings: None,
            choices: UpdateChoices::default(),
            state: State::Nothing,
            shown: false,
        }
    }
}

/// Today, as a number of days.
fn today() -> i64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |d| (d.as_secs() / 86_400) as i64)
}

impl UpdatesPane {
    fn change(&mut self, change: impl FnOnce(&mut UpdateChoices)) -> Result<(), String> {
        change(&mut self.choices);
        let Some(path) = &self.settings else {
            return Ok(());
        };
        (self.choices.save(path)).map_err(|e| format!("Cannot save {}: {e}", path.display()))
    }
}

impl SimfApp {
    /// Keeps the choices about updates in `settings` (`settings.toml`), and looks for one now if
    /// they say so and today's look has not been taken.
    pub fn use_update_settings(&mut self, settings: PathBuf) {
        self.updates.choices = UpdateChoices::load(&settings);
        self.updates.settings = Some(settings);
        std::thread::spawn(updates::tidy);
        if self.updates.choices.check == Some(true) && self.updates.choices.last != Some(today()) {
            self.ask_for_updates(false);
        }
    }

    /// Takes the releases from `source` and is `version`, installed or not, with `install` to
    /// start an installer: for the tests.
    pub fn set_updates(
        &mut self,
        source: Source,
        version: Version,
        installed: bool,
        install: fn(&Path) -> std::io::Result<()>,
    ) {
        let pane = &mut self.updates;
        (pane.source, pane.own) = (source, version);
        (pane.installed, pane.install) = (installed, install);
    }

    /// Looks for a newer SimF, as Help › Check for updates… does.
    pub fn check_for_updates(&mut self) {
        self.ask_for_updates(true);
    }

    fn ask_for_updates(&mut self, waiting: bool) {
        let work = updates::check(&self.updates.source, self.updates.own);
        self.updates.state = State::Asking(work, waiting);
    }

    /// Whether the window about updates is open.
    pub(super) fn updates_open(&self, ctx: &egui::Context) -> bool {
        match &self.updates.state {
            State::Nothing | State::Asking(_, false) => false,
            State::Newer(_, true) => self.updates.shown || !self.busy_for_updates(ctx),
            State::Ready(..) => self.leaving.is_none(),
            _ => true,
        }
    }

    /// Whether what SimF found by itself has to wait: the user is answering something else, or
    /// a circuit runs.
    fn busy_for_updates(&self, ctx: &egui::Context) -> bool {
        ctx.memory(|m| m.top_modal_layer().is_some())
            || egui::Popup::is_any_open(ctx)
            || ctx.egui_wants_keyboard_input()
            || self.live.is_some()
            || self.running.is_some()
            || self.leaving.is_some()
            || self.example_asked.is_some()
            || self.help.is_some()
            || self.import_dialog_open()
            || self.setup_open()
            || self.rust_setup_open()
            || self.report_open()
    }

    /// Takes what came from the network, if anything did.
    pub(super) fn poll_updates(&mut self) {
        let pane = &mut self.updates;
        match std::mem::take(&mut pane.state) {
            State::Asking(work, waiting) => {
                pane.state = match work.result() {
                    None => State::Asking(work, waiting),
                    Some(Err(why)) if waiting => State::Failed(why, None),
                    Some(Err(_)) => State::Nothing,
                    Some(Ok(found)) => {
                        // (A file that cannot be written is said when the user chooses.)
                        let _ = pane.change(|c| c.last = Some(today()));
                        let skipped = pane.choices.skipped.as_deref().and_then(Version::read);
                        match found.first() {
                            Some(new) if waiting || skipped != Some(new.version) => {
                                State::Newer(found, !waiting)
                            }
                            None if waiting => State::Newest,
                            _ => State::Nothing,
                        }
                    }
                }
            }
            State::Fetching(releases, download) => {
                let version = releases[0].version;
                pane.state = match download.result() {
                    None => State::Fetching(releases, download),
                    Some(Ok(())) => State::Ready(version, download),
                    Some(Err(why)) => State::Failed(why, Some(version)),
                }
            }
            other => pane.state = other,
        }
    }

    /// The window about updates.
    pub(super) fn updates_dialog(&mut self, ctx: &egui::Context) {
        self.poll_updates();
        self.updates.shown = self.updates_open(ctx);
        if !self.updates.shown {
            return;
        }
        let state = std::mem::take(&mut self.updates.state);
        let (own, installed) = (self.updates.own, self.updates.installed);
        let mut daily = self.updates.choices.check == Some(true);
        let daily_before = daily;
        let mut pressed = None;
        let modal = egui::Modal::new(Id::unique("updates")).show(ctx, |ui| {
            let colors = theme::of(ui.ctx());
            ui.set_width(520.0);
            let warn = |ui: &mut egui::Ui, text: &str| {
                let font = egui::TextStyle::Body.resolve(ui.style());
                ui.label(said::job(text, &font, colors.warn));
            };
            let buttons = match &state {
                State::Nothing | State::Asking(..) => {
                    ui.heading("Check for updates");
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Asking GitHub for SimF's releases…");
                    });
                    Buttons::new("Stop").no_cancel()
                }
                State::Newest => {
                    ui.heading("SimF is up to date");
                    ui.label(format!(
                        "You have SimF {own}, and there is no newer release."
                    ));
                    Buttons::close()
                }
                State::Newer(releases, _) => {
                    let new = &releases[0];
                    ui.heading(format!("SimF {} is here", new.version));
                    ui.label(format!("You have SimF {own}. What changed since then:"));
                    ui.add_space(4.0);
                    notes_ui(ui, releases);
                    ui.add_space(4.0);
                    let update = if installed && new.installer.is_some() {
                        ui.label(
                            "Update downloads the new version, checks it and asks before it \
                             closes this one.",
                        );
                        "Update"
                    } else {
                        ui.label(if installed {
                            "This version has no installer SimF can check: its page opens in \
                             your browser, with its files."
                        } else {
                            "This SimF was not put here by an installer: the page of the new \
                             version opens in your browser, with its files."
                        });
                        "Open its page"
                    };
                    let hint = format!("Say nothing more of {} by itself", new.version);
                    // (It may open by itself, while the user types.)
                    Buttons::new(update)
                        .cancel("Keep my version")
                        .other("Skip this version", hint)
                        .without_enter()
                }
                State::Fetching(releases, download) => {
                    ui.heading(format!("Downloading SimF {}", releases[0].version));
                    let size = download.size as f64 / 1e6;
                    ui.add(egui::ProgressBar::new(download.progress()).show_percentage());
                    ui.label(format!("{size:.1} MB. Stop leaves this version as it is."));
                    Buttons::new("Stop").no_cancel()
                }
                State::Ready(version, _) => {
                    ui.heading(format!("SimF {version} is ready to install"));
                    ui.label(
                        "It was downloaded, and it is the file that was published. SimF closes \
                         and the installer starts; you are asked to save your work first.",
                    );
                    Buttons::new("Close and install").cancel("Not now")
                }
                State::Failed(why, version) => {
                    ui.heading(match version {
                        None => "SimF could not look for updates".to_string(),
                        Some(version) => format!("SimF {version} was not installed"),
                    });
                    warn(ui, why);
                    match version {
                        None => Buttons::new("Try again").cancel("Close"),
                        Some(_) => Buttons::new("Open its page").cancel("Close"),
                    }
                }
            };
            if matches!(
                state,
                State::Newest | State::Newer(..) | State::Failed(_, None)
            ) {
                ui.add_space(4.0);
                ui.checkbox(&mut daily, "Look once a day, when SimF starts")
                    .on_hover_text(ASKS);
            }
            pressed = buttons.show(ui);
        });
        let closed = modal.should_close();
        self.updates.state = state;
        if daily != daily_before {
            self.look_daily(daily);
        }
        if let Some(pressed) = pressed.or(closed.then_some(Pressed::Cancel)) {
            self.answer_update(pressed, ctx);
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }

    /// Whether SimF looks by itself once a day.
    fn look_daily(&mut self, on: bool) {
        if let Err(why) = self.updates.change(|c| c.check = Some(on)) {
            self.status = Some(why);
        }
    }

    /// A button of the window about updates.
    fn answer_update(&mut self, pressed: Pressed, ctx: &egui::Context) {
        let state = std::mem::take(&mut self.updates.state);
        match (state, pressed) {
            (State::Newer(releases, _), Pressed::Main) => {
                let new = &releases[0];
                if !self.updates.installed || new.installer.is_none() {
                    ctx.open_url(egui::OpenUrl::new_tab(
                        self.updates.source.page(new.version),
                    ));
                    return;
                }
                self.updates.state = match Download::start(&self.updates.source, new) {
                    Ok(download) => State::Fetching(releases, download),
                    Err(why) => State::Failed(why, Some(new.version)),
                };
            }
            (State::Newer(releases, _), Pressed::Other) => {
                let version = releases[0].version.to_string();
                if let Err(why) = self.updates.change(|c| c.skipped = Some(version)) {
                    self.status = Some(why);
                }
            }
            (State::Ready(version, download), Pressed::Main) => {
                // (Kept, for when the question about unsaved work is cancelled.)
                self.updates.state = State::Ready(version, download);
                self.ask_or(Leave::Install, ctx);
            }
            (State::Failed(_, Some(version)), Pressed::Main) => {
                ctx.open_url(egui::OpenUrl::new_tab(self.updates.source.page(version)));
            }
            (State::Failed(_, None), Pressed::Main) => self.check_for_updates(),
            // Closed, or stopped: what was going on is let go of, and stops.
            _ => {}
        }
    }

    /// Starts the installer that is ready, and closes the window. If it does not start, or is no
    /// longer the file that was checked, SimF stays and says why.
    pub(super) fn install_update(&mut self, ctx: &egui::Context) {
        let State::Ready(version, mut download) = std::mem::take(&mut self.updates.state) else {
            return;
        };
        let started = download.check().and_then(|()| {
            (self.updates.install)(&download.file)
                .map_err(|e| format!("the installer does not start: {e}"))
        });
        match started {
            Ok(()) => {
                download.keep();
                self.leave(Leave::Quit, ctx);
            }
            Err(why) => self.updates.state = State::Failed(why, Some(version)),
        }
    }

    /// On the start page, until it is answered: whether SimF may look for updates by itself.
    pub(super) fn ask_to_look(&mut self, ui: &mut egui::Ui) {
        if self.updates.settings.is_none() || self.updates.choices.check.is_some() {
            return;
        }
        let colors = theme::of(ui.ctx());
        ui.add_space(12.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("May SimF look for a new version once a day?").strong());
            for (answer, on) in [("Yes, look", true), ("No", false)] {
                if ui.button(answer).clicked() {
                    self.look_daily(on);
                    if on {
                        self.ask_for_updates(false);
                    }
                }
            }
        });
        ui.label(RichText::new(ASKS).color(colors.weak));
    }
}

/// What a look for updates does.
const ASKS: &str = "It asks GitHub for the list of SimF's releases, and sends nothing about you or \
                    your circuits. Help › Check for updates… does it at any time.";

/// The changes of each of `releases`, in a frame that scrolls.
fn notes_ui(ui: &mut egui::Ui, releases: &[Release]) {
    let height = (ui.ctx().content_rect().height() - 320.0).clamp(80.0, 320.0);
    egui::Frame::group(ui.style()).show(ui, |ui| {
        egui::ScrollArea::vertical()
            .max_height(height)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for release in releases {
                    ui.label(
                        RichText::new(format!("SimF {}", release.version))
                            .size(16.0)
                            .strong(),
                    );
                    if release.notes.trim().is_empty() {
                        ui.label("(no notes)");
                    }
                    for (heading, line) in updates::lines(&release.notes) {
                        let text = RichText::new(line);
                        ui.label(if heading { text.strong() } else { text });
                    }
                    ui.add_space(8.0);
                }
            });
    });
}
