//! What the large parts of a circuit did after the edges before, and what of it holds again.
//!
//! The waveforms of a small part are kept and used again (see [`super::parts::waves`]), with
//! everything a change of their start makes of them. For a large part, such as a display whose
//! digits share their segments, that would be a matrix of thousands of numbers at each point.
//! So it takes part in the common time steps. But it does nearly the same each time the same
//! edge comes. What it did is its **trail**: its voltages and currents at each time point from
//! the edge on. The next time, the trail helps in one of two ways.
//!
//! **As a hint**, from a start that is only alike. The trail says where Newton's iterations may
//! start: at the voltages it leads to, not at those of the last point. And it says which step
//! to try, after an edge above all, where nothing else tells how short it has to be. The
//! iterations end by the same test as without a hint, the step has to pass the same truncation
//! error, and a point where the hint is no good is solved without it.
//!
//! **As the solution**, from the same start. If all the part depends on is the same (what the
//! drivers do, the voltages of the sources around it, the states its devices read) and every
//! voltage and current is within [`SAME`] of the trail's start, no more than Newton's iterations
//! leave open, then the same steps give the same solutions, and need not be solved again. The
//! difference of the start is kept: it is added to every point, so a slow capacitor charged by
//! fast edges does not stand still. The devices take their charges from these voltages as at any
//! other point. This ends with the trail, or as soon as a step has to be another than the
//! trail's: from there on the part is solved as ever.
//!
//! What was taken from a trail never becomes one, so nothing is lost from copy to copy. The
//! first time a trail is used again, the 2nd, the 4th, the 8th and so on, it is only a hint:
//! the points are solved and compared with it, as far as it is followed. (If another part's
//! step cuts that short, the next use is compared too.) After an edge where they do not agree,
//! trails are only hints, until all are forgotten ([`MOST_STORED`]).

use std::collections::HashMap;

use crate::SimOptions;

/// The largest difference between two starts that are the same: beside `vntol` or `abstol`, this
/// part of what `reltol` lets Newton's iterations leave open. With the defaults, 6 µV at a node
/// at 5 V. (`vntol` counts only as far as it is not more than this part of `reltol` volts.)
const SAME: f64 = 1e-3;
/// A trail is only a hint from voltages this close to its own start, in volts, and currents
/// this close, as a part of the larger of the two: a circuit with two states, such as a latch,
/// must not be led to the other one.
const CLOSE: f64 = 0.1;
/// Currents smaller than this, in amperes, are alike.
const SMALL: f64 = 1e-6;
/// A trail is too short when the next edge comes this many times later than it ends.
const LATE: f64 = 1.01;
/// How many trails after the same edge, from different starts, are kept.
const MOST_ALIKE: usize = 24;
/// A trail ends after this many points.
const MOST_POINTS: usize = 1024;
/// How many numbers the trails may hold before they are forgotten: 64 MB.
const MOST_STORED: usize = 8 << 20;
/// Two times are the same point of a trail when they differ by less than this part of the time
/// since the edge. (For a solution they must be the same but for rounding.)
const SAME_TIME: f64 = 1e-6;
/// The step to a point of the trail may be this much longer than the one wanted, whose length is
/// an estimate too: it is still held to its own truncation error.
const LONGER: f64 = 1.01;
/// And it is not worth it if it is shorter than this part of the one wanted.
const SHORTER: f64 = 0.75;

/// How well a time of the run is known: a few roundings of it.
fn rounding(t: f64) -> f64 {
    8.0 * f64::EPSILON * t
}

/// How a point of a trail was reached, and how it went on.
#[derive(Debug, Clone, Copy)]
pub(super) struct Reached {
    /// The order of the step that ended there.
    pub(super) order: usize,
    /// The largest next step the truncation error of the parts followed allows.
    pub(super) allowed: f64,
}

/// The voltages and currents of the parts followed, after one edge.
#[derive(Debug, Default)]
struct Trail {
    /// The time of each point, from the edge on; the first is the edge itself.
    times: Vec<f64>,
    /// The unknowns at each point, one point after the other, and what the parts draw from the
    /// fixed nodes.
    values: Vec<f64>,
    drawn: Vec<f64>,
    reached: Vec<Reached>,
    /// The next edge came later than ever before: it is worth solving again, to go on longer.
    short: bool,
}

