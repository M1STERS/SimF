//! Oscilloscopes on the sheet: what each channel reads, the scope's settings as it
//! reads them from its part, and the screen it shows after a run or during a live one.
//!
//! A scope is a component whose `[instrument]` is an oscilloscope: each channel reads
//! its pin's net against ground and puts nothing in the circuit. Its knobs are the
//! part's settings ([`Settings`]), saved with the schematic but never in its netlist.
//! What is not saved (RUN/STOP, a held sweep, Single's arming) is its [`ScopeUi`].
//!
//! Each frame, [`SimfApp::update_scopes`] works out every scope's screen once, for its
//! face on the sheet and its front panel: after a transient from the run's points up to
//! cursor 1 (or the end), during a live run from the points the scope keeps
//! ([`LiveBuffer`]). After a run it is worked out again only when what it shows from
//! changes.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};

use simf_components::{InstrumentKind, SymbolPoint};
use simf_core::AnalysisKind;
use simf_schematic::{Catalog, Connectivity, ItemId, Part, PartKind, Schematic};

use super::meters::pin_net;
use super::values::Points;
use super::{SimfApp, operating_point};
use crate::run::scope::{
    LiveBuffer, Screen, ScreenState, Settings, Shown, Sweep, TriggerMode, autoset_channel,
    autoset_time, couple, draw, find_sweep, letter, measure,
};

/// What a channel whose pin has no wire says.
pub const NOT_CONNECTED: &str = "not connected";

/// What a scope shows after a run that is not in time.
pub const NOT_IN_TIME: &str = "The oscilloscope shows a run in time: Play, or Simulate › Run for…";

/// How much of the newest signal AUTOSET looks at, at most, in seconds: enough for two
/// periods of 10 Hz. A live scope keeps at least this much.
pub const AUTOSET_WINDOW: f64 = 0.2;

/// The columns a scope's small screen on the sheet thins its traces to.
pub const FACE_COLUMNS: usize = 200;

/// A scope's `[instrument]`: the pins of its channels, A first, and where its screen is
/// on its symbol.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct ScopeDef {
    pub(super) channels: Vec<String>,
    pub(super) display: [SymbolPoint; 2],
}

/// The scope's instrument, if `part` is an oscilloscope.
pub(super) fn scope_of(part: &Part, catalog: &Catalog) -> Option<ScopeDef> {
    let PartKind::Component(name) = &part.kind else {
        return None;
    };
    let instrument = catalog.component(name).ok()?.instrument.clone()?;
    match instrument.kind {
        InstrumentKind::Oscilloscope { channels } => Some(ScopeDef {
            channels,
            display: instrument.display,
        }),
        _ => None,
    }
}

/// What a channel reads: `Ok(None)` ground, `Ok(Some(net))` a net, or why nothing.
pub(super) type Probe = Result<Option<String>, String>;

/// What each channel of scope `part` reads in a schematic whose nets are
/// `connectivity` (`None`: its netlist cannot be written).
pub(super) fn channel_probes(
    part: &Part,
    def: &ScopeDef,
    catalog: &Catalog,
    connectivity: Option<&Connectivity>,
) -> Vec<Probe> {
    let n = def.channels.len();
    let Some(connectivity) = connectivity else {
        return vec![Err("the schematic has mistakes: fix them first".into()); n];
    };
    let pins = match catalog.pins(part) {
        Ok(pins) => pins,
        Err(e) => return vec![Err(e); n],
    };
    def.channels
        .iter()
        .map(|pin| match pin_net(part, &pins, connectivity, pin) {
            Ok(Some(net)) => Ok(net),
            Ok(None) => Err(NOT_CONNECTED.into()),
            Err(e) => Err(e),
        })
        .collect()
}

/// What a channel reads, in words: `V(n1)`, `ground (0 V)`, `not connected`.
pub(super) fn probe_words(probe: &Probe) -> String {
    match probe {
        Ok(Some(net)) => format!("V({net})"),
        Ok(None) => "ground (0 V)".into(),
        Err(why) => why.clone(),
    }
}

