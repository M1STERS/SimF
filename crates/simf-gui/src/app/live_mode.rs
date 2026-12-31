//! Live runs from the window: starting one from the schematic (or a netlist as text),
//! the parts worked on the canvas, the points streamed into the viewer, the glowing
//! parts and the meters, and how the run ended.

use std::borrow::Cow;
use std::sync::Arc;
use std::time::Duration;

use eframe::egui::{self, RichText};
use simf_components::{ComponentDef, Control, GlowColor};
use simf_core::Event;
use simf_netlist::parse_value;
use simf_netlist::progress::Step;
use simf_schematic::{DEFAULT_TRANSIENT, ItemId, PartKind, Schematic, is_analysis};

use super::generator::{LiveGenerator, live_generators};
use super::lamps::{LiveLamp, live_lamps};
use super::lights::{LiveLight, live_lights};
use super::meters::{LiveMeter, live_meters};
use super::scope::{LiveScope, live_scopes};
use super::screens::{LiveScreen, live_screens};
use super::shafts::{LiveShaft, live_shafts};
use super::sounds::{LiveSound, live_sounds};
use super::values::{Picked, Points};
use super::{Drawer, Ran, SimfApp};
use crate::canvas::{ControlState, Gesture, GlowState, LiveAction};
use crate::icons::{self, Icon, Look};
use crate::run::live::{Clock, End, LiveJob, State, Status, WallClock};
use crate::run::{Glow, add_usb_lines, typed_settings};
use crate::runner::{Origin, RunProblem, crash_problem, parse_problem, run_problem};
use crate::theme;
use crate::waves::scale::engineering;
use crate::waves::{Viewer, Waves};

/// The events a live run keeps, the newest.
const LIVE_EVENTS: usize = 100_000;

/// The status line while a live run starts (reads its netlist, builds its firmware).
const STARTING: &str = "Starting the live run…";

/// The toolbar's text for the same, until a build is under way.
const STARTING_SHORT: &str = "Starting…";

/// The widest a build's bar is in the toolbar.
const BUILD_BAR: f32 = 260.0;

/// The status line once it has started.
const STARTED: &str = "Live run started: work its parts on the sheet (Esc stops it)";

/// A live run going on.
#[derive(Debug)]
pub(super) struct LiveRun {
    pub(super) job: LiveJob,
    /// The schematic it runs (none for a netlist as text): locked while it runs.
    ran: Option<Ran>,
    revision: u64,
    source: String,
    /// The parts worked: each one's request (`x1.position`) and state.
    pub(super) controls: Vec<(String, ControlState)>,
    pub(super) glows: Vec<LiveGlow>,
    /// The meters on the sheet, each with its last window of points.
    pub(super) meters: Vec<LiveMeter>,
    /// The lamps of the parts on the sheet.
    pub(super) lamps: Vec<LiveLamp>,
    /// The lit shapes of the parts on the sheet.
    pub(super) lights: Vec<LiveLight>,
    /// The turning parts of the symbols on the sheet.
    pub(super) shafts: Vec<LiveShaft>,
    pub(super) sounds: Vec<LiveSound>,
    /// The screens of the parts on the sheet.
    pub(super) screens: Vec<LiveScreen>,
    /// The oscilloscopes on the sheet, each with its newest points.
    pub(super) scopes: Vec<LiveScope>,
    /// The signal generators on the sheet, as their panels set them.
    pub(super) generators: Vec<LiveGenerator>,
    /// Which live run it is, for the scopes to start afresh on a new one.
    pub(super) generation: u64,
    pub(super) gesture: Gesture,
    /// Whether the viewer has its points (the first came).
    started: bool,
    /// Whether the controls start from the run's own values (once it has read them).
    initial: bool,
    /// The controls worked before that: they keep the value given, which the run
    /// takes when it starts.
    worked: Vec<usize>,
    /// Its events so far.
    pub(super) events: Vec<Event>,
    /// How many of its warnings Messages lists.
    warned: usize,
    /// Its warnings as Messages lists them.
    listed: crate::runner::Warnings,
    /// What the status line says while it starts.
    starting: String,
    /// The netlist it runs, as the Netlist tab shows it while it runs (with the
    /// boards' USB-serial lines).
    pub(super) text: String,
}

/// A part that glows, and the current through its pin so far.
#[derive(Debug)]
pub(super) struct LiveGlow {
    part: ItemId,
    name: String,
    signal: String,
    full: f64,
    color: [u8; 3],
    glow: Glow,
}

impl LiveRun {
    /// What the canvas shows of it.
    pub(super) fn scene(&self) -> (Vec<ControlState>, Vec<GlowState>) {
        let controls = self.controls.iter().map(|(_, c)| c.clone()).collect();
        let glows = self
            .glows
            .iter()
            .map(|g| GlowState {
                part: g.part,
                brightness: g.glow.brightness(g.full) as f32,
                color: g.color,
            })
            .collect();
        (controls, glows)
    }

