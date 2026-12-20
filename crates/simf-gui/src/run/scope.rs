//! What an oscilloscope shows, without egui: its settings, where its trigger fires,
//! which sweep a screen shows, what it measures, AC coupling and AUTOSET.
//!
//! A signal is its points `(time, value)`, joined by straight lines as the viewer draws
//! them. Trigger times and measurements are exact for those lines: a crossing's time
//! is interpolated on the piece that crosses, and minimum, maximum, mean and RMS take
//! the values interpolated at the screen's edges.
//!
//! The screen is [`DIVISIONS_ACROSS`] divisions of `time` seconds across and
//! [`DIVISIONS_DOWN`] divisions of each channel's `scale` volts down. The trigger point
//! is at the screen's centre, moved by `delay`: a screen whose trigger fired at `t`
//! shows `t + delay − 5·time` to `t + delay + 5·time`.

use std::borrow::Cow;
use std::collections::BTreeMap;

use super::meter::over;

/// Divisions across the screen.
pub const DIVISIONS_ACROSS: f64 = 10.0;

/// Divisions down the screen.
pub const DIVISIONS_DOWN: f64 = 8.0;

/// How many measurements the screen shows at once, as a bench scope's does.
pub const MAX_MEASURES: usize = 5;

/// A channel's position (its 0 V line, in divisions from the middle) is at most this
/// far up or down.
pub const MAX_POSITION: f64 = 4.0;

/// The delay is at most this many divisions either way.
pub const MAX_DELAY_DIVISIONS: f64 = 50.0;

/// The position, delay and level knobs move this many detents a division.
pub const DETENTS_PER_DIVISION: f64 = 50.0;

/// How long Auto keeps showing its last trigger, in seconds: once the newest trigger a
/// screen could show is this much later than the last one, Auto runs untriggered (as a
/// bench scope's auto timeout does).
pub const AUTO_TIMEOUT: f64 = 0.2;

/// The corner of AC coupling's high-pass, in hertz.
pub const AC_CORNER: f64 = 10.0;

/// The volts per division a channel's SCALE knob steps through: 1-2-5 from 1 mV to
/// 100 V.
pub fn volt_steps() -> Vec<f64> {
    steps(-3, 2)
}

/// The seconds per division the horizontal SCALE knob steps through: 1-2-5 from 1 µs
/// to 10 s.
pub fn time_steps() -> Vec<f64> {
    steps(-6, 1)
}

/// 1, 2 and 5 times each power of ten from `10^low` up to `10^high`, each the decimal
/// value read from its text (so `2e-3` is the nearest double to 0.002).
fn steps(low: i32, high: i32) -> Vec<f64> {
    let mut out = Vec::new();
    for e in low..=high {
        for m in [1, 2, 5] {
            if e == high && m > 1 {
                break;
            }
            out.push(format!("{m}e{e}").parse().expect("a number"));
        }
    }
    out
}

/// The step `turns` detents from `value` along `ladder` (increasing): from a value
/// between two steps, one detent goes to the next step that way. Stops at the ends.
pub fn step_along(ladder: &[f64], value: f64, turns: i32) -> f64 {
    if ladder.is_empty() {
        return value;
    }
    // Where `value` is: on a step, or between two.
    let tolerance = |s: f64| s * 1e-9;
    let mut k = match ladder
        .iter()
        .position(|&s| (s - value).abs() <= tolerance(s))
    {
        Some(k) => k as i64,
        None => {
            let above = ladder.partition_point(|&s| s < value) as i64;
            // Between `above - 1` and `above`: one detent up lands on `above`.
            if turns > 0 { above - 1 } else { above }
        }
    };
    k += i64::from(turns);
    ladder[k.clamp(0, ladder.len() as i64 - 1) as usize]
}

/// The edge a trigger fires on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slope {
    /// Going up through the level.
    Rising,
    /// Going down through it.
    Falling,
}

/// How the scope waits for its trigger.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TriggerMode {
    /// Sweeps on each trigger, and without one shows the signal anyway (`AUTO`).
    Auto,
    /// Sweeps only on a trigger; the last sweep stays until the next (`WAIT`).
    Normal,
    /// Sweeps once, on the first trigger after it is armed, then stops.
    Single,
}

/// How a channel's signal reaches its screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Coupling {
    /// As it is.
    Dc,
    /// Through a first-order high-pass at [`AC_CORNER`]: its mean goes, its shape
    /// stays (a slow square droops).
    Ac,
    /// Not at all: the trace is its 0 V line.
    Gnd,
}

/// What a measurement reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MeasureKind {
    /// Rising crossings per second.
    Frequency,
    /// Seconds between rising crossings.
    Period,
    /// The share of each period spent above the middle.
    Duty,
    /// The highest value on screen.
    Max,
    /// The lowest.
    Min,
    /// Max − min.
    PeakToPeak,
    /// The mean over the screen.
    Mean,
    /// The RMS over the screen (of the whole signal, offset included).
    Rms,
}

impl MeasureKind {
    /// Every kind, in the Measure menu's order.
    pub const ALL: [MeasureKind; 8] = [
        MeasureKind::Frequency,
        MeasureKind::Period,
        MeasureKind::Duty,
        MeasureKind::Max,
        MeasureKind::Min,
        MeasureKind::PeakToPeak,
        MeasureKind::Mean,
        MeasureKind::Rms,
    ];

    /// Its name in settings (`freq`).
    pub fn key(self) -> &'static str {
        match self {
            MeasureKind::Frequency => "freq",
            MeasureKind::Period => "period",
            MeasureKind::Duty => "duty",
            MeasureKind::Max => "max",
            MeasureKind::Min => "min",
            MeasureKind::PeakToPeak => "vpp",
            MeasureKind::Mean => "mean",
            MeasureKind::Rms => "rms",
        }
    }

    /// Its name on the screen (`Freq`).
    pub fn label(self) -> &'static str {
        match self {
            MeasureKind::Frequency => "Freq",
            MeasureKind::Period => "Period",
            MeasureKind::Duty => "Duty",
            MeasureKind::Max => "Max",
            MeasureKind::Min => "Min",
            MeasureKind::PeakToPeak => "Vpp",
            MeasureKind::Mean => "Mean",
            MeasureKind::Rms => "RMS",
        }
    }

    fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.key() == key)
    }
}

/// What the cursors measure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorMode {
    /// No cursors.
    Off,
    /// Two times: ΔT and 1/ΔT.
    Time,
    /// Two voltages: ΔV.
    Voltage,
}

/// A channel's settings.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Channel {
    /// Whether it is drawn.
    pub on: bool,
    /// Volts per division.
    pub scale: f64,
    /// Where its 0 V line is, in divisions above the middle.
    pub position: f64,
    /// How its signal reaches the screen.
    pub coupling: Coupling,
    /// Whether its signal is turned over.
    pub invert: bool,
}

impl Default for Channel {
    fn default() -> Self {
        Self {
            on: false,
            scale: 1.0,
            position: 0.0,
            coupling: Coupling::Dc,
            invert: false,
        }
    }
}

/// An oscilloscope's settings: what its knobs, buttons and menus are set to. They are
/// saved with the schematic as the part's settings ([`Settings::to_map`]), never in
/// the netlist.
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    /// One per channel, A first.
    pub channels: Vec<Channel>,
    /// The channel the vertical knobs work.
    pub selected: usize,
    /// Seconds per division.
    pub time: f64,
    /// Where the screen's centre is after the trigger, in seconds.
    pub delay: f64,
    /// The channel the trigger watches.
    pub source: usize,
    /// The edge it fires on.
    pub slope: Slope,
    /// The level it fires at, in volts (of the source as shown: coupled and inverted).
    pub level: f64,
    /// How it waits.
    pub mode: TriggerMode,
    /// The measurements shown, each with its channel, at most [`MAX_MEASURES`].
    pub measures: Vec<(MeasureKind, usize)>,
    /// What the cursors measure.
    pub cursor: CursorMode,
    /// The channel whose scale voltage cursors use.
    pub cursor_source: usize,
    /// The two cursors: times in seconds, or volts.
    pub cursors: [f64; 2],
}

impl Settings {
    /// A new scope's settings: channel A on and selected, the others off; 1 V/div, 1
    /// ms/div, no delay; the trigger on A, rising, at 0 V, Auto; no measurements, no
    /// cursors.
    pub fn new(channels: usize) -> Self {
        let mut list = vec![Channel::default(); channels.max(1)];
        list[0].on = true;
        Self {
            channels: list,
            selected: 0,
            time: 1e-3,
            delay: 0.0,
            source: 0,
            slope: Slope::Rising,
            level: 0.0,
            mode: TriggerMode::Auto,
            measures: Vec::new(),
            cursor: CursorMode::Off,
            cursor_source: 0,
            cursors: [0.0, 0.0],
        }
    }