/// The settings of scope `part` as it works with them, and what in them could not be
/// read (each such setting keeps its default).
///
/// What the part's settings leave out is chosen for the wires: a channel never switched
/// is on when its pin has a wire (A alone when none has), and the channel selected and
/// the trigger's source, never chosen, are the first channel that is on.
pub(super) fn settings_of(
    part: &Part,
    def: &ScopeDef,
    probes: &[Probe],
) -> (Settings, Vec<String>) {
    let (mut s, problems) = Settings::from_map(&part.settings, def.channels.len());
    let set = |key: String| part.settings.contains_key(&key);
    let wired: Vec<bool> = probes.iter().map(Result::is_ok).collect();
    let any = wired.iter().any(|&w| w);
    for (k, channel) in s.channels.iter_mut().enumerate() {
        if !set(format!("{}.on", letter(k).to_ascii_lowercase())) {
            channel.on = if any {
                wired.get(k).copied().unwrap_or(false)
            } else {
                k == 0
            };
        }
    }
    let first_on = s.channels.iter().position(|c| c.on);
    if let Some(first) = first_on {
        if !set("selected".into()) && !s.channels[s.selected].on {
            s.selected = first;
        }
        if !set("trigger.source".into()) && !s.channels[s.source].on {
            s.source = first;
        }
    }
    (s, problems)
}

/// The values of `net` (`None`: ground) at every point of `dataset`; `Err` names the
/// signal it lacks.
fn net_values<'a>(
    dataset: &'a impl Points,
    net: &Option<String>,
) -> Result<Cow<'a, [f64]>, String> {
    match net {
        None => Ok(Cow::Owned(vec![0.0; dataset.count()])),
        Some(net) => {
            let name = format!("V({net})");
            dataset.values_of(&name).ok_or(name)
        }
    }
}

/// A channel's net (`None`: ground) and its values in a run.
type NetValues<'a> = (Option<String>, Cow<'a, [f64]>);

/// Why a run lacks a channel's signal.
fn missing(name: &str) -> String {
    format!("{name} is not in the circuit: only instruments touch that wire")
}

/// A scope during a live run: what its channels read when it started, and the points
/// it keeps.
#[derive(Debug)]
pub(super) struct LiveScope {
    pub(super) part: ItemId,
    pub(super) probes: Vec<Probe>,
    buffer: LiveBuffer,
    /// A signal the run does not record, once its points show it.
    missing: Option<String>,
}

impl LiveScope {
    /// The signals it reads.
    pub(super) fn signals(&self) -> Vec<String> {
        let nets = self.probes.iter().flatten().flatten();
        nets.map(|net| format!("V({net})")).collect()
    }

    /// Takes a live run's new points.
    pub(super) fn push(&mut self, points: &impl Points) {
        let Some(times) = points.times() else {
            return;
        };
        let mut lists: Vec<Option<Cow<'_, [f64]>>> = Vec::with_capacity(self.probes.len());
        for probe in &self.probes {
            lists.push(match probe {
                Ok(net) => match net_values(points, net) {
                    Ok(values) => Some(values),
                    Err(name) => {
                        self.missing = Some(name);
                        None
                    }
                },
                Err(_) => None,
            });
        }
        let mut row = vec![0.0; lists.len()];
        for (i, &t) in times.iter().enumerate() {
            for (x, list) in row.iter_mut().zip(&lists) {
                *x = list.as_ref().and_then(|l| l.get(i).copied()).unwrap_or(0.0);
            }
            self.buffer.push(t, &row);
        }
    }
}

/// The scopes of `schematic`, ready for a live run whose nets are `connectivity`.
pub(super) fn live_scopes(
    schematic: &Schematic,
    catalog: &Catalog,
    connectivity: &Connectivity,
) -> Vec<LiveScope> {
    schematic
        .parts
        .iter()
        .filter_map(|part| {
            let def = scope_of(part, catalog)?;
            let probes = channel_probes(part, &def, catalog, Some(connectivity));
            let wired: Vec<bool> = probes.iter().map(Result::is_ok).collect();
            Some(LiveScope {
                part: part.id,
                probes,
                buffer: LiveBuffer::new(&wired),
                missing: None,
            })
        })
        .collect()
}

/// A sweep the screen holds: its points, kept, and where it was.
#[derive(Debug, Clone)]
pub(super) struct Held {
    shown: Shown<'static>,
    sweep: Sweep,
}

impl Held {
    /// Where the sweep is with `settings` now: around the same trigger (or the same
    /// middle, untriggered), with the screen's width as it is now.
    fn sweep(&self, settings: &Settings) -> Sweep {
        match self.sweep.trigger {
            Some(t) => Sweep::triggered(t, settings),
            None => {
                let centre = 0.5 * (self.sweep.start + self.sweep.end);
                let half = 0.5 * settings.span();
                Sweep {
                    start: centre - half,
                    end: centre + half,
                    trigger: None,
                }
            }
        }
    }