    /// What the pointer over glowing part `part` says: its average current and how
    /// brightly it is lit.
    pub(super) fn glow_text(&self, part: ItemId) -> Option<String> {
        let g = self.glows.iter().find(|g| g.part == part)?;
        let average = g.glow.average()?;
        Some(format!(
            "{}: {} average over the last {}, {:.0} % lit",
            g.name,
            engineering(average, "A"),
            engineering(crate::run::glow::WINDOW, "s"),
            100.0 * g.glow.brightness(g.full)
        ))
    }
}

/// The value of parameter `name` of `part` as written (in any case), if it is a plain
/// value, else `default` read the same way.
pub(super) fn value_of(
    parameters: &std::collections::BTreeMap<String, String>,
    name: &str,
    default: Option<&str>,
) -> Option<f64> {
    parameters
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .and_then(|(_, v)| parse_value(v))
        .or_else(|| default.and_then(parse_value))
}

/// The current at which what a part of the component `def` lights is fully lit: `full`, a
/// parameter's name or a value.
pub(super) fn full_current(
    full: &str,
    parameters: &std::collections::BTreeMap<String, String>,
    def: &ComponentDef,
) -> f64 {
    let full = match def.parameter(full) {
        Some(p) => value_of(
            parameters,
            &p.name,
            p.default.as_ref().map(|d| d.text.as_str()),
        ),
        None => parse_value(full),
    };
    full.unwrap_or(f64::INFINITY)
}

/// The colour a part of the component `def` with these parameters glows in.
pub(super) fn glow_color(
    color: &GlowColor,
    parameters: &std::collections::BTreeMap<String, String>,
    def: &ComponentDef,
) -> [u8; 3] {
    let (parameter, colors) = match color {
        GlowColor::Fixed(color) => return *color,
        GlowColor::By { parameter, colors } => (parameter, colors),
    };
    let chosen = def.parameter(parameter).map_or(0, |p| {
        let written = parameters
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(parameter))
            .map(|(_, v)| v.trim().trim_matches('"'));
        let place = |text: &str| {
            p.choice(text)
                .or_else(|| parse_value(text).map(|v| v as usize))
        };
        written
            .and_then(place)
            .or_else(|| p.default.as_ref().and_then(|d| place(&d.text)))
            .unwrap_or(0)
    });
    // The reader checked that there is one for each choice.
    colors
        .get(chosen)
        .or(colors.first())
        .copied()
        .unwrap_or([255; 3])
}

/// The parts of `schematic` a live run lets one work, with their requests, and the
/// parts that glow.
fn parts(
    schematic: &Schematic,
    catalog: &simf_schematic::Catalog,
) -> (Vec<(String, ControlState)>, Vec<LiveGlow>) {
    let mut controls = Vec::new();
    let mut glows = Vec::new();
    for part in &schematic.parts {
        let PartKind::Component(component) = &part.kind else {
            continue;
        };
        let Ok(def) = catalog.component(component) else {
            continue;
        };
        for p in def.parameters.iter().filter(|p| p.live) {
            let control = p.control.unwrap_or(Control::Knob);
            let (min, max) = (p.min.unwrap_or(0.0), p.max.unwrap_or(1.0));
            let default = p.default.as_ref().map(|d| d.text.as_str());
            let value = value_of(&part.parameters, &p.name, default).unwrap_or(min);
            controls.push((
                format!("{}.{}", part.netlist_name(), p.name),
                ControlState {
                    part: part.id,
                    control,
                    name: p.name.clone(),
                    value,
                    min,
                    max,
                    on_sheet: def.instrument.is_none(),
                },
            ));
        }
        if let Some(glow) = &def.glow {
            glows.push(LiveGlow {
                part: part.id,
                name: part.name.clone(),
                signal: format!("I({}:{})", part.netlist_name(), glow.pin),
                full: full_current(&glow.full, &part.parameters, &def),
                color: glow_color(&glow.color, &part.parameters, &def),
                glow: Glow::new(),
            });
        }
    }
    (controls, glows)
}

/// The values of signal `name` (in any case) in `points`, with their times.
pub(super) fn series<'a>(
    points: &'a impl Points,
    name: &str,
) -> Option<(&'a [f64], Cow<'a, [f64]>)> {
    Some((points.times()?, points.values_of(name)?))
}

/// Why Play cannot run `schematic`, if it cannot before its netlist is read: a
/// directive line that is an analysis (Play runs one transient).
fn directive_refusal(schematic: &Schematic) -> Option<String> {
    let (i, line) = schematic
        .directives
        .iter()
        .enumerate()
        .find(|(_, d)| is_analysis(d))?;
    Some(format!(
        "directive {} (`{}`) is an analysis, and Play runs one transient: delete it, or \
         set it in Simulate › Advanced analysis… and Run it",
        i + 1,
        line.trim()
    ))
}

/// The analysis line Play runs in place of the schematic's command, for this run: none
/// when the command is a `.tran` (its steps are kept), else the default transient.
fn play_command(schematic: &Schematic) -> Option<&'static str> {
    let own = schematic.command.split_whitespace().next().unwrap_or("");
    (!own.eq_ignore_ascii_case(".tran")).then_some(DEFAULT_TRANSIENT)
}