    /// The settings `map` (a part's) gives a scope of `channels` channels, and what
    /// could not be read: each such key keeps its default.
    pub fn from_map(map: &BTreeMap<String, String>, channels: usize) -> (Self, Vec<String>) {
        let mut s = Self::new(channels);
        let mut problems = Vec::new();
        let n = s.channels.len();
        let letter_index = |text: &str| -> Option<usize> {
            let mut chars = text.chars();
            let (Some(c), None) = (chars.next(), chars.next()) else {
                return None;
            };
            let k = (c.to_ascii_lowercase() as usize).checked_sub('a' as usize)?;
            (k < n).then_some(k)
        };
        for (key, value) in map {
            let v = value.trim();
            let number = || v.parse::<f64>().ok().filter(|x| x.is_finite());
            let flag = || match v {
                "true" => Some(true),
                "false" => Some(false),
                _ => None,
            };
            let ok = match key.split_once('.') {
                Some((channel, field)) if letter_index(channel).is_some() => {
                    let c = &mut s.channels[letter_index(channel).expect("checked")];
                    match field {
                        "on" => flag().map(|f| c.on = f).is_some(),
                        "scale" => number()
                            .filter(|x| (1e-3 * (1.0 - 1e-9)..=100.0 * (1.0 + 1e-9)).contains(x))
                            .map(|x| c.scale = x)
                            .is_some(),
                        "position" => number()
                            .filter(|x| x.abs() <= MAX_POSITION)
                            .map(|x| c.position = x)
                            .is_some(),
                        "coupling" => match v {
                            "dc" => Some(Coupling::Dc),
                            "ac" => Some(Coupling::Ac),
                            "gnd" => Some(Coupling::Gnd),
                            _ => None,
                        }
                        .map(|x| c.coupling = x)
                        .is_some(),
                        "invert" => flag().map(|f| c.invert = f).is_some(),
                        _ => false,
                    }
                }
                _ => match key.as_str() {
                    "selected" => letter_index(v).map(|k| s.selected = k).is_some(),
                    "time" => number()
                        .filter(|x| (1e-6 * (1.0 - 1e-9)..=10.0 * (1.0 + 1e-9)).contains(x))
                        .map(|x| s.time = x)
                        .is_some(),
                    "delay" => number().map(|x| s.delay = x).is_some(),
                    "trigger.source" => letter_index(v).map(|k| s.source = k).is_some(),
                    "trigger.slope" => match v {
                        "rising" => Some(Slope::Rising),
                        "falling" => Some(Slope::Falling),
                        _ => None,
                    }
                    .map(|x| s.slope = x)
                    .is_some(),
                    "trigger.level" => number().map(|x| s.level = x).is_some(),
                    "trigger.mode" => match v {
                        "auto" => Some(TriggerMode::Auto),
                        "normal" => Some(TriggerMode::Normal),
                        "single" => Some(TriggerMode::Single),
                        _ => None,
                    }
                    .map(|x| s.mode = x)
                    .is_some(),
                    "measure" => {
                        let list: Option<Vec<(MeasureKind, usize)>> = v
                            .split(',')
                            .filter(|item| !item.trim().is_empty())
                            .map(|item| {
                                let (kind, channel) = item.trim().split_once(':')?;
                                Some((MeasureKind::from_key(kind)?, letter_index(channel)?))
                            })
                            .collect();
                        list.filter(|l| l.len() <= MAX_MEASURES)
                            .map(|l| s.measures = l)
                            .is_some()
                    }
                    "cursor.mode" => match v {
                        "off" => Some(CursorMode::Off),
                        "time" => Some(CursorMode::Time),
                        "voltage" => Some(CursorMode::Voltage),
                        _ => None,
                    }
                    .map(|x| s.cursor = x)
                    .is_some(),
                    "cursor.source" => letter_index(v).map(|k| s.cursor_source = k).is_some(),
                    "cursor.a" => number().map(|x| s.cursors[0] = x).is_some(),
                    "cursor.b" => number().map(|x| s.cursors[1] = x).is_some(),
                    _ => false,
                },
            };
            if !ok {
                problems.push(format!(
                    "setting `{key}` = `{value}` is not understood; its default is used"
                ));
            }
        }
        // The delay is bounded by the time per division, read in any order.
        let limit = MAX_DELAY_DIVISIONS * s.time;
        if s.delay.abs() > limit {
            problems.push(format!(
                "setting `delay` = `{}` is more than {MAX_DELAY_DIVISIONS} divisions; its default is used",
                s.delay
            ));
            s.delay = 0.0;
        }
        (s, problems)
    }

    /// The settings as a part keeps them: only those that differ from a new scope's,
    /// so a new scope has none.
    pub fn to_map(&self) -> BTreeMap<String, String> {
        let base = Self::new(self.channels.len());
        let mut map = BTreeMap::new();
        let mut put = |key: String, value: String| {
            map.insert(key, value);
        };
        for (k, (c, d)) in self.channels.iter().zip(&base.channels).enumerate() {
            let l = letter(k).to_ascii_lowercase();
            if c.on != d.on {
                put(format!("{l}.on"), c.on.to_string());
            }
            if c.scale != d.scale {
                put(format!("{l}.scale"), c.scale.to_string());
            }
            if c.position != d.position {
                put(format!("{l}.position"), c.position.to_string());
            }
            if c.coupling != d.coupling {
                let text = match c.coupling {
                    Coupling::Dc => "dc",
                    Coupling::Ac => "ac",
                    Coupling::Gnd => "gnd",
                };
                put(format!("{l}.coupling"), text.into());
            }
            if c.invert != d.invert {
                put(format!("{l}.invert"), c.invert.to_string());
            }
        }
        let lower = |k: usize| letter(k).to_ascii_lowercase().to_string();
        if self.selected != base.selected {
            put("selected".into(), lower(self.selected));
        }
        if self.time != base.time {
            put("time".into(), self.time.to_string());
        }
        if self.delay != base.delay {
            put("delay".into(), self.delay.to_string());
        }
        if self.source != base.source {
            put("trigger.source".into(), lower(self.source));
        }
        if self.slope != base.slope {
            put("trigger.slope".into(), "falling".into());
        }
        if self.level != base.level {
            put("trigger.level".into(), self.level.to_string());
        }
        if self.mode != base.mode {
            let text = match self.mode {
                TriggerMode::Auto => "auto",
                TriggerMode::Normal => "normal",
                TriggerMode::Single => "single",
            };
            put("trigger.mode".into(), text.into());
        }
        if !self.measures.is_empty() {
            let list: Vec<String> = self
                .measures
                .iter()
                .map(|(kind, k)| format!("{}:{}", kind.key(), lower(*k)))
                .collect();
            put("measure".into(), list.join(","));
        }
        if self.cursor != base.cursor {
            let text = match self.cursor {
                CursorMode::Off => "off",
                CursorMode::Time => "time",
                CursorMode::Voltage => "voltage",
            };
            put("cursor.mode".into(), text.into());
        }
        if self.cursor_source != base.cursor_source {
            put("cursor.source".into(), lower(self.cursor_source));
        }
        if self.cursors[0] != base.cursors[0] {
            put("cursor.a".into(), self.cursors[0].to_string());
        }
        if self.cursors[1] != base.cursors[1] {
            put("cursor.b".into(), self.cursors[1].to_string());
        }
        map
    }

    /// The screen's width in seconds.
    pub fn span(&self) -> f64 {
        DIVISIONS_ACROSS * self.time
    }
}

/// A channel's letter, `A` for 0.
pub fn letter(k: usize) -> char {
    (b'A' + k.min(25) as u8) as char
}

/// The value at `t` of the straight piece from `(t0, x0)` to `(t1, x1)`: `x1` for a
/// vertical edge.
fn along(t0: f64, x0: f64, t1: f64, x1: f64, t: f64) -> f64 {
    if t1 <= t0 {
        x1
    } else {
        x0 + (x1 - x0) * (t - t0) / (t1 - t0)
    }
}

/// The time the piece from point `k − 1` to point `k` crosses `level` on `slope`, if it
/// does: rising is `v[k−1] < level ≤ v[k]`, falling `v[k−1] > level ≥ v[k]`, so a
/// point exactly on the level counts once.
fn crossing_at(times: &[f64], values: &[f64], k: usize, level: f64, slope: Slope) -> Option<f64> {
    let (a, b) = (values[k - 1], values[k]);
    let crosses = match slope {
        Slope::Rising => a < level && level <= b,
        Slope::Falling => a > level && level >= b,
    };
    if !crosses {
        return None;
    }
    let (t0, t1) = (times[k - 1], times[k]);
    if t1 <= t0 {
        return Some(t1);
    }
    Some(t0 + (level - a) / (b - a) * (t1 - t0))
}

/// Every time the signal crosses `level` on `slope`, in order.
pub fn crossings(times: &[f64], values: &[f64], level: f64, slope: Slope) -> Vec<f64> {
    let n = times.len().min(values.len());
    (1..n)
        .filter_map(|k| crossing_at(times, values, k, level, slope))
        .collect()
}

