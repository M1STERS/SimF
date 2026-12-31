//! Help › Set up Arduino boards…: what compiles sketches, downloaded and installed when the user
//! says yes: arduino-cli, and the platforms of the boards. The window also opens by itself when
//! Play or a run finds that one of them is missing (a build after a save only reports it). Nothing of it comes with SimF.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{self, Id, RichText};
use simf_netlist::arduino::{
    CompileError, Missing, Platforms, Settings, is_source, missing, platform_of,
};

use super::SimfApp;
use super::rebuild::{firmware_files, is_cargo};
use crate::arduino_cli::{self, CliSource};
use crate::dialog::{Buttons, Pressed};
use crate::said;
use crate::theme;
use crate::updates::Work;

/// The platforms offered at any time: the boards, the platform, and what it downloads and takes
/// on the disk (of `arduino:avr` 1.8.8 and `esp32:esp32` 3.3.12, for Windows).
const KNOWN: [(&str, &str, &str); 2] = [
    (
        "Arduino Uno, Nano and Mega",
        "arduino:avr",
        "downloads about 65 MB, takes about 250 MB",
    ),
    (
        "ESP32 DevKit",
        "esp32:esp32",
        "downloads about 2 GB, takes about 7 GB; it can take a long time",
    ),
];

/// The pages of what is downloaded, with their licences.
const PAGES: [(&str, &str); 3] = [
    ("arduino-cli", "https://github.com/arduino/arduino-cli"),
    (
        "Arduino's AVR platform",
        "https://github.com/arduino/ArduinoCore-avr",
    ),
    (
        "Espressif's ESP32 platform",
        "https://github.com/espressif/arduino-esp32",
    ),
];
const IDE_PAGE: &str = "https://www.arduino.cc/en/software";
const CLI_PAGE: &str = "https://arduino.github.io/arduino-cli/latest/installation/";

/// What was asked of SimF when something was missing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Wanted {
    /// Play.
    Play,
    /// Run.
    Run,
}

/// A platform in the window.
#[derive(Debug, Clone)]
struct Choice {
    /// The platform's name to arduino-cli.
    id: String,
    /// It is here already.
    installed: bool,
    /// The user wants it.
    wanted: bool,
}

/// What this computer has.
#[derive(Debug)]
struct Have {
    cli: bool,
    platforms: Vec<String>,
}

/// How an installation goes, told by its thread.
#[derive(Debug, Default)]
pub(super) struct Told {
    pub(super) what: String,
    /// The last line the program that works said.
    pub(super) line: String,
    /// A file on its way, and the size it will have.
    pub(super) file: Option<(PathBuf, u64)>,
}

#[derive(Debug, Default)]
enum State {
    #[default]
    Closed,
    /// It looks at what is here.
    Looking(Work<Have>),
    /// What to install; whether arduino-cli is here.
    Asking {
        cli: bool,
        choices: Vec<Choice>,
    },
    Working {
        work: Work<()>,
        told: Arc<Mutex<Told>>,
        since: Instant,
    },
    Done,
    Failed(String),
}

#[derive(Debug)]
pub(super) struct SetupPane {
    source: CliSource,
    state: State,
    /// What to offer again at the end.
    again: Option<Wanted>,
    /// The platforms that the circuit's programs are for, and one that was missed.
    needed: Vec<String>,
}

impl Default for SetupPane {
    fn default() -> Self {
        Self {
            source: CliSource::arduino(),
            state: State::Closed,
            again: None,
            needed: Vec::new(),
        }
    }
}

/// What this computer has, by arduino-cli if it is here.
fn look(settings: &Settings, stop: &AtomicBool) -> Result<Have, String> {
    match Platforms::new(settings) {
        Err(CompileError::NotFound { .. }) => Ok(Have {
            cli: false,
            platforms: Vec::new(),
        }),
        Err(e) => Err(e.to_string()),
        Ok(by) => Ok(Have {
            cli: true,
            // (A new arduino-cli may have to ask Arduino first, and be offline. The installation
            // asks again, and says what is wrong.)
            platforms: by.installed(stop).unwrap_or_default(),
        }),
    }
}