impl SimfApp {
    /// Play: runs what is open live (on its own thread), open-ended and paced to real
    /// time (see [`MAX_LEAD`](crate::run::live::MAX_LEAD)); its parts are worked on the
    /// canvas while it runs. Its programs' unsaved code is saved first. A schematic runs its `.tran` command, or the default
    /// transient (whose stop time is the time scale) in place of any other for this run;
    /// the file keeps its command. While a live run is paused, Play resumes it. Not
    /// while a batch run goes on.
    pub fn play(&mut self) {
        if self.live_status().is_some_and(|s| s.state == State::Paused) {
            self.pause_or_resume();
            return;
        }
        if self.running.is_some() || self.live.is_some() || self.waves_only {
            return;
        }
        // A text being typed is part of the sheet, which a run locks.
        self.editor.place_text(&mut self.document);
        if self.text.is_none() && !self.save_before_run() {
            return;
        }
        self.play_again();
    }

    /// Starts a live run of the files as they are on the disk: Play, once it has saved
    /// the code; and the restart a changed file asks for, which saves nothing (what is
    /// being typed is not ready).
    pub(super) fn play_again(&mut self) {
        let clock: Arc<dyn Clock> = match &self.live_clock {
            Some(clock) => clock.clone(),
            None => Arc::new(WallClock::new()),
        };
        self.problems.clear();
        self.problems_revision = None;
        let revision = self.document.revision();
        if self.text.is_some() {
            let Some((request, source)) = self.text_request() else {
                return;
            };
            let text = request.text.clone();
            self.serial.begin(Default::default(), Vec::new());
            self.live = Some(Box::new(LiveRun {
                job: LiveJob::start(request, clock),
                ran: None,
                revision,
                source,
                controls: Vec::new(),
                glows: Vec::new(),
                meters: Vec::new(),
                lamps: Vec::new(),
                lights: Vec::new(),
                shafts: Vec::new(),
                sounds: Vec::new(),
                screens: Vec::new(),
                scopes: Vec::new(),
                generators: Vec::new(),
                generation: super::next_generation(),
                gesture: Gesture::default(),
                started: false,
                initial: false,
                worked: Vec::new(),
                events: Vec::new(),
                warned: 0,
                listed: Default::default(),
                starting: STARTING.into(),
                text,
            }));
            self.status = Some(STARTING.into());
            return;
        }
        if let Some(why) = directive_refusal(self.document.schematic()) {
            self.drawer = Drawer::Messages;
            self.drawer_open = Some(true);
            self.problems = vec![RunProblem::new(why)];
            self.status = Some(format!("Error: {}", self.problems[0].message));
            self.problems_revision = Some(revision);
            return;
        }
        let (controls, glows) = parts(self.document.schematic(), &self.catalog);
        let live: Vec<String> = controls
            .iter()
            .map(|(request, _)| request.clone())
            .collect();
        let command = play_command(self.document.schematic());
        let Some((mut request, mut ran)) = self.schematic_request(command) else {
            return;
        };
        request.options.live = live;
        // Each micro part's serial line, for the Serial monitor: in this run only, at
        // the part's baud.
        let usb = add_usb_lines(
            self.document.schematic(),
            &self.catalog,
            &mut ran.generated,
            |part| typed_settings(part, &self.catalog).baud,
        );
        request.text = ran.generated.text.clone();
        let text = request.text.clone();
        let meters = live_meters(
            self.document.schematic(),
            &self.catalog,
            &ran.generated.connectivity,
        );
        let lights = live_lights(self.document.schematic(), &self.catalog);
        let shafts = live_shafts(self.document.schematic(), &self.catalog);
        let sounds = live_sounds(self.document.schematic(), &self.catalog);
        let screens = live_screens(self.document.schematic(), &self.catalog);
        let lamps = live_lamps(
            self.document.schematic(),
            &self.catalog,
            &ran.generated.connectivity,
        );
        let scopes = live_scopes(
            self.document.schematic(),
            &self.catalog,
            &ran.generated.connectivity,
        );
        let generators = live_generators(self.document.schematic(), &self.catalog);
        // cargo builds the Rust programs first, which takes long the first time.
        let starting = self.cargo_status().unwrap_or_else(|| STARTING.into());
        // The Serial monitor comes to the front, unless there is a scope to watch.
        if !self.serial_monitors().is_empty() && scopes.is_empty() {
            self.drawer = Drawer::Serial;
            self.drawer_open = Some(true);
        }
        self.serial.begin(
            usb,
            crate::run::sheet::renamed_parts(self.document.schematic()),
        );
        // What is in hand is put down (a part, a wire, a label not entered yet): nothing is
        // placed during a run.
        self.editor.set_tool(crate::editor::Tool::Select);
        self.live = Some(Box::new(LiveRun {
            job: LiveJob::start(request, clock),
            ran: Some(ran),
            revision,
            source: self.document.fallback_title(),
            controls,
            glows,
            meters,
            lamps,
            lights,
            shafts,
            sounds,
            screens,
            scopes,
            generators,
            generation: super::next_generation(),
            gesture: Gesture::default(),
            started: false,
            initial: false,
            worked: Vec::new(),
            events: Vec::new(),
            warned: 0,
            listed: Default::default(),
            starting: starting.clone(),
            text,
        }));
        self.send_networks();
        self.status = Some(starting);
    }

