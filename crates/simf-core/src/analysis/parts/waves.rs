//! Waveforms of single parts, solved once and used again.
//!
//! A chip that sends a byte moves the same wire the same way hundreds of times. While
//! nothing but the edges of drivers happens, each part of the circuit has a clock of its own:
//! from an edge on, its **waveform** is solved alone, with its own steps, until it rests or
//! the next edge cuts it. When the same edge comes again from the same voltages, the stored
//! waveform is used again instead. The run then only stops where something happens: a
//! waveform crosses a threshold of a chip's input, or a chip changes a pin.
//!
//! What keeps this exact:
//! - A waveform is used again only if all it depends on is the same: what the part's drivers
//!   do, the states its devices read, the voltages of the sources around it, what its watches read and their thresholds,
//!   and its own voltages and currents at the start, within [`SAME`].
//! - What little the start differs is not forgotten: each waveform knows how a small change
//!   of its start changes the rest of it, and that is added where the waveform ends. So a slow
//!   part driven by fast edges neither drifts nor stops short of where it goes.
//! - An edge that cuts a waveform gets a time step solved to that very moment.
//! - The steps are held to a truncation error [`FINER`] times smaller than the options ask.
//! - A share of the waveforms used again is solved again and compared. If one does not
//!   agree, that part's are never used again.
//!
//! Whatever this does not cover (a source that moves, a device with a memory of its own, a
//! large part that moves, a rule that reads a voltage that moves) goes back to the common
//! time steps of [`super`], which take over at the last stop as after any corner.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use super::{Element, Parts, Role};
use crate::analysis::transient::{Transient, TransientRun};
use crate::analysis::{Driven, Point, Simulator, WatchCrossing, load_context, sample};
use crate::matrix::Use;
use crate::played::{Curve, Layout, PartLayout, Place, Played, Shape, SupplyLayout};
use crate::{
    Circuit, Integration, IntegrationMethod, Iteration, Mode, SimError, SimOptions, Solution,
};

/// The largest difference of a stored waveform's start, in volts or amperes: what Newton's
/// iterations leave open too (`vntol`), or less.
const SAME: f64 = 1e-7;
/// A waveform's steps are held to a truncation error this many times smaller than SPICE's
/// `trtol` lets through. With SPICE's, the time constant of an edge comes out some 4 % too
/// short; a waveform that is used again and again is worth the shorter steps. And the errors of
/// Gear2 all go the same way, where those of the trapezoidal rule partly cancel: with 500, the
/// average of a PWM through a filter as slow as its period still came out further off than with
/// the common steps.
const FINER: f64 = 4000.0;
/// The smallest charge that counts is this many times smaller than `chgtol`: with SPICE's, the
/// current into a small capacitor dies out some 0.3 % off.
const FINER_CHARGE: f64 = 10.0;
/// A waveform's longest step, as a part of the transient's: the error of Gear2 adds up to h²/3
/// times the third derivative, that of the trapezoidal rule to h²/12, so with half the step
/// they are the same.
const LONGEST: f64 = 0.5;
/// Where a part's unknowns only move by rounding any more, its steps may grow to this many times
/// that: in a short step, the rounding of a large capacitor's charge is a current that hides
/// whether the part rests.
const LONGER: f64 = 64.0;
/// How far rounding moves an unknown, in parts of it.
const STILL: f64 = 8.0 * f64::EPSILON;
/// The largest part whose waveforms are kept.
const LARGEST: usize = 12;
/// A waveform with more points than this is not going anywhere (an oscillator).
const MOST_POINTS: usize = 4096;
/// How many numbers the stored waveforms may hold before they are forgotten: 64 MB.
const MOST_STORED: usize = 8 << 20;
/// How many waveforms with the same key, from different starts, are looked through.
const MOST_ALIKE: usize = 32;
/// A line between two recorded points may miss a value by this part of `reltol` of its largest
/// size: with all of it, results read between the points were off by more than those of the
/// common steps, though the points themselves are closer.
const STRAIGHT: f64 = 0.5;
/// At most this many points in a row are left out of the record.
const MOST_HIDDEN: usize = 128;
/// How many cuts of one waveform are remembered.
const MOST_CUTS: usize = 16;
/// Cuts this close, in seconds, are one, but for the waveform's slope.
const SAME_CUT: f64 = 1e-13;
/// Nothing in a waveform moved at this many points in a row before it is tried for rest.
const QUIET_POINTS: u32 = 2;
/// At most this many retakes locate a crossing.
const MOST_RETAKES: u32 = 10;
/// The first stop with nothing to stop for comes this part of the largest step after something
/// happened, and each one after it twice as late as the one before: a run advanced in pieces,
/// into which somebody types, then never goes far past where it was asked to stop.
const FIRST_CALM: f64 = 1.0 / 1024.0;
/// The smallest step, relative to the tolerance of crossings.
const SMALLEST: f64 = 1e-9;
/// The shortest first step of a waveform, relative to the tolerance of crossings. Where a current
/// jumps at the edge, the error estimate of the first step looks back over the jump and lets no
/// step through, however short. This one is taken anyway: whatever it gets wrong is over in a
/// thousandth of the shortest time that counts. From the next on, the estimate knows the
/// rates after the jump.
const FIRST: f64 = 1e-3;

/// What of a circuit can be played from waveforms, and what is playing now.
#[derive(Debug, Default)]
pub(super) struct Waves {
    /// By part. Empty if nothing in the circuit can.
    homes: Vec<Home>,
    /// The rules that can fire with time alone.
    timers: Vec<usize>,
    /// By part.
    shelves: Vec<Shelf>,
    /// The waveform each part plays; none for a part at rest.
    voices: Vec<Option<Voice>>,
    /// Whether the run is played from waveforms now.
    pub(super) active: bool,
    /// The parts whose drivers changed since the last stop.
    pub(super) touched: Vec<usize>,
    /// Something changed that any part may depend on.
    pub(super) unsettled: bool,
    /// The stored waveforms may no longer hold.
    stale: bool,
    /// The parts whose devices' histories do not belong to the last point.
    dirty: Vec<bool>,
    /// Until when the sources and the parts left at rest stay as they are.
    until: f64,
    /// The last time every subsystem was advanced.
    synced: f64,
    /// The last time something happened or a stop came with nothing to stop for, and how long
    /// after it the next such stop comes.
    paced: f64,
    calm: f64,
    /// Whether every part was at rest at the last stop, before what changed there.
    still: bool,
    /// The value of every recorded signal where nothing moves, and how many points it has.
    level: Vec<f64>,
    /// How many numbers the waveforms hold.
    stored: usize,
    /// The place of each device's currents among all of them.
    offsets: Vec<usize>,
    /// By signal: where it is recorded.
    columns: Vec<Option<usize>>,
    /// By supply: where its current is recorded.
    supply_columns: Vec<Option<usize>>,
    /// How the run's journal finds each signal.
    layout: Option<Arc<Layout>>,
    /// Which parts are on each fixed node, and where in their `fixed`; by place in
    /// [`Parts::fixed`].
    loads: Vec<Vec<(usize, usize)>>,
    room: Room,
}

/// Memory that [`Simulator::record_waves`] uses again at every stop.
#[derive(Debug, Default)]
struct Room {
    /// The parts that moved, each with its waveform's points, when it started and which of them
    /// it played.
    played: Vec<(usize, Arc<Shape>, f64, Range<usize>)>,
    /// Their values at the stop, one part after the other.
    ends: Vec<f64>,
    /// What the parts at rest draw from each fixed node, and what all do.
    still: Vec<f64>,
    drawn: Vec<f64>,
}

/// What there is to know about a part beforehand.
#[derive(Debug, Default)]
struct Home {
    /// Its devices repeat, it is small, and neither a rule nor a subsystem follows it.
    can: bool,
    /// The drivers' outputs in it: device and output.
    outputs: Vec<(usize, usize)>,
    /// Its other devices whose equations can change with time.
    timed: Vec<usize>,
    /// The states its devices read.
    states: Vec<usize>,
    /// The watches that read one of its nodes, and the nodes of other parts that they read
    /// too.
    watches: Vec<(usize, usize)>,
    others: Vec<(usize, usize)>,
    /// The devices with a recorded current: the device, and how many it reports.
    metered: Vec<(usize, usize)>,
    /// The place of each of its fixed nodes among all of them.
    fixed: Vec<usize>,
    /// Where each value of a point is recorded: its unknowns, what it draws from the fixed
    /// nodes (never), and its devices' currents.
    columns: Vec<Option<usize>>,
}

/// The waveforms of a part.
#[derive(Debug, Default)]
struct Shelf {
    waves: Vec<Wave>,
    known: HashMap<Vec<u64>, Vec<usize>>,
    /// The waveform and the point its devices' histories are at.
    loaded: Option<(usize, usize)>,
    /// One of its waveforms could not be solved, or one did not repeat.
    barred: bool,
    refused: bool,
}

