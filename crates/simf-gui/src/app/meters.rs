//! Meters on the sheet: what each reads, its reading now, and the text of its face.
//!
//! A meter is a component whose file has an `[instrument]` table. A voltmeter reads
//! V(+) − V(−) from its pins' nets, an ammeter the current of its `sense` source. The
//! reading is the mean (DC) or the RMS of the part that varies (AC) over the meter's
//! `window` of simulated time ([`crate::run::meter`]): during a live run the last
//! window, after a transient the window that ends at cursor 1, or at the end.

use std::borrow::Cow;
use std::collections::HashMap;

use simf_components::{InstrumentKind, MeterMode, SymbolPoint};
use simf_core::AnalysisKind;
use simf_schematic::{Connectivity, ItemId, Part, PartKind, Schematic};

use super::values::Points;
use super::{SimfApp, operating_point};
use crate::canvas::{MeterFace, TagState};
use crate::properties::MeterView;
use crate::run::{Reading, Window, over};
use crate::waves::scale::engineering;

/// What a face shows when it has no reading.
pub const NO_READING: &str = "– – –";

/// The signals a meter reads.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum MeterSignal {
    /// V(plus) − V(minus): each net's voltage, `None` for ground.
    Voltage {
        plus: Option<String>,
        minus: Option<String>,
    },
    /// A current, `I(X1:sense)`.
    Current(String),
}

impl MeterSignal {
    /// The signals a plot of it shows: a voltmeter's nets but ground, or the current.
    pub(super) fn plotted(&self) -> Vec<String> {
        match self {
            MeterSignal::Voltage { plus, minus } => plus
                .iter()
                .chain(minus)
                .map(|net| format!("V({net})"))
                .collect(),
            MeterSignal::Current(signal) => vec![signal.clone()],
        }
    }

    /// Its values at the points `range` of `dataset`: the difference of the two
    /// voltages, or the current. `Err` names a signal the dataset does not have.
    pub(super) fn values(
        &self,
        dataset: &impl Points,
        range: std::ops::Range<usize>,
    ) -> Result<Vec<f64>, String> {
        let find = |name: &str| dataset.values_of(name).ok_or_else(|| name.to_string());
        let n = range.len();
        let at = |values: &Option<Cow<'_, [f64]>>, k: usize| {
            let value = values.as_ref().and_then(|v| v.get(range.start + k));
            value.copied().unwrap_or(0.0)
        };
        match self {
            MeterSignal::Voltage { plus, minus } => {
                let side = |net: &Option<String>| {
                    let find = |n: &String| find(&format!("V({n})"));
                    net.as_ref().map(find).transpose()
                };
                let (p, m) = (side(plus)?, side(minus)?);
                Ok((0..n).map(|k| at(&p, k) - at(&m, k)).collect())
            }
            MeterSignal::Current(name) => {
                Ok(find(name)?.get(range.clone()).unwrap_or(&[]).to_vec())
            }
        }
    }

    /// Why a run's results lack `name`, one of its signals.
    fn missing(&self, name: &str) -> String {
        match self {
            MeterSignal::Voltage { .. } => {
                format!("{name} is not in the circuit: only meters touch that wire")
            }
            MeterSignal::Current(_) => format!("{name} is not recorded: run again to record it"),
        }
    }
}

/// Why an ammeter whose pins are all on one net reads nothing (a wire runs through it).
pub const SHORTED: &str = "The wire runs through it: both its pins are on the same wire, so no current goes through it. Cut the wire between its pins";

/// Whether all the pins of `part` are on one net of `connectivity`.
fn on_one_net(part: &Part, catalog: &simf_schematic::Catalog, connectivity: &Connectivity) -> bool {
    let Ok(pins) = catalog.pins(part) else {
        return false;
    };
    let nets: Vec<Option<&str>> = (0..pins.len())
        .map(|k| connectivity.pin_net((part.id, k)).map(|n| n.name.as_str()))
        .collect();
    nets.len() > 1 && nets[0].is_some() && nets.iter().all(|n| *n == nets[0])
}

