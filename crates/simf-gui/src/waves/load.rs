//! Results turned into plots for the viewer: each plot of a `.raw` file (SimF's or
//! LTspice's), or each analysis of a `.simr` file, becomes its signals and its runs, each
//! run a [`Table`].
//!
//! - A complex (AC) signal becomes two columns: its magnitude in dB and its phase in
//!   degrees ([`scale::decibels`], [`scale::degrees`]).
//! - A stepped plot is split into its runs where the axis returns to its first value
//!   ([`RawPlot::runs`]). The runs are named by the `.step` lines of an LTspice log of
//!   the same name beside the file when their count matches, else `run 1`, `run 2`….
//! - A sweep that runs downwards is turned round (the line drawn is the same).
//! - An operating point (and a `.tf`) has no axis: its points are listed, not drawn. So are
//!   the harmonics of a `.four` line.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use simf_core::{Dataset, FourierTable, Recording, Section, Signal, Stretch, Tape};
use simf_io::{RawData, RawPlot, is_results, read_raw, read_results};
use simf_netlist::{Run as SimRun, Simulation};

use super::scale;
use super::store::{BLOCK, Extremes, LIVE_BUDGET, Table};

/// What kind of analysis made a plot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlotKind {
    /// `.tran`.
    Transient,
    /// `.ac`: complex signals, shown as dB and degrees.
    Ac,
    /// `.dc` (and any other swept plot).
    Sweep,
    /// `.op`, `.tf`, or the harmonics of a `.four`: no axis, a list of values.
    OperatingPoint,
}

/// One signal of a plot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignalInfo {
    /// Its name, such as `V(out)`.
    pub name: String,
    /// Its unit, such as `V`, `A`, `s` or `Hz`, or empty.
    pub unit: String,
}

/// One run of a plot: the whole plot, or one step of a `.step`.
#[derive(Debug, Clone, PartialEq)]
pub struct Run {
    /// Its name (`r=2k`, `run 3`), empty for a plot without steps.
    pub label: String,
    /// Its points: one table with a column per signal; in a live run, which may have
    /// very many of which few signals move at once, a table of its own for each.
    /// [`table_of`](Run::table_of) finds a column in either.
    tables: Vec<Table>,
    /// How many points it keeps: a live run's only.
    limits: Option<Limits>,
    /// What a live run's points were made from.
    tapes: Tapes,
}

/// The newest pieces of a live run as the engine noted them. The tables have only the lowest and
/// the highest values of what was played from stored waveforms: every point of it is here.
#[derive(Debug, Clone, Default)]
struct Tapes {
    /// In time order, one right after another.
    pieces: VecDeque<Arc<Tape>>,
    /// By column of the run: the signal in the pieces.
    order: Vec<usize>,
    /// How many numbers each piece held when it was last counted, and all of them together.
    sizes: VecDeque<usize>,
    stored: usize,
    /// The piece to count next.
    next: usize,
    /// How many were counted since a test last looked.
    #[cfg(test)]
    counted: usize,
}

/// How many numbers a live run's pieces hold at most: about 128 MB. (A piece that came to hold more
/// is noticed when it is counted again, see [`COUNTED`].)
const TAPES: usize = 1 << 24;

/// How many of the pieces are counted again when one comes. Counting one looks at every waveform
/// it was played from: all of them at once took the window up to a tenth of a second.
const COUNTED: usize = 16;

/// The most points a [`Run::close_up`] has.
const CLOSE_UP: usize = 1 << 18;

/// A stop with at most this many points before it has them in the tables as they are.
const FEW: usize = 3;

impl PartialEq for Tapes {
    /// Whether they are the same pieces.
    fn eq(&self, other: &Self) -> bool {
        self.order == other.order
            && self.pieces.len() == other.pieces.len()
            && (self.pieces.iter().zip(&other.pieces)).all(|(a, b)| Arc::ptr_eq(a, b))
    }
}

impl Tapes {
    /// Adds a piece, and forgets the oldest ones while they hold more than `most` numbers.
    fn push(&mut self, tape: Tape, order: Vec<usize>, most: usize) {
        if order != self.order {
            *self = Self {
                order,
                ..Self::default()
            };
        }
        // What a piece holds may be more than when it came: a waveform it shared with the engine
        // or with an older piece is its own now. So all are counted again, a few at a time.
        for _ in 0..COUNTED.min(self.pieces.len()) {
            self.next %= self.pieces.len();
            let size = self.count(&self.pieces[self.next].clone());
            self.stored = self.stored - self.sizes[self.next] + size;
            self.sizes[self.next] = size;
            self.next += 1;
        }
        let size = self.count(&tape);
        self.stored += size;
        self.sizes.push_back(size);
        self.pieces.push_back(Arc::new(tape));
        while self.stored > most && self.pieces.len() > 1 {
            self.pieces.pop_front();
            self.stored -= self.sizes.pop_front().unwrap_or(0);
            self.next = self.next.saturating_sub(1);
        }
    }

    /// How many numbers `piece` holds now.
    fn count(&mut self, piece: &Tape) -> usize {
        #[cfg(test)]
        {
            self.counted += 1;
        }
        piece.stored()
    }