/// Gets arduino-cli to `program`, if there is one, then installs `wanted`.
fn install(
    settings: &Settings,
    cli: Option<(CliSource, PathBuf)>,
    wanted: &[String],
    told: &Mutex<Told>,
    stop: &AtomicBool,
) -> Result<(), String> {
    let tell = |what: String, file: Option<(PathBuf, u64)>| {
        *told.lock().unwrap_or_else(|e| e.into_inner()) = Told {
            what,
            line: String::new(),
            file,
        };
    };
    if let Some((source, program)) = cli {
        let what = format!("Downloading arduino-cli {}", source.version);
        let begun = |file: &Path| tell(what, Some((file.to_path_buf(), source.size)));
        arduino_cli::get(&source, &program, begun, stop)
            .map_err(|why| format!("arduino-cli was not installed: {why}"))?;
    }
    if wanted.is_empty() {
        return Ok(());
    }
    let by = Platforms::new(settings).map_err(|e| e.to_string())?;
    tell("Asking Arduino which platforms there are".into(), None);
    let failed = |what: &str, e: CompileError| format!("{what}: {e}");
    by.update_index(stop)
        .map_err(|e| failed("arduino-cli could not get the list of platforms", e))?;
    // (Without arduino-cli, what is here could not be told before: installing a platform again
    // would change its version.)
    let here = by
        .installed(stop)
        .map_err(|e| failed("arduino-cli could not tell what is installed", e))?;
    for platform in wanted.iter().filter(|p| !here.contains(p)) {
        tell(format!("Installing the platform {platform}"), None);
        let mut line = |line: &str| {
            // (A progress bar goes back to the beginning of its line.)
            let last = line.rsplit('\r').find(|part| !part.trim().is_empty());
            if let Some(last) = last {
                told.lock().unwrap_or_else(|e| e.into_inner()).line = last.trim().to_string();
            }
        };
        by.install(platform, &mut line, stop)
            .map_err(|e| failed(&format!("{platform} was not installed"), e))?;
    }
    Ok(())
}

impl SimfApp {
    /// Takes arduino-cli from `source`: for the tests.
    pub fn set_arduino_source(&mut self, source: CliSource) {
        self.setup.source = source;
    }

    /// Whether the window is open.
    pub(super) fn setup_open(&self) -> bool {
        !matches!(self.setup.state, State::Closed)
    }

    /// Opens the window, as Help › Set up Arduino boards… does.
    pub fn set_up_boards(&mut self) {
        self.open_setup(None, None);
    }

    /// After Play or a run that ended with an error: opens the window if what it says is that
    /// arduino-cli or a platform is missing.
    pub(super) fn set_up_what_is_missing(&mut self, wanted: Wanted) {
        // (An installation that goes on is not given up for a run that began before it.)
        if matches!(self.setup.state, State::Working { .. }) {
            return;
        }
        // The first says what went wrong; others may quote the program.
        match self.problems.first().and_then(|p| missing(&p.message)) {
            Some(Missing::Cli) => self.open_setup(Some(wanted), None),
            Some(Missing::Platform(id)) => self.open_setup(Some(wanted), Some(id)),
            None => self.set_up_missing_rust(wanted),
        }
    }

    fn open_setup(&mut self, again: Option<Wanted>, missed: Option<String>) {
        let folder = self.document.folder();
        let firmware = firmware_files(self.document.schematic(), &self.catalog, &folder);
        let mut needed: Vec<String> = missed.into_iter().collect();
        let sketches = firmware
            .iter()
            .filter(|f| is_source(&f.path) && !is_cargo(&f.path));
        needed.extend(sketches.filter_map(|f| platform_of(&f.board)));
        needed.sort();
        needed.dedup();
        let settings = self.arduino.clone();
        self.setup.again = again;
        self.setup.needed = needed;
        self.setup.state = State::Looking(Work::start(move |stop| look(&settings, stop)));
    }

    /// Takes what came of the work beside the window, if it ended.
    fn poll_setup(&mut self) {
        let pane = &mut self.setup;
        pane.state = match std::mem::take(&mut pane.state) {
            State::Looking(work) => match work.result() {
                None => State::Looking(work),
                Some(Err(why)) => State::Failed(why),
                Some(Ok(have)) => {
                    let known = KNOWN.iter().map(|(_, id, _)| (*id).to_string());
                    let mut ids: Vec<String> = known.collect();
                    let others = pane.needed.iter().filter(|id| !ids.contains(id));
                    let others: Vec<String> = others.cloned().collect();
                    ids.extend(others);
                    let choices = ids.into_iter().map(|id| {
                        let installed = have.platforms.contains(&id);
                        Choice {
                            wanted: !installed && pane.needed.contains(&id),
                            installed,
                            id,
                        }
                    });
                    State::Asking {
                        cli: have.cli,
                        choices: choices.collect(),
                    }
                }
            },
            State::Working { work, told, since } => match work.result() {
                None => State::Working { work, told, since },
                Some(Ok(())) => State::Done,
                Some(Err(why)) => State::Failed(why),
            },
            other => other,
        };
    }