/// The last crossing at or before `latest`, searched from the end.
fn last_crossing(
    times: &[f64],
    values: &[f64],
    level: f64,
    slope: Slope,
    latest: f64,
) -> Option<f64> {
    let n = times.len().min(values.len());
    // Pieces that start after `latest` cannot cross before it.
    let top = times[..n]
        .partition_point(|&t| t <= latest)
        .min(n.saturating_sub(1));
    (1..=top)
        .rev()
        .filter_map(|k| crossing_at(times, values, k, level, slope))
        .find(|&t| t <= latest)
}

/// The first crossing at or after `earliest`.
fn first_crossing(
    times: &[f64],
    values: &[f64],
    level: f64,
    slope: Slope,
    earliest: f64,
) -> Option<f64> {
    let n = times.len().min(values.len());
    let from = times[..n].partition_point(|&t| t < earliest).max(1);
    (from..n)
        .filter_map(|k| crossing_at(times, values, k, level, slope))
        .find(|&t| t >= earliest)
}

/// A sweep: the stretch of time a screen shows, and the trigger that placed it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sweep {
    /// Where the screen starts, in seconds.
    pub start: f64,
    /// Where it ends.
    pub end: f64,
    /// The trigger's time, `None` for a screen shown without one (Auto, Force).
    pub trigger: Option<f64>,
}

impl Sweep {
    /// The screen a trigger at `t` gives.
    pub fn triggered(t: f64, settings: &Settings) -> Self {
        let centre = t + settings.delay;
        let half = 0.5 * settings.span();
        Self {
            start: centre - half,
            end: centre + half,
            trigger: Some(t),
        }
    }

    /// The screen that ends at `end`, without a trigger.
    pub fn untriggered(end: f64, settings: &Settings) -> Self {
        Self {
            start: end - settings.span(),
            end,
            trigger: None,
        }
    }
}

/// The sweep the screen shows of a signal known up to `end` (its trigger source's
/// points as shown: coupled and inverted), for a finished run or a live one now:
///
/// - Normal: the last trigger whose screen ends by `end`; without one, nothing.
/// - Auto: the same, while that trigger is at most [`AUTO_TIMEOUT`] before the newest
///   one a screen ending at `end` could show; otherwise the screen that ends at `end`,
///   untriggered.
/// - Single: the first trigger at or after `armed` whose screen ends by `end`;
///   nothing before it.
pub fn find_sweep(
    times: &[f64],
    values: &[f64],
    settings: &Settings,
    end: f64,
    armed: f64,
) -> Option<Sweep> {
    // A trigger at t shows up to t + delay + half the screen.
    let latest = end - settings.delay - 0.5 * settings.span();
    let triggered = match settings.mode {
        TriggerMode::Single => first_crossing(times, values, settings.level, settings.slope, armed)
            .filter(|&t| t <= latest),
        TriggerMode::Normal => last_crossing(times, values, settings.level, settings.slope, latest),
        TriggerMode::Auto => last_crossing(times, values, settings.level, settings.slope, latest)
            .filter(|&t| latest - t <= AUTO_TIMEOUT),
    };
    match (triggered, settings.mode) {
        (Some(t), _) => Some(Sweep::triggered(t, settings)),
        (None, TriggerMode::Auto) => Some(Sweep::untriggered(end, settings)),
        (None, _) => None,
    }
}

/// The points of a signal from `from` to `to`: those inside, with the values
/// interpolated at both ends added (none where the signal has no points there).
pub fn clip(times: &[f64], values: &[f64], from: f64, to: f64) -> Vec<(f64, f64)> {
    let n = times.len().min(values.len());
    if n == 0 || to < from {
        return Vec::new();
    }
    let (first, last) = (times[0], times[n - 1]);
    let (from, to) = (from.max(first), to.min(last));
    if to < from {
        return Vec::new();
    }
    let value = |t: f64| {
        let k = times[..n].partition_point(|&x| x <= t);
        if k == 0 {
            values[0]
        } else if k >= n {
            values[n - 1]
        } else {
            along(times[k - 1], values[k - 1], times[k], values[k], t)
        }
    };
    let mut out = vec![(from, value(from))];
    let lo = times[..n].partition_point(|&t| t <= from);
    let hi = times[..n].partition_point(|&t| t < to);
    out.extend((lo..hi).map(|k| (times[k], values[k])));
    if to > from {
        out.push((to, value(to)));
    }
    out
}

/// What a channel measures over a stretch of its points.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Measures {
    /// The highest value, the edges' included.
    pub max: f64,
    /// The lowest.
    pub min: f64,
    /// The mean (by trapezoids).
    pub mean: f64,
    /// The RMS of the whole signal.
    pub rms: f64,
    /// Seconds between rising crossings, with at least two of them.
    pub period: Option<f64>,
    /// The share of those periods spent above the middle.
    pub duty: Option<f64>,
}

impl Measures {
    /// The value of `kind`, `None` where it cannot be read.
    pub fn get(&self, kind: MeasureKind) -> Option<f64> {
        match kind {
            MeasureKind::Frequency => self.period.map(|p| 1.0 / p),
            MeasureKind::Period => self.period,
            MeasureKind::Duty => self.duty,
            MeasureKind::Max => Some(self.max),
            MeasureKind::Min => Some(self.min),
            MeasureKind::PeakToPeak => Some(self.max - self.min),
            MeasureKind::Mean => Some(self.mean),
            MeasureKind::Rms => Some(self.rms),
        }
    }
}

/// What a signal measures from `from` to `to`, its points joined by straight lines;
/// `None` without points there.
///
/// Period and duty come from its crossings of the middle level `(min + max) / 2`, with
/// a hysteresis of 10 % of `max − min`: a crossing counts once the signal has gone 5 %
/// past the middle on the other side, so ripple on a slow edge adds none. With rising
/// crossings `t₁ … tₖ` (k ≥ 2), the period is `(tₖ − t₁) / (k − 1)`, and the duty is the
/// time above the middle between `t₁` and `tₖ` over `tₖ − t₁`.
pub fn measure(times: &[f64], values: &[f64], from: f64, to: f64) -> Option<Measures> {
    let points = clip(times, values, from, to);
    let (&(start, _), &(end, _)) = (points.first()?, points.last()?);
    let (min, max) = points
        .iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), &(_, x)| {
            (lo.min(x), hi.max(x))
        });
    let (t, x): (Vec<f64>, Vec<f64>) = points.iter().copied().unzip();
    let reading = over(&t, &x, end, end - start)?;
    let rms = (reading.rms * reading.rms + reading.mean * reading.mean).sqrt();
    let (period, duty) = period_and_duty(&points, min, max);
    Some(Measures {
        max,
        min,
        mean: reading.mean,
        rms,
        period,
        duty,
    })
}

/// The period and duty of `points` (see [`measure`]).
fn period_and_duty(points: &[(f64, f64)], min: f64, max: f64) -> (Option<f64>, Option<f64>) {
    if max <= min {
        return (None, None);
    }
    let middle = 0.5 * (min + max);
    let band = 0.05 * (max - min);
    let (low, high) = (middle - band, middle + band);
    // Which side the signal is on once it has left the band: None before it has.
    let mut side: Option<bool> = None;
    // The last crossing of the middle each way since the signal left its side.
    let (mut up_at, mut down_at): (Option<f64>, Option<f64>) = (None, None);
    let mut rises = Vec::new();
    let mut falls = Vec::new();
    for pair in points.windows(2) {
        let ((t0, x0), (t1, x1)) = (pair[0], pair[1]);
        if x0 < middle && middle <= x1 {
            up_at = Some(if t1 <= t0 {
                t1
            } else {
                t0 + (middle - x0) / (x1 - x0) * (t1 - t0)
            });
        }
        if x0 > middle && middle >= x1 {
            down_at = Some(if t1 <= t0 {
                t1
            } else {
                t0 + (middle - x0) / (x1 - x0) * (t1 - t0)
            });
        }
        if x1 >= high && side != Some(true) {
            if side == Some(false)
                && let Some(t) = up_at
            {
                rises.push(t);
            }
            side = Some(true);
        } else if x1 <= low && side != Some(false) {
            if side == Some(true)
                && let Some(t) = down_at
            {
                falls.push(t);
            }
            side = Some(false);
        }
    }
    if rises.len() < 2 {
        return (None, None);
    }
    let (first, last) = (rises[0], rises[rises.len() - 1]);
    let period = (last - first) / (rises.len() - 1) as f64;
    // Each period's time high: from its rise to the fall after it.
    let mut high_time = 0.0;
    for pair in rises.windows(2) {
        let Some(&fall) = falls.iter().find(|&&f| f > pair[0] && f <= pair[1]) else {
            return (Some(period), None);
        };
        high_time += fall - pair[0];
    }
    (Some(period), Some(high_time / (last - first)))
}

/// A first-order high-pass at [`AC_CORNER`], fed a signal's points as they come: exact
/// for the straight lines between them. It starts with its capacitor empty, so the
/// first value passes as it is and then decays.
#[derive(Debug, Clone, Default)]
pub struct HighPass {
    /// The last input and output.
    last: Option<(f64, f64, f64)>,
}

