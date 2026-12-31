//! Help › Set up Rust for the ESP32-C3…: Rust, which builds the ESP32-C3's Rust programs, as a
//! copy of SimF's own, downloaded and installed when the user says yes. The window also opens
//! by itself when Play or a run finds no Rust, or one without what the ESP32-C3 needs. Nothing
//! of it comes with SimF.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{self, Id, RichText};
use simf_netlist::arduino::Processes;
use simf_netlist::cargo::missing;

use super::SimfApp;
use super::setup_pane::{Told, Wanted, working_ui};
use crate::dialog::{Buttons, Pressed};
use crate::rust_tools::{self, RustSource, TARGET, TOOLCHAIN};
use crate::said;
use crate::theme;
use crate::updates::Work;

/// What Rust 1.99.1's five parts for this take: their files on Rust's server, in bytes, and on
/// the disk, in megabytes (measured).
const PARTS: u64 = 141_370_792;
const ON_DISK: u64 = 770;

/// The pages of what is downloaded, with their licences.
const PAGES: [(&str, &str); 2] = [
    ("Rust", "https://www.rust-lang.org/policies/licenses"),
    ("rustup", "https://github.com/rust-lang/rustup"),
];
const RUST_PAGE: &str = "https://www.rust-lang.org/tools/install";

#[derive(Debug, Default)]
enum State {
    #[default]
    Closed,
    /// What to say: the Rust that is here, if any.
    Asking(Option<PathBuf>),
    Working {
        work: Work<()>,
        told: Arc<Mutex<Told>>,
        since: Instant,
    },
    Done,
    Failed(String),
}

#[derive(Debug)]
pub(super) struct RustPane {
    source: RustSource,
    state: State,
    /// What to offer again at the end.
    again: Option<Wanted>,
}

impl Default for RustPane {
    fn default() -> Self {
        Self {
            source: RustSource::rust(),
            state: State::Closed,
            again: None,
        }
    }
}

impl SimfApp {
    /// Takes Rust's installer from `source`: for the tests.
    pub fn set_rust_source(&mut self, source: RustSource) {
        self.rust_setup.source = source;
    }

    /// Whether the window is open.
    pub(super) fn rust_setup_open(&self) -> bool {
        !matches!(self.rust_setup.state, State::Closed)
    }

    /// Opens the window, as Help › Set up Rust for the ESP32-C3… does.
    pub fn set_up_rust(&mut self) {
        self.open_rust_setup(None);
    }

    /// After Play or a run that ended with an error: opens the window if what it says is that
    /// Rust, or what the ESP32-C3 needs of it, is missing.
    pub(super) fn set_up_missing_rust(&mut self, wanted: Wanted) {
        if matches!(self.rust_setup.state, State::Working { .. }) {
            return;
        }
        let lacks = self.problems.first().is_some_and(|p| missing(&p.message));
        // (With its own copy there, that is not what helps.)
        if lacks && self.cargo.lookup().own_cargo().is_none() {
            self.open_rust_setup(Some(wanted));
        }
    }

    fn open_rust_setup(&mut self, again: Option<Wanted>) {
        self.rust_setup.again = again;
        self.rust_setup.state = State::Asking(self.cargo.find().ok());
    }