/// The ammeters of `schematic` that a wire runs through (their pins all on one net),
/// whose 0 V sources would make a loop no run can solve: each with what to say.
pub(super) fn shorted_ammeters(
    schematic: &Schematic,
    catalog: &simf_schematic::Catalog,
    connectivity: &Connectivity,
) -> Vec<(ItemId, String)> {
    schematic
        .parts
        .iter()
        .filter(|part| {
            instrument_of(part, catalog)
                .is_some_and(|i| matches!(i.kind, MeterKind::Ammeter { .. }))
                && on_one_net(part, catalog, connectivity)
        })
        .map(|part| (part.id, format!("{}: {SHORTED}", part.name)))
        .collect()
}

/// What the meter `part` reads in a schematic whose nets are `connectivity`, or why
/// it reads nothing.
pub(super) fn meter_signal(
    part: &Part,
    instrument: &MeterDef,
    catalog: &simf_schematic::Catalog,
    connectivity: Option<&Connectivity>,
) -> Result<MeterSignal, String> {
    match &instrument.kind {
        MeterKind::Ammeter { sense } => {
            if connectivity.is_some_and(|c| on_one_net(part, catalog, c)) {
                return Err(SHORTED.into());
            }
            Ok(MeterSignal::Current(format!(
                "I({}:{sense})",
                part.netlist_name()
            )))
        }
        MeterKind::Voltmeter { plus, minus } => {
            let Some(connectivity) = connectivity else {
                return Err("The schematic has mistakes: fix them first".into());
            };
            let pins = catalog.pins(part)?;
            let net = |pin: &str, sign: &str| -> Result<Option<String>, String> {
                pin_net(part, &pins, connectivity, pin)?
                    .ok_or_else(|| format!("Its {sign} pin connects to nothing"))
            };
            let (plus, minus) = (net(plus, "+")?, net(minus, "−")?);
            // Both pins on one net read 0, as both on ground do.
            if plus.is_some() && plus == minus {
                return Ok(MeterSignal::Voltage {
                    plus: None,
                    minus: None,
                });
            }
            Ok(MeterSignal::Voltage { plus, minus })
        }
    }
}

/// The net that pin `pin` of instrument `part` (whose pins are `pins`) reads in
/// `connectivity`: `Some(None)` for ground, `Some(Some(name))` for another net, and
/// `None` when it connects to nothing, which is also when its net has only this part's
/// pins (such a net has no node in the circuit). `Err` names a pin the part lacks.
pub(super) fn pin_net(
    part: &Part,
    pins: &[simf_schematic::SymbolPin],
    connectivity: &Connectivity,
    pin: &str,
) -> Result<Option<Option<String>>, String> {
    let k = pins
        .iter()
        .position(|p| p.name.eq_ignore_ascii_case(pin))
        .ok_or_else(|| format!("`{}` has no pin `{pin}`", part.name))?;
    let Some(net) = connectivity.pin_net((part.id, k)) else {
        return Ok(None);
    };
    if net.name == "0" {
        return Ok(Some(None));
    }
    if net.pins.iter().all(|&(id, _)| id == part.id) {
        return Ok(None);
    }
    Ok(Some(Some(net.name.clone())))
}

/// What a meter reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum MeterKind {
    /// V(plus) − V(minus), by its pins.
    Voltmeter { plus: String, minus: String },
    /// The current of its `sense` source.
    Ammeter { sense: String },
}

/// A meter's `[instrument]`: what it reads, how, and where its display is.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct MeterDef {
    pub(super) kind: MeterKind,
    pub(super) mode: MeterMode,
    /// The parameter that holds its window.
    pub(super) window: String,
    pub(super) display: [SymbolPoint; 2],
}