/// One waveform: what a part does from an edge on, as far as it was needed.
#[derive(Debug, Default)]
struct Wave {
    /// How many numbers a point has: the part's unknowns, what it draws, its currents, and
    /// what a change of each unknown at the start makes of each unknown there.
    stride: usize,
    times: Vec<f64>,
    values: Vec<f64>,
    /// Whether the point is recorded: without it, a line between its neighbours would miss.
    shown: Vec<bool>,
    /// The largest size of each value so far, without the changes.
    peaks: Vec<f64>,
    /// The charges and fluxes the changes make at the last two points, the last first.
    fluxes: [Vec<f64>; 2],
    /// The next step.
    next: f64,
    /// What its watches read at the last point.
    reads: Vec<bool>,
    crossings: Vec<Crossing>,
    /// For how many points nothing moved, how many to wait for the next trial of rest, and
    /// how many it waited last.
    quiet: u32,
    left: u32,
    waited: u32,
    /// Whether nothing moved at the last point but by rounding.
    still: bool,
    /// Once it came to rest after its last point: the values from then on.
    rest: Option<Vec<f64>>,
    /// Points solved where an edge cut it.
    cuts: Vec<(f64, Vec<f64>)>,
    /// How often it was used again.
    uses: u32,
    /// Its points as the run's journal has them, until there are more; and whether the last of
    /// them were solved for the voice that plays it now.
    shared: Option<Arc<Shape>>,
    fresh: bool,
}

/// A watch that crossed a threshold: where the waveform's point after it is, where it
/// crossed, which of the part's watches, and what it reads then.
#[derive(Debug, Clone, Copy)]
struct Crossing {
    stop: f64,
    at: f64,
    watch: usize,
    value: bool,
}

/// A waveform being played.
#[derive(Debug)]
struct Voice {
    wave: usize,
    /// When it started.
    from: f64,
    /// The next crossing and the next point to record.
    crossing: usize,
    point: usize,
    /// How much its start differed from the waveform's.
    change: Vec<f64>,
    /// What the part's drivers do in it: the level and the conductance of each output.
    drives: Vec<u64>,
}

impl Wave {
    fn last(&self) -> usize {
        self.times.len() - 1
    }

    /// Whether it is solved for `to` seconds from its start on, or is at rest by then.
    fn covers(&self, to: f64) -> bool {
        self.rest.is_some() || self.times[self.last()] >= to
    }

    /// The step's order that ended at point `k`: the first two have no history.
    fn order(k: usize) -> usize {
        if k >= 3 { 2 } else { 1 }
    }

    /// The step that ends at point `k`, or one of `step` from the point before it, with the
    /// two before that.
    fn steps(&self, k: usize, step: f64) -> [f64; 3] {
        let gap = |j: usize| {
            if j == 0 {
                step
            } else {
                self.times[j] - self.times[j - 1]
            }
        };
        [step, gap(k - 1), gap(k.saturating_sub(2))]
    }

    fn point(&self, k: usize) -> &[f64] {
        &self.values[k * self.stride..(k + 1) * self.stride]
    }

    fn curve(&self) -> Curve<'_> {
        Curve {
            times: &self.times,
            values: &self.values,
            stride: self.stride,
            base: 0,
            last: self.last(),
            rest: self.rest.as_deref(),
        }
    }

    /// The last point not after `tau`.
    fn before(&self, tau: f64) -> usize {
        self.curve().before(tau)
    }

    /// The first values of a point at `tau`, as many as `out` holds: a cubic through its
    /// neighbours, or the point solved for a cut there.
    fn at(&self, tau: f64, out: &mut [f64]) {
        let place = self.curve().place(tau);
        if !matches!(place, Place::Rest)
            && let Some((_, cut)) = self.cuts.iter().find(|cut| cut.0 == tau)
        {
            let n = out.len();
            out.copy_from_slice(&cut[..n]);
            return;
        }
        self.read(place, out);
    }

    fn between(&self, tau: f64, out: &mut [f64]) {
        self.read(self.curve().between(tau), out);
    }

    fn read(&self, place: Place, out: &mut [f64]) {
        let curve = self.curve();
        for (i, out) in out.iter_mut().enumerate() {
            *out = curve.read(place, i);
        }
    }

    /// Its points for the run's journal, and which of the recorded ones there are those from
    /// `points`: the first `stride` values, all points or, while more are being solved, those
    /// needed after `before`.
    fn shape(
        &mut self,
        points: Range<usize>,
        before: f64,
        stride: usize,
    ) -> (Arc<Shape>, Range<usize>) {
        let last = self.last();
        let whole = self.shared.is_some() || self.rest.is_some() || !self.fresh;
        // (The last point is recorded, whether it had to be or not.)
        if whole && (points.end <= last || self.shown[last]) {
            let shape = self.shared.take().unwrap_or_else(|| {
                let shown = (0..=last).filter(|&k| self.shown[k]);
                Arc::new(Shape::new(self.curve(), stride, 0..last + 1, shown))
            });
            self.shared = Some(Arc::clone(&shape));
            let shown = shape.shown_before(points.start)..shape.shown_before(points.end);
            return (shape, shown);
        }
        // A value between two points needs one more on each side.
        // (And one more, for the rounding of the times.)
        let start = self.before(before).saturating_sub(2);
        let end = (points.end + 3).min(last + 1);
        let shown = points.filter(|&k| self.shown[k] || k == last);
        let shape = Shape::new(self.curve(), stride, start..end, shown);
        let shown = 0..shape.shown_before(usize::MAX);
        (Arc::new(shape), shown)
    }

    /// Adds to the unknowns `x` at `tau` what `change` at the start makes there.
    fn add_change(&self, tau: f64, change: &[f64], x: &mut [f64]) {
        let n = change.len();
        if change.iter().all(|&c| c == 0.0) {
            return;
        }
        let mut whole = vec![0.0; self.stride];
        self.at(tau, &mut whole);
        let map = &whole[self.stride - n * n..];
        for (row, x) in x.iter_mut().enumerate() {
            *x += (0..n).map(|k| map[row * n + k] * change[k]).sum::<f64>();
        }
    }

    /// How much longer than the last step, up to twice, the one after the point `values` at `tau`
    /// may be.
    ///
    /// The truncation error of a charge says nothing of a small part of it: a capacitor on
    /// 5 V whose voltage settles by its last microvolt carries a current that a step far too
    /// long still gets wrong. So every value, the currents too, must also stay within
    /// `reltol` of its largest size from where a parabola through the points before leads, or
    /// the steps stop growing.
    fn growth(&self, tau: f64, values: &[f64], options: &SimOptions, is_current: &[bool]) -> f64 {
        let last = self.last();
        if last < 2 {
            return 2.0;
        }
        let points = [last, last - 1, last - 2];
        let t = points.map(|k| self.times[k]);
        // (Lagrange's weights.)
        let weight = |i: usize, j: usize, k: usize| {
            (tau - t[j]) * (tau - t[k]) / ((t[i] - t[j]) * (t[i] - t[k]))
        };
        let weights = [weight(0, 1, 2), weight(1, 2, 0), weight(2, 0, 1)];
        let mut worst: f64 = 0.0;
        for (i, (&value, &peak)) in values.iter().zip(&self.peaks).enumerate() {
            let small = if is_current.get(i) == Some(&false) {
                options.vntol
            } else {
                options.abstol
            };
            let led: f64 = points
                .iter()
                .zip(&weights)
                .map(|(&k, w)| w * self.point(k)[i])
                .sum();
            // About half of what the third derivative makes there is the step's own error.
            let error = 0.5 * (value - led).abs();
            worst = worst.max(error / (options.reltol * peak + small));
        }
        (0.9 / worst.cbrt()).clamp(1.0, 2.0)
    }

    fn push(&mut self, tau: f64, values: &[f64]) {
        for (peak, v) in self.peaks.iter_mut().zip(values) {
            *peak = peak.max(v.abs());
        }
        self.times.push(tau);
        self.values.extend_from_slice(values);
        self.shown.push(false);
    }

    /// Finds which points from `from` on have to be recorded: where a line from the one
    /// recorded before would miss a value by more than [`STRAIGHT`] allows.
    /// `is_current` says which unknowns are; every other value is a current.
    fn thin(&mut self, from: usize, options: &SimOptions, is_current: &[bool]) {
        let mut start = self.shown[..from.max(1)]
            .iter()
            .rposition(|&s| s)
            .unwrap_or(0);
        for next in start + 2..self.times.len() {
            let (t0, a) = (self.times[start], self.point(start));
            let (tau, b) = (self.times[next], self.point(next));
            let straight = next - start <= MOST_HIDDEN
                && (start + 1..next).all(|k| {
                    let s = (self.times[k] - t0) / (tau - t0);
                    let point = self.point(k);
                    self.peaks.iter().enumerate().all(|(i, peak)| {
                        let small = if is_current.get(i) == Some(&false) {
                            options.vntol
                        } else {
                            options.abstol
                        };
                        let line = a[i] + (b[i] - a[i]) * s;
                        (point[i] - line).abs() <= STRAIGHT * options.reltol * peak + small
                    })
                });
            self.shown[next - 1] = !straight;
            if !straight {
                start = next - 1;
            }
        }
    }

    /// How many numbers it holds.
    fn size(&self) -> usize {
        self.values.len() + self.times.len() + 64
    }
}