    /// Paces live runs by `clock` from now on, in place of the wall clock (for tests:
    /// a [`ManualClock`](crate::run::ManualClock) runs them only as far as it says).
    pub fn set_live_clock(&mut self, clock: Arc<dyn Clock>) {
        self.live_clock = Some(clock);
    }

    /// Whether a live run goes on (or is paused).
    pub fn is_live(&self) -> bool {
        self.live.is_some()
    }

    /// How the live run is going, if there is one.
    pub fn live_status(&self) -> Option<Status> {
        self.live.as_ref().map(|l| l.job.status())
    }

    /// The live run's parts that can be worked, as the canvas shows them.
    pub fn live_controls(&self) -> Vec<ControlState> {
        self.live.as_ref().map(|l| l.scene().0).unwrap_or_default()
    }

    /// How brightly the part `name` glows in the live run (0 to 1), if it glows.
    pub fn live_brightness(&self, name: &str) -> Option<f64> {
        let live = self.live.as_ref()?;
        let g = live
            .glows
            .iter()
            .find(|g| g.name.eq_ignore_ascii_case(name))?;
        Some(g.glow.brightness(g.full))
    }

    /// The live run's events so far.
    pub fn live_events(&self) -> &[Event] {
        self.live.as_ref().map_or(&[], |l| l.events.as_slice())
    }

    /// The netlist the live run runs: the schematic's, with each board's USB-serial
    /// line.
    pub fn live_netlist(&self) -> Option<&str> {
        self.live.as_ref().map(|l| l.text.as_str())
    }

    /// Pauses the live run, or goes on if it is paused.
    pub fn pause_or_resume(&mut self) {
        let Some(live) = &self.live else {
            return;
        };
        let answer = match live.job.status().state {
            State::Paused => live.job.resume(),
            State::Running => live.job.pause(),
            _ => Ok(()),
        };
        if let Err(e) = answer {
            self.status = Some(e);
        }
    }

    /// Sets control `index` of the live run to `value` (as the canvas does).
    pub(super) fn set_control(&mut self, index: usize, value: f64) {
        let Some(live) = &mut self.live else {
            return;
        };
        let Some((request, state)) = live.controls.get_mut(index) else {
            return;
        };
        state.value = value;
        if !live.initial {
            live.worked.push(index);
        }
        if let Err(e) = live.job.set(request, value) {
            self.status = Some(e);
        }
    }

    /// Works the live run's part named `name` (as the window shows it) as a click or drag
    /// would: sets its live parameter `parameter` to `value` (for scripts and tests).
    pub fn set_live_value(
        &mut self,
        name: &str,
        parameter: &str,
        value: f64,
    ) -> Result<(), String> {
        let live = self.live.as_ref().ok_or("no live run")?;
        let netlist = self
            .document
            .schematic()
            .part_named(name)
            .map_or_else(|| name.to_string(), |p| p.netlist_name());
        let request = format!("{netlist}.{parameter}");
        let index = live
            .controls
            .iter()
            .position(|(r, _)| r.eq_ignore_ascii_case(&request))
            .ok_or_else(|| format!("`{request}` is not worked in this run"))?;
        let control = live.controls[index].1.control;
        // (Half a step more is the same date or time, set once more.)
        if let Some(wanted) = control.problem(value.floor()) {
            return Err(format!("`{request}` must be {wanted}, got {value}"));
        }
        self.set_control(index, value);
        Ok(())
    }

    /// The sheet is not shown: a date or a time that was being typed on it is set.
    pub(super) fn leave_live_entry(&mut self) {
        let Some(live) = self.live.as_mut().filter(|l| l.gesture.is_typing()) else {
            return;
        };
        let controls: Vec<_> = live.controls.iter().map(|(_, c)| c.clone()).collect();
        if let Some((index, value)) = live.gesture.leave_entry(&controls) {
            self.set_control(index, value);
        }
    }

    /// What the pointer did to the live run's parts.
    pub(super) fn live_actions(&mut self, actions: Vec<LiveAction>) {
        for action in actions {
            match action {
                LiveAction::Set { index, value } => self.set_control(index, value),
                LiveAction::Probe(at) => self.probe_at(at),
                LiveAction::Select(Some(id)) => {
                    self.document.select([id]);
                    // A click on a probe or a meter plots it: nothing on the sheet is
                    // edited now.
                    if self.document.schematic().probe(id).is_some() {
                        self.plot_probe(id);
                    } else if self.is_meter(id) {
                        self.plot_meter(id);
                    } else if self.is_scope(id) || self.is_generator(id) {
                        self.show_instrument_panel(id);
                    }
                }
                LiveAction::Select(None) => self.document.clear_selection(),
            }
        }
    }