impl HighPass {
    /// Its time constant, 1 / (2π · corner).
    pub fn tau() -> f64 {
        1.0 / (2.0 * std::f64::consts::PI * AC_CORNER)
    }

    /// Takes the input `x` at `t` (after the last), and gives the output there.
    pub fn push(&mut self, t: f64, x: f64) -> f64 {
        let y = match self.last {
            None => x,
            Some((t0, x0, y0)) => {
                let h = t - t0;
                if h <= 0.0 {
                    // A vertical edge passes through.
                    y0 + (x - x0)
                } else {
                    // y' + y/τ = s on a straight piece of slope s: exactly,
                    // y1 = y0·e^(−h/τ) + s·τ·(1 − e^(−h/τ)).
                    let tau = Self::tau();
                    let decay = (-h / tau).exp();
                    let rise = -(-h / tau).exp_m1();
                    y0 * decay + (x - x0) * (tau / h) * rise
                }
            }
        };
        self.last = Some((t, x, y));
        y
    }

    /// The whole signal through it, from its start.
    pub fn filter(times: &[f64], values: &[f64]) -> Vec<f64> {
        let mut filter = Self::default();
        times
            .iter()
            .zip(values)
            .map(|(&t, &x)| filter.push(t, x))
            .collect()
    }
}

/// What AUTOSET sets a channel to, from what it measures on screen: the smallest
/// scale that fits its peak-to-peak in 6 divisions, and the position that centres it,
/// to a detent of [`DETENTS_PER_DIVISION`]. A steady level (or a small ripple on one),
/// which that position could not bring on screen, has 0 V and the signal both fitted
/// instead, as a DC-coupled scope shows it. `None` for a flat 0 V, which keeps its
/// scale.
pub fn autoset_channel(min: f64, max: f64) -> Option<(f64, f64)> {
    if !(min.is_finite() && max.is_finite()) {
        return None;
    }
    let (scale, position) = match fit_channel(min, max) {
        Some(centred) if centred.1.abs() <= MAX_POSITION => centred,
        _ => fit_channel(min.min(0.0), max.max(0.0))?,
    };
    Some((scale, position.clamp(-MAX_POSITION, MAX_POSITION)))
}

/// The smallest scale that fits `min` to `max` in 6 divisions, and the position (not
/// limited) that centres them, to a detent; `None` when they are one value.
fn fit_channel(min: f64, max: f64) -> Option<(f64, f64)> {
    let pp = max - min;
    if pp.is_nan() || pp <= 0.0 || pp.is_infinite() {
        return None;
    }
    let ladder = volt_steps();
    let scale = ladder
        .iter()
        .copied()
        .find(|&s| pp <= 6.0 * s * (1.0 + 1e-12))
        .unwrap_or(ladder[ladder.len() - 1]);
    let position =
        (-(0.5 * (min + max)) / scale * DETENTS_PER_DIVISION).round() / DETENTS_PER_DIVISION;
    Some((scale, position))
}

/// What AUTOSET sets the time per division to for a signal of `period`: the smallest
/// step that shows at least two and a half periods. With the trigger at the centre,
/// two periods exactly would put the rises either side on the screen's edges, where
/// no measurement reads them; two and a half keep two whole periods inside.
pub fn autoset_time(period: f64) -> Option<f64> {
    if period.is_nan() || period <= 0.0 || period.is_infinite() {
        return None;
    }
    let ladder = time_steps();
    Some(
        ladder
            .iter()
            .copied()
            .find(|&s| DIVISIONS_ACROSS * s >= 2.5 * period * (1.0 - 1e-12))
            .unwrap_or(ladder[ladder.len() - 1]),
    )
}

/// The points of a signal to draw from `from` to `to` on `width` columns: all of them
/// when there are few, and otherwise each column's first, lowest, highest and last
/// points in their order, so a column of a thousand points draws as four and a spike
/// of one point is never lost.
pub fn columns(points: &[(f64, f64)], from: f64, to: f64, width: usize) -> Vec<(f64, f64)> {
    if points.len() <= 4 * width.max(1) || to <= from {
        return points.to_vec();
    }
    let column = |t: f64| {
        (((t - from) / (to - from)) * width as f64)
            .floor()
            .clamp(0.0, width as f64 - 1.0) as usize
    };
    let mut out = Vec::with_capacity(4 * width + 2);
    let mut k = 0;
    while k < points.len() {
        let c = column(points[k].0);
        let mut end = k;
        while end < points.len() && column(points[end].0) == c {
            end += 1;
        }
        let run = &points[k..end];
        let (mut lo, mut hi) = (0, 0);
        for (i, p) in run.iter().enumerate() {
            if p.1 < run[lo].1 {
                lo = i;
            }
            if p.1 > run[hi].1 {
                hi = i;
            }
        }
        let mut picks = vec![0, lo, hi, run.len() - 1];
        picks.sort_unstable();
        picks.dedup();
        out.extend(picks.into_iter().map(|i| run[i]));
        k = end;
    }
    out
}

/// A reading as a scope's screen writes it: 4 significant digits and an SI prefix, its
/// zeros kept (`1.000 kHz`, `250.0 µs`, `-2.500 V`); `– –` for none.
pub fn reading(value: Option<f64>, unit: &str) -> String {
    let Some(value) = value.filter(|v| v.is_finite()) else {
        return "– –".into();
    };
    if value == 0.0 {
        return format!("0.000 {unit}");
    }
    const PREFIXES: [(i32, &str); 9] = [
        (-15, "f"),
        (-12, "p"),
        (-9, "n"),
        (-6, "µ"),
        (-3, "m"),
        (0, ""),
        (3, "k"),
        (6, "M"),
        (9, "G"),
    ];
    let mut exponent = ((value.abs().log10() / 3.0).floor() as i32 * 3).clamp(-15, 9);
    loop {
        let scaled = value / 10f64.powi(exponent);
        let digits = (scaled.abs().log10().floor() as i32 + 1).max(1);
        let decimals = (4 - digits).max(0) as usize;
        let text = format!("{scaled:.decimals$}");
        // Rounding can carry into a new group of three (999.96 -> 1000).
        if text
            .trim_start_matches('-')
            .split('.')
            .next()
            .map_or(0, str::len)
            > 3
            && exponent < 9
        {
            exponent += 3;
            continue;
        }
        let prefix = PREFIXES
            .iter()
            .find(|(e, _)| *e == exponent)
            .map_or("", |(_, p)| p);
        return format!("{text} {prefix}{unit}");
    }
}

/// The points each screen column keeps at most, once thinned: enough for a screen
/// 2000 pixels wide.
pub const SCREEN_COLUMNS: usize = 2000;

/// A scope's channels as its screen shows them (coupled and inverted), on shared times:
/// `None` for a channel with no signal (not connected, or not needed).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Shown<'a> {
    /// The points' times, in order.
    pub times: Cow<'a, [f64]>,
    /// Each channel's values at those times.
    pub channels: Vec<Option<Cow<'a, [f64]>>>,
}

impl Shown<'_> {
    /// The points from `from` to `to`, with one more each side, as a copy that keeps
    /// them (a held sweep, which the buffer it came from moves past).
    pub fn keep(&self, from: f64, to: f64) -> Shown<'static> {
        let lo = self.times.partition_point(|&t| t < from).saturating_sub(1);
        let hi = (self.times.partition_point(|&t| t <= to) + 1).min(self.times.len());
        let lo = lo.min(hi);
        Shown {
            times: Cow::Owned(self.times[lo..hi].to_vec()),
            channels: self
                .channels
                .iter()
                .map(|c| {
                    c.as_ref()
                        .map(|v| Cow::Owned(v.get(lo..hi).unwrap_or(&[]).to_vec()))
                })
                .collect(),
        }
    }

    /// The newest time, if there are points.
    pub fn newest(&self) -> Option<f64> {
        self.times.last().copied()
    }
}

/// A channel's values as its screen shows them: as they are, through AC coupling (`ac`,
/// the same values through [`HighPass`] from their start, computed here when not
/// given), or 0 for GND; then turned over if inverted.
pub fn couple<'a>(
    times: &[f64],
    raw: &'a [f64],
    ac: Option<&'a [f64]>,
    channel: &Channel,
) -> Cow<'a, [f64]> {
    let coupled: Cow<'a, [f64]> = match channel.coupling {
        Coupling::Dc => Cow::Borrowed(raw),
        Coupling::Ac => match ac {
            Some(ac) => Cow::Borrowed(ac),
            None => Cow::Owned(HighPass::filter(times, raw)),
        },
        Coupling::Gnd => Cow::Owned(vec![0.0; raw.len()]),
    };
    if channel.invert {
        Cow::Owned(coupled.iter().map(|x| -x).collect())
    } else {
        coupled
    }
}