    /// The pieces with the points over `a ≤ x ≤ b` and the one on each side, if they are all
    /// here.
    fn around(&self, a: f64, b: f64) -> Option<impl Iterator<Item = &Tape>> {
        let ends = |k: usize| self.pieces[k].end().unwrap_or(f64::INFINITY);
        let count = self.pieces.len();
        let find = |t: f64| {
            let (mut low, mut high) = (0, count);
            while low < high {
                let middle = usize::midpoint(low, high);
                if ends(middle) < t {
                    low = middle + 1;
                } else {
                    high = middle;
                }
            }
            low
        };
        let (from, to) = (find(a), (find(b) + 1).min(count));
        let whole = self
            .pieces
            .get(from)?
            .start()
            .is_some_and(|start| start <= a);
        if from == 0 && !whole {
            return None;
        }
        let pieces = self.pieces.range(from.saturating_sub(1)..to);
        Some(pieces.map(|piece| &**piece))
    }
}

/// A piece of a live run, ready to be added to it.
#[derive(Debug)]
pub(super) struct Strip {
    /// By column of the run.
    tables: Vec<Table>,
    tape: Tape,
    order: Vec<usize>,
}

impl Strip {
    /// Makes the points `more` ready for a live run whose signals are `signals`: what the
    /// engine solved as it is, and of what it played the lowest and the highest values up to
    /// each stop. Signals are matched by name. In a `long` run, which thins its tables again and
    /// again, a signal with many points here gets the lowest and the highest values of longer
    /// stretches: it would lose the others soon, and the pieces themselves have them for a
    /// closer look.
    pub(super) fn new(signals: &[SignalInfo], more: Tape, long: bool) -> Result<Self, String> {
        let solved = more.solved();
        let order: Vec<usize> = signals
            .iter()
            .enumerate()
            .map(|(k, s)| {
                // Nearly always in the same order.
                let same = solved
                    .tracks()
                    .get(k)
                    .filter(|other| other.name() == s.name);
                let find = || {
                    let mut tracks = solved.tracks().iter();
                    tracks.position(|t| t.name().eq_ignore_ascii_case(&s.name))
                };
                same.map(|_| k)
                    .or_else(find)
                    .ok_or_else(|| format!("the points have no {}", s.name))
            })
            .collect::<Result<_, _>>()?;
        let mut tables = vec![Table::empty(1); order.len()];
        let (Some(start), Some(end)) = (more.start(), more.end()) else {
            return Ok(Self {
                tables,
                tape: more,
                order,
            });
        };
        if let Some(table) = tables.first() {
            table
                .check_times(solved.times())
                .map_err(|e| e.to_string())?;
        }
        // By signal of the points: the column.
        let mut columns = vec![None; solved.tracks().len()];
        for (column, &signal) in order.iter().enumerate() {
            columns[signal] = Some(column);
        }
        // The time of the last point looked at.
        let mut since = start;
        let mut spans = vec![0; order.len()];
        let mut adders: Vec<_> = tables.iter_mut().map(Table::adder).collect();
        for section in more.sections() {
            match section {
                Section::Solved(points) => {
                    let times = solved.times();
                    since = times[points.end - 1];
                    for ((adder, &signal), place) in adders.iter_mut().zip(&order).zip(&mut spans) {
                        let track = &solved.tracks()[signal];
                        for (points, stretch) in track.stretches_in(points.clone(), place) {
                            match stretch {
                                Stretch::Values(values) => {
                                    for (&t, &value) in times[points].iter().zip(values) {
                                        adder.point(t, value);
                                    }
                                }
                                Stretch::Held(value) => {
                                    adder.point(times[points.start], value);
                                    adder.point(times[points.end - 1], value);
                                }
                            }
                        }
                    }
                }
                Section::Played(stops) => {
                    for at in stops {
                        let time = more.stop_time(at);
                        let span = more.span(at);
                        if let Some(levels) = more.levels(at) {
                            let from = span.map_or(time, |span| span.0);
                            for (adder, &signal) in adders.iter_mut().zip(&order) {
                                let level = levels[signal];
                                if adder.last().is_none_or(|v| v.to_bits() != level.to_bits()) {
                                    adder.hold(since);
                                    adder.point(from, level);
                                }
                            }
                        }
                        more.moving(at, |moving| {
                            let Some(column) = columns[moving.signal] else {
                                return;
                            };
                            let adder = &mut adders[column];
                            let still = adder
                                .last()
                                .is_some_and(|v| v.to_bits() == moving.end.to_bits());
                            let [min, max] = moving.range;
                            if still && (span.is_none() || (min == max && min == moving.end)) {
                                return;
                            }
                            adder.hold(since);
                            // (With no points of its own, it goes straight there.)
                            match span.filter(|_| min <= max) {
                                Some((first, last, count)) if count > FEW && first < last => {
                                    adder.block(first, last, moving.range);
                                }
                                Some(_) => {
                                    let (times, values) = more.between(at, moving.signal);
                                    for (t, value) in times.into_iter().zip(values) {
                                        adder.point(t, value);
                                    }
                                }
                                None => {}
                            }
                            adder.point(time, moving.end);
                        });
                        since = time;
                    }
                }
            }
        }
        adders.iter_mut().for_each(|adder| adder.hold(end));
        drop(adders);
        if long {
            tables.iter_mut().for_each(Table::condense);
        }
        Ok(Self {
            tables,
            tape: more,
            order,
        })
    }
}

/// The points of a signal over some interval: those a run keeps, or made again for it.
#[derive(Debug, Clone)]
pub enum Lines<'a> {
    /// A run's table, and the signal's column in it.
    Kept(&'a Table, usize),
    /// A table of its own.
    CloseUp(Table),
}