impl Waves {
    pub(super) fn new(
        circuit: &Circuit,
        uses: &[Use],
        parts: &[super::Part],
        roles: &[Role],
    ) -> Self {
        let mut waves = Self::default();
        let mut offset = 0;
        for device in circuit.devices() {
            waves.offsets.push(offset);
            offset += device.current_names().len();
        }
        if circuit.subsystems().iter().any(|s| !s.signals().is_empty()) {
            // They may change at any time.
            return waves;
        }
        // The parts a rule reads: their voltages must not move unseen.
        let mut home_of = vec![usize::MAX; roles.len()];
        for (k, part) in parts.iter().enumerate() {
            for &row in &part.rows {
                home_of[row] = k;
            }
        }
        let mut ruled = vec![false; parts.len()];
        for (i, rule) in circuit.rules().iter().enumerate() {
            let trigger = rule.trigger();
            let mut rows: Vec<usize> = trigger.rows().collect();
            if trigger.reads_time() {
                waves.timers.push(i);
                // Its guards are read before the parts that move are solved at its time.
                rows.extend(rule.guard_rows());
            }
            // (The voltages that the values it sets are made of are known when it fires.)
            let others = rule.guard_rows().chain(rule.assignment_rows());
            rows.extend(others.filter(|&row| matches!(roles[row], Role::Supply)));
            for row in rows {
                match roles[row] {
                    Role::Free => ruled[home_of[row]] = true,
                    Role::Fixed => {}
                    // The current of a supply moves with everything.
                    Role::Supply => return waves,
                }
            }
        }
        // And those whose voltages a subsystem follows, at every time step.
        for subsystem in circuit.subsystems() {
            for (i, &(p, n)) in subsystem.supplies().iter().enumerate() {
                if subsystem.is_momentary(i) {
                    continue;
                }
                for row in [p, n].into_iter().filter_map(|node| node.row()) {
                    if matches!(roles[row], Role::Free) {
                        ruled[home_of[row]] = true;
                    }
                }
            }
        }
        for (k, part) in parts.iter().enumerate() {
            let mut home = Home {
                can: part.rows.len() <= LARGEST && !ruled[k],
                ..Home::default()
            };
            for element in &part.elements {
                let device = &circuit.devices()[element.device];
                home.can &= device.is_repeatable();
                home.states
                    .extend(uses[element.device].states.borrow().iter());
                match element.output {
                    Some(output) => {
                        // (The common's current would be the sum of several parts'.)
                        home.can &= device.current_names().is_empty();
                        home.outputs.push((element.device, output));
                    }
                    None if element.timed => home.timed.push(element.device),
                    None => {}
                }
            }
            for (s, subsystem) in circuit.subsystems().iter().enumerate() {
                for (w, watch) in subsystem.watches().iter().enumerate() {
                    let rows = [Some(watch.p), Some(watch.n), watch.supply];
                    let rows = rows.into_iter().flatten().filter_map(|n| n.row());
                    let rows: Vec<usize> = rows.collect();
                    if !rows.iter().any(|&row| home_of[row] == k) {
                        continue;
                    }
                    home.watches.push((s, w));
                    for row in rows {
                        let other = home_of[row];
                        if other != usize::MAX && other != k && !home.others.contains(&(row, other))
                        {
                            home.others.push((row, other));
                        }
                    }
                }
            }
            waves.homes.push(home);
        }
        waves
    }
}

impl Waves {
    /// Whether the waveforms of part `k` can be kept.
    pub(super) fn keeps(&self, k: usize) -> bool {
        self.homes.get(k).is_some_and(|home| home.can)
    }

    /// The states the devices of part `k` read, if they are known.
    pub(super) fn states(&self, k: usize) -> Option<&[usize]> {
        self.homes.get(k).map(|home| &home.states[..])
    }
}

impl Parts {
    /// Whether the run is played from waveforms now.
    pub(in crate::analysis) fn is_playing(&self) -> bool {
        self.waves.active
    }

    /// Gets ready for a transient that records the signals `keep` says.
    pub(in crate::analysis) fn prepare_waves(
        &mut self,
        circuit: &Circuit,
        named_nodes: usize,
        keep: Option<&[bool]>,
    ) {
        let waves = &mut self.waves;
        let count = self.parts.len();
        waves.shelves = (0..count).map(|_| Shelf::default()).collect();
        waves.voices = (0..count).map(|_| None).collect();
        waves.dirty = vec![false; count];
        waves.stored = 0;
        waves.active = false;
        waves.touched.clear();
        waves.unsettled = false;
        waves.stale = false;
        waves.level.clear();
        waves.layout = None;
        let signals = named_nodes
            + circuit
                .devices()
                .iter()
                .map(|d| d.current_names().len())
                .sum::<usize>();
        let mut places = 0..;
        waves.columns = (0..signals)
            .map(|s| {
                if keep.is_none_or(|keep| keep[s]) {
                    places.next()
                } else {
                    None
                }
            })
            .collect();
        for (home, part) in waves.homes.iter_mut().zip(&self.parts) {
            let place = |&row: &usize| self.fixed.iter().position(|&f| f == row).unwrap_or(0);
            home.fixed = part.fixed.iter().map(place).collect();
            home.columns.clear();
            let of_row = |&row: &usize| (row < named_nodes).then(|| waves.columns[row]).flatten();
            home.columns.extend(part.rows.iter().map(of_row));
            home.columns.extend(part.fixed.iter().map(|_| None));
            home.metered.clear();
            for element in part.elements.iter().filter(|e| e.output.is_none()) {
                let names = circuit.devices()[element.device].current_names().len();
                let first = named_nodes + waves.offsets[element.device];
                let own = &waves.columns[first..first + names];
                if own.iter().any(Option::is_some) {
                    home.metered.push((element.device, names));
                    home.columns.extend(own);
                }
            }
        }
        waves.supply_columns = self
            .supplies
            .iter()
            .map(|s| waves.columns[named_nodes + waves.offsets[s.device]])
            .collect();
        waves.loads = self
            .fixed
            .iter()
            .map(|&row| {
                let of = |(k, part): (usize, &super::Part)| {
                    let at = part.fixed.iter().position(|&f| f == row)?;
                    Some((k, at))
                };
                self.parts.iter().enumerate().filter_map(of).collect()
            })
            .collect();
    }

    /// The stored waveforms are not to be used again: something they do not name has
    /// changed.
    pub(in crate::analysis) fn forget_waves(&mut self) {
        self.waves.stale = true;
    }

    fn clear_waves(&mut self) {
        self.waves.stale = false;
        for shelf in &mut self.waves.shelves {
            shelf.waves.clear();
            shelf.known.clear();
            shelf.loaded = None;
        }
        self.waves.stored = 0;
    }
}

impl Simulator {
    /// Whether part `k` can play a waveform from `t` on.
    fn can_play(&mut self, all: &Parts, k: usize, t: f64) -> bool {
        let home = &all.waves.homes[k];
        if !home.can || all.waves.shelves[k].barred {
            return false;
        }
        let devices = self.circuit.devices_mut();
        home.timed
            .iter()
            .all(|&d| devices[d].steady_until(t) == f64::INFINITY)
            && home.outputs.iter().all(|&(d, output)| {
                devices[d]
                    .as_driver_mut()
                    .is_some_and(|d| d.output_steady_until(output, t) == f64::INFINITY)
            })
            && home
                .others
                .iter()
                .all(|&(_, other)| all.waves.voices[other].is_none())
    }

    /// Starts to play the run from waveforms at its last point, if every part that moves
    /// can.
    pub(in crate::analysis) fn start_playing(&mut self, run: &mut TransientRun) {
        let Some(mut all) = self.parts.take() else {
            return;
        };
        self.start_voices(&mut all, run);
        self.parts = Some(all);
    }