/// The meter's instrument, if `part` is a meter (not an oscilloscope or a generator, nor
/// another part).
pub(super) fn instrument_of(part: &Part, catalog: &simf_schematic::Catalog) -> Option<MeterDef> {
    let PartKind::Component(name) = &part.kind else {
        return None;
    };
    let instrument = catalog.component(name).ok()?.instrument.clone()?;
    let (kind, meter) = match instrument.kind {
        InstrumentKind::Voltmeter { plus, minus, meter } => {
            (MeterKind::Voltmeter { plus, minus }, meter)
        }
        InstrumentKind::Ammeter { sense, meter } => (MeterKind::Ammeter { sense }, meter),
        InstrumentKind::Oscilloscope { .. } | InstrumentKind::Generator { .. } => return None,
    };
    Some(MeterDef {
        kind,
        mode: meter.mode,
        window: meter.window,
        display: instrument.display,
    })
}

/// The window of meter `part` in seconds: its `window` parameter as given, or its
/// default; `None` when either is a formula, not a plain value.
pub(super) fn window_of(
    part: &Part,
    instrument: &MeterDef,
    catalog: &simf_schematic::Catalog,
) -> Option<f64> {
    let PartKind::Component(name) = &part.kind else {
        return None;
    };
    let def = catalog.component(name).ok()?;
    let default = def
        .parameter(&instrument.window)
        .and_then(|p| p.default.as_ref())
        .map(|d| d.text.as_str());
    super::live_mode::value_of(&part.parameters, &instrument.window, default)
        .filter(|w| *w > 0.0 && w.is_finite())
}

/// The value a reading shows: the mean for a DC meter, the RMS for an AC one.
fn shown(mode: MeterMode, reading: &Reading) -> f64 {
    match mode {
        MeterMode::Dc => reading.mean,
        MeterMode::Ac => reading.rms,
    }
}

/// What a reading was taken over, in words: `mean over the last 100 ms`, `RMS of the
/// AC part over the 40 ms from the start`.
fn over_words(mode: MeterMode, reading: &Reading, window: f64) -> String {
    let what = match mode {
        MeterMode::Dc => "mean",
        MeterMode::Ac => "RMS of the AC part",
    };
    let length = reading.to - reading.from;
    if length <= 0.0 {
        return format!("{what} at one instant (the run has a single point)");
    }
    if length < window * (1.0 - 1e-9) {
        format!(
            "{what} over the {} from the start (shorter than its window, {})",
            engineering(length, "s"),
            engineering(window, "s")
        )
    } else {
        format!("{what} over the last {}", engineering(window, "s"))
    }
}

/// A meter during a live run: its points over the last window.
#[derive(Debug)]
pub(super) struct LiveMeter {
    pub(super) part: ItemId,
    signal: Result<MeterSignal, String>,
    mode: MeterMode,
    window: Window,
    /// A signal the run does not record, once its points show it.
    missing: Option<String>,
}

impl LiveMeter {
    /// The signals it reads.
    pub(super) fn signals(&self) -> Vec<String> {
        self.signal
            .as_ref()
            .map_or(Vec::new(), MeterSignal::plotted)
    }

    /// Takes a live run's new points.
    pub(super) fn push(&mut self, points: &impl Points) {
        let Ok(signal) = &self.signal else {
            return;
        };
        let Some(times) = points.times() else {
            return;
        };
        match signal.values(points, 0..points.count()) {
            Ok(values) => {
                for (&t, &x) in times.iter().zip(&values) {
                    self.window.push(t, x);
                }
            }
            Err(name) => self.missing = Some(name),
        }
    }

    /// Its reading now, with what it was taken over, or why there is none.
    fn value(&self) -> Result<(f64, String), String> {
        self.signal.as_ref().map_err(Clone::clone)?;
        if let (Some(name), Ok(signal)) = (&self.missing, &self.signal) {
            return Err(signal.missing(name));
        }
        let reading = self
            .window
            .reading()
            .ok_or_else(|| "The live run has no points yet".to_string())?;
        Ok((
            shown(self.mode, &reading),
            over_words(self.mode, &reading, self.window.span()),
        ))
    }
}