/// What the status bar says the screen is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScreenState {
    /// Running, with no points yet.
    Run,
    /// The screen shows a triggered sweep.
    Triggered,
    /// Auto with no trigger: the newest screen, untriggered.
    Auto,
    /// Waiting for a trigger (Normal, or Single armed).
    Wait,
    /// Stopped: RUN/STOP, or a Single sweep taken.
    Stop,
}

impl ScreenState {
    /// Its text on the status bar.
    pub fn label(self) -> &'static str {
        match self {
            ScreenState::Run => "RUN",
            ScreenState::Triggered => "T'D",
            ScreenState::Auto => "AUTO",
            ScreenState::Wait => "WAIT",
            ScreenState::Stop => "STOP",
        }
    }
}

/// What a scope's screen shows now.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Screen {
    /// Its state; `None` while it is dark.
    pub state: Option<ScreenState>,
    /// Why it is dark, if it is.
    pub dark: Option<String>,
    /// The time it shows, if it shows any.
    pub sweep: Option<Sweep>,
    /// Each channel's trace, thinned to [`SCREEN_COLUMNS`] columns; empty when it is
    /// off or has no signal.
    pub traces: Vec<Vec<(f64, f64)>>,
    /// The value of each of the settings' measurements, `None` where it cannot be read.
    pub measures: Vec<Option<f64>>,
    /// The trigger source's frequency over the screen.
    pub frequency: Option<f64>,
    /// Something more to say (a short buffer, a signal the run lacks).
    pub note: Option<String>,
}

impl Screen {
    /// A dark screen, saying why.
    pub fn dark(why: impl Into<String>) -> Self {
        Self {
            dark: Some(why.into()),
            ..Self::default()
        }
    }
}

/// The screen of `sweep` (none: an empty screen) over `shown`, in `state`: the traces
/// of the channels that are on, the measurements and the counter.
pub fn draw(
    shown: &Shown,
    settings: &Settings,
    sweep: Option<Sweep>,
    state: ScreenState,
) -> Screen {
    let n = settings.channels.len();
    let mut screen = Screen {
        state: Some(state),
        sweep,
        traces: vec![Vec::new(); n],
        measures: vec![None; settings.measures.len()],
        ..Screen::default()
    };
    let Some(sweep) = sweep else {
        return screen;
    };
    let values = |k: usize| shown.channels.get(k).and_then(|c| c.as_deref());
    for (k, channel) in settings.channels.iter().enumerate() {
        if let (true, Some(v)) = (channel.on, values(k)) {
            let points = clip(&shown.times, v, sweep.start, sweep.end);
            screen.traces[k] = columns(&points, sweep.start, sweep.end, SCREEN_COLUMNS);
        }
    }
    // Each channel measured once, however many measurements read it.
    let mut measured: Vec<Option<Option<Measures>>> = vec![None; n];
    let mut measures_of = |k: usize| -> Option<Measures> {
        *measured.get_mut(k)?.get_or_insert_with(|| {
            values(k).and_then(|v| measure(&shown.times, v, sweep.start, sweep.end))
        })
    };
    for (slot, &(kind, k)) in screen.measures.iter_mut().zip(&settings.measures) {
        *slot = measures_of(k).and_then(|m| m.get(kind));
    }
    screen.frequency = measures_of(settings.source).and_then(|m| m.get(MeasureKind::Frequency));
    screen
}

/// The cursors' readouts: ΔT and 1/ΔT for time cursors, ΔV for voltage ones (each
/// cursor's value as the settings keep it: seconds from the screen's centre, or volts).
pub fn cursor_readout(settings: &Settings) -> Vec<(&'static str, f64)> {
    let delta = settings.cursors[1] - settings.cursors[0];
    match settings.cursor {
        CursorMode::Off => Vec::new(),
        CursorMode::Time => {
            let mut out = vec![("ΔT", delta.abs())];
            if delta != 0.0 {
                out.push(("1/ΔT", 1.0 / delta.abs()));
            }
            out
        }
        CursorMode::Voltage => vec![("ΔV", delta.abs())],
    }
}

/// A live run's points kept for a scope: the newest stretch of each channel's signal,
/// as its net has it and through AC coupling (filtered as the points come).
#[derive(Debug, Clone)]
pub struct LiveBuffer {
    times: Vec<f64>,
    raw: Vec<Option<Vec<f64>>>,
    ac: Vec<Option<Vec<f64>>>,
    filters: Vec<HighPass>,
    /// Points dropped to stay under [`LIVE_POINTS`].
    capped: bool,
}

/// The points a live scope keeps: it drops back to this many once it holds 10 % more.
pub const LIVE_POINTS: usize = 1_000_000;

impl LiveBuffer {
    /// A buffer for channels of which those `true` in `signals` have a signal.
    pub fn new(signals: &[bool]) -> Self {
        let lists = || {
            signals
                .iter()
                .map(|&s| s.then(Vec::new))
                .collect::<Vec<_>>()
        };
        Self {
            times: Vec::new(),
            raw: lists(),
            ac: lists(),
            filters: vec![HighPass::default(); signals.len()],
            capped: false,
        }
    }

    /// Takes a point at `t`: each channel's value (those with no signal are skipped).
    pub fn push(&mut self, t: f64, values: &[f64]) {
        self.times.push(t);
        for (k, raw) in self.raw.iter_mut().enumerate() {
            if let Some(raw) = raw {
                let x = values.get(k).copied().unwrap_or(0.0);
                raw.push(x);
                let y = self.filters[k].push(t, x);
                if let Some(ac) = &mut self.ac[k] {
                    ac.push(y);
                }
            }
        }
        if self.times.len() > LIVE_POINTS + LIVE_POINTS / 10 {
            self.drop_front(self.times.len() - LIVE_POINTS);
            self.capped = true;
        }
    }

    /// Drops the points older than `keep` seconds before the newest (one is kept before
    /// that, so the line into the stretch is whole).
    pub fn trim(&mut self, keep: f64) {
        let Some(&newest) = self.times.last() else {
            return;
        };
        let k = self
            .times
            .partition_point(|&t| t < newest - keep)
            .saturating_sub(1);
        if k > 0 {
            self.drop_front(k);
            self.capped = false;
        }
    }

    fn drop_front(&mut self, k: usize) {
        self.times.drain(..k);
        for list in self.raw.iter_mut().chain(self.ac.iter_mut()).flatten() {
            list.drain(..k);
        }
    }

    /// Whether points were dropped to stay under [`LIVE_POINTS`], so it holds less time
    /// than asked.
    pub fn capped(&self) -> bool {
        self.capped
    }

    /// How many points it holds.
    pub fn len(&self) -> usize {
        self.times.len()
    }

    /// Whether it holds none.
    pub fn is_empty(&self) -> bool {
        self.times.is_empty()
    }