    fn draw(&self, settings: &Settings, state: ScreenState) -> Screen {
        draw(&self.shown, settings, Some(self.sweep(settings)), state)
    }
}

/// What a button of the front panel asks for that needs the scope's points.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ScopeRequest {
    /// RUN/STOP pressed while running: hold the screen as it is.
    Stop,
    /// SINGLE: wait for one trigger from now.
    Single,
    /// AUTOSET.
    Autoset,
    /// LEVEL's push: the level to the middle of the source.
    Level,
    /// FORCE: one sweep now, without a trigger.
    Force,
    /// RUN/STOP pressed while stopped: Single waits for a trigger from now on.
    Rearm,
}

/// A scope's state that is not saved: RUN/STOP, what it holds, its last screen.
#[derive(Debug, Default)]
pub(super) struct ScopeUi {
    /// Stopped by RUN/STOP (the simulation goes on).
    pub(super) stopped: bool,
    /// The sweep shown while stopped, or by Normal while it waits for the next trigger.
    held: Option<Held>,
    /// Single's sweep, once taken: shown until it is armed again.
    single: Option<Held>,
    /// Where Single waits from (a live run's time when it was armed).
    armed: Option<f64>,
    /// What the panel asked for this frame.
    pub(super) requests: Vec<ScopeRequest>,
    /// What the screen shows now.
    pub(super) screen: Screen,
    /// What the screen was worked out from, after a run: it is kept while that stays.
    batch: Option<BatchKey>,
    /// The results it last showed, to start afresh on new ones.
    generation: Option<u64>,
    /// The menu its soft keys show.
    pub(super) menu: Menu,
    /// The Measure menu's choice: the kind (in [`MeasureKind::ALL`]) and channel that
    /// Add adds.
    pub(super) pick: (usize, usize),
    /// Whether its panel is in a window of its own.
    pub(super) popped: bool,
    /// The cursor being dragged on its screen.
    pub(super) dragging: Option<usize>,
}

/// The menu the soft keys beside the screen show.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Menu {
    /// None: the keys are blank.
    #[default]
    None,
    /// A channel's: coupling and invert.
    Channel(usize),
    /// The trigger's: source, slope and mode.
    Trigger,
    /// Measure: source, kind, add, clear.
    Measure,
    /// Cursor: mode and source.
    Cursor,
}

/// What a screen after a run is worked out from.
#[derive(Debug, Clone, PartialEq)]
struct BatchKey {
    generation: u64,
    settings: Settings,
    end: f64,
    probes: Vec<Probe>,
    stopped: bool,
}

impl ScopeUi {
    /// Starts afresh for a new run: nothing held, Single armed again. RUN/STOP stays as
    /// it is, as a bench scope's does.
    fn restart(&mut self) {
        self.held = None;
        self.single = None;
        self.armed = None;
        self.batch = None;
    }
}