impl Lines<'_> {
    /// The table with the points, and the signal's column in it.
    pub fn table(&self) -> (&Table, usize) {
        match self {
            Lines::Kept(table, column) => (table, *column),
            Lines::CloseUp(table) => (table, 0),
        }
    }
}

/// How many points a live run keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Limits {
    /// Those of all its signals together.
    pub(super) all: usize,
    /// Those of any one of them.
    pub(super) each: usize,
    /// The numbers of the pieces they were made from.
    pub(super) tapes: usize,
}

impl Run {
    /// A run whose points are all in `table`. Signal `s` is column `s`, or, in an AC plot,
    /// columns `2s` (dB) and `2s + 1` (degrees).
    pub fn new(label: String, table: Table) -> Self {
        Self {
            label,
            tables: vec![table],
            limits: None,
            tapes: Tapes::default(),
        }
    }

    /// The table that holds the points of column `column` (see [`Plot::columns`]), and which
    /// of its columns that is.
    pub fn table_of(&self, column: usize) -> (&Table, usize) {
        match &self.tables[..] {
            [all] => (all, column),
            each => (&each[column], 0),
        }
    }

    /// The points of column `column` over `a ≤ x ≤ b`, and the one on each side, to be read one
    /// by one: every point where they were not kept in the table as they were but
    /// can still be made again, and are not too many.
    pub fn lines(&self, column: usize, a: f64, b: f64) -> Lines<'_> {
        let (table, place) = self.table_of(column);
        if self.is_live()
            && table.has_merged(a, b)
            && let Some(close) = self.close_up(column, a, b)
        {
            return Lines::CloseUp(close);
        }
        Lines::Kept(table, place)
    }

    fn close_up(&self, column: usize, a: f64, b: f64) -> Option<Table> {
        let (lo, hi) = self.x_range()?;
        let (a, b) = (a.clamp(lo, hi), b.clamp(lo, hi));
        let signal = *self.tapes.order.get(column)?;
        let mut left = CLOSE_UP;
        for piece in self.tapes.around(a, b)? {
            let solved = piece.solved().times();
            let within = solved.partition_point(|&t| t <= b) - solved.partition_point(|&t| t < a);
            left = left.checked_sub(within)?;
            let end = (piece.stop_from(b) + 1).min(piece.stops());
            for at in piece.stop_from(a)..end {
                left = left.checked_sub(piece.points_at(at))?;
            }
        }
        let (mut x, mut y) = (Vec::new(), Vec::new());
        for piece in self.tapes.around(a, b)? {
            let (times, values) = piece.series(&[signal], a, b);
            x.extend(times);
            y.extend(values.into_iter().flatten());
        }
        Table::new(x, vec![y]).ok()
    }

    /// What the line of column `column` does over `a ≤ x ≤ b` ([`Table::extremes`]).
    pub fn extremes(&self, column: usize, a: f64, b: f64) -> Option<Extremes> {
        let lines = self.lines(column, a, b);
        let (table, place) = lines.table();
        let all = table.extremes(place, a, b)?;
        if !self.is_live() || !table.has_merged(a, b) {
            return Some(all);
        }
        // Too many to make them all: only those at both ends, up to a stop, whose point is in
        // the table.
        let (lo, hi) = self.x_range()?;
        let (a, b) = (a.max(lo), b.min(hi));
        let ends = || {
            let first = self.tapes.around(a, a)?.last()?;
            let from =
                first.stop_time((first.stop_from(a) < first.stops()).then(|| first.stop_from(a))?);
            let last = self.tapes.around(b, b)?.last()?;
            let to = last.stop_time(last.stop_from(b).checked_sub(1)?);
            if from > to {
                return None;
            }
            let start = self.close_up(column, a, from)?.extremes(0, a, from)?;
            let end = self.close_up(column, to, b)?.extremes(0, to, b)?;
            let middle = table.extremes(place, from, to)?;
            Some(Extremes {
                first: start.first,
                last: end.last,
                min: start.min.min(middle.min).min(end.min),
                max: start.max.max(middle.max).max(end.max),
            })
        };
        Some(ends().unwrap_or(all))
    }

    /// Its tables: one, or for a live run one per signal.
    pub fn tables(&self) -> &[Table] {
        &self.tables
    }

    pub(super) fn tables_mut(&mut self) -> &mut [Table] {
        &mut self.tables
    }

    /// The first and last value of the axis.
    pub fn x_range(&self) -> Option<(f64, f64)> {
        // (Every signal of a live run has its first point and its last.)
        self.tables.first()?.x_range()
    }

    /// Whether it is a live run's: of a stretch where a signal keeps its value it has only the
    /// ends.
    pub fn is_live(&self) -> bool {
        self.limits.is_some()
    }

    /// Makes it a live run's, with no points: a table for each of `signals` signals.
    fn go_live(&mut self, signals: usize) {
        // Tables that grow alike would all move to larger memory in the same frame: each
        // starts with a little more than the one before.
        self.tables = (0..signals)
            .map(|k| Table::empty(1).with_room_for(256 + 256 * k / signals))
            .collect();
        self.limits = Some(Limits {
            all: LIVE_POINTS,
            each: LIVE_BUDGET,
            tapes: TAPES,
        });
    }

    #[cfg(test)]
    pub(super) fn set_limits(&mut self, limits: Limits) {
        self.limits = Some(limits);
    }

    /// Adds the points `more` of a live run whose signals are `signals`, without thinning.
    /// When they are refused, none is added.
    pub(super) fn append(&mut self, signals: &[SignalInfo], more: Tape) -> Result<(), String> {
        self.add(Strip::new(signals, more, false)?)
    }

    /// As [`append`](Self::append), with most of the work done.
    pub(super) fn add(&mut self, strip: Strip) -> Result<(), String> {
        let Some(start) = strip.tape.start() else {
            return Ok(());
        };
        if let Some(table) = self.tables.first() {
            table.check_times(&[start]).map_err(|e| e.to_string())?;
        }
        for (table, more) in self.tables.iter_mut().zip(&strip.tables) {
            table.join(more);
        }
        let most = self.limits.map_or(TAPES, |limits| limits.tapes);
        self.tapes.push(strip.tape, strip.order, most);
        Ok(())
    }

    /// The most points a signal may keep now, if the run has too many: those of the signals with
    /// more are to be thinned. The signals with few points keep them all, and the others
    /// share what is left. When it is the limit of all that is passed, a quarter of it is free
    /// again afterwards.
    pub(super) fn excess(&self) -> Option<usize> {
        let limits = self.limits?;
        let mut lengths: Vec<usize> = self.tables.iter().map(Table::len).collect();
        let longest = lengths.iter().copied().max()?;
        if longest <= limits.each && lengths.iter().sum::<usize>() <= limits.all {
            return None;
        }
        lengths.sort_unstable();
        let mut left = limits.all / 4 * 3;
        let mut most = limits.each;
        for (k, &length) in lengths.iter().enumerate() {
            let share = left / (lengths.len() - k);
            if length > share {
                most = most.min(share);
                break;
            }
            left -= length;
        }
        let most = most.max(4 * BLOCK);
        (longest > most).then_some(most)
    }

    /// Thins it if it has too many points.
    fn thin(&mut self) {
        while let Some(most) = self.excess() {
            for table in self.tables.iter_mut().filter(|t| t.len() > most) {
                table.set_budget(most);
                table.thin_to_budget();
            }
        }
    }
}

