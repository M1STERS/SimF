//! Live runs from the window: starting one from the schematic (or a netlist as text),
//! the parts worked on the canvas, the points streamed into the viewer, the glowing
//! parts, and how the run ended.

use std::sync::Arc;
use std::time::Duration;

use eframe::egui::{self, RichText};
use simf_components::Control;
use simf_core::{Dataset, Event};
use simf_netlist::parse_value;
use simf_schematic::{ItemId, PartKind, Schematic};

use super::{Ran, SimfApp};
use crate::canvas::{ControlState, Gesture, GlowState, LiveAction};
use crate::run::live::{Clock, End, LiveJob, State, Status, WallClock};
use crate::run::{Glow, add_usb_lines};
use crate::runner::{Origin, RunProblem, crash_problem, parse_problem, run_problem};
use crate::waves::scale::engineering;
use crate::waves::{Viewer, Waves};

/// The events a live run keeps, the newest.
const LIVE_EVENTS: usize = 100_000;

/// The status line while a live run starts (reads its netlist, builds its firmware).
const STARTING: &str = "Starting the live run…";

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
    /// The netlist it runs, as the netlist pane shows it while it runs (with the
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
fn value_of(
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
                format!("{}.{}", part.name, p.name),
                ControlState {
                    part: part.id,
                    control,
                    name: p.name.clone(),
                    value,
                    min,
                    max,
                },
            ));
        }
        if let Some(glow) = &def.glow {
            let full = match def.parameter(&glow.full) {
                Some(p) => value_of(
                    &part.parameters,
                    &p.name,
                    p.default.as_ref().map(|d| d.text.as_str()),
                ),
                None => parse_value(&glow.full),
            };
            glows.push(LiveGlow {
                part: part.id,
                name: part.name.clone(),
                signal: format!("I({}:{})", part.name, glow.pin),
                full: full.unwrap_or(f64::INFINITY),
                color: glow.color,
                glow: Glow::new(),
            });
        }
    }
    (controls, glows)
}

/// The values of signal `name` (in any case) in `points`, with their times.
fn series<'a>(points: &'a Dataset, name: &str) -> Option<(&'a [f64], &'a [f64])> {
    let t = &points.axis.as_ref()?.values;
    let s = points
        .signals
        .iter()
        .find(|s| s.name.eq_ignore_ascii_case(name))?;
    Some((t, &s.values))
}

impl SimfApp {
    /// Starts what is open live (on its own thread): open-ended, paced to real time
    /// (see [`MAX_LEAD`](crate::run::live::MAX_LEAD)); its parts are worked on the canvas while
    /// it runs. Not while another run goes on.
    pub fn run_live(&mut self) {
        if self.running.is_some() || self.live.is_some() || self.waves_only {
            return;
        }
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
            self.serial.begin(Vec::new());
            self.live = Some(Box::new(LiveRun {
                job: LiveJob::start(request, clock),
                ran: None,
                revision,
                source,
                controls: Vec::new(),
                glows: Vec::new(),
                gesture: Gesture::default(),
                started: false,
                initial: false,
                worked: Vec::new(),
                events: Vec::new(),
                text,
            }));
            self.status = Some(STARTING.into());
            return;
        }
        let (controls, glows) = parts(self.document.schematic(), &self.catalog);
        let live: Vec<String> = controls
            .iter()
            .map(|(request, _)| request.clone())
            .collect();
        let Some((mut request, mut ran)) = self.schematic_request() else {
            return;
        };
        request.options.live = live;
        // Each board's USB-serial line, for the terminal: in this run only.
        let usb = add_usb_lines(
            self.document.schematic(),
            &self.catalog,
            &mut ran.generated,
            self.serial.baud,
        );
        request.text = ran.generated.text.clone();
        let text = request.text.clone();
        self.serial.begin(usb);
        self.live = Some(Box::new(LiveRun {
            job: LiveJob::start(request, clock),
            ran: Some(ran),
            revision,
            source: self.document.fallback_title(),
            controls,
            glows,
            gesture: Gesture::default(),
            started: false,
            initial: false,
            worked: Vec::new(),
            events: Vec::new(),
            text,
        }));
        self.status = Some(STARTING.into());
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

    /// Works the live run's part named `name` as a click or drag would: sets its live
    /// parameter `parameter` to `value` (for scripts and tests).
    pub fn set_live_value(
        &mut self,
        name: &str,
        parameter: &str,
        value: f64,
    ) -> Result<(), String> {
        let live = self.live.as_ref().ok_or("no live run")?;
        let request = format!("{name}.{parameter}");
        let index = live
            .controls
            .iter()
            .position(|(r, _)| r.eq_ignore_ascii_case(&request))
            .ok_or_else(|| format!("`{request}` is not worked in this run"))?;
        self.set_control(index, value);
        Ok(())
    }