    fn start_voices(&mut self, all: &mut Parts, run: &mut TransientRun) {
        let t = run.t;
        if all.waves.homes.is_empty() || !all.in_use {
            return;
        }
        let awake = all.awake.clone();
        if !awake.iter().all(|&k| self.can_play(all, k, t)) {
            return;
        }
        // Two that move must not be read by one watch.
        let moves = |&(_, other): &(usize, usize)| awake.contains(&other);
        if awake
            .iter()
            .any(|&k| all.waves.homes[k].others.iter().any(moves))
        {
            return;
        }
        let devices = self.circuit.devices();
        let sources = all.supplies.iter().map(|s| s.device);
        let until = sources
            .map(|d| devices[d].steady_until(t))
            .fold(all.until, f64::min);
        if until <= t + run.hmin {
            return;
        }
        // The parts just put to rest are at their states of rest from now on.
        let mut rested = run.x.clone();
        for &k in &all.settling {
            let part = &all.parts[k];
            for (&row, &value) in part.rows.iter().zip(&part.rest) {
                rested[row] = value;
            }
        }
        for (subsystem, values) in self.circuit.subsystems().iter().zip(&self.watch_values) {
            let mut watches = subsystem.watches().iter().zip(values);
            if watches.any(|(w, &value)| w.reads(Solution::new(&rested), value) != value) {
                // A threshold is crossed right now: the common steps tell the subsystem.
                return;
            }
        }
        all.settling.clear();
        run.x = rested;
        if all.waves.stale {
            all.clear_waves();
        }
        let point = Point {
            mode: Mode::Transient,
            time: t,
            ..Point::DC
        };
        all.waves.level = self.signal_values(&run.x, &point);
        // (Points before `tstart` are not recorded: nothing else tells it.)
        run.points.journal.going = false;
        all.waves.active = true;
        all.waves.until = until;
        all.waves.synced = t;
        all.waves.paced = t;
        all.waves.calm = FIRST_CALM * run.tmax;
        all.waves.touched.clear();
        all.waves.unsettled = false;
        for k in awake {
            self.start_voice(all, k, run);
        }
    }

    /// Part `k` starts a waveform at the run's time from its unknowns in the run's `x`: a
    /// stored one if there is one that fits, or a new one.
    fn start_voice(&mut self, all: &mut Parts, k: usize, run: &TransientRun) {
        let (t, x) = (run.t, &run.x);
        let home = &all.waves.homes[k];
        let part = &all.parts[k];
        // (Its sources are not in the key: a part plays only after the last corner of each, and
        // a waveform is forgotten if one is changed during the run.)
        let mut key = Vec::with_capacity(8 + 3 * home.watches.len());
        self.drives(home, t, &mut key);
        let drives = key.clone();
        key.extend(part.fixed.iter().map(|&row| x[row].to_bits()));
        key.extend(home.states.iter().map(|&s| self.states[s].to_bits()));
        key.extend(home.others.iter().map(|&(row, _)| x[row].to_bits()));
        let mut reads = Vec::with_capacity(home.watches.len());
        for &(s, w) in &home.watches {
            let watch = &self.circuit.subsystems()[s].watches()[w];
            reads.push(self.watch_values[s][w]);
            key.extend([
                watch.rising.to_bits(),
                watch.falling.to_bits() ^ u64::from(self.watch_values[s][w]),
            ]);
        }
        let start: Vec<f64> = part.rows.iter().map(|&row| x[row]).collect();
        let shelf = &all.waves.shelves[k];
        let fits = |&&wave: &&usize| {
            let stored = shelf.waves[wave].values.iter().zip(&start);
            stored.clone().all(|(a, b)| (a - b).abs() <= SAME)
        };
        // (A part refused has none.)
        let alike = shelf.known.get(&key);
        let found = alike.and_then(|waves| waves.iter().find(fits)).copied();
        let mut voice = Voice {
            wave: 0,
            from: t,
            crossing: 0,
            point: 1,
            change: vec![0.0; start.len()],
            drives,
        };
        if let Some(wave) = found {
            self.stats.waveforms_reused += 1;
            let stored = &mut all.waves.shelves[k].waves[wave];
            stored.uses += 1;
            stored.fresh = false;
            for ((change, &a), &b) in voice.change.iter_mut().zip(&stored.values).zip(&start) {
                *change = b - a;
            }
            // Solved again and compared at the first use, and at every use after twice as
            // many as before.
            if !stored.uses.is_power_of_two() || self.repeats(all, k, wave, &voice, run) {
                voice.wave = wave;
                all.waves.voices[k] = Some(voice);
                return;
            }
            self.stats.waveforms_refused += 1;
            let shelf = &mut all.waves.shelves[k];
            shelf.refused = true;
            shelf.known.clear();
            voice.change.fill(0.0);
        }
        if all.waves.stored > MOST_STORED {
            self.clear_shelves(all);
        }
        let wave = self.new_wave(all, k, start, reads, run);
        let shelf = &mut all.waves.shelves[k];
        shelf.waves.push(wave);
        voice.wave = shelf.waves.len() - 1;
        if shelf.refused {
            // Only the one that plays is needed.
        } else {
            let alike = shelf.known.entry(key).or_default();
            if alike.len() >= MOST_ALIKE {
                alike.remove(0);
            }
            alike.push(voice.wave);
        }
        self.stats.waveforms += 1;
        all.waves.voices[k] = Some(voice);
    }

    /// Adds what the drivers of a part do at `t` to `drives`: the level and the conductance
    /// of each output.
    fn drives(&mut self, home: &Home, t: f64, drives: &mut Vec<u64>) {
        for &(device, output) in &home.outputs {
            let driver = self.circuit.devices_mut()[device].as_driver_mut();
            let (level, conductance) = driver
                .and_then(|d| d.drive(output, t))
                .unwrap_or((f64::NAN, f64::NAN));
            drives.extend([level.to_bits(), conductance.to_bits()]);
        }
    }

    /// A waveform of part `k` with its first point only.
    fn new_wave(
        &mut self,
        all: &mut Parts,
        k: usize,
        start: Vec<f64>,
        reads: Vec<bool>,
        run: &TransientRun,
    ) -> Wave {
        let n = start.len();
        let (home, part) = (&all.waves.homes[k], &all.parts[k]);
        let seen = home.columns.len();
        let mut values = start;
        // What it drew and carried before the edge.
        values.extend(&part.drawn);
        for column in &home.columns[values.len()..] {
            values.push(column.map_or(0.0, |c| all.waves.level[c]));
        }
        let mut wave = Wave {
            stride: seen + n * n,
            times: vec![0.0],
            peaks: values.iter().map(|v| v.abs()).collect(),
            shown: vec![true],
            next: 0.5 * run.finest,
            reads,
            ..Wave::default()
        };
        values.extend((0..n * n).map(|i| f64::from(u8::from(i % (n + 1) == 0))));
        // The charges of the start, by a step short enough to tell them.
        if n > 0 {
            let step = run.finest;
            let integration = self.wave_step(1, [step; 3]);
            let point = Point {
                mode: Mode::Transient,
                time: run.t,
                integration: Some(&integration),
                ..Point::DC
            };
            all.scratch.copy_from_slice(&run.x);
            let mut x = std::mem::take(&mut all.scratch);
            let (_, charges) = self.matrices(&all.parts[k], &mut x, &point, &integration);
            all.scratch = x;
            let map = &values[seen..];
            let flux = times(&all.parts[k].pattern, &charges, map, n);
            wave.fluxes = [flux.clone(), flux];
        }
        wave.values = values;
        all.waves.shelves[k].loaded = None;
        wave
    }

    fn wave_step(&self, order: usize, steps: [f64; 3]) -> Integration {
        let options = SimOptions {
            trtol: self.options.trtol / FINER,
            chgtol: self.options.chgtol / FINER_CHARGE,
            ..self.options
        };
        Integration::new(IntegrationMethod::Gear2, order, steps, &options)
    }

    /// The matrix of `part`'s equations in the step `point`, and the charges and fluxes in it,
    /// per volt or ampere: both around `x`.
    fn matrices(
        &mut self,
        part: &super::Part,
        x: &mut [f64],
        point: &Point<'_>,
        integration: &Integration,
    ) -> (Vec<f64>, Vec<f64>) {
        self.load_part(part, x, point, Iteration::FromSolution);
        let whole: Vec<f64> = part.own.iter().map(|&e| self.system.values[e]).collect();
        let forever = self.wave_step(1, [super::FOREVER; 3]);
        let still = Point {
            integration: Some(&forever),
            ..*point
        };
        self.load_part(part, x, &still, Iteration::FromSolution);
        let scale = 1.0 / (integration.a0() - forever.a0());
        let charges = part.own.iter().zip(&whole);
        let charges = charges.map(|(&e, &a)| (a - self.system.values[e]) * scale);
        let charges = charges.collect();
        (whole, charges)
    }

    /// Forgets every waveform but those being played.
    fn clear_shelves(&mut self, all: &mut Parts) {
        let waves = &mut all.waves;
        waves.stored = 0;
        for (shelf, voice) in waves.shelves.iter_mut().zip(&mut waves.voices) {
            shelf.known.clear();
            shelf.loaded = None;
            let kept = voice
                .as_mut()
                .map(|v| shelf.waves.swap_remove(std::mem::take(&mut v.wave)));
            shelf.waves.clear();
            waves.stored += kept.as_ref().map_or(0, Wave::size);
            shelf.waves.extend(kept);
        }
    }