    /// The window.
    pub(super) fn rust_setup_dialog(&mut self, ctx: &egui::Context) {
        let pane = &mut self.rust_setup;
        pane.state = match std::mem::take(&mut pane.state) {
            State::Working { work, told, since } => match work.result() {
                None => State::Working { work, told, since },
                Some(Ok(())) => State::Done,
                Some(Err(why)) => State::Failed(why),
            },
            other => other,
        };
        if matches!(pane.state, State::Closed) {
            return;
        }
        let state = std::mem::take(&mut pane.state);
        let lookup = self.cargo.lookup();
        let (own, own_is_here) = (lookup.own.is_some(), lookup.own_cargo().is_some());
        let (again, source) = (self.rust_setup.again, &self.rust_setup.source);
        let mut pressed = None;
        let modal = egui::Modal::new(Id::unique("set up rust")).show(ctx, |ui| {
            let colors = theme::of(ui.ctx());
            ui.set_width(540.0);
            let buttons = match &state {
                State::Closed => Buttons::close(),
                State::Asking(here) => {
                    ui.heading(if again.is_some() {
                        "Rust is missing to build this circuit's program"
                    } else {
                        "Set up Rust for the ESP32-C3"
                    });
                    ui.label(
                        "SimF builds the ESP32-C3's Rust programs with cargo, which is part of \
                         Rust. (Its Arduino sketches need the ESP32 platform instead: Help › Set \
                         up Arduino boards….)",
                    );
                    ui.add_space(6.0);
                    if own_is_here {
                        ui.label("SimF's own copy of Rust is installed.");
                    } else if let (Some(here), None) = (here, again) {
                        ui.label(format!("Rust is installed ({}).", here.display()));
                        ui.label(
                            "SimF builds with it. If it lacks something that a program needs, \
                             SimF offers a copy of its own then.",
                        );
                    } else if own {
                        offer_ui(ui, source, here.as_deref());
                    } else {
                        ui.label(format!(
                            "Rust's page says how to install it. Then run `rustup target add \
                             {TARGET}`, which adds the ESP32-C3's kind of processor."
                        ));
                    }
                    let install = !own_is_here && (here.is_none() || again.is_some());
                    match (install, own) {
                        (false, _) => Buttons::close(),
                        (true, true) => Buttons::new("Download and install")
                            .cancel("Not now")
                            .without_enter(),
                        (true, false) => Buttons::new("Open Rust's page")
                            .cancel("Not now")
                            .without_enter(),
                    }
                }
                State::Working { told, since, .. } => {
                    ui.heading("Setting up Rust");
                    let told = told.lock().unwrap_or_else(|e| e.into_inner());
                    working_ui(ui, &told, *since, "Stop leaves nothing of it");
                    Buttons::new("Stop").no_cancel().without_enter()
                }
                State::Done => {
                    ui.heading("Rust is ready");
                    ui.label(
                        "SimF builds the ESP32-C3's Rust programs now. The first build of each \
                         downloads the crates it uses, and takes a minute or two.",
                    );
                    match again {
                        Some(Wanted::Play) => Buttons::new("Play").cancel("Close"),
                        Some(Wanted::Run) => Buttons::new("Run").cancel("Close"),
                        None => Buttons::close(),
                    }
                    .without_enter()
                }
                State::Failed(why) => {
                    ui.heading("Rust is not set up");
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
        match pressed.or(closed.then_some(Pressed::Cancel)) {
            Some(pressed) => self.answer_rust_setup(state, pressed, ctx),
            None => self.rust_setup.state = state,
        }
        ctx.request_repaint_after(Duration::from_millis(100));
    }

    /// A button of the window.
    fn answer_rust_setup(&mut self, state: State, pressed: Pressed, ctx: &egui::Context) {
        let again = self.rust_setup.again;
        match (state, pressed) {
            (State::Asking(here), Pressed::Main) => {
                let lookup = self.cargo.lookup();
                if lookup.own_cargo().is_some() || (here.is_some() && again.is_none()) {
                    return;
                }
                let Some(folder) = lookup.own else {
                    ctx.open_url(egui::OpenUrl::new_tab(RUST_PAGE));
                    return;
                };
                let told = Arc::new(Mutex::new(Told::default()));
                let (source, tell) = (self.rust_setup.source.clone(), told.clone());
                let runner = self.cargo.runner.clone();
                let runner = runner.unwrap_or_else(|| Arc::new(Processes));
                let work = Work::start(move |stop| {
                    let set = |what: String, file| {
                        *tell.lock().unwrap_or_else(|e| e.into_inner()) = Told {
                            what,
                            line: String::new(),
                            file,
                        };
                    };
                    let begun = |file: &Path| {
                        let what = format!("Downloading rustup {}", source.version);
                        set(what, Some((file.to_path_buf(), source.size)));
                    };
                    let mut line = |line: &str| {
                        let line = line.trim_start_matches("info:").trim();
                        if line.is_empty() {
                            return;
                        }
                        let mut told = tell.lock().unwrap_or_else(|e| e.into_inner());
                        if told.file.take().is_some() {
                            told.what = format!("Installing Rust {TOOLCHAIN}");
                        }
                        told.line = line.to_string();
                    };
                    rust_tools::get(&source, &folder, &*runner, begun, &mut line, stop)
                        .map_err(|why| format!("Rust was not installed: {why}"))
                });
                self.rust_setup.state = State::Working {
                    work,
                    told,
                    since: Instant::now(),
                };
            }
            (State::Failed(_), Pressed::Main) => self.open_rust_setup(again),
            (State::Done, Pressed::Main) => match again {
                Some(Wanted::Play) => self.play_again(),
                Some(Wanted::Run) => self.run(),
                None => {}
            },
            // Closed, or stopped: what was going on is let go of, and stops.
            _ => {}
        }
    }
}

/// What is offered, and what each thing is.
fn offer_ui(ui: &mut egui::Ui, source: &RustSource, here: Option<&Path>) {
    let colors = theme::of(ui.ctx());
    let weak = |text: String| RichText::new(text).color(colors.weak);
    if here.is_some() {
        ui.label(
            "The Rust on this computer lacks something that the program needs (the error says \
             what). A copy of SimF's own has it.",
        );
        ui.add_space(4.0);
    }
    ui.label(format!(
        "Rust {TOOLCHAIN} with the ESP32-C3's kind of processor, by rustup {}, Rust's own \
         installer",
        source.version
    ));
    ui.label(weak(format!(
        "downloads {:.0} MB, takes about {ON_DISK} MB, in a folder of SimF's",
        (source.size + PARTS) as f64 / 1e6
    )));
    ui.add_space(4.0);
    ui.label(
        "It needs nothing of Microsoft's. Another Rust on this computer, and its settings, stay \
         as they are.",
    );
    ui.add_space(6.0);
    ui.label(
        "None of this is part of SimF. It is downloaded from its makers, each part under its own \
         licence.",
    );
    ui.horizontal_wrapped(|ui| {
        ui.label("Read about them:");
        for (name, page) in PAGES {
            ui.hyperlink_to(name, page);
        }
    });
}