/// The meters of `schematic`, ready for a live run whose nets are `connectivity`.
pub(super) fn live_meters(
    schematic: &Schematic,
    catalog: &simf_schematic::Catalog,
    connectivity: &Connectivity,
) -> Vec<LiveMeter> {
    schematic
        .parts
        .iter()
        .filter_map(|part| {
            let instrument = instrument_of(part, catalog)?;
            let window = window_of(part, &instrument, catalog);
            let signal = match window {
                Some(_) => meter_signal(part, &instrument, catalog, Some(connectivity)),
                None => Err(format!("Its `{}` is not a plain value", instrument.window)),
            };
            Some(LiveMeter {
                part: part.id,
                signal,
                mode: instrument.mode,
                window: Window::new(window.unwrap_or(0.1)),
                missing: None,
            })
        })
        .collect()
}

impl SimfApp {
    /// The nets of the schematic as it is, if its netlist can be written.
    fn connectivity(&self) -> Option<&Connectivity> {
        match self.netlist.as_ref().map(|n| &n.result) {
            Some(Ok(generated)) => Some(&generated.connectivity),
            _ => None,
        }
    }

    /// The reading of meter `part` now, with what it was taken over, or why there is
    /// none:
    ///
    /// - during a live run, over its last window;
    /// - after a run of the circuit as it is: an operating point's value (an AC meter
    ///   reads 0 there); after a transient, over the window that ends at cursor 1, or
    ///   at the end of the (first) run; after a DC sweep, a DC meter's value at cursor
    ///   1 or at the end.
    pub(super) fn meter_value(
        &self,
        part: &Part,
        instrument: &MeterDef,
    ) -> Result<(f64, String), String> {
        if let Some(live) = &self.live {
            return match live.meters.iter().find(|m| m.part == part.id) {
                Some(meter) => meter.value(),
                None => Err("It was not on the sheet when the live run started".into()),
            };
        }
        let signal = meter_signal(part, instrument, &self.catalog, self.connectivity())?;
        let Some(results) = &self.results else {
            return Err("Press Play (F5) to see its reading".into());
        };
        if !self.results_current() {
            return Err("The circuit changed since the last run: run it again".into());
        }
        let missing = |name: String| signal.missing(&name);
        if let Some(op) = operating_point(&results.simulation) {
            let value = signal.values(op, 0..op.len()).map_err(missing)?;
            let value = match instrument.mode {
                MeterMode::Dc => value.last().copied().unwrap_or(0.0),
                MeterMode::Ac => 0.0,
            };
            return Ok((value, "at the operating point".into()));
        }
        let Some(dataset) = results
            .simulation
            .runs
            .first()
            .and_then(|r| r.datasets.first())
        else {
            return Err("The last run has no results".into());
        };
        if dataset.analysis == AnalysisKind::Ac {
            return Err(
                "An AC analysis gives no single value: plot what it reads to see it".into(),
            );
        }
        if matches!(
            dataset.analysis,
            AnalysisKind::Noise | AnalysisKind::TransferFunction
        ) {
            return Err(
                "A noise analysis or a .tf gives no voltages or currents: run a .op, .dc or .tran to read them".into(),
            );
        }
        if !self.waves_from_run {
            return Err("The viewer shows a waveform file: run again to see the value".into());
        }
        let Some(times) = dataset.axis.as_ref().map(|a| a.values.as_slice()) else {
            return Err("The last run has no axis".into());
        };
        let cursor = self.waves.as_ref().and_then(|v| v.cursor_x(0));
        let place = |at: f64, unit: &str| {
            let at = engineering(at, unit);
            if cursor.is_some() {
                format!("ending at {at} (cursor 1)")
            } else {
                format!("ending at {at} (the end)")
            }
        };
        match dataset.analysis {
            AnalysisKind::DcSweep => {
                if instrument.mode == MeterMode::Ac {
                    return Err(
                        "An AC meter reads a run in time: Play, or Simulate › Run for…".into(),
                    );
                }
                let unit = self
                    .waves
                    .as_ref()
                    .map_or("", |v| v.plot().axis.unit.as_str())
                    .to_string();
                // A sweep may run downwards: its value at the cursor, or at its last
                // point.
                // The end, as for probes, is the axis's top, whichever way it ran.
                let top = times.iter().copied().fold(f64::NEG_INFINITY, f64::max);
                let at = cursor.unwrap_or(top);
                let values = signal.values(dataset, 0..times.len()).map_err(missing)?;
                let value = sweep_value(times, &values, at)
                    .ok_or_else(|| "The cursor is outside the sweep".to_string())?;
                let at = engineering(at, &unit);
                let place = if cursor.is_some() {
                    format!("at {at} (cursor 1)")
                } else {
                    format!("at {at} (the end)")
                };
                Ok((value, place))
            }
            _ => {
                let window = window_of(part, instrument, &self.catalog)
                    .ok_or_else(|| format!("Its `{}` is not a plain value", instrument.window))?;
                let end = cursor.unwrap_or_else(|| times.last().copied().unwrap_or(0.0));
                // Only the points of the window (and one each side) are read.
                let last = times.last().copied().unwrap_or(0.0);
                let start = (end.min(last) - window).max(times.first().copied().unwrap_or(0.0));
                let from = times.partition_point(|&t| t <= start).saturating_sub(1);
                let to = (times.partition_point(|&t| t <= end) + 1).min(times.len());
                let from = from.min(to);
                let values = signal.values(dataset, from..to).map_err(missing)?;
                let reading = over(&times[from..to], &values, end, window)
                    .ok_or_else(|| "The cursor is before the run's start".to_string())?;
                Ok((
                    shown(instrument.mode, &reading),
                    format!(
                        "{}, {}",
                        over_words(instrument.mode, &reading, window),
                        place(reading.to, "s")
                    ),
                ))
            }
        }
    }