    /// What the pointer did to the live run's parts.
    pub(super) fn live_actions(&mut self, actions: Vec<LiveAction>) {
        for action in actions {
            match action {
                LiveAction::Set { index, value } => self.set_control(index, value),
                LiveAction::Probe(at) => self.probe_at(at),
                LiveAction::Select(Some(id)) => self.document.select([id]),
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
        }
    }

    /// What the window does each frame, without the window: takes what the live run
    /// gave.
    pub fn take_live(&mut self) {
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
            // Unless a notice has taken its place, the status line no longer says the
            // run is starting.
            if self.status.as_deref() == Some(STARTING) {
                self.status = Some(STARTED.into());
            }
        }
        let output = live.job.take();
        if let Some(points) = output.points {
            for g in &mut live.glows {
                if let Some((t, i)) = series(&points, &g.signal) {
                    for (&t, &i) in t.iter().zip(i) {
                        g.glow.push(t, i);
                    }
                }
            }
            if live.started
                && let Some(viewer) = &mut self.waves
            {
                if let Err(e) = viewer.push(&points) {
                    self.status = Some(format!("The viewer cannot take the points: {e}"));
                }
            } else {
                // The first points, or the viewer was closed: it shows the run again,
                // from here on.
                if !live.started {
                    // The viewer is the live run's from now on: the last run's results
                    // are gone from it, and Save results does not save them under its
                    // points.
                    self.results = None;
                }
                let waves = Waves::live(&points, &live.source);
                match &mut self.waves {
                    Some(viewer) => viewer.replace_waves(waves),
                    None => self.waves = Some(Viewer::new(waves)),
                }
                if let Some(viewer) = &mut self.waves {
                    viewer.follow(live.job.time_scale().unwrap_or(1.0));
                }
                self.waves_from_run = true;
                live.started = true;
            }
        }
        self.serial.terminal.feed(&output.events);
        live.events.extend(output.events);
        // The newest only: a sketch that prints logs hundreds of events a second.
        if live.events.len() > LIVE_EVENTS {
            live.events.drain(..live.events.len() - LIVE_EVENTS);
        }
        if let Some(notice) = output.notices.last() {
            self.status = Some(notice.clone());
        }
        if let Some(end) = live.job.take_end() {
            let live = self.live.take().expect("checked");
            self.finish_live(end, *live, status);
        }
    }

    fn finish_live(&mut self, end: End, live: LiveRun, status: Status) {
        let LiveRun { ran, revision, .. } = live;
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
        // The problem is listed in the netlist tab.
        self.serial.shown = false;
        if let (Some(text), Some(line)) = (&mut self.text, problem.line) {
            text.mark_line(line);
        }
        self.problems = crate::runner::listed(problem);
        self.status = Some(format!("Error: {}", self.problems[0].message));
        self.problems_revision = Some(revision);
    }

    /// The live run's buttons and speed, in the toolbar.
    pub(super) fn live_controls_ui(&mut self, ui: &mut egui::Ui) {
        let Some(live) = &self.live else {
            if ui
                .button("Live")
                .on_hover_text(
                    "Run live: paced to real time, its parts worked by the pointer (Shift+F5)",
                )
                .clicked()
            {
                self.run_live();
            }
            return;
        };
        let status = live.job.status();
        let pause = match status.state {
            State::Paused => "Resume",
            _ => "Pause",
        };
        if ui
            .add_enabled(
                matches!(status.state, State::Running | State::Paused),
                egui::Button::new(pause),
            )
            .on_hover_text("F6")
            .clicked()
        {
            self.pause_or_resume();
        }
        if ui.button("Stop").on_hover_text("Esc").clicked() {
            self.stop();
            return;
        }
        ui.label(RichText::new(live_text(status)).strong());
    }
}

/// What the toolbar says of a live run: "live: 1.23 s, 0.31× real time".
pub(super) fn live_text(status: Status) -> String {
    let time = engineering(status.time, "s");
    match status.state {
        State::Starting => "live: starting (reading the netlist, building firmware)".into(),
        State::Paused => format!("live: paused at {time}"),
        State::Ended => format!("live: ended at {time}"),
        State::Running => match status.speed {
            Some(speed) => format!("live: {time}, {speed:.2}× real time"),
            None => format!("live: {time}"),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