    /// The window.
    pub(super) fn setup_dialog(&mut self, ctx: &egui::Context) {
        self.poll_setup();
        if !self.setup_open() {
            return;
        }
        let mut state = std::mem::take(&mut self.setup.state);
        // Without a place for SimF's own copy, the user installs arduino-cli.
        let own = self.arduino.own_cli().is_some();
        let (again, needed) = (self.setup.again, &self.setup.needed);
        let source = &self.setup.source;
        let mut pressed = None;
        let modal = egui::Modal::new(Id::unique("set up boards")).show(ctx, |ui| {
            let colors = theme::of(ui.ctx());
            ui.set_width(540.0);
            let buttons = match &mut state {
                State::Closed | State::Looking(_) => {
                    ui.heading("Set up Arduino boards");
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Looking at what is installed…");
                    });
                    Buttons::new("Stop").no_cancel().without_enter()
                }
                State::Asking { cli, choices } => {
                    ui.heading(if again.is_some() {
                        "Something is missing to compile this circuit's program"
                    } else {
                        "Set up Arduino boards"
                    });
                    asking_ui(ui, *cli, own, source, choices, needed);
                    let some = !*cli || choices.iter().any(|c| c.wanted);
                    let all = *cli && choices.iter().all(|c| c.installed);
                    // (It may open by itself, while the user types.)
                    if all {
                        Buttons::close()
                    } else if !*cli && !own {
                        Buttons::new("Open arduino-cli's page")
                            .cancel("Not now")
                            .without_enter()
                    } else {
                        let buttons = Buttons::new("Download and install")
                            .can(some)
                            .cancel("Not now")
                            .without_enter();
                        if *cli {
                            buttons
                        } else {
                            buttons.other("Get the Arduino IDE instead", IDE_HINT.into())
                        }
                    }
                }
                State::Working { told, since, .. } => {
                    ui.heading("Setting up Arduino boards");
                    let told = told.lock().unwrap_or_else(|e| e.into_inner());
                    working_ui(ui, &told, *since, "Stop leaves what is already installed");
                    Buttons::new("Stop").no_cancel().without_enter()
                }
                State::Done => {
                    ui.heading("Arduino boards are ready");
                    ui.label("What you chose is installed. SimF compiles their programs now.");
                    match again {
                        Some(Wanted::Play) => Buttons::new("Play").cancel("Close"),
                        Some(Wanted::Run) => Buttons::new("Run").cancel("Close"),
                        None => Buttons::close(),
                    }
                    .without_enter()
                }
                State::Failed(why) => {
                    ui.heading("The boards are not set up");
                    let font = egui::TextStyle::Body.resolve(ui.style());
                    let height = (ui.ctx().content_rect().height() - 220.0).clamp(80.0, 300.0);
                    egui::ScrollArea::vertical()
                        .max_height(height)
                        .show(ui, |ui| ui.label(said::job(why, &font, colors.warn)));
                    Buttons::new("Try again").cancel("Close").without_enter()
                }
            };
            pressed = buttons.show(ui);
        });
        // A click beside it, or Esc, does not throw away a long download.
        let closed = modal.should_close() && !matches!(state, State::Working { .. });
        self.setup.state = state;
        if let Some(pressed) = pressed.or(closed.then_some(Pressed::Cancel)) {
            self.answer_setup(pressed, ctx);
        }
        ctx.request_repaint_after(Duration::from_millis(100));
    }

    /// A button of the window.
    fn answer_setup(&mut self, pressed: Pressed, ctx: &egui::Context) {
        let state = std::mem::take(&mut self.setup.state);
        let open = |page: &str| ctx.open_url(egui::OpenUrl::new_tab(page));
        match (state, pressed) {
            (State::Asking { cli: false, .. }, Pressed::Other) => open(IDE_PAGE),
            (State::Asking { cli, choices }, Pressed::Main) => {
                let own = self.arduino.own_cli();
                let get = match (cli, own) {
                    (true, _) => None,
                    (false, Some(own)) => Some((self.setup.source.clone(), own)),
                    (false, None) => return open(CLI_PAGE),
                };
                let wanted: Vec<String> = (choices.into_iter().filter(|c| c.wanted))
                    .map(|c| c.id)
                    .collect();
                if get.is_none() && wanted.is_empty() {
                    return;
                }
                let told = Arc::new(Mutex::new(Told::default()));
                let (settings, tell) = (self.arduino.clone(), told.clone());
                let work = Work::start(move |stop| install(&settings, get, &wanted, &tell, stop));
                self.setup.state = State::Working {
                    work,
                    told,
                    since: Instant::now(),
                };
            }
            (State::Failed(_), Pressed::Main) => {
                let again = self.setup.again;
                let needed = std::mem::take(&mut self.setup.needed);
                self.open_setup(again, None);
                self.setup.needed = needed;
            }
            (State::Done, Pressed::Main) => match self.setup.again {
                Some(Wanted::Play) => self.play_again(),
                Some(Wanted::Run) => self.run(),
                None => {}
            },
            // Closed, or stopped: what was going on is let go of, and stops.
            _ => {}
        }
    }
}