    /// Whether waveform `wave` of part `k`, solved again from where `voice` starts, is the same
    /// as far as it is known.
    fn repeats(
        &mut self,
        all: &mut Parts,
        k: usize,
        wave: usize,
        voice: &Voice,
        run: &TransientRun,
    ) -> bool {
        let part = &all.parts[k];
        let start: Vec<f64> = part.rows.iter().map(|&row| run.x[row]).collect();
        let n = start.len();
        let watches = &all.waves.homes[k].watches;
        let reads = watches.iter().map(|&(s, w)| self.watch_values[s][w]);
        let reads = reads.collect();
        let mut fresh = self.new_wave(all, k, start, reads, run);
        let stored = std::mem::take(&mut all.waves.shelves[k].waves[wave]);
        let end = stored.times[stored.last()];
        let solved = self.extend_wave(all, k, &mut fresh, None, (voice.from, end), run);
        let end = end.min(fresh.times[fresh.last()]);
        let options = &self.options;
        let mut same = matches!(solved, Ok(true));
        let mut here = vec![0.0; n];
        for (i, &tau) in fresh.times.iter().enumerate().take_while(|t| *t.1 <= end) {
            stored.at(tau, &mut here);
            stored.add_change(tau, &voice.change, &mut here);
            let pairs = here.iter().zip(fresh.point(i)).zip(&stored.peaks);
            same &= pairs
                .zip(&all.parts[k].is_current)
                .all(|(((a, b), peak), &current)| {
                    let small = if current {
                        options.abstol
                    } else {
                        options.vntol
                    };
                    (a - b).abs() <= options.reltol * peak + small
                });
        }
        let within = |wave: &Wave| -> Vec<Crossing> {
            let known = wave.crossings.iter();
            known.filter(|c| c.stop < end).copied().collect()
        };
        let (old, new) = (within(&stored), within(&fresh));
        same &= old.len() == new.len()
            && old
                .iter()
                .zip(&new)
                .all(|(a, b)| (a.watch, a.value) == (b.watch, b.value));
        all.waves.shelves[k].waves[wave] = stored;
        same
    }

    /// Sets the histories of `part`'s devices to point `at` of `wave`, which started at
    /// `from`, and leaves the point's unknowns in `x`.
    fn load_history(
        &mut self,
        part: &super::Part,
        wave: &Wave,
        at: usize,
        from: f64,
        x: &mut [f64],
    ) {
        let first = at.saturating_sub(2);
        for j in first..=at {
            for (&row, &value) in part.rows.iter().zip(wave.point(j)) {
                x[row] = value;
            }
            let time = from + wave.times[j];
            if j == first {
                let point = Point {
                    mode: Mode::TransientOp { uic: false },
                    time,
                    ..Point::DC
                };
                self.accept_part(part, x, &point);
                continue;
            }
            // The order of the last one makes its rate; of the others only the charges count.
            let order = if j == at { Wave::order(j) } else { 1 };
            let step = wave.times[j] - wave.times[j - 1];
            let integration = self.wave_step(order, wave.steps(j, step));
            let point = Point {
                mode: Mode::Transient,
                time,
                integration: Some(&integration),
                ..Point::DC
            };
            self.accept_part(part, x, &point);
        }
    }

    fn accept_part(&mut self, part: &super::Part, x: &[f64], point: &Point<'_>) {
        let ctx = load_context(&self.options, &self.states, x, point, Iteration::Next);
        for element in &part.elements {
            element.accept(&mut self.circuit, &ctx);
        }
    }

    /// The values of a point: the unknowns of `part` in `x`, what it draws, and the
    /// currents of its devices, whose histories are at the point.
    fn read_point(
        &self,
        home: &Home,
        part: &super::Part,
        x: &[f64],
        point: &Point<'_>,
    ) -> Vec<f64> {
        let mut values: Vec<f64> = part.rows.iter().map(|&row| x[row]).collect();
        values.extend(&part.drawn);
        let ctx = load_context(&self.options, &self.states, x, point, Iteration::Next);
        for &(device, _) in &home.metered {
            self.circuit.devices()[device].currents(&ctx, &mut values);
        }
        values
    }

    /// Solves `wave` of part `k`, started at `from`, until it covers `to` seconds or
    /// rests. `id` is its place on the part's shelf, if it is there. Returns whether it could.
    fn extend_wave(
        &mut self,
        all: &mut Parts,
        k: usize,
        wave: &mut Wave,
        id: Option<usize>,
        (from, to): (f64, f64),
        run: &TransientRun,
    ) -> Result<bool, SimError> {
        if wave.covers(to) {
            return Ok(true);
        }
        let mut now = std::mem::take(&mut all.scratch);
        now.copy_from_slice(&run.x);
        let loaded = all.waves.shelves[k].loaded.take();
        if id.is_none() || loaded != id.map(|id| (id, wave.last())) {
            self.load_history(&all.parts[k], wave, wave.last(), from, &mut now);
        }
        for (&row, &value) in all.parts[k].rows.iter().zip(wave.point(wave.last())) {
            now[row] = value;
        }
        all.waves.dirty[k] = true;
        wave.shared = None;
        wave.fresh = true;
        let before = wave.size();
        let points = wave.times.len();
        let result = self.solve_wave(all, k, wave, (from, to), run, &mut now);
        // (Early points were judged before the waveform's size was known.)
        let first = if points < 256 { 0 } else { points };
        wave.thin(first, &self.options, &all.parts[k].is_current);
        all.waves.stored += wave.size() - before;
        all.scratch = now;
        if wave.rest.is_none() {
            all.waves.shelves[k].loaded = id.map(|id| (id, wave.last()));
        }
        result
    }

    fn solve_wave(
        &mut self,
        all: &mut Parts,
        k: usize,
        wave: &mut Wave,
        (from, to): (f64, f64),
        run: &TransientRun,
        now: &mut [f64],
    ) -> Result<bool, SimError> {
        let smallest = SMALLEST * run.finest;
        let mut next = now.to_vec();
        let mut retakes = 0;
        while wave.rest.is_none() && wave.times[wave.last()] < to {
            if wave.times.len() >= MOST_POINTS || wave.next < smallest {
                return Ok(false);
            }
            let index = wave.times.len();
            let tau = wave.times[index - 1];
            let longer = if wave.still { LONGER } else { 1.0 };
            let step = wave.next.min(longer * LONGEST * run.tmax);
            let steps = if index == 1 {
                [step; 3]
            } else {
                wave.steps(index, step)
            };
            let integration = self.wave_step(Wave::order(index), steps);
            let point = Point {
                mode: Mode::Transient,
                time: from + tau + step,
                integration: Some(&integration),
                ..Point::DC
            };
            next.copy_from_slice(now);
            let iterations = self
                .options
                .tran_max_iterations
                .max(self.options.dc_max_iterations);
            let Parts {
                parts,
                levels,
                waves,
                ..
            } = &mut *all;
            let (part, home) = (&mut parts[k], &waves.homes[k]);
            let Some(count) =
                self.solve_part(part, false, &mut next, levels, &point, iterations)?
            else {
                self.stats.rejected_steps += 1;
                wave.next = step / 8.0;
                continue;
            };
            self.stats.newton_iterations += count as u64;
            self.draw(part, &next);
            let ctx = load_context(&self.options, &self.states, &next, &point, Iteration::Next);
            let lte = part
                .elements
                .iter()
                .map(|e: &Element| e.truncation_step(&mut self.circuit, &ctx))
                .fold(f64::INFINITY, f64::min);
            let first = FIRST * run.finest;
            let over_a_jump = index == 1 && lte < 0.9 * step;
            if over_a_jump && step > first {
                self.stats.rejected_steps += 1;
                wave.next = lte.max(first);
                continue;
            }
            if lte < 0.9 * step && !over_a_jump {
                self.stats.rejected_steps += 1;
                wave.next = lte;
                continue;
            }

            // The watches that crossed a threshold, each located within the tolerance.
            let (x0, x1) = (Solution::new(now), Solution::new(&next));
            let mut crossed: Vec<(f64, usize)> = Vec::new();
            for (i, &(s, w)) in home.watches.iter().enumerate() {
                let watch = &self.circuit.subsystems()[s].watches()[w];
                if watch.reads(x1, wave.reads[i]) != wave.reads[i] {
                    let d0 = watch.distance(x0, wave.reads[i]);
                    let d1 = watch.distance(x1, wave.reads[i]);
                    let part = if d1 > d0 {
                        (-d0 / (d1 - d0)).clamp(0.0, 1.0)
                    } else {
                        1.0
                    };
                    crossed.push((tau + part * step, i));
                }
            }
            let first = crossed.iter().map(|c| c.0).fold(f64::INFINITY, f64::min);
            if first < tau + step - run.finest && retakes < MOST_RETAKES {
                retakes += 1;
                self.stats.rejected_steps += 1;
                wave.next = first + 0.5 * run.finest - tau;
                continue;
            }
            retakes = 0;

            // How the start's changes go on: the charges they left at the last points flow
            // on through the matrix of this step.
            let n = part.rows.len();
            let mut map = vec![0.0; n * n];
            if n > 0 {
                let (matrix, charges) = self.matrices(part, &mut next, &point, &integration);
                let (a1, a2) = integration.past();
                part.stepping.values.copy_from_slice(&matrix);
                for column in 0..n {
                    for (row, rhs) in part.stepping.rhs.iter_mut().enumerate().take(n) {
                        let at = row * n + column;
                        *rhs = -(a1 * wave.fluxes[0][at] + a2 * wave.fluxes[1][at]);
                    }
                    let super::Part {
                        stepping, pattern, ..
                    } = &mut *part;
                    if !self.solve_equations(stepping, pattern) {
                        return Ok(false);
                    }
                    for row in 0..n {
                        map[row * n + column] = part.stepping.solution[row];
                    }
                }
                wave.fluxes.swap(0, 1);
                wave.fluxes[0] = times(&part.pattern, &charges, &map, n);
            }

            self.accept_part(part, &next, &point);
            self.stats.accepted_steps += 1;
            let mut values = self.read_point(home, part, &next, &point);
            let seen = values.len();
            values.extend(map);
            let end = tau + step;
            let growth = wave.growth(end, &values[..seen], &self.options, &part.is_current);
            wave.push(end, &values);
            for (at, i) in crossed {
                wave.reads[i] = !wave.reads[i];
                wave.crossings.push(Crossing {
                    stop: end,
                    at,
                    watch: i,
                    value: wave.reads[i],
                });
            }
            wave.next = growth * step;
            if !over_a_jump {
                wave.next = wave.next.min(lte);
            }

            part.rest.clear();
            part.rest.extend(part.rows.iter().map(|&row| next[row]));
            let last = part.rows.iter().map(|&row| now[row]);
            wave.still =
                (last.clone().zip(&part.rest)).all(|(a, b)| (a - b).abs() <= STILL * b.abs());
            let moved = part.moved(last, &part.rest, &self.options);
            now.copy_from_slice(&next);
            if moved {
                wave.quiet = 0;
                continue;
            }
            wave.quiet += 1;
            if wave.quiet < QUIET_POINTS {
                continue;
            }
            if wave.left > 0 && !wave.still {
                wave.left -= 1;
                continue;
            }
            let drawn = part.drawn.clone();
            if !self.comes_to_rest(part, now, levels, point.time)? {
                part.drawn = drawn;
                wave.waited = (2 * wave.waited).clamp(1, super::LONGEST_WAIT);
                wave.left = wave.waited;
                continue;
            }
            // (`comes_to_rest` has left the devices' histories at rest.)
            for (&row, &value) in part.rows.iter().zip(&part.rest) {
                next[row] = value;
            }
            let always = Point {
                mode: Mode::Transient,
                time: point.time,
                ..Point::DC
            };
            let mut values = self.read_point(home, part, &next, &always);
            let last = wave.last();
            // A threshold may be just where it rests, which no point before reaches.
            let stop = wave.times[last] + 0.5 * run.finest;
            for (i, &(s, w)) in home.watches.iter().enumerate() {
                let watch = &self.circuit.subsystems()[s].watches()[w];
                if watch.reads(Solution::new(&next), wave.reads[i]) != wave.reads[i] {
                    wave.reads[i] = !wave.reads[i];
                    wave.crossings.push(Crossing {
                        stop,
                        at: stop,
                        watch: i,
                        value: wave.reads[i],
                    });
                }
            }
            wave.shown[last] = true;
            values.extend_from_slice(&wave.point(last)[seen..]);
            wave.rest = Some(values);
        }
        Ok(true)
    }