impl Trail {
    fn point<'a>(&self, values: &'a [f64], k: usize) -> &'a [f64] {
        let n = values.len() / self.times.len();
        &values[k * n..(k + 1) * n]
    }

    fn length(&self) -> f64 {
        self.times.last().copied().unwrap_or(0.0)
    }

    fn size(&self) -> usize {
        self.values.len() + self.drawn.len() + 4 * self.times.len()
    }

    /// The first point after `tau`, which is only known to `rounding`.
    fn after(&self, tau: f64, rounding: f64) -> usize {
        self.times
            .partition_point(|&t| t <= tau + SAME_TIME * tau + rounding)
    }

    /// Adds `sign` times the unknowns at `tau` to `out`: a point's, or those of a cubic through
    /// the points around. `false` if the trail does not reach that far. `tau` is only known to
    /// `rounding`.
    fn add_at(&self, tau: f64, rounding: f64, sign: f64, out: &mut [f64]) -> bool {
        let after = self.after(tau, rounding);
        let mut add = |k: usize, weight: f64| {
            for (out, v) in out.iter_mut().zip(self.point(&self.values, k)) {
                *out += sign * weight * v;
            }
        };
        let Some(before) = after.checked_sub(1) else {
            return false;
        };
        if tau - self.times[before] <= SAME_TIME * tau + rounding {
            add(before, 1.0);
            return true;
        }
        if after == self.times.len() {
            return false;
        }
        // The step after the edge holds the jump: nothing leads over it.
        let around = if before == 0 {
            0..2
        } else {
            before.saturating_sub(1).max(1)..(after + 2).min(self.times.len())
        };
        for k in around.clone() {
            let weight = around
                .clone()
                .filter(|&j| j != k)
                .map(|j| (tau - self.times[j]) / (self.times[k] - self.times[j]))
                .product();
            add(k, weight);
        }
        true
    }
}

/// The trails after one edge.
#[derive(Debug, Default)]
struct Alike {
    /// By number, the one used last at the end.
    trails: Vec<usize>,
    /// How often one was found again from the same start.
    uses: u32,
    /// One of them did not repeat: they are only hints.
    refused: bool,
}

/// What of the trail followed holds now.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Use {
    /// Nothing but hints.
    Hint,
    /// It is solved again to be compared; the run is at this point of it.
    Check(usize),
    /// Its points are the solution; the run is at this one.
    Solution(usize),
    /// Its points were the solution, or as solved again, up to its end.
    Ended,
}

/// What drives the parts followed, and all else they depend on.
#[derive(Debug, Default)]
pub(super) struct Causes {
    /// The device and the number of each driver's output.
    pub(super) outputs: Vec<(usize, usize)>,
    /// The fixed nodes, and the states read.
    pub(super) fixed: Vec<usize>,
    pub(super) states: Vec<usize>,
    /// The sources, and other devices that may change with time.
    pub(super) timed: Vec<usize>,
    /// Whether a device has a memory that is not known here: nothing repeats then.
    pub(super) forgetful: bool,
}

/// The trails of a run.
#[derive(Debug)]
pub(super) struct Trails {
    /// The unknowns followed, part by part, and which of them are currents.
    rows: Vec<usize>,
    is_current: Vec<bool>,
    /// For each part of the circuit, where its unknowns start in `rows` and what it draws in
    /// all the parts draw, if it is followed.
    first: Vec<Option<(usize, usize)>>,
    /// How many fixed nodes the parts draw from.
    draws: usize,
    causes: Causes,
    trails: Vec<Trail>,
    /// By what the parts depended on before the edge and after it.
    known: HashMap<Vec<u64>, Alike>,
    /// How many numbers the trails hold.
    stored: usize,
    /// The trail being made, when its edge was, and what the parts depended on before and
    /// after. It has no points before the first edge.
    current: Trail,
    from: f64,
    /// The time of the last point since then.
    last: f64,
    edge: Vec<u64>,
    now: Vec<u64>,
    /// A point of it was not solved: it is not to be kept.
    unfit: bool,
    /// The last point was a corner of something in the circuit.
    corner: bool,
    /// The trail followed, how, and how much the start differed from its own.
    guide: Option<usize>,
    using: Use,
    change: Vec<f64>,
    /// The largest size of each unknown in the trail compared with.
    peaks: Vec<f64>,
    reltol: f64,
    vntol: f64,
    abstol: f64,
    /// Work space: where it leads.
    ahead: Vec<f64>,
}