/// The screen of `shown` (points up to `end`, from `start`), with `ui`'s state; the
/// panel's requests are carried out first. `live`: Normal holds its last sweep while
/// it waits (after a run, the points are all there: it waits with an empty screen).
fn sweep_screen(
    ui: &mut ScopeUi,
    shown: &Shown,
    settings: &mut Settings,
    start: f64,
    end: f64,
    live: bool,
) -> Screen {
    for request in std::mem::take(&mut ui.requests) {
        match request {
            ScopeRequest::Stop => {
                let sweep = ui
                    .screen
                    .sweep
                    .filter(|_| ui.screen.dark.is_none())
                    .map(|s| Held {
                        shown: shown.keep(s.start, s.end),
                        sweep: s,
                    });
                // What the screen showed stays: Single's sweep, or the one held (Normal
                // waiting: its points may be gone from a live run's buffer by now), or
                // the one on the screen.
                ui.held = ui.single.clone().or(ui.held.take()).or(sweep);
                ui.stopped = true;
            }
            ScopeRequest::Single => {
                ui.single = None;
                ui.held = None;
                ui.stopped = false;
                ui.armed = Some(if live { end } else { start });
                settings.mode = TriggerMode::Single;
            }
            ScopeRequest::Force => {
                let sweep = Sweep::untriggered(end, settings);
                let held = Held {
                    shown: shown.keep(sweep.start, sweep.end),
                    sweep,
                };
                if settings.mode == TriggerMode::Single {
                    ui.single = Some(held);
                } else {
                    ui.held = Some(held);
                }
            }
            ScopeRequest::Rearm => ui.armed = Some(if live { end } else { start }),
            ScopeRequest::Autoset => autoset(shown, settings, end),
            ScopeRequest::Level => {
                if let Some(middle) = middle(shown, settings, ui.screen.sweep, end) {
                    settings.level = middle;
                }
            }
        }
    }
    if ui.stopped {
        return match &ui.held {
            Some(held) => held.draw(settings, ScreenState::Stop),
            None => draw(shown, settings, None, ScreenState::Stop),
        };
    }
    if settings.mode != TriggerMode::Single {
        ui.single = None;
    }
    if let Some(single) = &ui.single {
        return single.draw(settings, ScreenState::Stop);
    }
    let armed = ui.armed.unwrap_or(start);
    let source = shown
        .channels
        .get(settings.source)
        .and_then(|c| c.as_deref())
        .unwrap_or(&[]);
    let times = if source.is_empty() {
        &[][..]
    } else {
        &shown.times[..]
    };
    match find_sweep(times, source, settings, end, armed) {
        Some(sweep) => match settings.mode {
            TriggerMode::Single => {
                let held = Held {
                    shown: shown.keep(sweep.start, sweep.end),
                    sweep,
                };
                let screen = held.draw(settings, ScreenState::Stop);
                ui.single = Some(held);
                screen
            }
            TriggerMode::Normal if live => {
                // Kept for when it waits: copied once a trigger, not every frame.
                if ui.held.as_ref().map(|h| h.sweep) != Some(sweep) {
                    ui.held = Some(Held {
                        shown: shown.keep(sweep.start, sweep.end),
                        sweep,
                    });
                }
                draw(shown, settings, Some(sweep), ScreenState::Triggered)
            }
            _ => {
                let state = if sweep.trigger.is_some() {
                    ScreenState::Triggered
                } else {
                    ScreenState::Auto
                };
                ui.held = None;
                draw(shown, settings, Some(sweep), state)
            }
        },
        None => match &ui.held {
            Some(held) if settings.mode != TriggerMode::Single => {
                held.draw(settings, ScreenState::Wait)
            }
            // Single waits with an empty screen: a sweep Normal held is not its own.
            _ => draw(shown, settings, None, ScreenState::Wait),
        },
    }
}

/// How much of a live run a scope keeps, in seconds before the newest point: two
/// screens and the delay (a screen whose trigger is up to a screen back, moved by the
/// delay), and at least what AUTOSET reads.
fn live_keep(settings: &Settings) -> f64 {
    (2.0 * settings.span() + settings.delay.abs()).max(AUTOSET_WINDOW)
}

/// The middle of the trigger source's minimum and maximum over `sweep` (or over the
/// newest screen when there is none): where LEVEL's push puts the level.
fn middle(shown: &Shown, settings: &Settings, sweep: Option<Sweep>, end: f64) -> Option<f64> {
    let sweep = sweep.unwrap_or_else(|| Sweep::untriggered(end, settings));
    let source = shown.channels.get(settings.source)?.as_deref()?;
    let m = measure(&shown.times, source, sweep.start, sweep.end)?;
    Some(0.5 * (m.min + m.max))
}

/// AUTOSET from the newest [`AUTOSET_WINDOW`] of `shown`: each channel that is on and
/// has a signal fitted in 6 divisions and centred, the time per division for two and a
/// half periods of the source ([`autoset_time`]), the level at its middle, Auto, no
/// delay.
fn autoset(shown: &Shown, settings: &mut Settings, end: f64) {
    let from = end - AUTOSET_WINDOW;
    for (k, channel) in settings.channels.iter_mut().enumerate() {
        let Some(values) = shown.channels.get(k).and_then(|c| c.as_deref()) else {
            continue;
        };
        if !channel.on {
            continue;
        }
        if let Some(m) = measure(&shown.times, values, from, end)
            && let Some((scale, position)) = autoset_channel(m.min, m.max)
        {
            channel.scale = scale;
            channel.position = position;
        }
    }
    if let Some(source) = shown
        .channels
        .get(settings.source)
        .and_then(|c| c.as_deref())
        && let Some(m) = measure(&shown.times, source, from, end)
    {
        if let Some(time) = m.period.and_then(autoset_time) {
            settings.time = time;
        }
        settings.level = 0.5 * (m.min + m.max);
    }
    settings.delay = 0.0;
    settings.mode = TriggerMode::Auto;
}