/// One plot: an analysis's signals and runs.
#[derive(Debug, Clone, PartialEq)]
pub struct Plot {
    /// The `Plotname:` line, such as `Transient Analysis`.
    pub name: String,
    /// What made it.
    pub kind: PlotKind,
    /// The axis (time, frequency, the swept value); for an operating point, what names
    /// its points.
    pub axis: SignalInfo,
    /// Whether the axis starts logarithmic (an AC sweep by decades or octaves).
    pub log_axis: bool,
    /// The signals, the axis left out.
    pub signals: Vec<SignalInfo>,
    /// The runs, at least one unless `problem` says why not.
    pub runs: Vec<Run>,
    /// Why some or all runs could not be read.
    pub problem: Option<String>,
}

impl Plot {
    /// Whether the plot has several runs (a `.step`).
    pub fn is_stepped(&self) -> bool {
        self.runs.len() > 1
    }

    /// The columns of signal `s` in each run's table: one, or (AC) dB then degrees.
    pub fn columns(&self, s: usize) -> (usize, Option<usize>) {
        match self.kind {
            PlotKind::Ac => (2 * s, Some(2 * s + 1)),
            _ => (s, None),
        }
    }

    /// The first and last value of the axis over all runs.
    pub fn x_range(&self) -> Option<(f64, f64)> {
        self.runs
            .iter()
            .filter_map(Run::x_range)
            .reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
    }

    /// Finds a signal by name, ignoring case.
    pub fn signal(&self, name: &str) -> Option<usize> {
        self.signals
            .iter()
            .position(|s| s.name.eq_ignore_ascii_case(name))
    }
}

/// The plots of one file (or one simulation).
#[derive(Debug, Clone, PartialEq)]
pub struct Waves {
    /// Where they came from: the file, or the simulation's title.
    pub source: String,
    /// The file, if they came from one.
    pub path: Option<PathBuf>,
    /// The plots, in the file's order.
    pub plots: Vec<Plot>,
}

impl Waves {
    /// Reads a `.simr` file, or a `.raw` file and the `.step` lines of an LTspice log beside
    /// it.
    pub fn open(path: &Path) -> Result<Self, String> {
        let bytes = std::fs::read(path).map_err(|e| format!("cannot read the file: {e}"))?;
        let source: String = path.file_name().map_or_else(
            || path.display().to_string(),
            |n| n.to_string_lossy().into(),
        );
        if is_results(&bytes) {
            let results = read_results(&bytes).map_err(|e| e.to_string())?;
            let runs: Vec<SimRun> = results
                .runs
                .into_iter()
                .map(|run| SimRun {
                    step: run.step,
                    datasets: run.datasets,
                    fourier: run.fourier,
                })
                .collect();
            return Ok(Self {
                path: Some(path.to_path_buf()),
                ..Self::from_runs(&runs, &source)
            });
        }
        let raw = read_raw(&bytes).map_err(|e| e.to_string())?;
        let labels = log_beside(path)
            .map(|text| step_labels(&text))
            .unwrap_or_default();
        Ok(Self {
            source,
            path: Some(path.to_path_buf()),
            plots: raw.iter().map(|p| plot(p, &labels)).collect(),
        })
    }