/// Where a step ends, in the parts that are followed.
#[derive(Debug, Clone, Copy)]
pub(super) struct Hint<'a> {
    first: &'a [Option<(usize, usize)>],
    values: &'a [f64],
    /// If this is the solution, what the parts draw, and the largest next step.
    drawn: Option<&'a [f64]>,
    pub(super) allowed: f64,
}

impl<'a> Hint<'a> {
    /// The unknowns of part `k`, which has `count` of them.
    pub(super) fn of(&self, k: usize, count: usize) -> Option<&'a [f64]> {
        let (first, _) = (*self.first.get(k)?)?;
        self.values.get(first..first + count)
    }

    /// What part `k` draws from its `count` fixed nodes, if this is the solution.
    pub(super) fn drawn(&self, k: usize, count: usize) -> Option<&'a [f64]> {
        let (_, first) = (*self.first.get(k)?)?;
        self.drawn?.get(first..first + count)
    }
}

impl Default for Trails {
    fn default() -> Self {
        Self::new(Causes::default(), &SimOptions::default())
    }
}

impl Trails {
    /// Trails of parts that depend on `causes`.
    pub(super) fn new(causes: Causes, options: &SimOptions) -> Self {
        Self {
            rows: Vec::new(),
            is_current: Vec::new(),
            first: Vec::new(),
            draws: 0,
            causes,
            trails: Vec::new(),
            known: HashMap::new(),
            stored: 0,
            current: Trail::default(),
            from: 0.0,
            last: 0.0,
            edge: Vec::new(),
            now: Vec::new(),
            unfit: false,
            corner: true,
            guide: None,
            using: Use::Hint,
            change: Vec::new(),
            peaks: Vec::new(),
            reltol: options.reltol,
            vntol: options.vntol,
            abstol: options.abstol,
            ahead: Vec::new(),
        }
    }

    /// Follows one more part: number `k`, with the unknowns `rows`, which draws from `draws`
    /// fixed nodes.
    pub(super) fn follow(&mut self, k: usize, rows: &[usize], is_current: &[bool], draws: usize) {
        self.first.resize(k, None);
        self.first.push(Some((self.rows.len(), self.draws)));
        self.rows.extend_from_slice(rows);
        self.is_current.extend_from_slice(is_current);
        self.draws += draws;
    }

    /// Whether any part is followed.
    pub(super) fn any(&self) -> bool {
        !self.rows.is_empty()
    }

    pub(super) fn causes(&self) -> &Causes {
        &self.causes
    }

    /// Something changed that the trails do not know of.
    pub(super) fn forget(&mut self) {
        self.trails.clear();
        self.known.clear();
        self.stored = 0;
        self.guide = None;
        self.using = Use::Hint;
        self.unfit = true;
    }

    /// The point just accepted was a corner of something in the circuit: a source, a rule or
    /// the output of a chip.
    pub(super) fn meet_corner(&mut self) {
        self.corner = true;
    }

    /// Whether [`turn`](Self::turn) has to be asked what the last point's corner was.
    pub(super) fn at_corner(&self) -> bool {
        self.any() && self.corner
    }

    /// From the corner at `t` on, where the circuit is at `x`, the parts depend on `now`. If
    /// that is new, a trail starts. `steady` says that nothing they depend on changes before the
    /// next edge.
    pub(super) fn turn(&mut self, t: f64, x: &[f64], now: Vec<u64>, steady: bool) {
        self.corner = false;
        if now == self.now {
            // Something else had a corner here, which the steps have to follow.
            self.leave();
            return;
        }
        self.keep();
        self.edge = std::mem::replace(&mut self.now, now);
        self.edge.extend_from_slice(&self.now);
        self.from = t;
        self.unfit = false;
        let start = Reached {
            order: 1,
            allowed: 0.0,
        };
        let nothing = vec![0.0; self.draws];
        self.note(t, x, &nothing, start);
        self.using = Use::Hint;
        let Some((far, guide)) = self.closest() else {
            return;
        };
        self.guide = Some(guide);
        let Some(alike) = self.known.get_mut(&self.edge) else {
            return;
        };
        alike.trails.retain(|&k| k != guide);
        alike.trails.push(guide);
        if far <= 1.0 && steady && !self.causes.forgetful && !alike.refused {
            alike.uses += 1;
            let trail = &mut self.trails[guide];
            self.using = if alike.uses.is_power_of_two() || std::mem::take(&mut trail.short) {
                Use::Check(0)
            } else {
                Use::Solution(0)
            };
            let start = self.current.values.iter().zip(&trail.values);
            self.change.clear();
            self.change.extend(start.map(|(a, b)| a - b));
            if let Use::Check(_) = self.using {
                self.peaks.clear();
                self.peaks.resize(self.rows.len(), 0.0);
                for point in self.trails[guide].values.chunks(self.rows.len()) {
                    for (peak, v) in self.peaks.iter_mut().zip(point) {
                        *peak = peak.max(v.abs());
                    }
                }
            }
        }
    }