/// The channels a screen needs: those that are on, the trigger's source, and those
/// measured.
fn needed(settings: &Settings) -> Vec<bool> {
    let mut need: Vec<bool> = settings.channels.iter().map(|c| c.on).collect();
    for k in std::iter::once(settings.source).chain(settings.measures.iter().map(|m| m.1)) {
        if let Some(n) = need.get_mut(k) {
            *n = true;
        }
    }
    need
}

impl SimfApp {
    /// Works out each scope's screen for this frame (and carries out what its panel
    /// asked for), and forgets the scopes no longer on the sheet.
    pub(super) fn update_scopes(&mut self) {
        let scopes: Vec<(Part, ScopeDef)> = self
            .document
            .schematic()
            .parts
            .iter()
            .filter_map(|p| scope_of(p, &self.catalog).map(|d| (p.clone(), d)))
            .collect();
        self.scopes
            .retain(|id, _| scopes.iter().any(|(p, _)| p.id == *id));
        for (part, def) in scopes {
            let probes = self.scope_probes(&part, &def);
            let (settings, _) = settings_of(&part, &def, &probes);
            let mut changed = settings.clone();
            let mut ui = self.scopes.remove(&part.id).unwrap_or_default();
            let screen = if self.live.is_some() {
                self.live_screen(&mut ui, part.id, &mut changed)
            } else {
                self.batch_screen(&mut ui, &probes, &mut changed)
            };
            ui.screen = screen;
            self.scopes.insert(part.id, ui);
            if changed != settings {
                self.document.set_settings(part.id, changed.to_map());
            }
        }
    }

    /// What each channel of scope `part` reads: in a live run, what it read when the
    /// run started; else in the schematic as it is.
    pub(super) fn scope_probes(&self, part: &Part, def: &ScopeDef) -> Vec<Probe> {
        if let Some(live) = &self.live {
            return match live.scopes.iter().find(|s| s.part == part.id) {
                Some(scope) => scope.probes.clone(),
                None => vec![
                    Err("it was not on the sheet when the live run started".into());
                    def.channels.len()
                ],
            };
        }
        channel_probes(part, def, &self.catalog, self.scope_connectivity())
    }

    /// The nets of the schematic as it is, if its netlist can be written.
    fn scope_connectivity(&self) -> Option<&Connectivity> {
        match self.netlist.as_ref().map(|n| &n.result) {
            Some(Ok(generated)) => Some(&generated.connectivity),
            _ => None,
        }
    }

    /// The screen of scope `id` during the live run.
    fn live_screen(&mut self, ui: &mut ScopeUi, id: ItemId, settings: &mut Settings) -> Screen {
        let live = self.live.as_mut().expect("a live run");
        let generation = live.generation;
        let Some(scope) = live.scopes.iter_mut().find(|s| s.part == id) else {
            return Screen::dark("It was not on the sheet when the live run started");
        };
        if ui.generation != Some(generation) {
            ui.restart();
            ui.generation = Some(generation);
        }
        let keep = live_keep(settings);
        scope.buffer.trim(keep);
        let shown = scope.buffer.shown(settings);
        let (Some(&start), Some(end)) = (shown.times.first(), shown.newest()) else {
            ui.requests.clear();
            let mut screen = draw(&shown, settings, None, ScreenState::Run);
            screen.state = Some(if ui.stopped {
                ScreenState::Stop
            } else {
                ScreenState::Run
            });
            return screen;
        };
        let mut screen = sweep_screen(ui, &shown, settings, start, end, true);
        if let Some(name) = &scope.missing {
            screen.note = Some(missing(name));
        } else if scope.buffer.capped() {
            screen.note = Some(format!(
                "Only about the newest {} million points fit in its memory: a shorter time per division shows all of them",
                crate::run::scope::LIVE_POINTS / 1_000_000
            ));
        }
        screen
    }