    /// The live run's scene for the canvas, if one goes on over the schematic.
    pub(super) fn live_scene(&self) -> Option<(Vec<ControlState>, Vec<GlowState>)> {
        self.live
            .as_ref()
            .filter(|l| l.ran.is_some())
            .map(|l| l.scene())
    }

    /// Takes what the live run gave since the last frame: points to the viewer and the
    /// glows, events, notices; and its end, once it has ended.
    pub(super) fn poll_live(&mut self, ctx: &egui::Context) {
        if self.live.is_some() {
            ctx.request_repaint_after(Duration::from_millis(16));
            self.take_live();
            self.poll_pages(ctx);
            self.poll_phone();
        } else if let Some(viewer) = &mut self.waves {
            // Points of a run that was dropped may still be on their way.
            if let Err(e) = viewer.wind_down() {
                self.status = Some(format!("The viewer cannot take the points: {e}"));
            }
            if viewer.is_busy() {
                ctx.request_repaint_after(Duration::from_millis(16));
            }
        }
        self.follow_page();
    }

    /// What the window does each frame, without the window: takes what the live run
    /// gave.
    pub fn take_live(&mut self) {
        // The probes' signals, for the viewer the first points (or the points after it
        // was closed) open.
        let probe_signals = if self
            .live
            .as_ref()
            .is_some_and(|l| !l.started || self.waves.is_none())
        {
            self.probe_signals()
        } else {
            Vec::new()
        };
        let bauds = self.serial_bauds();
        let Some(live) = &mut self.live else {
            return;
        };
        let status = live.job.status();
        if !live.initial && status.state != State::Starting {
            for p in live.job.live_parameters() {
                if let Some(k) = live
                    .controls
                    .iter()
                    .position(|(r, _)| r.eq_ignore_ascii_case(&p.name))
                    && !live.worked.contains(&k)
                {
                    live.controls[k].1.value = p.initial;
                }
            }
            live.initial = true;
            self.serial.sources = live.job.uart_sources();
            self.serial.usb_chips = live.job.usb_chips();
            self.library_pane.built(live.job.libraries());
            // Unless a notice has taken its place, the status line no longer says the
            // run is starting.
            if self.status.as_deref() == Some(live.starting.as_str()) {
                self.status = Some(STARTED.into());
            }
        }
        // The points fed before that could not come into the viewer yet. While too many
        // wait there, the next stay with the run, which waits in its turn if it must.
        let full = self.waves.as_mut().is_some_and(|viewer| {
            if let Err(e) = viewer.catch_up() {
                self.status = Some(format!("The viewer cannot take the points: {e}"));
            }
            viewer.is_full()
        });
        let output = if full {
            live.job.take_all_but_points()
        } else {
            live.job.take()
        };
        super::screens::push(&mut live.screens, output.screens);
        for points in &output.points {
            for g in &mut live.glows {
                let points = Picked::new(points, [g.signal.clone()]);
                if let Some((t, i)) = series(&points, &g.signal) {
                    for (&t, &i) in t.iter().zip(&*i) {
                        g.glow.push(t, i);
                    }
                }
            }
            for scope in &mut live.scopes {
                scope.push(&Picked::new(points, scope.signals()));
            }
            for meter in &mut live.meters {
                meter.push(&Picked::new(points, meter.signals()));
            }
            for light in &mut live.lights {
                light.push(&Picked::new(points, light.signals()));
            }
            for shaft in &mut live.shafts {
                shaft.push(&Picked::new(points, shaft.signals()));
            }
            for sound in &mut live.sounds {
                sound.push(&Picked::new(points, sound.signals()));
            }
            for lamp in &mut live.lamps {
                lamp.push(&Picked::new(points, lamp.signals()));
            }
        }
        if !output.points.is_empty() {
            let mut points = output.points.into_iter();
            if (!live.started || self.waves.is_none())
                && let Some(first) = points.next()
            {
                // The first points, or the viewer was closed: it shows the run again,
                // from here on.
                if !live.started {
                    // The viewer is the live run's from now on: the last run's results
                    // are gone from it, and Save results does not save them under its
                    // points.
                    self.results = None;
                }
                let waves = Waves::live_from(first, &live.source);
                match &mut self.waves {
                    Some(viewer) => viewer.replace_waves(waves),
                    None => self.waves = Some(Viewer::new(waves)),
                }
                if let Some(viewer) = &mut self.waves {
                    viewer.name_parts(crate::run::sheet::renamed_parts(self.document.schematic()));
                    SimfApp::plot_if_empty(viewer, &probe_signals);
                }
                // The scopes' panels show the run first, if there are any (even over a
                // Serial monitor left in front); otherwise the monitor stays in front.
                if !live.started && (!live.scopes.is_empty() || self.drawer != Drawer::Serial) {
                    self.drawer = if live.scopes.is_empty() {
                        Drawer::Graphs
                    } else {
                        Drawer::Instruments
                    };
                    self.drawer_open = Some(true);
                }
                if let Some(viewer) = &mut self.waves {
                    viewer.follow(live.job.time_scale().unwrap_or(1.0));
                }
                self.waves_from_run = true;
                live.started = true;
            }
            if let Some(viewer) = &mut self.waves
                && let Err(e) = viewer.feed(points)
            {
                self.status = Some(format!("The viewer cannot take the points: {e}"));
            }
        }
        if !output.events.is_empty() {
            self.serial.terminal.listen(bauds);
            self.serial.terminal.feed(&output.events);
        }
        self.serial.terminal.settle(status.time);
        live.events.extend(output.events);
        // The newest only: a sketch that prints logs hundreds of events a second.
        if live.events.len() > LIVE_EVENTS {
            live.events.drain(..live.events.len() - LIVE_EVENTS);
        }
        if let Some(notice) = output.notices.last() {
            self.status = Some(notice.clone());
        }
        // The simulator's warnings are listed in Messages, as a batch run's are.
        let warnings = live.job.warnings();
        if warnings.len() > live.warned {
            let origin = live.ran.as_ref().map(|r| Origin {
                schematic: &r.schematic,
                generated: &r.generated,
            });
            for w in &warnings[live.warned..] {
                live.listed.add(&mut self.problems, w, origin.as_ref());
            }
            live.warned = warnings.len();
            self.problems_revision = Some(live.revision);
        }
        // The run is over once it had ended before its last points were taken, and all of
        // them are in the viewer.
        let settled = !full && !self.waves.as_ref().is_some_and(Viewer::is_busy);
        if status.state == State::Ended
            && settled
            && let Some(end) = live.job.take_end()
        {
            self.serial.terminal.settle(f64::INFINITY);
            let live = self.live.take().expect("checked");
            self.finish_live(end, *live, status);
        }
    }