    /// The trail after the same edge whose start is the closest to this one's, if it is close,
    /// and how far it is: up to 1 it is the same.
    fn closest(&self) -> Option<(f64, usize)> {
        let start = &self.current.values;
        let relative = SAME * self.reltol;
        let far = |k: usize| {
            let trail = &self.trails[k];
            let pairs = start.iter().zip(trail.point(&trail.values, 0));
            pairs
                .zip(&self.is_current)
                .map(|((a, b), &current)| {
                    let (difference, size) = ((a - b).abs(), a.abs().max(b.abs()));
                    let (same, close) = if current {
                        (self.abstol + relative * size, CLOSE * size.max(SMALL))
                    } else {
                        (relative.min(self.vntol) + relative * size, CLOSE)
                    };
                    if difference > close {
                        f64::INFINITY
                    } else {
                        difference / same
                    }
                })
                .fold(0.0, f64::max)
        };
        let alike = self.known.get(&self.edge)?.trails.iter();
        alike
            .map(|&k| (far(k), k))
            .filter(|(far, _)| far.is_finite())
            .min_by(|a, b| a.0.total_cmp(&b.0))
    }

    /// Keeps the trail made last, if all of it was solved: in the place of the one it started
    /// like, unless that one goes on for longer.
    fn keep(&mut self) {
        let trail = std::mem::take(&mut self.current);
        let guide = self.guide.take();
        // (If it was solved again, the new one takes its place.)
        if let Some(old) = guide.filter(|_| self.using == Use::Ended && self.unfit) {
            self.trails[old].short |= self.last > LATE * self.trails[old].length();
        }
        let edge = std::mem::take(&mut self.edge);
        if self.unfit || trail.times.len() < 2 {
            return;
        }
        if self.stored > MOST_STORED {
            self.forget();
        }
        let guide = guide.filter(|&k| k < self.trails.len() && self.using != Use::Hint);
        let alike = self.known.entry(edge).or_default();
        let place = match guide {
            Some(old) if self.trails[old].length() > trail.length() * (1.0 + SAME_TIME) => return,
            Some(old) => old,
            None if alike.trails.len() < MOST_ALIKE => {
                self.trails.push(Trail::default());
                alike.trails.push(self.trails.len() - 1);
                self.trails.len() - 1
            }
            None => {
                // The one not used for longest makes room.
                alike.trails.rotate_left(1);
                alike.trails[MOST_ALIKE - 1]
            }
        };
        self.stored -= self.trails[place].size();
        self.stored += trail.size();
        self.trails[place] = trail;
    }

    /// Notes the accepted point `x` at `t`, reached as `reached` says, where the parts draw
    /// `drawn` from the fixed nodes.
    pub(super) fn note(&mut self, t: f64, x: &[f64], drawn: &[f64], reached: Reached) {
        if let Use::Solution(at) | Use::Check(at) = &mut self.using {
            *at += 1;
        }
        self.last = t - self.from;
        if self.edge.is_empty() || self.unfit || self.current.times.len() >= MOST_POINTS {
            return;
        }
        let tau = t - self.from;
        let values = self.rows.iter().map(|&row| x[row]);
        self.current.times.push(tau);
        self.current.values.extend(values);
        self.current.drawn.extend_from_slice(drawn);
        self.current.reached.push(reached);
        if let Use::Check(at) = self.using
            && !self.agrees(at)
        {
            self.using = Use::Hint;
            if let Some(alike) = self.known.get_mut(&self.edge) {
                alike.refused = true;
            }
        }
    }