    /// The screen of a scope after a run: of the transient up to cursor 1 (or its end),
    /// or dark, saying why.
    fn batch_screen(
        &mut self,
        ui: &mut ScopeUi,
        probes: &[Probe],
        settings: &mut Settings,
    ) -> Screen {
        let Some(results) = &self.results else {
            ui.requests.clear();
            return Screen::dark("Press Play (F5) to see the circuit's signals");
        };
        if !self.results_current() {
            ui.requests.clear();
            return Screen::dark("The circuit changed since the last run: run it again");
        }
        let generation = results.generation;
        if ui.generation != Some(generation) {
            ui.restart();
            ui.generation = Some(generation);
        }
        if operating_point(&results.simulation).is_some() {
            ui.requests.clear();
            return Screen::dark(NOT_IN_TIME);
        }
        let Some(dataset) = results
            .simulation
            .runs
            .first()
            .and_then(|r| r.datasets.first())
        else {
            ui.requests.clear();
            return Screen::dark("The last run has no results");
        };
        if dataset.analysis != AnalysisKind::Transient {
            ui.requests.clear();
            return Screen::dark(NOT_IN_TIME);
        }
        if !self.waves_from_run {
            ui.requests.clear();
            return Screen::dark("The viewer shows a waveform file: run again to see it here");
        }
        let Some(times) = dataset.axis.as_ref().map(|a| a.values.as_slice()) else {
            ui.requests.clear();
            return Screen::dark("The last run has no axis");
        };
        let (Some(&start), Some(&last)) = (times.first(), times.last()) else {
            ui.requests.clear();
            return Screen::dark("The last run has no points");
        };
        let end = self
            .waves
            .as_ref()
            .and_then(|v| v.cursor_x(0))
            .unwrap_or(last)
            .clamp(start, last);
        let key = BatchKey {
            generation,
            settings: settings.clone(),
            end,
            probes: probes.to_vec(),
            stopped: ui.stopped,
        };
        if ui.requests.is_empty() && ui.batch.as_ref() == Some(&key) {
            return ui.screen.clone();
        }
        // The channels' values, through AC coupling where it is on (kept per net until
        // the results change).
        if self.scope_ac.0 != generation {
            self.scope_ac = (generation, HashMap::new());
        }
        let need = needed(settings);
        let mut note = None;
        let mut raws: Vec<Option<NetValues<'_>>> = Vec::new();
        for (k, probe) in probes.iter().enumerate() {
            raws.push(match (need.get(k).copied().unwrap_or(false), probe) {
                (true, Ok(net)) => match net_values(dataset, net) {
                    Ok(values) => Some((net.clone(), values)),
                    Err(name) => {
                        note = Some(missing(&name));
                        None
                    }
                },
                _ => None,
            });
        }
        let ac_cache = &mut self.scope_ac.1;
        for (k, raw) in raws.iter().enumerate() {
            if let Some((net, values)) = raw
                && settings
                    .channels
                    .get(k)
                    .is_some_and(|c| c.coupling == crate::run::scope::Coupling::Ac)
            {
                let name = net.clone().unwrap_or_else(|| "0".into());
                ac_cache
                    .entry(name)
                    .or_insert_with(|| crate::run::scope::HighPass::filter(times, values));
            }
        }
        let shown = Shown {
            times: Cow::Borrowed(times),
            channels: raws
                .iter()
                .enumerate()
                .map(|(k, raw)| {
                    let (net, values) = raw.as_ref()?;
                    let name = net.clone().unwrap_or_else(|| "0".into());
                    let ac = ac_cache.get(&name).map(Vec::as_slice);
                    Some(couple(times, values, ac, &settings.channels[k]))
                })
                .collect(),
        };
        let mut screen = sweep_screen(ui, &shown, settings, start, end, false);
        screen.note = note;
        ui.batch = Some(BatchKey {
            settings: settings.clone(),
            stopped: ui.stopped,
            ..key
        });
        screen
    }

    /// What each scope's small screen on the sheet shows: its panel's traces, thinned
    /// to 200 columns.
    pub fn scope_faces(&self) -> HashMap<ItemId, crate::canvas::ScopeFace> {
        let mut faces = HashMap::new();
        for part in &self.document.schematic().parts {
            let Some(def) = scope_of(part, &self.catalog) else {
                continue;
            };
            let Some(ui) = self.scopes.get(&part.id) else {
                continue;
            };
            let screen = &ui.screen;
            let probes = self.scope_probes(part, &def);
            let (settings, _) = settings_of(part, &def, &probes);
            let mut traces = Vec::new();
            if let Some(sweep) = screen.sweep.filter(|s| s.end > s.start) {
                for (k, trace) in screen.traces.iter().enumerate() {
                    let Some(channel) = settings.channels.get(k) else {
                        continue;
                    };
                    if trace.len() < 2 {
                        continue;
                    }
                    let thin =
                        crate::run::scope::columns(trace, sweep.start, sweep.end, FACE_COLUMNS);
                    let points = thin
                        .iter()
                        .map(|&(t, v)| {
                            let across = (t - sweep.start) / (sweep.end - sweep.start);
                            let up = v / channel.scale + channel.position;
                            [
                                across as f32,
                                (0.5 - up / crate::run::scope::DIVISIONS_DOWN) as f32,
                            ]
                        })
                        .collect();
                    traces.push((k, points));
                }
            }
            faces.insert(
                part.id,
                crate::canvas::ScopeFace {
                    traces,
                    dark: screen.dark.is_some(),
                    display: def.display,
                },
            );
        }
        faces
    }