    /// The unknowns of part `k` at `t`, into `x`: where no point of its waveform is, a
    /// time step is solved from the last one to that very moment. Returns its place in the
    /// waveform.
    fn cut(&mut self, all: &mut Parts, k: usize, t: f64, x: &mut [f64]) -> Result<f64, SimError> {
        let Some(voice) = &all.waves.voices[k] else {
            return Ok(0.0);
        };
        let (id, from) = (voice.wave, voice.from);
        let tau = t - from;
        let n = all.parts[k].rows.len();
        let mut wave = std::mem::take(&mut all.waves.shelves[k].waves[id]);
        let known = wave.cuts.iter().any(|cut| cut.0 == tau);
        let result = if known {
            Ok(())
        } else if !self.still_drives(all, k) {
            // (`Wave::at` goes between its points.)
            Ok(())
        } else {
            self.solve_cut(all, k, &mut wave, from, tau, x)
        };
        let mut values = vec![0.0; n];
        wave.at(tau, &mut values);
        if let Some(voice) = &all.waves.voices[k] {
            wave.add_change(tau, &voice.change, &mut values);
        }
        for (&row, value) in all.parts[k].rows.iter().zip(values) {
            x[row] = value;
        }
        all.waves.shelves[k].waves[id] = wave;
        result.map(|()| tau)
    }

    /// Whether the drivers of part `k` still know what they did in the waveform it plays: not
    /// after a change dated before the waveform started.
    fn still_drives(&mut self, all: &Parts, k: usize) -> bool {
        let Some(voice) = &all.waves.voices[k] else {
            return false;
        };
        let mut drives = Vec::with_capacity(voice.drives.len());
        self.drives(&all.waves.homes[k], voice.from, &mut drives);
        drives == voice.drives
    }

    /// Solves `wave` at `tau`, between two of its points, unless it is as good as at one.
    fn solve_cut(
        &mut self,
        all: &mut Parts,
        k: usize,
        wave: &mut Wave,
        from: f64,
        tau: f64,
        x: &[f64],
    ) -> Result<(), SimError> {
        let before = wave.before(tau);
        if before == wave.last() {
            return Ok(());
        }
        let step = tau - wave.times[before];
        let gap = wave.times[before + 1] - wave.times[before];
        if step < 1e-3 * gap || step > (1.0 - 1e-9) * gap {
            return Ok(());
        }
        let mut values =
            if let Some((at, near)) = wave.cuts.iter().find(|c| (c.0 - tau).abs() <= SAME_CUT) {
                // The difference is what the waveform moves in between.
                let (mut here, mut there) = (vec![0.0; wave.stride], vec![0.0; wave.stride]);
                wave.between(tau, &mut here);
                wave.between(*at, &mut there);
                let moved = here.iter().zip(&there).map(|(a, b)| a - b);
                near.iter().zip(moved).map(|(v, d)| v + d).collect()
            } else {
                let mut now = std::mem::take(&mut all.scratch);
                now.copy_from_slice(x);
                all.waves.shelves[k].loaded = None;
                all.waves.dirty[k] = true;
                self.load_history(&all.parts[k], wave, before, from, &mut now);
                let steps = if before == 0 {
                    [step; 3]
                } else {
                    wave.steps(before + 1, step)
                };
                let integration = self.wave_step(Wave::order(before + 1), steps);
                let point = Point {
                    mode: Mode::Transient,
                    // What cuts it has changed the drivers already, from that very moment on.
                    // Nothing in the part changed with time since the waveform started.
                    time: from,
                    integration: Some(&integration),
                    ..Point::DC
                };
                let iterations = self.options.dc_max_iterations;
                let Parts {
                    parts,
                    levels,
                    waves,
                    ..
                } = &mut *all;
                let part = &mut parts[k];
                let solved = self.solve_part(part, false, &mut now, levels, &point, iterations);
                let mut values = vec![0.0; wave.stride];
                wave.between(tau, &mut values);
                let result = solved.map(|count| {
                    if count.is_some() {
                        self.draw(part, &now);
                        self.accept_part(part, &now, &point);
                        let solved = self.read_point(&waves.homes[k], part, &now, &point);
                        values[..solved.len()].copy_from_slice(&solved);
                    }
                });
                all.scratch = now;
                result?;
                values
            };
        if wave.cuts.len() >= MOST_CUTS {
            wave.cuts.remove(0);
        }
        values.shrink_to_fit();
        wave.cuts.push((tau, values));
        Ok(())
    }