    /// The results of one simulation (one analysis, no steps).
    pub fn from_dataset(dataset: &Dataset, source: &str) -> Self {
        Self {
            source: source.to_string(),
            path: None,
            plots: vec![plot(&RawPlot::from_dataset(dataset, source), &[])],
        }
    }

    /// A live run's results so far: its first points (`first`, a transient), in a plot
    /// which keeps at most [`LIVE_POINTS`] points, and [`LIVE_BUDGET`] of each signal, as
    /// more are pushed.
    pub fn live(first: &Dataset, source: &str) -> Self {
        let mut waves = Self::from_dataset(first, source);
        if let Some(points) = Recording::from_dataset(first) {
            waves.go_live(points.into());
        }
        waves
    }

    /// As [`live`](Waves::live), from the engine's notes of the first points.
    pub fn live_from(first: Tape, source: &str) -> Self {
        let mut waves = Self::from_dataset(&first.clone().into_dataset(), source);
        waves.go_live(first);
        waves
    }

    fn go_live(&mut self, first: Tape) {
        if let [plot] = &mut self.plots[..]
            && let [run] = &mut plot.runs[..]
        {
            run.go_live(plot.signals.len());
            if let Err(e) = run.append(&plot.signals, first) {
                plot.problem = Some(e);
            }
        }
    }

    /// Adds a live run's next points (`more`, with the signals of the first) to the
    /// end of its plot. Signals are matched by name.
    pub fn push(&mut self, more: &Dataset) -> Result<(), String> {
        let plot = self
            .plots
            .first_mut()
            .ok_or_else(|| "no plot to add points to".to_string())?;
        let run = plot
            .runs
            .first_mut()
            .filter(|run| run.is_live())
            .ok_or_else(|| "no live run to add points to".to_string())?;
        let more = Recording::from_dataset(more)
            .ok_or_else(|| "the points are not a transient's".to_string())?;
        run.append(&plot.signals, more.into())?;
        run.thin();
        Ok(())
    }

    /// The results of a simulation: a plot per analysis, in the netlist's order, whose
    /// runs are those of its `.step` lines, named as SimF names them (`r=2000`); then one
    /// per signal of its `.four` lines, a list of harmonics.
    pub fn from_simulation(simulation: &Simulation, source: &str) -> Self {
        Self::from_runs(&simulation.runs, source)
    }

    /// [`Waves::from_simulation`], from its runs.
    fn from_runs(runs: &[SimRun], source: &str) -> Self {
        let analyses = runs.first().map_or(0, |r| r.datasets.len());
        let stepped = runs.first().is_some_and(|r| !r.step.is_empty());
        let labels: Vec<String> = if stepped {
            runs.iter().map(SimRun::label).collect()
        } else {
            Vec::new()
        };
        let mut plots: Vec<Plot> = (0..analyses)
            .map(|index| {
                let raw = |run: &SimRun| RawPlot::from_dataset(&run.datasets[index], source);
                let first = &runs[0];
                // A file may say anything: runs that do not hold the same are not shown
                // as one plot.
                if let Some(other) = runs.iter().position(|r| {
                    r.datasets
                        .get(index)
                        .is_none_or(|d| !alike(d, &first.datasets[index]))
                }) {
                    let mut only = plot(&raw(first), &[]);
                    only.runs.truncate(1);
                    only.problem = Some(format!(
                        "run {} does not have the same signals as the first",
                        other + 1
                    ));
                    return only;
                }
                if first.datasets[index].analysis.is_one_point() {
                    // One point per run, listed with the run's label.
                    let points: Vec<RawPlot> = runs.iter().map(raw).collect();
                    return match RawPlot::stepped(points) {
                        Ok(joined) => plot(&joined, &labels),
                        Err(e) => Plot {
                            problem: Some(e.to_string()),
                            ..plot(&raw(first), &[])
                        },
                    };
                }
                // Each run is a plot of its own; their runs are put together, so a run
                // never depends on where its axis returns to its first value.
                let mut joined = plot(&raw(first), &[]);
                joined.runs.truncate(1);
                for (r, run) in runs.iter().enumerate().skip(1) {
                    let one = plot(&raw(run), &[]);
                    if let Some(problem) = one.problem {
                        joined.problem = Some(problem);
                    }
                    joined.runs.extend(one.runs.into_iter().take(1));
                    debug_assert_eq!(joined.runs.len(), r + 1);
                }
                if stepped {
                    for (run, label) in joined.runs.iter_mut().zip(&labels) {
                        run.label = label.clone();
                    }
                }
                joined
            })
            .collect();
        let tables = runs.first().map_or(0, |r| r.fourier.len());
        plots.extend((0..tables).map(|k| {
            let of_runs: Vec<&FourierTable> =
                runs.iter().filter_map(|r| r.fourier.get(k)).collect();
            harmonics(&of_runs, &labels)
        }));
        Self {
            source: source.to_string(),
            path: None,
            plots,
        }
    }
}

/// The points of all its signals together that a live run keeps at most: 12 Mi, 192 MiB of
/// numbers (each its time and its value). (More memory is used while the run goes on: the
/// pyramid, the points that wait, and the tables just thinned, whose memory the next
/// thinning uses.)
pub const LIVE_POINTS: usize = 3 << 22;