    /// Whether the schematic has an oscilloscope.
    pub(super) fn has_scope(&self) -> bool {
        self.document
            .schematic()
            .parts
            .iter()
            .any(|p| scope_of(p, &self.catalog).is_some())
    }

    /// Whether `id` is an oscilloscope.
    pub(super) fn is_scope(&self, id: ItemId) -> bool {
        self.document
            .schematic()
            .part(id)
            .is_some_and(|p| scope_of(p, &self.catalog).is_some())
    }

    /// What each channel of scope `part` reads, a line each: `A: V(out)`.
    fn channel_lines(&self, part: &Part, def: &ScopeDef) -> Vec<String> {
        self.scope_probes(part, def)
            .iter()
            .enumerate()
            .map(|(k, p)| format!("{}: {}", letter(k), probe_words(p)))
            .collect()
    }

    /// What the pointer over scope `id` says: what each channel reads.
    pub(super) fn scope_hover(&self, id: ItemId) -> Option<String> {
        let part = self.document.schematic().part(id)?;
        let def = scope_of(part, &self.catalog)?;
        Some(format!(
            "Oscilloscope {}: {}. Double-click it for its panel",
            part.name,
            self.channel_lines(part, &def).join("; ")
        ))
    }

    /// What the property pane shows for the selected scope, when one alone is selected.
    pub(super) fn scope_view(&self) -> Option<crate::properties::ScopeView> {
        let mut selection = self.document.selection().iter();
        let (Some(&id), None) = (selection.next(), selection.next()) else {
            return None;
        };
        let part = self.document.schematic().part(id)?;
        let def = scope_of(part, &self.catalog)?;
        Some(crate::properties::ScopeView {
            part: id,
            channels: self.channel_lines(part, &def),
            popped: self.scopes.get(&id).is_some_and(|s| s.popped),
        })
    }

    /// The screen of the scope named `name` now, as its face and panel show it.
    pub fn scope_screen(&self, name: &str) -> Option<&Screen> {
        let part = self.document.schematic().part_named(name)?;
        self.scopes.get(&part.id).map(|ui| &ui.screen)
    }

    /// The settings the scope named `name` works with now.
    pub fn scope_settings(&self, name: &str) -> Option<Settings> {
        let part = self.document.schematic().part_named(name)?;
        let def = scope_of(part, &self.catalog)?;
        let probes = self.scope_probes(part, &def);
        Some(settings_of(part, &def, &probes).0)
    }

    /// What each channel of the scope named `name` reads, in words (`V(n1)`, `not
    /// connected`).
    pub fn scope_channels(&self, name: &str) -> Option<Vec<String>> {
        let part = self.document.schematic().part_named(name)?;
        let def = scope_of(part, &self.catalog)?;
        Some(
            self.scope_probes(part, &def)
                .iter()
                .map(probe_words)
                .collect(),
        )
    }

    /// The settings of the schematic's scopes that cannot be read, each with its part:
    /// they keep their defaults.
    pub fn scope_warnings(&self) -> Vec<String> {
        self.scope_problems().into_iter().map(|(_, w)| w).collect()
    }

    /// [`SimfApp::scope_warnings`], each with its part.
    pub(super) fn scope_problems(&self) -> Vec<(ItemId, String)> {
        let mut out = Vec::new();
        for part in &self.document.schematic().parts {
            let Some(def) = scope_of(part, &self.catalog) else {
                continue;
            };
            let (_, problems) = Settings::from_map(&part.settings, def.channels.len());
            out.extend(
                problems
                    .into_iter()
                    .map(|p| (part.id, format!("{}: {p}", part.name))),
            );
        }
        out
    }