    fn finish_live(&mut self, end: End, live: LiveRun, status: Status) {
        // The generators stay where they were set (their problems' items are the same).
        let kept = self.keep_generator_values(&live);
        let LiveRun { ran, revision, .. } = live;
        let revision = if kept {
            self.document.revision()
        } else {
            revision
        };
        let schematic = match &ran {
            Some(ran) => &ran.schematic,
            None => self.document.schematic(),
        };
        let origin = ran.as_ref().map(|r| Origin {
            schematic,
            generated: &r.generated,
        });
        let problem = match end {
            End::Stopped => {
                self.status = Some(format!(
                    "Live run stopped at {}",
                    engineering(status.time, "s")
                ));
                return;
            }
            End::Parse(e) => parse_problem(e, origin.as_ref()),
            End::Run(e) | End::Failed(e) => run_problem(&e, origin.as_ref()),
            End::Refused(why) => {
                let mut problem = RunProblem::new(why);
                problem.command = true;
                problem
            }
            End::Crashed(message) => crash_problem(&message),
        };
        // The problem is listed in Messages.
        self.drawer = Drawer::Messages;
        self.drawer_open = Some(true);
        if let (Some(text), Some(line)) = (&mut self.text, problem.line) {
            text.mark_line(line);
        }
        self.problems = crate::runner::listed(problem);
        self.status = Some(format!("Error: {}", self.problems[0].message));
        self.problems_revision = Some(revision);
        self.set_up_what_is_missing(super::setup_pane::Wanted::Play);
    }

    /// The live run's controls in the toolbar, laid out right to left: Pause or Resume,
    /// where Play was (a double click on Play does not pause or stop its run), Stop, then
    /// how the run goes.
    pub(super) fn live_controls_ui(&mut self, ui: &mut egui::Ui) {
        let colors = theme::of(ui.ctx());
        let Some(live) = &self.live else {
            return;
        };
        let status = live.job.status();
        let building = live.job.building();
        let (icon, name, look) = match status.state {
            State::Paused => (Icon::Play, "Resume", Look::Primary),
            _ => (Icon::Pause, "Pause", Look::Outlined),
        };
        let can = matches!(status.state, State::Running | State::Paused);
        let button = ui
            .add_enabled_ui(can, |ui| {
                icons::steady_button(ui, icon, name, &["Pause", "Resume"], look)
            })
            .inner
            .on_hover_text(format!("{name} (F6)"));
        // The second click of a double click on Play is no pause.
        if button.clicked() && !button.double_clicked() {
            self.pause_or_resume();
        }
        if icons::button(ui, Icon::Stop, Some("Stop"), "Stop", Look::Outlined, false)
            .on_hover_text("Stop the live run (Esc)")
            .clicked()
        {
            self.stop();
            return;
        }
        if status.state == State::Starting {
            starting_ui(ui, building.as_ref());
            return;
        }
        // Whole, or in short where there is no room for more.
        let said = live_text(status);
        let [short, shortest] = live_short(status);
        if let Some(shown) = super::drawer::fitting(ui, &[&said, &short, &shortest]) {
            let label = egui::Label::new(RichText::new(shown).color(colors.told));
            ui.add(label.extend()).on_hover_text(&said);
        }
    }
}