/// The text of the LTspice log that goes with a raw file: `x.log` for `x.raw`, and for
/// the operating point LTspice writes beside a transient, `x.op.raw`, also `x.log`.
fn log_beside(path: &Path) -> Option<String> {
    let mut candidates = vec![path.with_extension("log")];
    if let Some(stem) = path.file_stem().and_then(|s| s.to_str())
        && let Some(base) = stem.strip_suffix(".op")
    {
        candidates.push(path.with_file_name(format!("{base}.log")));
    }
    let bytes = candidates.iter().find_map(|p| std::fs::read(p).ok())?;
    Some(decode(&bytes))
}

/// Log text, written by LTspice in UTF-8 or (older versions) UTF-16LE.
pub(crate) fn decode(bytes: &[u8]) -> String {
    let nuls = bytes.iter().filter(|&&b| b == 0).count();
    if bytes.len() >= 2 && nuls * 4 > bytes.len() {
        let units: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        String::from_utf16_lossy(&units)
            .trim_start_matches('\u{feff}')
            .to_string()
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    }
}

/// The runs a log names, in order: what follows `.step` on each of its `.step` lines
/// (`r=316.227766016838`).
pub fn step_labels(log: &str) -> Vec<String> {
    log.lines()
        .filter_map(|line| line.trim().strip_prefix(".step "))
        .map(|rest| rest.trim().to_string())
        .collect()
}

/// A unit from a raw file's variable type.
fn unit(kind: &str) -> &'static str {
    let kind = kind.to_ascii_lowercase();
    if kind == "voltage-density" {
        "V/√Hz"
    } else if kind == "current-density" {
        "A/√Hz"
    } else if kind == "impedance" {
        "Ω"
    } else if kind == "admittance" {
        "S"
    } else if kind.contains("current") {
        "A"
    } else if kind.contains("voltage") {
        "V"
    } else if kind == "time" {
        "s"
    } else if kind == "frequency" {
        "Hz"
    } else {
        ""
    }
}

fn info(variable: &simf_io::RawVariable) -> SignalInfo {
    SignalInfo {
        name: variable.name.clone(),
        unit: unit(&variable.kind).to_string(),
    }
}

/// One plot of a raw file, its runs named by `labels` when their count matches.
pub fn plot(raw: &RawPlot, labels: &[String]) -> Plot {
    let complex = matches!(raw.data, RawData::Complex(_));
    let name = raw.plotname.clone();
    let lower = name.to_ascii_lowercase();
    let kind = if lower.contains("operating point") || lower == "transfer function" {
        PlotKind::OperatingPoint
    } else if complex || lower.contains("ac analysis") {
        PlotKind::Ac
    } else if lower.contains("transient") {
        PlotKind::Transient
    } else {
        PlotKind::Sweep
    };
    let mut result = Plot {
        name,
        kind,
        axis: SignalInfo {
            name: "point".into(),
            unit: String::new(),
        },
        log_axis: false,
        signals: Vec::new(),
        runs: Vec::new(),
        problem: None,
    };
    if raw.variables.is_empty() {
        result.problem = Some("the plot has no variables".into());
        return result;
    }
    if kind == PlotKind::OperatingPoint {
        operating_point(raw, labels, &mut result);
        return result;
    }

    result.axis = info(&raw.variables[0]);
    result.signals = raw.variables[1..].iter().map(info).collect();
    // A decade sweep (AC, or real like .noise) opens with a logarithmic x axis.
    result.log_axis = raw.has_flag("log");
    let ranges = raw.runs();
    let count = ranges.len();
    let named = labels.len() == count && count > 1;
    for (r, range) in ranges.into_iter().enumerate() {
        let (x, columns): (Vec<f64>, Vec<Vec<f64>>) = match &raw.data {
            RawData::Real(data) => (
                data[0][range.clone()].to_vec(),
                data[1..]
                    .iter()
                    .map(|c| c[range.clone()].to_vec())
                    .collect(),
            ),
            RawData::Complex(data) => (
                data[0][range.clone()].iter().map(|z| z.re).collect(),
                data[1..]
                    .iter()
                    .flat_map(|c| {
                        let z = &c[range.clone()];
                        [
                            z.iter().map(|z| scale::decibels(z.re, z.im)).collect(),
                            z.iter().map(|z| scale::degrees(z.re, z.im)).collect(),
                        ]
                    })
                    .collect(),
            ),
        };
        let label = if named {
            labels[r].clone()
        } else if count > 1 {
            format!("run {}", r + 1)
        } else {
            String::new()
        };
        match table(x, columns) {
            Ok(table) => result.runs.push(Run::new(label, table)),
            Err(e) => {
                let which = if label.is_empty() {
                    String::new()
                } else {
                    format!(" ({label})")
                };
                result.problem = Some(format!("{}{which}: {e}", result.axis.name));
            }
        }
    }
    result
}

/// Whether two runs' results of an analysis have the same signals.
fn alike(a: &Dataset, b: &Dataset) -> bool {
    let shape = |s: &Signal| (s.name.clone(), s.kind, s.is_complex());
    a.analysis == b.analysis
        && a.axis.as_ref().map(shape) == b.axis.as_ref().map(shape)
        && a.signals.iter().map(shape).eq(b.signals.iter().map(shape))
}