    /// Sets the scope `id`'s settings (a knob turned, a button pressed): saved with
    /// the schematic, no step of undo, and the results stay current.
    pub(super) fn set_scope(&mut self, id: ItemId, settings: &Settings) {
        // `to_map` leaves out what equals a new scope's, but a missing `on`,
        // `selected` or `trigger.source` is read back from the wires (`settings_of`):
        // each is written when that reading would differ from what was set.
        let mut map = settings.to_map();
        if let Some(part) = self.document.schematic().part(id).cloned()
            && let Some(def) = scope_of(&part, &self.catalog)
        {
            let probes = self.scope_probes(&part, &def);
            let read = |map: &BTreeMap<String, String>| {
                let part = Part {
                    settings: map.clone(),
                    ..part.clone()
                };
                settings_of(&part, &def, &probes).0
            };
            let lower = |k: usize| letter(k).to_ascii_lowercase().to_string();
            let back = read(&map);
            for (k, (set, got)) in settings.channels.iter().zip(&back.channels).enumerate() {
                if set.on != got.on {
                    map.insert(format!("{}.on", lower(k)), set.on.to_string());
                }
            }
            let back = read(&map);
            if back.selected != settings.selected {
                map.insert("selected".into(), lower(settings.selected));
            }
            if back.source != settings.source {
                map.insert("trigger.source".into(), lower(settings.source));
            }
        }
        self.document.set_settings(id, map);
    }

    /// Asks scope `id` for something that needs its points, done when its screen is
    /// next worked out.
    pub(super) fn scope_request(&mut self, id: ItemId, request: ScopeRequest) {
        self.scopes.entry(id).or_default().requests.push(request);
    }

    /// RUN/STOP on scope `id`: runs it again when stopped (Single's sweep let go too,
    /// as Single goes back to waiting), and stops it otherwise.
    pub(super) fn scope_run_stop(&mut self, id: ItemId) {
        let ui = self.scopes.entry(id).or_default();
        if ui.stopped {
            ui.stopped = false;
            ui.held = None;
            ui.single = None;
            ui.batch = None;
            ui.requests.push(ScopeRequest::Rearm);
        } else {
            ui.requests.push(ScopeRequest::Stop);
        }
    }

    /// Presses a scope's button by name, as a click on it does (for scripts and tests):
    /// `run/stop`, `single`, `autoset`, `level` (LEVEL's push) or `force`.
    pub fn press_scope(&mut self, name: &str, button: &str) -> Result<(), String> {
        let id = self
            .document
            .schematic()
            .part_named(name)
            .filter(|p| scope_of(p, &self.catalog).is_some())
            .map(|p| p.id)
            .ok_or_else(|| format!("no oscilloscope `{name}`"))?;
        let request = match button {
            "run/stop" => {
                self.scope_run_stop(id);
                return Ok(());
            }
            "single" => ScopeRequest::Single,
            "autoset" => ScopeRequest::Autoset,
            "level" => ScopeRequest::Level,
            "force" => ScopeRequest::Force,
            _ => return Err(format!("no button `{button}`")),
        };
        self.scope_request(id, request);
        Ok(())
    }

    /// Sets the scope named `name`'s settings as its knobs would (for scripts and
    /// tests).
    pub fn set_scope_settings(&mut self, name: &str, settings: &Settings) -> Result<(), String> {
        let id = self
            .document
            .schematic()
            .part_named(name)
            .filter(|p| scope_of(p, &self.catalog).is_some())
            .map(|p| p.id)
            .ok_or_else(|| format!("no oscilloscope `{name}`"))?;
        self.set_scope(id, settings);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_live_scope_keeps_two_screens_and_its_delay_and_at_least_what_autoset_reads() {
        let mut s = Settings::new(4);
        s.time = 1e-3;
        assert_eq!(live_keep(&s), AUTOSET_WINDOW);
        s.time = 50e-3;
        assert!((live_keep(&s) - 1.0).abs() < 1e-12);
        s.delay = -0.3;
        assert!((live_keep(&s) - 1.3).abs() < 1e-12);
    }

    #[test]
    fn a_held_screen_without_a_trigger_keeps_its_middle_when_the_time_changes() {
        let held = Held {
            shown: Shown {
                times: Cow::Owned(Vec::new()),
                channels: Vec::new(),
            },
            sweep: Sweep {
                start: 0.0,
                end: 10e-3,
                trigger: None,
            },
        };
        let mut s = Settings::new(4);
        s.time = 2e-3;
        let sweep = held.sweep(&s);
        assert_eq!(sweep.trigger, None);
        assert!((sweep.start + 5e-3).abs() < 1e-12, "{sweep:?}");
        assert!((sweep.end - 15e-3).abs() < 1e-12, "{sweep:?}");
    }
}