/// What can be done on the sheet while a run goes on with `controls`: in short for the status
/// row, and in full.
pub(super) fn live_hint(controls: &[ControlState]) -> (String, String) {
    let any = |kind| controls.iter().any(|c| c.on_sheet && c.control == kind);
    let knobs = any(Control::Knob);
    let (switches, buttons) = (any(Control::Toggle), any(Control::Press));
    let mut short: Vec<&str> = Vec::new();
    let mut full: Vec<&str> = Vec::new();
    let clocks = any(Control::Date) || any(Control::Time);
    let clicked = match (knobs, switches, clocks) {
        (true, true, true) => "Click knobs, switches and dates",
        (true, true, false) => "Click knobs and switches",
        (true, false, true) => "Click knobs and dates",
        (true, false, false) => "Click knobs",
        (false, true, true) => "Click switches and dates",
        (false, true, false) => "Click switches",
        (false, false, true) => "Click dates and times",
        (false, false, false) => "",
    };
    if !clicked.is_empty() {
        short.push(clicked);
    }
    if knobs {
        full.push("Click a knob for its slider, or turn the wheel over it");
    }
    if switches {
        full.push("Click a switch to flip it");
    }
    if clocks {
        full.push("Click a date or a time to type another");
    }
    if any(Control::Stick) {
        short.push(if short.is_empty() {
            "Drag sticks"
        } else {
            "drag sticks"
        });
        full.push(
            "Drag a stick to push it: it springs back when it is let go, and stays with Shift held",
        );
    }
    if buttons {
        short.push(if short.is_empty() {
            "Hold buttons"
        } else {
            "hold buttons"
        });
        full.push("Hold the mouse button on a push button to press it");
    }
    let plots = "Alt+click plots";
    let short = if short.is_empty() {
        "Alt+click a wire or a pin to plot it".into()
    } else {
        format!("{}; {plots}", short.join(", "))
    };
    full.push("Alt+click a wire or the end of a pin to plot it");
    full.push("The circuit can be changed again after Stop (Esc)");
    (short, full.join(". "))
}

/// What the toolbar shows while a run starts, laid out right to left: how far the build
/// under way is, on a bar; before that is known, and while nothing is built, a turning
/// circle.
fn starting_ui(ui: &mut egui::Ui, building: Option<&Step>) {
    let said = building.map_or_else(|| STARTING_SHORT.into(), crate::run::building);
    let percent = building.and_then(Step::percent);
    let hint = match (building, percent) {
        (Some(step), Some(_)) => format!(
            "{} is compiled before the run: how far it is, estimated",
            step.name
        ),
        (Some(step), None) => format!("{} is compiled before the run", step.name),
        (None, _) => "The circuit is read before the run".into(),
    };
    let short = percent.map_or_else(String::new, |p| format!("{p} %"));
    if let Some(fraction) = building.and_then(|b| b.fraction) {
        // The bar's text has its margins inside it.
        let width = |ui: &egui::Ui| ui.available_width().min(BUILD_BAR);
        let shown = ui
            .scope(|ui| {
                ui.set_max_width(width(ui) - 2.0 * ui.spacing().item_spacing.x);
                super::drawer::fitting(ui, &[&said, &short])
            })
            .inner;
        if let Some(shown) = shown {
            let bar = egui::ProgressBar::new(fraction as f32)
                .text(shown)
                .desired_width(width(ui));
            ui.add(bar).on_hover_text(hint);
        }
        return;
    }
    let circle = ui.spacing().interact_size.y * 0.7;
    let room = ui.available_width() - circle - ui.spacing().item_spacing.x;
    if room < 0.0 {
        return;
    }
    let shown = ui
        .scope(|ui| {
            ui.set_max_width(room);
            super::drawer::fitting(ui, &[&said])
        })
        .inner;
    if let Some(shown) = shown {
        let label = egui::Label::new(RichText::new(shown).color(theme::of(ui.ctx()).told));
        ui.add(label.extend()).on_hover_text(&hint);
    }
    turning(ui, circle).on_hover_text(&hint);
}

/// A circle that turns once a second. It turns with the redraws that a live run asks for
/// ([`SimfApp::poll_live`]) and asks for none itself: egui's own asks for as many as the
/// computer can give, while the compiler needs it.
fn turning(ui: &mut egui::Ui, size: f32) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::Vec2::splat(size), egui::Sense::hover());
    response.widget_info(|| egui::WidgetInfo::new(egui::accesskit::Role::ProgressIndicator));
    let turn = std::f32::consts::TAU;
    let begin = ui.input(|i| i.time).fract() as f32 * turn;
    let points: Vec<_> = (0..=24)
        .map(|k| {
            let angle = begin + 0.7 * turn * k as f32 / 24.0;
            rect.center() + (0.5 * size - 2.0) * egui::Vec2::angled(angle)
        })
        .collect();
    let stroke = egui::Stroke::new(2.0, theme::of(ui.ctx()).told);
    ui.painter().add(egui::Shape::line(points, stroke));
    response
}