/// The harmonics of one signal of a `.four` line, listed as an operating point is: one
/// point for each run (`runs`, at least one, whose names are `labels` if it is stepped).
/// A `.step` may change the frequency, which is then not in the names, and the number of
/// harmonics: a run without one has no value there.
fn harmonics(runs: &[&FourierTable], labels: &[String]) -> Plot {
    let first = runs[0];
    let info = |name: String, unit: &str| SignalInfo {
        name,
        unit: unit.to_string(),
    };
    let unit = if first.signal.starts_with(['i', 'I']) {
        "A"
    } else {
        "V"
    };
    let same = runs
        .iter()
        .all(|t| t.fourier.frequency == first.fourier.frequency);
    let frequency = |n: usize| scale::engineering(first.fourier.frequency * n as f64, "Hz");
    let count = runs.iter().map(|t| t.fourier.harmonics.len()).max();
    let count = count.unwrap_or(0);
    let mut signals = vec![info("mean value".into(), unit)];
    for n in 1..=count {
        let at = if same {
            format!(" ({})", frequency(n))
        } else {
            String::new()
        };
        signals.push(info(format!("harmonic {n}{at}"), unit));
        signals.push(info(format!("phase {n}"), "°"));
    }
    signals.push(info("total harmonic distortion".into(), "%"));
    let values = |table: &FourierTable| -> Vec<Vec<f64>> {
        let f = &table.fourier;
        std::iter::once(f.dc)
            .chain((0..count).flat_map(|k| {
                f.harmonics
                    .get(k)
                    .map_or([f64::NAN; 2], |h| [h.amplitude, h.phase])
            }))
            .chain([f.distortion().map_or(f64::NAN, |d| 100.0 * d)])
            .map(|v| vec![v])
            .collect()
    };
    Plot {
        name: if same {
            format!("Fourier of {} at {}", first.signal, frequency(1))
        } else {
            format!("Fourier of {}", first.signal)
        },
        kind: PlotKind::OperatingPoint,
        axis: info("point".into(), ""),
        log_axis: false,
        signals,
        runs: runs
            .iter()
            .enumerate()
            .map(|(r, table)| {
                Run::new(
                    labels.get(r).cloned().unwrap_or_default(),
                    Table::new(vec![0.0], values(table)).expect("one point"),
                )
            })
            .collect(),
        problem: None,
    }
}

/// A table of one run, turned round if its axis runs downwards.
fn table(mut x: Vec<f64>, mut columns: Vec<Vec<f64>>) -> Result<Table, String> {
    if x.len() > 1 && x[0] > x[x.len() - 1] {
        x.reverse();
        for c in &mut columns {
            c.reverse();
        }
    }
    Table::new(x, columns).map_err(|e| e.to_string())
}