    /// Plays the run up to the next moment something happens. It may go back to the common
    /// steps there.
    pub(in crate::analysis) fn play(
        &mut self,
        run: &mut TransientRun,
        hmin: f64,
    ) -> Result<(), SimError> {
        self.check_stop()?;
        let Some(mut all) = self.parts.take() else {
            return Ok(());
        };
        let next = self.next_stop(&mut all, run, hmin);
        self.parts = Some(all);
        let Some((until, rules)) = next? else {
            // A waveform could not be solved: nothing has happened yet at this time.
            return self.stop_playing(run);
        };
        let t = run.t;
        self.stats.parts_at_rest += self.parts.as_ref().map_or(0, |all| {
            all.waves.voices.iter().filter(|v| v.is_none()).count() as u64
        });
        // What each subsystem waits for.
        let mut due: Vec<bool> = Vec::with_capacity(self.watch_values.len());
        let Some(all) = self.parts.as_mut() else {
            return Ok(());
        };
        let calm = until >= all.waves.paced + all.waves.calm;
        let all_due =
            calm || until >= all.waves.synced + run.tmax || until >= all.waves.until - hmin;
        if all_due {
            all.waves.synced = until;
        }
        if calm {
            all.waves.paced = until;
            all.waves.calm = (2.0 * all.waves.calm).min(run.tmax);
        }
        for subsystem in self.circuit.subsystems_mut() {
            let reached = |at: f64| at <= until + hmin;
            due.push(
                all_due
                    || subsystem.next_event().is_some_and(reached)
                    || subsystem.next_look().is_some_and(reached),
            );
        }
        let mut crossings: Vec<WatchCrossing> = Vec::new();
        for (voice, k) in all.waves.voices.iter_mut().zip(0..) {
            let Some(voice) = voice else { continue };
            let wave = &all.waves.shelves[k].waves[voice.wave];
            while let Some(c) = wave.crossings.get(voice.crossing)
                && voice.from + c.stop <= until
            {
                let (subsystem, watch) = all.waves.homes[k].watches[c.watch];
                due[subsystem] = true;
                crossings.push(WatchCrossing {
                    subsystem,
                    watch,
                    value: c.value,
                    time: voice.from + c.at,
                });
                voice.crossing += 1;
            }
        }
        crossings.sort_by(|a, b| {
            let key = |c: &WatchCrossing| (c.subsystem, c.watch);
            a.time.total_cmp(&b.time).then(key(a).cmp(&key(b)))
        });
        run.t = until;
        if !run.spec.open_ended {
            self.report(until / run.spec.tstop);
        }

        // The subsystems, as at any time point (see `Simulator::step_transient`).
        let unsteady = self.sample_playing(run, &due)?;
        let told = !crossings.is_empty();
        for c in crossings {
            self.watch_values[c.subsystem][c.watch] = c.value;
            self.circuit.subsystems_mut()[c.subsystem].input_changed(c.watch, c.value, c.time);
            self.stats.events += 1;
        }
        let mut driven = Driven::Nothing;
        for k in (0..due.len()).filter(|&k| due[k]) {
            driven = driven.max(self.advance_subsystem(k, until)?);
        }

        let Some(mut all) = self.parts.take() else {
            return Ok(());
        };
        if told || !all.waves.touched.is_empty() {
            all.waves.paced = until;
            all.waves.calm = FIRST_CALM * run.tmax;
        }
        let result = self.finish_stop(&mut all, run, t, !rules.is_empty());
        let leave = all.waves.unsettled || !rules.is_empty() || unsteady;
        let ends = until >= all.waves.until - hmin;
        let still = all.waves.still;
        self.parts = Some(all);
        let going = result?;
        if !rules.is_empty() {
            let x = run.x.clone();
            self.fire(rules, &x, until)?;
        }
        if !going || leave || ends {
            self.stop_playing(run)?;
            if driven == Driven::Changed && still && !leave && !ends {
                // A driver began to move, nothing else does, and nothing has jumped.
                run.resume_smoothly();
            }
        }
        Ok(())
    }

    /// When the next thing happens, and the rules that fire then; `None` if a waveform
    /// cannot be solved that far.
    fn next_stop(
        &mut self,
        all: &mut Parts,
        run: &TransientRun,
        hmin: f64,
    ) -> Result<Option<(f64, Vec<usize>)>, SimError> {
        let t = run.t;
        // Later than `t`, whatever is wanted: a change already due is made after the
        // shortest of steps.
        let after = |at: f64| at.max(t + hmin);
        let calm = all.waves.paced + all.waves.calm;
        let mut until = calm.min(all.waves.until).min(all.waves.synced + run.tmax);
        if !run.spec.open_ended {
            until = until.min(run.spec.tstop);
        }
        if run.spec.tstart > t + hmin {
            until = until.min(run.spec.tstart);
        }
        for subsystem in self.circuit.subsystems_mut() {
            if let Some(event) = subsystem.next_event() {
                until = until.min(event);
            }
        }
        until = after(until);
        for k in 0..all.waves.voices.len() {
            let Some(voice) = &all.waves.voices[k] else {
                continue;
            };
            let (id, from, crossing) = (voice.wave, voice.from, voice.crossing);
            if !all.waves.shelves[k].waves[id].covers(until - from) {
                let mut wave = std::mem::take(&mut all.waves.shelves[k].waves[id]);
                let solved =
                    self.extend_wave(all, k, &mut wave, Some(id), (from, until - from), run);
                all.waves.shelves[k].waves[id] = wave;
                if !solved? {
                    all.waves.shelves[k].barred = true;
                    return Ok(None);
                }
            }
            if let Some(c) = all.waves.shelves[k].waves[id].crossings.get(crossing) {
                until = until.min(after(from + c.stop));
            }
        }
        for subsystem in self.circuit.subsystems_mut() {
            subsystem.look_ahead(until)?;
            if let Some(event) = subsystem.next_event() {
                until = until.min(after(event));
            }
            if let Some(look) = subsystem.next_look().filter(|&at| at > t + hmin) {
                until = until.min(look);
            }
            if let Some(corner) = subsystem.next_corner(t) {
                until = until.min(after(corner));
            }
        }
        // The rules of time: no part they read moves.
        let mut rules = Vec::new();
        let fires = |sim: &mut Self, i: usize, at: f64| {
            let (rule, states) = (&sim.circuit.rules()[i], &sim.states);
            rule.trigger().holds(&run.x, at, states, &mut sim.formulas)
        };
        let mut candidates = Vec::new();
        for &i in &all.waves.timers {
            if !fires(self, i, t) && fires(self, i, until) {
                let (mut low, mut high) = (t, until);
                while high - low > run.event_tolerance.min(run.finest).max(hmin) {
                    let middle = low + 0.5 * (high - low);
                    if fires(self, i, middle) {
                        high = middle;
                    } else {
                        low = middle;
                    }
                }
                candidates.push((high, i));
            }
        }
        if let Some(first) = candidates.iter().map(|c| c.0).reduce(f64::min) {
            for (_, i) in candidates {
                let (states, scratch) = (&self.states, &mut self.formulas);
                let rule = &self.circuit.rules()[i];
                if rule.trigger().holds(&run.x, first, states, scratch)
                    && rule.guards_hold(&run.x, first, states, scratch)
                {
                    rules.push(i);
                }
            }
            until = first;
        }
        Ok(Some((until, rules)))
    }

    /// Gives the subsystems that are `due` the voltages of their supplies at the run's time.
    /// Returns whether thresholds moved with them, which no waveform knows of.
    fn sample_playing(&mut self, run: &mut TransientRun, due: &[bool]) -> Result<bool, SimError> {
        let mut moved = false;
        for k in (0..due.len()).filter(|&k| due[k]) {
            let Some(mut all) = self.parts.take() else {
                return Ok(false);
            };
            let mut result = Ok(());
            for i in 0..all.feeding[k].len() {
                let home = all.feeding[k][i];
                if all.waves.voices[home].is_some() && result.is_ok() {
                    result = self.cut(&mut all, home, run.t, &mut run.x).map(|_| ());
                }
            }
            self.parts = Some(all);
            result?;
            let subsystem = &mut self.circuit.subsystems_mut()[k];
            let thresholds: Vec<(f64, f64)> = {
                let watches = subsystem.watches().iter();
                watches.map(|w| (w.rising, w.falling)).collect()
            };
            sample(subsystem.as_mut(), Solution::new(&run.x), &mut self.sampled);
            let now = subsystem.watches().iter().map(|w| (w.rising, w.falling));
            moved |= !now.eq(thresholds);
        }
        Ok(moved)
    }

    /// Ends a stop reached from `before`: cuts the waveforms that something changed, records
    /// the points, and starts the new waveforms. Returns whether every part can still play.
    fn finish_stop(
        &mut self,
        all: &mut Parts,
        run: &mut TransientRun,
        before: f64,
        everything: bool,
    ) -> Result<bool, SimError> {
        let t = run.t;
        let mut touched = std::mem::take(&mut all.waves.touched);
        touched.sort_unstable();
        touched.dedup();
        if everything {
            for k in 0..all.parts.len() {
                self.cut(all, k, t, &mut run.x)?;
            }
        } else {
            for &k in &touched {
                self.cut(all, k, t, &mut run.x)?;
            }
        }
        self.record_waves(all, run, before);
        // Those that came to rest by now.
        for k in 0..all.parts.len() {
            let Some(voice) = &all.waves.voices[k] else {
                continue;
            };
            let wave = &all.waves.shelves[k].waves[voice.wave];
            let tau = t - voice.from;
            let Some(rest) = wave.rest.as_ref().filter(|_| tau > wave.times[wave.last()]) else {
                continue;
            };
            if voice.crossing < wave.crossings.len() {
                // It is yet to be told.
                continue;
            }
            let part = &mut all.parts[k];
            let n = part.rows.len();
            part.rest.clear();
            part.rest.extend_from_slice(&rest[..n]);
            // (Its drivers are steady, or it would not play.)
            part.until = f64::INFINITY;
            wave.add_change(tau, &voice.change, &mut part.rest);
            part.drawn.copy_from_slice(&rest[n..n + part.fixed.len()]);
            for (&row, &value) in part.rows.iter().zip(&part.rest) {
                run.x[row] = value;
            }
            all.waves.voices[k] = None;
            // Nothing of it was solved here, if its waveform was stored.
            all.waves.dirty[k] = true;
        }
        all.waves.still = all.waves.voices.iter().all(Option::is_none);
        let mut going = true;
        for &k in &touched {
            // What it draws at the cut, for the first point of the next.
            if let Some(voice) = all.waves.voices[k].take() {
                let wave = &all.waves.shelves[k].waves[voice.wave];
                let part = &mut all.parts[k];
                let n = part.rows.len();
                let mut values = vec![0.0; n + part.fixed.len()];
                wave.at(t - voice.from, &mut values);
                part.drawn.copy_from_slice(&values[n..]);
            }
        }
        for &k in &touched {
            if going && self.can_play(all, k, t) {
                self.start_voice(all, k, run);
            } else {
                going = false;
                all.waves.dirty[k] = true;
                all.parts[k].wake();
                all.waves.shelves[k].loaded = None;
            }
        }
        if !going {
            all.waves.touched = touched;
        }
        Ok(going)
    }