    /// Whether the last point noted, reached by the same steps as point `k` of the trail followed,
    /// is that point: within what the options let Newton's iterations leave open.
    fn agrees(&self, k: usize) -> bool {
        let Some(trail) = self.guide.map(|k| &self.trails[k]) else {
            return true;
        };
        let n = self.rows.len();
        let now = &self.current.values[self.current.values.len() - n..];
        let then = trail.point(&trail.values, k).iter().zip(&self.change);
        now.iter()
            .zip(then)
            .zip(self.peaks.iter().zip(&self.is_current))
            .all(|((now, (then, change)), (peak, &current))| {
                let small = if current { self.abstol } else { self.vntol };
                (now - (then + change)).abs() <= self.reltol * peak + small
            })
    }

    /// The next step is not that of the trail followed, if it was up to now.
    pub(super) fn leave(&mut self) {
        match self.using {
            Use::Solution(_) => self.using = Use::Hint,
            Use::Check(_) => {
                self.using = Use::Hint;
                // Only a part of it was compared: the next use is compared again.
                if let Some(alike) = self.known.get_mut(&self.edge) {
                    alike.uses = alike.uses.saturating_sub(1);
                }
            }
            Use::Hint | Use::Ended => {}
        }
    }

    /// The last point was not solved part by part.
    pub(super) fn spoil(&mut self) {
        self.leave();
        self.unfit = true;
    }

    /// The step from `t` that the trail followed goes on with, and its order, if it is the
    /// solution or compared with it.
    pub(super) fn next(&self, t: f64) -> Option<(f64, usize)> {
        let (Use::Solution(at) | Use::Check(at)) = self.using else {
            return None;
        };
        let trail = &self.trails[self.guide?];
        let end = self.from + trail.times.get(at + 1)?;
        (end > t).then(|| (end - t, trail.reached[at + 1].order))
    }

    /// The step to try from `t` when `wanted` is the longest that seems possible: one that ends
    /// at a point of the trail followed, if one is near. After a jump (`jumped`) nothing is
    /// known of how long it may be but what the trail did.
    pub(super) fn step(&self, t: f64, wanted: f64, jumped: bool) -> f64 {
        let Some(guide) = self.guide else {
            return wanted;
        };
        let times = &self.trails[guide].times;
        let tau = t - self.from;
        let next = self.trails[guide].after(tau, rounding(t));
        let farthest = times.partition_point(|&at| at - tau <= LONGER * wanted);
        if farthest <= next {
            return wanted;
        }
        if jumped {
            return times[next] - tau;
        }
        let step = times[farthest - 1] - tau;
        if step < SHORTER * wanted {
            return wanted;
        }
        step
    }