/// An operating point: one point per step. A stepped one from LTspice or SimF has the
/// stepped quantity first (type `param`): it names the points and is not a signal.
fn operating_point(raw: &RawPlot, labels: &[String], result: &mut Plot) {
    let RawData::Real(data) = &raw.data else {
        result.problem = Some("an operating point with complex values".into());
        return;
    };
    let points = raw.points();
    let param = raw.variables[0].kind.eq_ignore_ascii_case("param") && raw.variables.len() > 1;
    let first = usize::from(param);
    result.signals = raw.variables[first..].iter().map(info).collect();
    let columns: Vec<Vec<f64>> = data[first..].to_vec();
    if param {
        result.axis = info(&raw.variables[0]);
    }
    let point_label = |p: usize| {
        if labels.len() == points && points > 1 {
            labels[p].clone()
        } else if param {
            format!("{}={}", raw.variables[0].name, data[0][p])
        } else if points > 1 {
            format!("point {}", p + 1)
        } else {
            String::new()
        }
    };
    // The first column names one quantity: with a second `.step`, the same name
    // comes back; the point number tells them apart.
    let mut names: Vec<String> = (0..points).map(point_label).collect();
    let repeated = (0..points).any(|p| names[..p].contains(&names[p]));
    if repeated {
        for (p, name) in names.iter_mut().enumerate() {
            *name = format!("point {}: {name}", p + 1);
        }
    }
    for p in 0..points {
        let values = columns.iter().map(|c| vec![c[p]]).collect();
        let table = Table::new(vec![0.0], values).expect("one point");
        result.runs.push(Run::new(names[p].clone(), table));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signals_share_the_points_of_a_live_run() {
        // The most a signal may keep, for tables of these lengths.
        let most = |all: usize, each: usize, lengths: &[usize]| {
            let mut run = Run::new(String::new(), Table::empty(0));
            run.go_live(0);
            run.limits = Some(Limits {
                all,
                each,
                tapes: 0,
            });
            let table = |n: usize| {
                Table::new((0..n).map(|k| k as f64).collect(), vec![vec![0.0; n]]).unwrap()
            };
            run.tables = lengths.iter().map(|&n| table(n)).collect();
            run.excess()
        };
        assert_eq!(most(4000, 2000, &[2000, 1000, 1000]), None);
        // One over its own limit.
        assert_eq!(most(40_000, 2000, &[2001, 10, 10]), Some(2000));
        // Over the limit of all: 3000 to share. The two short ones keep theirs, 400 in all.
        assert_eq!(most(4000, 4000, &[100, 3000, 2000, 300]), Some(1300));
        // One long, one nearly as long as its share: only the long one is thinned.
        assert_eq!(most(4000, 4000, &[2900, 1400]), Some(1600));
        assert_eq!(most(4000, 4000, &[1001; 4]), Some(750));
        // Never below what a table can be thinned to, and never without end.
        assert_eq!(most(100, 100, &[70, 70]), Some(4 * BLOCK));
        assert_eq!(most(100, 100, &[60, 60]), None);
    }

    #[test]
    fn a_new_piece_has_only_a_few_of_the_others_counted() {
        use simf_core::{AnalysisKind, Signal, SignalKind};
        // A piece of `n` points of one signal: 2 n numbers.
        let piece = |n: usize| -> Tape {
            let mut time = Signal::new("time", SignalKind::Time);
            time.values = (0..n).map(|k| k as f64).collect();
            let mut v = Signal::new("V(a)", SignalKind::Voltage);
            v.values = (0..n).map(|k| k as f64).collect();
            let data = Dataset {
                analysis: AnalysisKind::Transient,
                axis: Some(time),
                signals: vec![v],
                events: Vec::new(),
            };
            Recording::from_dataset(&data).unwrap().into()
        };
        let mut tapes = Tapes::default();
        for _ in 0..500 {
            tapes.push(piece(10), vec![0], 10_000);
        }
        assert_eq!((tapes.pieces.len(), tapes.stored), (500, 10_000));
        // One as large as 300 of them: the oldest 300 go, and the window does not wait for all
        // the others to be counted 300 times. (Only what `count` counts is seen here: nothing else
        // may ask a piece for its size while the window waits.)
        tapes.counted = 0;
        tapes.push(piece(3000), vec![0], 10_000);
        assert_eq!((tapes.pieces.len(), tapes.stored), (201, 10_000));
        assert!(tapes.counted <= COUNTED + 1, "{} counted", tapes.counted);
        // A size that is no longer right is found within one round.
        tapes.sizes[150] = 1;
        tapes.stored -= 19;
        for _ in 0..201_usize.div_ceil(COUNTED) {
            tapes.push(piece(1), vec![0], 20_000);
        }
        // Also while each new piece makes an old one go: none is passed over.
        let most = tapes.stored;
        tapes.sizes.iter_mut().for_each(|size| *size -= 1);
        tapes.stored -= tapes.sizes.len();
        for _ in 0..tapes.pieces.len().div_ceil(COUNTED) {
            tapes.push(piece(10), vec![0], most);
        }
        let sizes: Vec<usize> = tapes.pieces.iter().map(|p| p.stored()).collect();
        assert_eq!(tapes.sizes, sizes);
        assert_eq!(tapes.stored, sizes.iter().sum::<usize>());
    }

    #[test]
    fn a_close_up_has_no_more_points_than_it_may() {
        use simf_core::{AnalysisKind, Signal, SignalKind};
        let n = CLOSE_UP + 1000;
        let mut time = Signal::new("time", SignalKind::Time);
        time.values = (0..n).map(|k| k as f64).collect();
        let mut v = Signal::new("V(a)", SignalKind::Voltage);
        v.values = (0..n).map(|k| f64::from(k as u8 % 7)).collect();
        let data = Dataset {
            analysis: AnalysisKind::Transient,
            axis: Some(time),
            signals: vec![v],
            events: Vec::new(),
        };
        let signals = [SignalInfo {
            name: "V(a)".into(),
            unit: "V".into(),
        }];
        let mut run = Run::new(String::new(), Table::empty(0));
        run.go_live(1);
        run.limits = Some(Limits {
            all: 1 << 16,
            each: 1 << 16,
            tapes: TAPES,
        });
        let points = Recording::from_dataset(&data).unwrap();
        run.append(&signals, points.into()).unwrap();
        run.thin();
        let of = |a: f64, b: f64| match run.lines(0, a, b) {
            Lines::CloseUp(table) => table.len(),
            Lines::Kept(..) => 0,
        };
        assert_eq!(of(0.0, n as f64), 0);
        assert!((1000..1010).contains(&of(500.5, 1500.5)));
    }

    #[test]
    fn step_lines_of_a_log() {
        let log = "LTspice 26.0.2\n\n.step r=100\nsolver = Normal\n.OP point found.\n\n\
                   .step r=316.227766016838\n  .step r=1000 c=1n \n.stepped not\n";
        assert_eq!(
            step_labels(log),
            ["r=100", "r=316.227766016838", "r=1000 c=1n"]
        );
    }

    #[test]
    fn utf16_logs_are_read() {
        let text = "\u{feff}.step r=1\n.step r=2\n";
        let bytes: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert_eq!(step_labels(&decode(&bytes)), ["r=1", "r=2"]);
        assert_eq!(decode(b".step x=1"), ".step x=1");
    }

    #[test]
    fn units_from_variable_types() {
        assert_eq!(unit("voltage"), "V");
        assert_eq!(unit("device_current"), "A");
        assert_eq!(unit("subckt_current"), "A");
        assert_eq!(unit("time"), "s");
        assert_eq!(unit("frequency"), "Hz");
        assert_eq!(unit("param"), "");
        assert_eq!(unit("voltage-density"), "V/√Hz");
        assert_eq!(unit("current-density"), "A/√Hz");
        assert_eq!(unit("impedance"), "Ω");
        assert_eq!(unit("admittance"), "S");
    }

    #[test]
    fn a_downward_sweep_is_turned_round() {
        let t = table(vec![3.0, 2.0, 1.0], vec![vec![30.0, 20.0, 10.0]]).unwrap();
        assert_eq!(t.x(), [1.0, 2.0, 3.0]);
        assert_eq!(t.y(0), [10.0, 20.0, 30.0]);
        assert!(table(vec![1.0, 3.0, 2.0], vec![vec![0.0; 3]]).is_err());
    }
}