    /// Notes what the waveforms did after `before`, up to the run's time.
    fn record_waves(&mut self, all: &mut Parts, run: &mut TransientRun, before: f64) {
        let t = run.t;
        // (Before `tstart` only the values where the signals are now count.)
        let recorded = t >= run.spec.tstart;
        self.check_layout(all, run, recorded);
        let waves = &mut all.waves;
        let Room {
            mut played,
            mut ends,
            mut still,
            mut drawn,
        } = std::mem::take(&mut waves.room);
        ends.clear();
        still.clear();
        for (k, voice) in waves.voices.iter_mut().enumerate() {
            let Some(voice) = voice else { continue };
            let wave = &mut waves.shelves[k].waves[voice.wave];
            let time = |point: usize| wave.times.get(point).map(|&tau| voice.from + tau);
            let mut first = voice.point;
            while time(first).is_some_and(|at| at < t && (at <= before || at < run.spec.tstart)) {
                first += 1;
            }
            let rest = wave.times.get(first..).unwrap_or(&[]);
            let end = first + rest.partition_point(|&tau| voice.from + tau < t);
            voice.point = end;
            let home = &waves.homes[k];
            let from = ends.len();
            ends.resize(from + home.columns.len(), 0.0);
            let values = &mut ends[from..];
            if time(end) == Some(t) {
                values.copy_from_slice(&wave.point(end)[..values.len()]);
            } else {
                wave.at(t - voice.from, values);
            }
            for (column, &value) in home.columns.iter().zip(&*values) {
                if let Some(column) = *column {
                    waves.level[column] = value;
                }
            }
            if recorded {
                let (shape, shown) = wave.shape(first..end, before - voice.from, values.len());
                played.push((k, shape, voice.from, shown));
            }
        }
        let Some(layout) = &waves.layout else { return };
        // What the parts at rest draw from each fixed node.
        if layout.nodes > 0 {
            let shunt = self.shunt.unwrap_or(0.0);
            for (&row, loads) in all.fixed.iter().zip(&waves.loads) {
                let rest = loads.iter().filter(|(k, _)| waves.voices[*k].is_none());
                let rest: f64 = rest.map(|&(k, at)| all.parts[k].drawn[at]).sum();
                still.push(rest + shunt * run.x[row]);
            }
        }
        let mut left = &ends[..];
        drawn.clone_from(&still);
        for k in (0..waves.voices.len()).filter(|&k| waves.voices[k].is_some()) {
            let (values, rest) = left.split_at(waves.homes[k].columns.len());
            left = rest;
            if layout.nodes > 0 {
                for (value, &node) in values[layout.parts[k].rows..]
                    .iter()
                    .zip(&layout.parts[k].fixed)
                {
                    drawn[node] += value;
                }
            }
        }
        layout.currents(&mut drawn, 1, |supply, current| {
            if let Some(column) = layout.supplies[supply].column {
                waves.level[column] = current[0];
            }
        });
        // (Not recorded, nothing was played.)
        let mut left = &ends[..];
        let voices = played.drain(..).map(|(part, shape, from, shown)| {
            let (values, rest) = left.split_at(waves.homes[part].columns.len());
            left = rest;
            Played {
                part,
                shape,
                from,
                shown,
                values,
            }
        });
        if recorded {
            let after = run.points.solved.len();
            run.points.journal.stop(after, t, &still, voices);
        } else {
            drop(voices);
        }
        waves.room = Room {
            played,
            ends,
            still,
            drawn,
        };
    }

    /// The supplies whose currents are found from what the parts draw, if any is recorded, as
    /// their equations are now: one that stands on another first.
    fn supply_layouts(&self, all: &Parts) -> impl Iterator<Item = SupplyLayout> {
        let values = &self.system.values;
        let place = |row: usize| all.fixed.iter().position(|&f| f == row).unwrap_or(0);
        let columns = &all.waves.supply_columns;
        let seen = columns.iter().any(Option::is_some);
        let supplies = all.supplies.iter().zip(columns).rev().filter(move |_| seen);
        supplies.map(move |(supply, &column)| SupplyLayout {
            node: place(supply.node.0),
            by: -values[supply.node.2],
            base: supply
                .base
                .map(|(row, _, entry)| (place(row), values[entry])),
            column,
        })
    }

    /// Sees that the run's journal goes on, with the supplies' equations as they are now, if
    /// the stop is `recorded`. The first one that is after some that are not begins anew, with
    /// what every signal is by then.
    fn check_layout(&self, all: &mut Parts, run: &mut TransientRun, recorded: bool) {
        run.points.journal.going &= recorded;
        let known = all.waves.layout.as_ref();
        let known =
            known.filter(|layout| layout.supplies.iter().cloned().eq(self.supply_layouts(all)));
        if known.is_some() && (run.points.journal.going || !recorded) {
            return;
        }
        let layout = known.cloned().unwrap_or_else(|| {
            let parts = all.waves.homes.iter().zip(&all.parts);
            let parts = parts.map(|(home, part)| PartLayout {
                columns: home.columns.clone(),
                rows: part.rows.len(),
                fixed: home.fixed.clone(),
            });
            let supplies: Vec<SupplyLayout> = self.supply_layouts(all).collect();
            let nodes = if supplies.is_empty() {
                0
            } else {
                all.fixed.len()
            };
            let signals = all.waves.level.len();
            Arc::new(Layout::new(parts.collect(), supplies, nodes, signals))
        });
        all.waves.layout = Some(Arc::clone(&layout));
        if recorded {
            run.points.journal.start(layout, &all.waves.level);
        }
    }

    /// Goes back to the common time steps, from the run's time on: every unknown and every
    /// device's history is that of the time, and the next step is short.
    pub(in crate::analysis) fn stop_playing(
        &mut self,
        run: &mut TransientRun,
    ) -> Result<(), SimError> {
        let Some(mut all) = self.parts.take() else {
            return Ok(());
        };
        if !all.waves.active {
            self.parts = Some(all);
            return Ok(());
        }
        let t = run.t;
        let mut result = Ok(());
        let point = Point {
            mode: Mode::TransientOp { uic: false },
            time: t,
            ..Point::DC
        };
        let touched = std::mem::take(&mut all.waves.touched);
        for k in 0..all.parts.len() {
            let moving = all.waves.voices[k].is_some();
            if moving {
                result = result.and(self.cut(&mut all, k, t, &mut run.x).map(|_| ()));
                all.waves.voices[k] = None;
                all.parts[k].wake();
            } else if !touched.contains(&k) {
                all.parts[k].asleep = true;
            }
            if std::mem::take(&mut all.waves.dirty[k]) || moving {
                self.accept_part(&all.parts[k], &run.x, &point);
            }
            all.waves.shelves[k].loaded = None;
        }
        // (The supplies' currents: the next point solves for them.)
        all.waves.active = false;
        all.waves.touched.clear();
        all.unread = true;
        all.count_rest();
        if std::mem::take(&mut all.waves.unsettled) {
            all.wake_all();
        }
        self.parts = Some(all);
        run.resume();
        result
    }
}

/// The product of the matrix `values`, in the places of `pattern`, and the square matrix
/// `right` of `n` rows, kept by rows.
fn times(pattern: &[(usize, usize)], values: &[f64], right: &[f64], n: usize) -> Vec<f64> {
    let mut product = vec![0.0; n * n];
    for (&(row, col), &a) in pattern.iter().zip(values) {
        for k in 0..n {
            product[row * n + k] += a * right[col * n + k];
        }
    }
    product
}

/// Whether a transient's own settings leave its steps to it.
pub(in crate::analysis) fn may_play(spec: &Transient, options: &SimOptions) -> bool {
    options.waveforms && !spec.fixed_step && options.method == IntegrationMethod::Trapezoidal
}