const IDE_HINT: &str = "Its page opens in your browser. The Arduino IDE 2 has a copy of \
                        arduino-cli, which SimF finds; its Boards Manager installs the platforms.";

/// What is missing, what each thing is, and the choices.
fn asking_ui(
    ui: &mut egui::Ui,
    cli: bool,
    own: bool,
    source: &CliSource,
    choices: &mut [Choice],
    needed: &[String],
) {
    let colors = theme::of(ui.ctx());
    let weak = |text: String| RichText::new(text).color(colors.weak);
    ui.label(
        "SimF compiles sketches as the Arduino IDE does: with arduino-cli, and a platform for \
         each family of boards.",
    );
    ui.add_space(6.0);
    if cli {
        ui.label("arduino-cli is installed");
    } else if own {
        ui.label(format!(
            "arduino-cli {}, a program of Arduino's",
            source.version
        ));
        ui.label(weak(format!(
            "downloads {:.0} MB, into a folder of SimF's",
            source.size as f64 / 1e6
        )));
    } else {
        ui.label("arduino-cli is not installed. Its page says how; then open this window again.");
        return;
    }
    ui.add_space(4.0);
    for choice in choices {
        let known = KNOWN.iter().find(|(_, id, _)| *id == choice.id);
        let name = match known {
            Some((boards, id, _)) => format!("{boards} ({id})"),
            None => format!("The platform {}", choice.id),
        };
        if choice.installed {
            ui.label(format!("{name}: installed"));
            continue;
        }
        ui.checkbox(&mut choice.wanted, name);
        let mut about = known.map_or("", |(_, _, size)| size).to_string();
        if needed.contains(&choice.id) {
            let this = "this circuit needs it";
            about = if about.is_empty() {
                this.into()
            } else {
                format!("{this}; {about}")
            };
        }
        if !about.is_empty() {
            ui.indent(&choice.id, |ui| ui.label(weak(about)));
        }
    }
    ui.add_space(6.0);
    ui.label(
        "None of this is part of SimF. It is downloaded from its makers, each under its own \
         licence. The platforms go to Arduino's own folder, which the Arduino IDE uses too.",
    );
    ui.horizontal_wrapped(|ui| {
        ui.label("Read about them:");
        for (name, page) in PAGES {
            ui.hyperlink_to(name, page);
        }
    });
}

/// How far it is.
pub(super) fn working_ui(ui: &mut egui::Ui, told: &Told, since: Instant, after_stop: &str) {
    let colors = theme::of(ui.ctx());
    if let Some((file, size)) = &told.file {
        ui.label(format!("{}…", told.what));
        let here = std::fs::metadata(file).map_or(0, |about| about.len());
        let part = (here as f64 / *size as f64).min(1.0) as f32;
        ui.add(egui::ProgressBar::new(part).show_percentage());
    } else {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(format!("{}…", told.what));
        });
        let font = egui::TextStyle::Body.resolve(ui.style());
        let line = said::job(&told.line, &font, colors.weak);
        ui.add(egui::Label::new(line).truncate());
    }
    let seconds = since.elapsed().as_secs();
    ui.label(format!(
        "{}:{:02} so far. SimF has to stay open; {after_stop}.",
        seconds / 60,
        seconds % 60
    ));
}