/// What the toolbar says of a live run: "live: 1.23 s, 0.31× real time".
pub(super) fn live_text(status: Status) -> String {
    let time = engineering(status.time, "s");
    match status.state {
        State::Starting => STARTING_SHORT.into(),
        State::Paused => format!("live: paused at {time}"),
        State::Ended => format!("live: ended at {time}"),
        State::Running => match status.speed {
            Some(speed) => format!("live: {time}, {speed:.2}× real time"),
            None => format!("live: {time}"),
        },
    }
}

/// The same for a narrow window, the longer first.
fn live_short(status: Status) -> [String; 2] {
    let time = engineering(status.time, "s");
    match status.state {
        State::Running => [format!("live: {time}"), time],
        State::Starting => [STARTING_SHORT.into(), STARTING_SHORT.into()],
        State::Paused => [format!("paused at {time}"), "paused".into()],
        State::Ended => [format!("ended at {time}"), "ended".into()],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The window drives a live run whose table is thinned at every few points: when the
    /// run is over, all it computed is in the viewer.
    #[test]
    fn a_run_that_ends_during_a_thinning_loses_no_point() {
        let text = "ends\nV1 a 0 SIN(0 1 1k)\nR1 a b 1k\nC1 b 0 1u\n.tran 0 1m\n";
        for round in 0..5 {
            let dir = std::env::temp_dir().join(format!("simf-ends-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let path = dir.join("ends.cir");
            std::fs::write(&path, text).unwrap();
            let mut app = SimfApp::new(simf_schematic::Document::default(), Vec::new());
            app.open(&path);
            let clock = Arc::new(crate::run::ManualClock::new());
            app.set_live_clock(clock.clone());
            app.play();
            let start = std::time::Instant::now();
            while app.waves().is_none() {
                assert!(
                    start.elapsed() < Duration::from_secs(30),
                    "{:?}",
                    app.status()
                );
                app.take_live();
            }
            app.waves_mut().unwrap().set_budget(64);
            for _ in 0..20 {
                clock.advance(2e-3);
                std::thread::sleep(Duration::from_millis(2));
                app.take_live();
            }
            let live = app.live.as_ref().unwrap();
            live.job.stop();
            while !live.job.is_done() {
                assert!(start.elapsed() < Duration::from_secs(30), "never stops");
                std::thread::yield_now();
            }
            let time = live.job.status().time;
            app.wait_for_live();
            assert!(!app.is_live());
            let viewer = app.waves().unwrap();
            assert!(!viewer.is_busy(), "round {round}");
            for table in viewer.plot().runs[0].tables() {
                assert_eq!(table.x().last(), Some(&time), "round {round}");
                assert!(table.len() <= 64);
            }
        }
    }

    #[test]
    fn in_short_a_run_is_said_to_be_live_only_while_it_goes_on() {
        let short = |state| {
            live_short(Status {
                state,
                time: 1.2,
                speed: None,
            })
        };
        assert_eq!(short(State::Running), ["live: 1.2 s", "1.2 s"]);
        assert_eq!(short(State::Paused), ["paused at 1.2 s", "paused"]);
        assert_eq!(short(State::Ended), ["ended at 1.2 s", "ended"]);
    }

    #[test]
    fn the_hint_names_what_the_circuit_has() {
        let control = |control, on_sheet| ControlState {
            part: ItemId(1),
            control,
            name: "x".into(),
            value: 0.0,
            min: 0.0,
            max: 1.0,
            on_sheet,
        };
        let short = |kinds: &[Control]| {
            let controls: Vec<_> = kinds.iter().map(|&k| control(k, true)).collect();
            live_hint(&controls).0
        };
        let (knob, press, toggle) = (Control::Knob, Control::Press, Control::Toggle);
        assert_eq!(short(&[]), "Alt+click a wire or a pin to plot it");
        assert_eq!(short(&[press]), "Hold buttons; Alt+click plots");
        assert_eq!(
            short(&[toggle, press]),
            "Click switches, hold buttons; Alt+click plots"
        );
        assert_eq!(
            short(&[press, toggle, knob]),
            "Click knobs and switches, hold buttons; Alt+click plots"
        );
        assert_eq!(
            short(&[Control::Date, Control::Time]),
            "Click dates and times; Alt+click plots"
        );
        assert_eq!(
            short(&[Control::Stick, press]),
            "Drag sticks, hold buttons; Alt+click plots"
        );
        // An instrument's knobs are on its panel.
        let (short, full) = live_hint(&[control(knob, false)]);
        assert_eq!(short, "Alt+click a wire or a pin to plot it");
        assert!(!full.contains("knob") && full.contains("after Stop"));
    }

    #[test]
    fn the_toolbar_says_how_the_run_goes() {
        let status = |state, time, speed| Status { state, time, speed };
        assert_eq!(
            live_text(status(State::Running, 1.234, Some(0.314))),
            "live: 1.234 s, 0.31× real time"
        );
        assert_eq!(live_text(status(State::Running, 0.0, None)), "live: 0 s");
        assert_eq!(
            live_text(status(State::Paused, 2e-3, None)),
            "live: paused at 2 ms"
        );
    }
}