    /// The reading of the meter named `name` now, with what it was taken over, or why
    /// there is none; `None` when there is no meter of that name.
    pub fn meter_reading(&self, name: &str) -> Option<Result<(f64, String), String>> {
        let part = self.document.schematic().part_named(name)?;
        let instrument = instrument_of(part, &self.catalog)?;
        Some(self.meter_value(part, &instrument))
    }

    /// What each meter's face shows now.
    pub fn meter_faces(&self) -> HashMap<ItemId, MeterFace> {
        let mut faces = HashMap::new();
        for part in &self.document.schematic().parts {
            let Some(instrument) = instrument_of(part, &self.catalog) else {
                continue;
            };
            let broken = match &self.live {
                Some(live) => live
                    .meters
                    .iter()
                    .find(|m| m.part == part.id)
                    .is_some_and(|m| m.signal.is_err()),
                None => {
                    meter_signal(part, &instrument, &self.catalog, self.connectivity()).is_err()
                }
            };
            let (text, state) = match self.meter_value(part, &instrument) {
                Ok((value, _)) => (
                    engineering(value, unit_of_meter(&instrument)),
                    TagState::Value,
                ),
                Err(_) if broken => (NO_READING.to_string(), TagState::Broken),
                Err(_) => (NO_READING.to_string(), TagState::Idle),
            };
            faces.insert(
                part.id,
                MeterFace {
                    text,
                    state,
                    display: instrument.display,
                },
            );
        }
        faces
    }

    /// The reading of meter `part` in words: `2.5 V, mean over the last 100 ms, ending
    /// at 1 s (the end)`, or why there is none.
    fn meter_text(&self, part: &Part, instrument: &MeterDef) -> String {
        match self.meter_value(part, instrument) {
            Ok((value, place)) => {
                format!("{}, {place}", engineering(value, unit_of_meter(instrument)))
            }
            Err(why) => why,
        }
    }