    /// Where the step from `x` at `t` to `end`, of order `order`, ends. If the trail followed
    /// was followed step by step up to `t` and has no such step, it is only a hint from now on.
    pub(super) fn hint(&mut self, x: &[f64], t: f64, end: f64, order: usize) -> Option<Hint<'_>> {
        let guide = self.guide?;
        self.ahead.clear();
        if let Use::Solution(at) | Use::Check(at) = self.using {
            let solution = matches!(self.using, Use::Solution(_));
            self.unfit |= solution;
            let k = at + 1;
            let trail = &self.trails[guide];
            let same = |&at: &f64| (self.from + at - end).abs() <= rounding(end);
            if trail.times.get(k).is_some_and(same) && trail.reached[k].order == order {
                let point = trail.point(&trail.values, k).iter();
                self.ahead
                    .extend(point.zip(&self.change).map(|(v, change)| v + change));
            } else if k == trail.times.len() {
                self.using = Use::Ended;
            } else {
                self.leave();
            }
        }
        let trail = &self.trails[guide];
        if let Use::Solution(at) | Use::Check(at) = self.using {
            let solution = matches!(self.using, Use::Solution(_));
            return Some(Hint {
                first: &self.first,
                values: &self.ahead,
                drawn: solution.then(|| trail.point(&trail.drawn, at + 1)),
                allowed: trail.reached[at + 1].allowed,
            });
        }
        self.ahead.extend(self.rows.iter().map(|&row| x[row]));
        let led = trail.add_at(end - self.from, rounding(end), 1.0, &mut self.ahead)
            && trail.add_at(t - self.from, rounding(t), -1.0, &mut self.ahead);
        led.then_some(Hint {
            first: &self.first,
            values: &self.ahead,
            drawn: None,
            allowed: 0.0,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Trails of one voltage, with nothing it depends on.
    fn trails() -> Trails {
        let mut trails = Trails::new(Causes::default(), &SimOptions::default());
        trails.follow(0, &[0], &[false], 0);
        // (The first edge has nothing before it, so it is like no other.)
        turn(&mut trails, 0, 3.0);
        trails
    }

    /// Notes the points `(time, voltage)` as solved with the trapezoidal rule.
    fn solve(trails: &mut Trails, points: &[(f64, f64)]) {
        let reached = Reached {
            order: 2,
            allowed: 1.0,
        };
        for &(t, v) in points {
            trails.note(t, &[v], &[], reached);
        }
    }

    /// What the trail followed says of the voltage at the end of the step from `v` at `t`, and
    /// whether that is the solution.
    fn led(trails: &mut Trails, (t, v): (f64, f64), end: f64) -> Option<(f64, bool)> {
        let hint = trails.hint(&[v], t, end, 2)?;
        Some((hint.of(0, 1)?[0], hint.drawn(0, 0).is_some()))
    }

    /// The edge number `k`, 1 s after the one before: up and down in turn.
    fn turn(trails: &mut Trails, k: u32, volts: f64) {
        trails.turn(f64::from(k), &[volts], vec![u64::from(k % 2)], true);
    }

    #[test]
    fn a_trail_leads_along_a_cubic_but_not_over_the_jump() {
        let cubic = |t: f64| 1.0 + t * (2.0 + t * (3.0 - 4.0 * t));
        let mut trail = Trail {
            times: vec![0.0, 0.1, 0.25, 0.5, 1.0],
            ..Trail::default()
        };
        trail.values = trail.times.iter().map(|&t| cubic(t)).collect();
        // The edge itself, before the jump.
        trail.values[0] = -7.0;
        for t in [0.3, 0.45, 0.25, 1.0] {
            let mut out = [5.0];
            assert!(trail.add_at(t, 0.0, -1.0, &mut out));
            assert!((out[0] - (5.0 - cubic(t))).abs() < 1e-12, "{t}: {out:?}");
        }
        let mut out = [0.0];
        assert!(trail.add_at(0.05, 0.0, 1.0, &mut out));
        assert!((out[0] - 0.5 * (cubic(0.1) - 7.0)).abs() < 1e-12);
        assert!(!trail.add_at(1.1, 0.0, 1.0, &mut out));
    }

    #[test]
    fn a_step_ends_at_the_farthest_point_not_after_the_one_wanted() {
        let mut trails = trails();
        turn(&mut trails, 1, 0.0);
        assert_eq!(trails.step(1.0, 0.3, true), 0.3);
        solve(&mut trails, &[(1.01, 1.0), (1.03, 1.0), (1.07, 1.0)]);
        turn(&mut trails, 2, 0.0);
        turn(&mut trails, 3, 0.01);
        // After the jump it is as short as the trail's, whatever is wanted.
        assert!((trails.step(3.0, 0.5, true) - 0.01).abs() < 1e-12);
        assert!((trails.step(3.01, 0.021, false) - 0.02).abs() < 1e-12);
        assert!((trails.step(3.01, 0.061, false) - 0.06).abs() < 1e-12);
        // Nothing near: neither a longer one nor a much shorter one.
        assert_eq!(trails.step(3.01, 0.019, false), 0.019);
        assert_eq!(trails.step(3.01, 0.05, false), 0.05);
    }

    /// Hours into a run a time is only known to some picoseconds: the point of the trail just
    /// reached is not still ahead.
    #[test]
    fn late_in_a_run_a_step_goes_on_from_the_point_reached() {
        let mut trails = trails();
        let ends = [1e-9, 3e-9, 7e-9];
        for k in [1, 8001] {
            turn(&mut trails, k, 0.0);
            let from = f64::from(k);
            if k == 1 {
                solve(&mut trails, &ends.map(|tau| (from + tau, 1.0)));
                turn(&mut trails, 2, 0.0);
                continue;
            }
            for (reached, next) in ends.iter().zip(&ends[1..]) {
                let t = from + reached;
                let step = trails.step(t, 1.001 * (next - reached), false);
                assert!((step - (next - reached)).abs() < 1e-11, "{step}");
                let (v, _) = led(&mut trails, (t, 5.0), t + step).unwrap();
                assert!((v - 5.0).abs() < 1e-9, "{v}");
            }
        }
    }

    #[test]
    fn only_the_same_start_repeats_and_a_far_one_is_not_even_a_hint() {
        // After two uses, which are compared.
        let cases = [(1e-7, Some(true)), (1e-5, Some(false)), (0.2, None)];
        for (difference, wanted) in cases {
            let mut trails = trails();
            for k in [1, 3, 5] {
                turn(&mut trails, k, 0.0);
                solve(&mut trails, &[(f64::from(k) + 0.1, 2.0)]);
                turn(&mut trails, k + 1, 3.0);
            }
            turn(&mut trails, 7, difference);
            let led = led(&mut trails, (7.0, difference), 7.1);
            assert_eq!(led.map(|l| l.1), wanted, "{difference}");
            // The difference stays.
            if let Some((v, _)) = led {
                assert!((v - (2.0 + difference)).abs() < 1e-12, "{v}");
            }
        }
    }

    #[test]
    fn a_trail_that_does_not_repeat_is_only_a_hint_from_then_on() {
        let mut trails = trails();
        for (k, volts) in [(1, 2.0), (3, 2.0), (5, 2.1), (7, 2.0), (9, 2.0)] {
            turn(&mut trails, k, 0.0);
            let t = f64::from(k);
            let solution = led(&mut trails, (t, 0.0), t + 0.1).map(|l| l.1);
            assert_eq!(solution, (k > 1).then_some(false), "edge {k}");
            solve(&mut trails, &[(t + 0.1, volts)]);
            turn(&mut trails, k + 1, 3.0);
        }
    }

    #[test]
    fn a_comparison_cut_short_is_made_again() {
        let mut trails = trails();
        let mut compared = Vec::new();
        for k in (1..=13).step_by(2) {
            let t = f64::from(k);
            turn(&mut trails, k, 0.0);
            let known = led(&mut trails, (t, 0.0), t + 0.1).is_some_and(|l| l.1);
            compared.push(!known);
            solve(&mut trails, &[(t + 0.1, 2.0)]);
            // In the uses 1 and 2 another part's step comes before the trail's second point.
            if k == 3 || k == 5 {
                trails.leave();
            }
            solve(&mut trails, &[(t + 0.2, 2.0)]);
            turn(&mut trails, k + 1, 3.0);
        }
        // Solved, cut short twice, then the uses 1, 2, 3 and 4.
        assert_eq!(compared, [true, true, true, true, true, false, true]);
    }

    #[test]
    fn a_trail_that_was_too_short_is_solved_again() {
        let mut trails = trails();
        let mut solved = Vec::new();
        for k in (1..=15).step_by(2) {
            let t = f64::from(k);
            turn(&mut trails, k, 0.0);
            // From some time on the next edge is later.
            for at in [0.1, 0.2, 0.4].iter().take(if k < 11 { 2 } else { 3 }) {
                let known = led(&mut trails, (t, 0.0), t + at).is_some_and(|l| l.1);
                solved.push(!known);
                solve(&mut trails, &[(t + at, *at)]);
            }
            turn(&mut trails, k + 1, 3.0);
        }
        // The first is solved, and the uses 1, 2 and 4, to compare; of use 5 what is missing, and
        // all of use 6. Then it is known to its end.
        let wanted: Vec<bool> = [[1, 1].as_slice(), &[1, 1], &[1, 1], &[0, 0], &[1, 1]]
            .into_iter()
            .chain([[0, 0, 1].as_slice(), &[1, 1, 1], &[0, 0, 0]])
            .flatten()
            .map(|&solved| solved == 1)
            .collect();
        assert_eq!(solved, wanted);
    }

    #[test]
    fn another_corner_ends_the_repetition() {
        let mut trails = trails();
        for k in [1, 3, 5] {
            turn(&mut trails, k, 0.0);
            solve(&mut trails, &[(f64::from(k) + 0.1, 2.0)]);
            if k < 5 {
                solve(&mut trails, &[(f64::from(k) + 0.2, 2.0)]);
                turn(&mut trails, k + 1, 3.0);
            }
        }
        assert!(trails.next(5.1).is_some());
        trails.meet_corner();
        assert!(trails.at_corner());
        trails.turn(5.1, &[2.0], vec![1], true);
        assert!(trails.next(5.1).is_none());
    }
}