    /// Its channels as the screen shows them with `settings`.
    pub fn shown(&self, settings: &Settings) -> Shown<'_> {
        Shown {
            times: Cow::Borrowed(&self.times),
            channels: settings
                .channels
                .iter()
                .enumerate()
                .map(|(k, channel)| {
                    let raw = self.raw.get(k)?.as_deref()?;
                    let ac = self.ac.get(k).and_then(|a| a.as_deref());
                    Some(couple(&self.times, raw, ac, channel))
                })
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The test wave: 0 → 5 V, period 1 ms, rise = fall = 10 µs, 240 µs flat on top,
    /// from t = 0 for `periods` periods, its corners as points.
    fn pulse(periods: usize) -> (Vec<f64>, Vec<f64>) {
        let (mut t, mut v) = (Vec::new(), Vec::new());
        for p in 0..periods {
            let base = p as f64 * 1e-3;
            for (dt, x) in [(0.0, 0.0), (10e-6, 5.0), (250e-6, 5.0), (260e-6, 0.0)] {
                t.push(base + dt);
                v.push(x);
            }
        }
        t.push(periods as f64 * 1e-3);
        v.push(0.0);
        (t, v)
    }

    fn close(a: f64, b: f64, tolerance: f64) -> bool {
        (a - b).abs() <= tolerance * b.abs().max(1.0)
    }

    #[test]
    fn the_last_crossing_is_never_after_the_latest_time_even_on_the_piece_across_it() {
        // Rises through 5 at 0.5 and at 3.5; the piece from 3 to 4 straddles 3.2.
        let (t, v) = ([0.0, 1.0, 2.0, 3.0, 4.0], [0.0, 10.0, 0.0, 0.0, 10.0]);
        assert_eq!(last_crossing(&t, &v, 5.0, Slope::Rising, 3.2), Some(0.5));
        assert_eq!(last_crossing(&t, &v, 5.0, Slope::Rising, 3.5), Some(3.5));
        assert_eq!(last_crossing(&t, &v, 5.0, Slope::Rising, 0.4), None);
    }

    #[test]
    fn the_ladders_are_1_2_5() {
        let v = volt_steps();
        assert_eq!(v.first(), Some(&1e-3));
        assert_eq!(v.last(), Some(&100.0));
        assert_eq!(v.len(), 5 * 3 + 1);
        assert_eq!(&v[..4], &[1e-3, 2e-3, 5e-3, 1e-2]);
        let t = time_steps();
        assert_eq!(t.first(), Some(&1e-6));
        assert_eq!(t.last(), Some(&10.0));
        assert!(t.contains(&200e-6));
        assert!(t.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn a_detent_steps_along_the_ladder_and_stops_at_its_ends() {
        let v = volt_steps();
        assert_eq!(step_along(&v, 1.0, 1), 2.0);
        assert_eq!(step_along(&v, 1.0, -1), 0.5);
        assert_eq!(step_along(&v, 1.0, 3), 10.0);
        assert_eq!(step_along(&v, 100.0, 1), 100.0);
        assert_eq!(step_along(&v, 1e-3, -2), 1e-3);
        // Between two steps, one detent goes to the next step that way.
        assert_eq!(step_along(&v, 3.0, 1), 5.0);
        assert_eq!(step_along(&v, 3.0, -1), 2.0);
        assert_eq!(step_along(&v, 3.0, 0), 5.0);
    }

    #[test]
    fn a_ramp_triggers_exactly_where_it_crosses() {
        let (t, v) = (vec![0.0, 1e-3], vec![0.0, 5.0]);
        assert_eq!(crossings(&t, &v, 2.5, Slope::Rising), [0.5e-3]);
        assert!(crossings(&t, &v, 2.5, Slope::Falling).is_empty());
        let down = [5.0, 0.0];
        assert_eq!(crossings(&t, &down, 2.5, Slope::Falling), [0.5e-3]);
        // A level outside the signal never triggers.
        assert!(crossings(&t, &v, 6.0, Slope::Rising).is_empty());
        assert!(crossings(&t, &v, -1.0, Slope::Rising).is_empty());
    }

    #[test]
    fn a_point_exactly_on_the_level_counts_once() {
        let t = [0.0, 1.0, 2.0];
        let v = [0.0, 2.5, 5.0];
        assert_eq!(crossings(&t, &v, 2.5, Slope::Rising), [1.0]);
        // Touching the level and going back is no rising crossing past it.
        let v = [0.0, 2.5, 0.0];
        assert_eq!(crossings(&t, &v, 2.5, Slope::Rising), [1.0]);
        assert!(crossings(&t, &v, 2.5, Slope::Falling).is_empty());
        // A vertical edge crosses at its time.
        let (t, v) = ([0.0, 1.0, 1.0, 2.0], [0.0, 0.0, 5.0, 5.0]);
        assert_eq!(crossings(&t, &v, 2.5, Slope::Rising), [1.0]);
    }

    fn settings(mode: TriggerMode, level: f64) -> Settings {
        let mut s = Settings::new(4);
        s.mode = mode;
        s.level = level;
        s.time = 100e-6;
        s
    }

    #[test]
    fn auto_and_normal_show_the_last_trigger_with_a_full_screen_after_it() {
        let (t, v) = pulse(10);
        // Rising crossings at k ms + 5 µs. The screen is 1 ms wide, the trigger at its
        // centre, so it needs 0.5 ms after the trigger: by the end at 10 ms, the last
        // is at 9.005 ms; by 9.4 ms, the one at 8.005 ms.
        for mode in [TriggerMode::Auto, TriggerMode::Normal] {
            let s = settings(mode, 2.5);
            let sweep = find_sweep(&t, &v, &s, 10e-3, 0.0).unwrap();
            assert!(close(sweep.trigger.unwrap(), 9.005e-3, 1e-12), "{sweep:?}");
            assert!(close(sweep.start, 8.505e-3, 1e-12), "{sweep:?}");
            assert!(close(sweep.end, 9.505e-3, 1e-12), "{sweep:?}");
            let earlier = find_sweep(&t, &v, &s, 9.4e-3, 0.0).unwrap();
            assert!(close(earlier.trigger.unwrap(), 8.005e-3, 1e-12));
        }
        // The delay moves the screen after the trigger: 0.3 ms later needs 0.3 ms more.
        let mut s = settings(TriggerMode::Normal, 2.5);
        s.delay = 0.3e-3;
        let sweep = find_sweep(&t, &v, &s, 9.7e-3, 0.0).unwrap();
        assert!(close(sweep.trigger.unwrap(), 8.005e-3, 1e-12), "{sweep:?}");
        assert!(close(sweep.start, 7.805e-3, 1e-12), "{sweep:?}");
    }

    #[test]
    fn without_a_trigger_auto_shows_the_end_and_normal_nothing() {
        let (t, v) = pulse(10);
        let s = settings(TriggerMode::Auto, 6.0);
        assert_eq!(
            find_sweep(&t, &v, &s, 10e-3, 0.0),
            Some(Sweep {
                start: 10e-3 - 1e-3,
                end: 10e-3,
                trigger: None
            })
        );
        let s = settings(TriggerMode::Normal, 6.0);
        assert_eq!(find_sweep(&t, &v, &s, 10e-3, 0.0), None);
        // The default level, 0 V, never rises through a 0–5 V wave: Auto runs untriggered.
        let s = settings(TriggerMode::Auto, 0.0);
        assert_eq!(find_sweep(&t, &v, &s, 10e-3, 0.0).unwrap().trigger, None);
    }

    #[test]
    fn auto_runs_untriggered_once_its_last_trigger_is_older_than_its_timeout() {
        // One pulse of the test wave, then nothing: its rise is at 5 µs.
        let (mut t, mut v) = pulse(1);
        t.push(1.0);
        v.push(0.0);
        let s = settings(TriggerMode::Auto, 2.5);
        // The newest trigger a screen ending at `end` can show is at end − 0.5 ms.
        let at = |end: f64| find_sweep(&t, &v, &s, end, 0.0).unwrap();
        let held = at(0.5e-3 + 5e-6 + AUTO_TIMEOUT - 1e-6);
        assert!(close(held.trigger.unwrap(), 5e-6, 1e-12), "{held:?}");
        let end = 0.5e-3 + 5e-6 + AUTO_TIMEOUT + 1e-3;
        assert_eq!(
            at(end),
            Sweep {
                start: end - 1e-3,
                end,
                trigger: None
            }
        );
        // Normal keeps it however old it is.
        let s = settings(TriggerMode::Normal, 2.5);
        let sweep = find_sweep(&t, &v, &s, 0.9, 0.0).unwrap();
        assert!(close(sweep.trigger.unwrap(), 5e-6, 1e-12), "{sweep:?}");
    }

    #[test]
    fn single_takes_the_first_trigger_after_it_is_armed() {
        let (t, v) = pulse(10);
        let s = settings(TriggerMode::Single, 2.5);
        let sweep = find_sweep(&t, &v, &s, 10e-3, 0.0).unwrap();
        // The first at 5 µs, with its screen from −495 µs: before the run is empty.
        assert!(close(sweep.trigger.unwrap(), 5e-6, 1e-12));
        let sweep = find_sweep(&t, &v, &s, 10e-3, 3.2e-3).unwrap();
        assert!(close(sweep.trigger.unwrap(), 4.005e-3, 1e-12));
        // Nothing until its screen is full.
        assert_eq!(find_sweep(&t, &v, &s, 4.3e-3, 3.2e-3), None);
    }

    #[test]
    fn the_test_wave_measures_by_arithmetic() {
        let (t, v) = pulse(10);
        let m = measure(&t, &v, 0.0, 10e-3).unwrap();
        // Rising crossings of 2.5 V at k ms + 5 µs, falling at k ms + 255 µs.
        assert!(close(m.period.unwrap(), 1e-3, 1e-9), "{m:?}");
        assert!(close(m.get(MeasureKind::Frequency).unwrap(), 1000.0, 1e-9));
        assert!(close(m.duty.unwrap(), 0.25, 1e-9), "{m:?}");
        assert_eq!((m.min, m.max), (0.0, 5.0));
        assert_eq!(m.get(MeasureKind::PeakToPeak), Some(5.0));
        // Per period: 5 V for 240 µs and two edges of 10 µs at a mean of 2.5 V:
        // mean = (5·240 + 2·2.5·10) / 1000 = 1.25 V. The square: 25·240 + two edges of
        // 10 µs · 25/3 = (6000 + 166.67)/1000, and RMS its root.
        assert!(close(m.mean, 1.25, 1e-12), "{m:?}");
        let square: f64 = (25.0 * 240.0 + 2.0 * 10.0 * 25.0 / 3.0) / 1000.0;
        assert!(close(m.rms, square.sqrt(), 1e-12), "{m:?}");
    }

    #[test]
    fn fewer_than_two_rising_crossings_read_no_period() {
        let (t, v) = pulse(3);
        // From 0.5 ms to 1.4 ms: one rise only.
        let m = measure(&t, &v, 0.5e-3, 1.4e-3).unwrap();
        assert_eq!((m.period, m.duty), (None, None));
        assert_eq!(m.get(MeasureKind::Frequency), None);
        // Flat: nothing to cross.
        let m = measure(&[0.0, 1.0], &[2.0, 2.0], 0.0, 1.0).unwrap();
        assert_eq!(
            (m.period, m.duty, m.min, m.max, m.mean),
            (None, None, 2.0, 2.0, 2.0)
        );
        assert_eq!(m.rms, 2.0);
        // No points there.
        assert_eq!(measure(&[0.0, 1.0], &[0.0, 1.0], 2.0, 3.0), None);
    }

    #[test]
    fn the_edges_of_the_screen_count_in_min_and_max() {
        // A ramp from 0 to 10 over 1 s, read from 0.25 to 0.5: 2.5 to 5.
        let m = measure(&[0.0, 1.0], &[0.0, 10.0], 0.25, 0.5).unwrap();
        assert_eq!((m.min, m.max), (2.5, 5.0));
        assert!(close(m.mean, 3.75, 1e-12));
    }

    #[test]
    fn hysteresis_ignores_ripple_on_a_slow_edge() {
        // Three rises from 0 to 1, each with a wiggle at the middle: 0.5 → 0.5 + w →
        // 0.5 − w, then on up. Inside the band (5 % of the 1 V peak-to-peak either side), each rise
        // counts once, 1 s apart; a wiggle past the band counts as a fall and a rise.
        let wave = |w: f64| {
            let (mut t, mut v) = (Vec::new(), Vec::new());
            for p in 0..3 {
                let b = p as f64;
                for (dt, x) in [
                    (0.0, 0.0),
                    (0.2, 0.5),
                    (0.21, 0.5 + w),
                    (0.22, 0.5 - w),
                    (0.4, 1.0),
                    (0.6, 1.0),
                    (0.8, 0.0),
                ] {
                    t.push(b + dt);
                    v.push(x);
                }
            }
            measure(&t, &v, 0.0, 3.0).unwrap()
        };
        let m = wave(0.04);
        assert!(close(m.period.unwrap(), 1.0, 1e-12), "{m:?}");
        let m = wave(0.06);
        assert!(m.period.unwrap() < 0.9, "{m:?}");
    }

    #[test]
    fn a_sine_s_frequency_is_read_closely() {
        let f = 50.0;
        let n = 20_000;
        let t: Vec<f64> = (0..=n).map(|k| k as f64 * 0.1 / n as f64).collect();
        let v: Vec<f64> = t
            .iter()
            .map(|&t| 2.0 + (2.0 * std::f64::consts::PI * f * t + 0.3).sin())
            .collect();
        let m = measure(&t, &v, 0.0, 0.1).unwrap();
        assert!(
            close(m.get(MeasureKind::Frequency).unwrap(), f, 1e-6),
            "{m:?}"
        );
        assert!(close(m.duty.unwrap(), 0.5, 1e-4), "{m:?}");
    }

    #[test]
    fn ac_coupling_is_an_exact_high_pass() {
        // A 1 V step at 0: e^(−t/τ) at every point, whatever the steps.
        let tau = HighPass::tau();
        let times = [0.0, 0.0, 1e-3, 1.7e-3, 5e-3, 0.02, 0.1];
        let values = [0.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0];
        let out = HighPass::filter(&times, &values);
        for (&t, &y) in times.iter().zip(&out).skip(1) {
            assert!(close(y, (-t / tau).exp(), 1e-12), "{t}: {y}");
        }
        // A steady 2 V decays from 2 to 0.
        let out = HighPass::filter(&[0.0, 0.05, 1.0], &[2.0, 2.0, 2.0]);
        assert_eq!(out[0], 2.0);
        assert!(close(out[1], 2.0 * (-0.05 / tau).exp(), 1e-12));
        assert!(out[2].abs() < 1e-20);
        // A ramp of slope s settles to s·τ.
        let out = HighPass::filter(&[0.0, 10.0], &[0.0, 30.0]);
        assert!(close(out[1], 3.0 * tau, 1e-9), "{}", out[1]);
    }

    #[test]
    fn ac_coupling_takes_a_square_s_mean_away() {
        let (t, v) = pulse(200);
        let y = HighPass::filter(&t, &v);
        // After about 12 time constants (0.2 s), the last period's mean is about 0.
        let m = measure(&t, &y, 0.199, 0.2).unwrap();
        assert!(m.mean.abs() < 0.05, "{m:?}");
        assert!(m.max > 3.5 && m.min < -1.0, "{m:?}");
    }

    #[test]
    fn autoset_shows_a_steady_level_with_0_v() {
        // A level centred at its own scale would be off the screen (or a flat one has no
        // scale): 0 V and the signal both fit 6 divisions, as on a DC-coupled scope.
        assert_eq!(autoset_channel(5.0, 5.0), Some((1.0, -2.5)));
        assert_eq!(autoset_channel(1.0, 1.0), Some((0.2, -2.5)));
        // Flat but for rounding: 1.83 V at 500 mV/div, its middle to a detent.
        assert_eq!(
            autoset_channel(1.830126, 1.830126 + 1e-12),
            Some((0.5, -1.84))
        );
        assert_eq!(autoset_channel(-3.0, -3.0), Some((0.5, 3.0)));
        // A small ripple on a large level: the level, not the ripple, at 1 V/div.
        assert_eq!(autoset_channel(4.999, 5.001), Some((1.0, -2.5)));
    }

    #[test]
    fn autoset_fits_the_test_wave() {
        let (scale, position) = autoset_channel(0.0, 5.0).unwrap();
        assert_eq!(scale, 1.0);
        assert_eq!(position, -2.5);
        // 500 mV/div would need 10 divisions; 6.1 V needs 2 V/div.
        // 5.5 V fits 6 divisions of 1 V, not 5.
        assert_eq!(autoset_channel(0.0, 5.5).unwrap().0, 1.0);
        assert_eq!(autoset_channel(0.0, 6.1).unwrap().0, 2.0);
        // Flat at 0 V: nothing to fit, the scale is kept.
        assert_eq!(autoset_channel(0.0, 0.0), None);
        // A small signal about 0 V is centred, as any other.
        assert_eq!(autoset_channel(-0.01, 0.01), Some((5e-3, 0.0)));
        // Two and a half periods at least: 2 ms at 200 µs/div is two exactly, with
        // rises on both edges of a centred trigger; 500 µs/div shows five.
        assert_eq!(autoset_time(1e-3), Some(500e-6));
        // 0.4 ms: 1 ms is 2.5 periods, just enough.
        assert_eq!(autoset_time(0.4e-3), Some(100e-6));
        assert_eq!(autoset_time(0.41e-3), Some(200e-6));
        assert_eq!(autoset_time(0.0), None);
        // A very slow signal takes the longest step.
        assert_eq!(autoset_time(100.0), Some(10.0));
    }

    #[test]
    fn columns_keep_every_column_s_extremes() {
        let n = 100_000;
        let mut points: Vec<(f64, f64)> = (0..n).map(|k| (k as f64, 0.0)).collect();
        points[54_321].1 = 7.0;
        points[12_345].1 = -3.0;
        let drawn = columns(&points, 0.0, n as f64, 500);
        assert!(drawn.len() <= 4 * 500, "{}", drawn.len());
        assert!(drawn.contains(&(54_321.0, 7.0)));
        assert!(drawn.contains(&(12_345.0, -3.0)));
        assert!(drawn.windows(2).all(|w| w[0].0 <= w[1].0));
        // Few points: all of them.
        let few = [(0.0, 1.0), (1.0, 2.0)];
        assert_eq!(columns(&few, 0.0, 1.0, 500), few);
    }

    #[test]
    fn clip_adds_the_edges() {
        let points = clip(&[0.0, 1.0, 2.0], &[0.0, 10.0, 0.0], 0.5, 1.5);
        assert_eq!(points, [(0.5, 5.0), (1.0, 10.0), (1.5, 5.0)]);
        assert_eq!(clip(&[0.0, 1.0], &[0.0, 1.0], 2.0, 3.0), []);
        // Past the run's ends: what it has.
        assert_eq!(
            clip(&[0.0, 1.0], &[0.0, 1.0], -1.0, 0.5),
            [(0.0, 0.0), (0.5, 0.5)]
        );
    }

    #[test]
    fn settings_round_trip_and_a_new_scope_writes_none() {
        assert!(Settings::new(4).to_map().is_empty());
        let mut s = Settings::new(4);
        s.channels[1] = Channel {
            on: true,
            scale: 0.5,
            position: -2.5,
            coupling: Coupling::Ac,
            invert: true,
        };
        s.channels[0].on = false;
        s.selected = 1;
        s.time = 200e-6;
        s.delay = 0.1e-3;
        s.source = 1;
        s.slope = Slope::Falling;
        s.level = 2.5;
        s.mode = TriggerMode::Single;
        s.measures = vec![(MeasureKind::Frequency, 0), (MeasureKind::PeakToPeak, 1)];
        s.cursor = CursorMode::Time;
        s.cursor_source = 1;
        s.cursors = [1e-3, 2e-3];
        let map = s.to_map();
        assert_eq!(map["measure"], "freq:a,vpp:b");
        assert_eq!(map["b.coupling"], "ac");
        let (again, problems) = Settings::from_map(&map, 4);
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(again, s);
    }

    #[test]
    fn settings_that_cannot_be_read_keep_their_defaults() {
        let map: BTreeMap<String, String> = [
            ("a.scale", "0"),
            ("b.on", "maybe"),
            ("e.on", "true"),
            ("time", "1m"),
            ("trigger.slope", "sideways"),
            ("measure", "freq:a,bogus:b"),
            ("colour", "red"),
            ("a.position", "9"),
            ("trigger.level", "2.5"),
        ]
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        let (s, problems) = Settings::from_map(&map, 4);
        let mut expected = Settings::new(4);
        expected.level = 2.5;
        assert_eq!(s, expected);
        assert_eq!(problems.len(), 8, "{problems:?}");
        assert!(problems.iter().any(|p| p.contains("`a.scale` = `0`")));
        // A delay beyond 50 divisions of the time per division.
        let map: BTreeMap<String, String> = [("delay".to_string(), "1".to_string())].into();
        let (s, problems) = Settings::from_map(&map, 4);
        assert_eq!(s.delay, 0.0);
        assert_eq!(problems.len(), 1);
        // A two-channel scope has no channel C.
        let map: BTreeMap<String, String> = [("c.on".to_string(), "true".to_string())].into();
        assert_eq!(Settings::from_map(&map, 2).1.len(), 1);
    }

    fn shown_of(t: &[f64], channels: Vec<Option<Vec<f64>>>) -> Shown<'static> {
        Shown {
            times: Cow::Owned(t.to_vec()),
            channels: channels.into_iter().map(|c| c.map(Cow::Owned)).collect(),
        }
    }

    #[test]
    fn coupling_and_invert_change_what_the_screen_shows() {
        let t = [0.0, 1e-3, 2e-3];
        let raw = [2.0, 2.0, 3.0];
        let mut c = Channel::default();
        assert_eq!(&*couple(&t, &raw, None, &c), &raw);
        c.invert = true;
        assert_eq!(&*couple(&t, &raw, None, &c), &[-2.0, -2.0, -3.0]);
        c.invert = false;
        c.coupling = Coupling::Gnd;
        assert_eq!(&*couple(&t, &raw, None, &c), &[0.0; 3]);
        c.coupling = Coupling::Ac;
        assert_eq!(
            &*couple(&t, &raw, None, &c),
            &HighPass::filter(&t, &raw)[..]
        );
        // Values already filtered are used as they are.
        let given = [9.0, 8.0, 7.0];
        assert_eq!(&*couple(&t, &raw, Some(&given), &c), &given);
    }

    #[test]
    fn a_screen_draws_the_channels_that_are_on_and_measures_its_sweep() {
        let (t, v) = pulse(10);
        let mut s = Settings::new(2);
        s.channels[1].on = false;
        s.measures = vec![
            (MeasureKind::Frequency, 0),
            (MeasureKind::Duty, 0),
            (MeasureKind::PeakToPeak, 1),
        ];
        let shown = shown_of(&t, vec![Some(v.clone()), Some(v.clone())]);
        // The 1 ms/div screen centred on 5 ms: 0 to 10 ms.
        let sweep = Sweep::triggered(5e-3, &s);
        let screen = draw(&shown, &s, Some(sweep), ScreenState::Triggered);
        assert_eq!(screen.state, Some(ScreenState::Triggered));
        assert_eq!(screen.traces[0], clip(&t, &v, 0.0, 10e-3));
        assert!(screen.traces[1].is_empty(), "B is off");
        assert!(close(screen.measures[0].unwrap(), 1000.0, 1e-9));
        assert!(close(screen.measures[1].unwrap(), 0.25, 1e-9));
        // An off channel is measured all the same, as it has a signal.
        assert_eq!(screen.measures[2], Some(5.0));
        assert!(close(screen.frequency.unwrap(), 1000.0, 1e-9));
        // No sweep: an empty screen, measuring nothing.
        let empty = draw(&shown, &s, None, ScreenState::Wait);
        assert_eq!(empty.traces, vec![Vec::new(), Vec::new()]);
        assert_eq!(empty.measures, vec![None; 3]);
        assert_eq!(empty.frequency, None);
        // A channel without a signal draws nothing and measures nothing.
        let shown = shown_of(&t, vec![None, Some(v)]);
        let screen = draw(&shown, &s, Some(sweep), ScreenState::Triggered);
        assert!(screen.traces[0].is_empty());
        assert_eq!(screen.measures[0], None);
        assert_eq!(screen.frequency, None);
    }

    #[test]
    fn a_kept_stretch_has_one_point_more_each_side() {
        let t = [0.0, 1.0, 2.0, 3.0, 4.0];
        let shown = shown_of(&t, vec![Some(vec![0.0, 10.0, 20.0, 30.0, 40.0]), None]);
        let kept = shown.keep(1.5, 2.5);
        assert_eq!(&*kept.times, &[1.0, 2.0, 3.0]);
        assert_eq!(kept.channels[0].as_deref(), Some(&[10.0, 20.0, 30.0][..]));
        assert_eq!(kept.channels[1], None);
        let all = shown.keep(-5.0, 9.0);
        assert_eq!(&*all.times, &t);
        assert_eq!(shown.newest(), Some(4.0));
    }

    #[test]
    fn the_cursors_read_their_differences() {
        let mut s = Settings::new(1);
        assert!(cursor_readout(&s).is_empty());
        s.cursor = CursorMode::Time;
        s.cursors = [-0.25e-3, 0.75e-3];
        let r = cursor_readout(&s);
        assert_eq!(r[0], ("ΔT", 1e-3));
        assert_eq!(r[1], ("1/ΔT", 1000.0));
        s.cursors = [2e-3, 1e-3];
        assert_eq!(cursor_readout(&s)[0], ("ΔT", 1e-3));
        s.cursors = [1e-3, 1e-3];
        assert_eq!(cursor_readout(&s), vec![("ΔT", 0.0)]);
        s.cursor = CursorMode::Voltage;
        s.cursors = [3.5, 1.0];
        assert_eq!(cursor_readout(&s), vec![("ΔV", 2.5)]);
    }

    #[test]
    fn a_live_buffer_keeps_its_newest_stretch_and_filters_as_it_goes() {
        let mut b = LiveBuffer::new(&[true, false]);
        assert!(b.is_empty());
        let (t, v) = pulse(20);
        for (&t, &x) in t.iter().zip(&v) {
            b.push(t, &[x, 99.0]);
        }
        assert_eq!(b.len(), t.len());
        let mut s = Settings::new(2);
        let shown = b.shown(&s);
        assert_eq!(&*shown.times, &t[..]);
        assert_eq!(shown.channels[0].as_deref(), Some(&v[..]));
        assert_eq!(shown.channels[1], None, "B has no signal");
        // AC: the same values through the high-pass from the start.
        s.channels[0].coupling = Coupling::Ac;
        let ac = b.shown(&s).channels[0].clone().unwrap();
        assert_eq!(&*ac, &HighPass::filter(&t, &v)[..]);
        // Trimmed to the last 5 ms, with one point before.
        b.trim(5e-3);
        let kept = b.shown(&s);
        let first = t.partition_point(|&x| x < 20e-3 - 5e-3) - 1;
        assert_eq!(&*kept.times, &t[first..]);
        // The filter's values stay those of the whole signal.
        assert_eq!(
            &*kept.channels[0].clone().unwrap(),
            &HighPass::filter(&t, &v)[first..]
        );
        assert!(!b.capped());
    }

    #[test]
    fn a_live_buffer_never_holds_much_more_than_its_cap() {
        let mut b = LiveBuffer::new(&[true]);
        let n = LIVE_POINTS + LIVE_POINTS / 10 + 1;
        for k in 0..n {
            b.push(k as f64, &[k as f64]);
        }
        assert_eq!(b.len(), LIVE_POINTS);
        assert!(b.capped());
        assert_eq!(
            b.shown(&Settings::new(1)).times[0],
            (n - LIVE_POINTS) as f64
        );
    }

    #[test]
    fn readings_keep_four_digits_and_their_zeros() {
        assert_eq!(reading(Some(1000.0), "Hz"), "1.000 kHz");
        assert_eq!(reading(Some(250e-6), "s"), "250.0 µs");
        assert_eq!(reading(Some(-2.5), "V"), "-2.500 V");
        assert_eq!(reading(Some(12.345), "V"), "12.35 V");
        assert_eq!(reading(Some(999.96), "Hz"), "1.000 kHz");
        assert_eq!(reading(Some(0.0), "V"), "0.000 V");
        assert_eq!(reading(None, "V"), "– –");
        assert_eq!(reading(Some(f64::NAN), "V"), "– –");
    }
}