    /// What the pointer over meter `id` says.
    pub(super) fn meter_hover(&self, id: ItemId) -> Option<String> {
        let part = self.document.schematic().part(id)?;
        let instrument = instrument_of(part, &self.catalog)?;
        Some(format!(
            "{} {}: {}",
            meter_title(&instrument),
            part.name,
            self.meter_text(part, &instrument)
        ))
    }

    /// Plots what meter `id` reads (a double click on it, or a click during a live
    /// run), or says why not: a voltmeter's two nets (the viewer has no difference of
    /// two signals), or one when the other is ground; an ammeter's current.
    pub fn plot_meter(&mut self, id: ItemId) {
        self.refresh_netlist();
        let Some(part) = self.document.schematic().part(id).cloned() else {
            return;
        };
        let Some(instrument) = instrument_of(&part, &self.catalog) else {
            return;
        };
        let signal = match &self.live {
            Some(live) => live
                .meters
                .iter()
                .find(|m| m.part == id)
                .map(|m| m.signal.clone())
                .unwrap_or_else(|| Err("It was not on the sheet when the live run started".into())),
            None => meter_signal(&part, &instrument, &self.catalog, self.connectivity()),
        };
        match signal {
            Err(why) => self.status = Some(why),
            Ok(signal) => {
                let signals = signal.plotted();
                if signals.is_empty() {
                    self.status = Some("Both its pins are on the same wire: it reads 0 V".into());
                }
                for s in &signals {
                    self.plot_signal(s);
                }
            }
        }
    }

    /// Whether `id` is a meter.
    pub(super) fn is_meter(&self, id: ItemId) -> bool {
        self.document
            .schematic()
            .part(id)
            .is_some_and(|part| instrument_of(part, &self.catalog).is_some())
    }

    /// What the property pane shows for the selected meter, when one alone is
    /// selected.
    pub(super) fn meter_view(&self) -> Option<MeterView> {
        let mut selection = self.document.selection().iter();
        let (Some(&id), None) = (selection.next(), selection.next()) else {
            return None;
        };
        let part = self.document.schematic().part(id)?;
        let instrument = instrument_of(part, &self.catalog)?;
        let reading = self
            .meter_value(part, &instrument)
            .map(|(value, place)| (engineering(value, unit_of_meter(&instrument)), place));
        Some(MeterView { part: id, reading })
    }
}

/// The unit a meter shows.
fn unit_of_meter(instrument: &MeterDef) -> &'static str {
    match instrument.kind {
        MeterKind::Voltmeter { .. } => "V",
        MeterKind::Ammeter { .. } => "A",
    }
}

/// `DC voltmeter`, `AC ammeter`.
fn meter_title(instrument: &MeterDef) -> &'static str {
    match (&instrument.kind, instrument.mode) {
        (MeterKind::Voltmeter { .. }, MeterMode::Dc) => "DC voltmeter",
        (MeterKind::Voltmeter { .. }, MeterMode::Ac) => "AC voltmeter",
        (MeterKind::Ammeter { .. }, MeterMode::Dc) => "DC ammeter",
        (MeterKind::Ammeter { .. }, MeterMode::Ac) => "AC ammeter",
    }
}

/// The value of a sweep's points at `at`, interpolated between the two around it,
/// whichever way the sweep runs; `None` outside it.
fn sweep_value(axis: &[f64], values: &[f64], at: f64) -> Option<f64> {
    if axis.len() == 1 {
        return (axis[0] == at).then(|| values[0]);
    }
    axis.windows(2).zip(values.windows(2)).find_map(|(x, y)| {
        let (lo, hi) = if x[0] <= x[1] {
            (x[0], x[1])
        } else {
            (x[1], x[0])
        };
        if at < lo || at > hi {
            return None;
        }
        if x[1] == x[0] {
            return Some(y[1]);
        }
        Some(y[0] + (y[1] - y[0]) * (at - x[0]) / (x[1] - x[0]))
    })
}
