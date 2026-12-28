//! The points of a run played from stored waveforms, kept as which waveform played when.
//!
//! A chip on a bus moves the same wires the same way tens of thousands of times a second, and
//! each time a stored waveform of some hundred points is played. Copying them all would cost
//! far more than simulating them. So a [`Journal`] notes at each stop of the run which
//! [`Shape`] each part played and from when, and what every value was at the stop itself. The
//! points in between are made from that when somebody asks for them, on any thread, always
//! the same bit for bit.

use std::ops::Range;
use std::sync::Arc;

use crate::recording::Track;

/// Points of a waveform: all it has, or a window of them.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Curve<'a> {
    pub(crate) times: &'a [f64],
    /// The points' values, `stride` of each.
    pub(crate) values: &'a [f64],
    pub(crate) stride: usize,
    /// Which point of the waveform the first one here is, and which its last one is, here or
    /// not.
    pub(crate) base: usize,
    pub(crate) last: usize,
    /// Its values after the last point, once it came to rest.
    pub(crate) rest: Option<&'a [f64]>,
}

/// Where a moment falls in a [`Curve`].
#[derive(Debug, Clone, Copy)]
pub(crate) enum Place {
    /// At this point, or at the last one there is.
    Point(usize),
    /// After the last point, at rest.
    Rest,
    /// Between point `k` and the next, `h` seconds apart, at the part `s` of the way; the gaps
    /// to the points before and after those two, if they count.
    Between {
        k: usize,
        h: f64,
        s: f64,
        before: Option<f64>,
        after: Option<f64>,
    },
}

impl<'a> Curve<'a> {
    fn time(&self, k: usize) -> f64 {
        self.times[k - self.base]
    }

    pub(crate) fn point(&self, k: usize) -> &'a [f64] {
        let at = (k - self.base) * self.stride;
        &self.values[at..at + self.stride]
    }

    /// The last point not after `tau`.
    pub(crate) fn before(&self, tau: f64) -> usize {
        self.base + self.times.partition_point(|&t| t <= tau).max(1) - 1
    }

    /// Where `tau` falls.
    pub(crate) fn place(&self, tau: f64) -> Place {
        let end = self.base + self.times.len() - 1;
        if end == self.last && tau > self.time(end) && self.rest.is_some() {
            return Place::Rest;
        }
        self.between(tau)
    }

    /// Where `tau` falls among the points.
    pub(crate) fn between(&self, tau: f64) -> Place {
        let k = self.before(tau);
        if self.time(k) >= tau || k == self.last {
            return Place::Point(k);
        }
        let (t0, t1) = (self.time(k), self.time(k + 1));
        let h = t1 - t0;
        Place::Between {
            k,
            h,
            s: (tau - t0) / h,
            before: (k > 1).then(|| t0 - self.time(k - 1)),
            after: (k + 1 < self.last).then(|| self.time(k + 2) - t1),
        }
    }

    /// Value `i` at `place`: between two points, on a cubic through its neighbours.
    pub(crate) fn read(&self, place: Place, i: usize) -> f64 {
        let (k, h, s, before, after) = match place {
            Place::Point(k) => return self.point(k)[i],
            Place::Rest => return self.rest.map_or(f64::NAN, |rest| rest[i]),
            Place::Between {
                k,
                h,
                s,
                before,
                after,
            } => (k, h, s, before, after),
        };
        let (a, b) = (self.point(k)[i], self.point(k + 1)[i]);
        if k == 0 {
            // The first step holds the jump.
            return a + (b - a) * s;
        }
        let (s2, s3) = (s * s, s * s * s);
        let slope = (b - a) / h;
        // The slope at each end, of the parabola through three points, but never so steep
        // that the curve leaves the range between them.
        let hold = |m: f64| {
            if m * slope <= 0.0 {
                0.0
            } else if m.abs() > 3.0 * slope.abs() {
                3.0 * slope
            } else {
                m
            }
        };
        let left = before.map_or(slope, |g| {
            ((a - self.point(k - 1)[i]) / g * h + slope * g) / (g + h)
        });
        let right = after.map_or(slope, |g| {
            (slope * g + (self.point(k + 2)[i] - b) / g * h) / (h + g)
        });
        a * (2.0 * s3 - 3.0 * s2 + 1.0)
            + h * hold(left) * (s3 - 2.0 * s2 + s)
            + b * (3.0 * s2 - 2.0 * s3)
            + h * hold(right) * (s3 - s2)
    }
}

/// How many recorded points a block of [`Shape::blocks`] has.
const BLOCK: usize = 16;

/// Points of a stored waveform as they were when a part played it; many stops share one.
#[derive(Debug)]
pub(crate) struct Shape {
    stride: usize,
    base: usize,
    last: usize,
    times: Vec<f64>,
    values: Vec<f64>,
    rest: Option<Vec<f64>>,
    /// Which points of the waveform are recorded: a line between the others' neighbours is as
    /// good.
    shown: Vec<u32>,
    /// The smallest and the largest of each value over each [`BLOCK`] of recorded points.
    blocks: Vec<[f64; 2]>,
}

impl Shape {
    /// Points `from.start` to `from.end` of `curve`, which holds all of its waveform's, with
    /// the first `stride` values of each; `shown` says which are recorded.
    pub(crate) fn new(
        curve: Curve<'_>,
        stride: usize,
        points: Range<usize>,
        shown: impl Iterator<Item = usize>,
    ) -> Self {
        let mut values = Vec::with_capacity(points.len() * stride);
        for k in points.clone() {
            values.extend_from_slice(&curve.point(k)[..stride]);
        }
        let mut shape = Self {
            stride,
            base: points.start,
            last: curve.last,
            times: curve.times[points].to_vec(),
            values,
            rest: curve.rest.map(|rest| rest[..stride].to_vec()),
            shown: shown.map(|k| k as u32).collect(),
            blocks: Vec::new(),
        };
        let whole = shape.shown.len() / BLOCK;
        let mut blocks = Vec::with_capacity(whole * stride);
        for b in 0..whole {
            for i in 0..stride {
                blocks.push(shape.fold(i, b * BLOCK..(b + 1) * BLOCK));
            }
        }
        shape.blocks = blocks;
        shape
    }

    fn curve(&self) -> Curve<'_> {
        Curve {
            times: &self.times,
            values: &self.values,
            stride: self.stride,
            base: self.base,
            last: self.last,
            rest: self.rest.as_deref(),
        }
    }

    /// How many of the recorded points come before point `k` of the waveform.
    pub(crate) fn shown_before(&self, k: usize) -> usize {
        self.shown.partition_point(|&s| (s as usize) < k)
    }

    fn fold(&self, i: usize, points: Range<usize>) -> [f64; 2] {
        let curve = self.curve();
        let mut range = [f64::INFINITY, f64::NEG_INFINITY];
        for &k in &self.shown[points] {
            let v = curve.point(k as usize)[i];
            range = [range[0].min(v), range[1].max(v)];
        }
        range
    }

    /// The smallest and the largest of value `i` over the recorded points `points`.
    fn range(&self, i: usize, points: Range<usize>) -> [f64; 2] {
        let (first, end) = (points.start.div_ceil(BLOCK), points.end / BLOCK);
        if first >= end {
            return self.fold(i, points);
        }
        let mut range = join(
            self.fold(i, points.start..first * BLOCK),
            self.fold(i, end * BLOCK..points.end),
        );
        for b in first..end {
            range = join(range, self.blocks[b * self.stride + i]);
        }
        range
    }

    /// How many numbers it holds.
    fn size(&self) -> usize {
        self.values.len() + self.times.len() + self.shown.len() / 2 + 2 * self.blocks.len()
    }
}

fn join(a: [f64; 2], b: [f64; 2]) -> [f64; 2] {
    [a[0].min(b[0]), a[1].max(b[1])]
}

/// Where each signal of a run is found while it is played from waveforms.
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct Layout {
    pub(crate) parts: Vec<PartLayout>,
    pub(crate) supplies: Vec<SupplyLayout>,
    /// How many nodes the supplies fix.
    pub(crate) nodes: usize,
    /// By signal.
    homes: Vec<Home>,
}

/// What a part's points hold: its unknowns, what it draws from the fixed nodes around it, and
/// its devices' currents.
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct PartLayout {
    /// The signal each value is.
    pub(crate) columns: Vec<Option<usize>>,
    /// The first value that is drawn from a fixed node, and which node each of them is from.
    pub(crate) rows: usize,
    pub(crate) fixed: Vec<usize>,
}

/// A supply, in the order their currents are found: one that stands on another first.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SupplyLayout {
    /// The node it fixes.
    pub(crate) node: usize,
    /// What that node draws is divided by this.
    pub(crate) by: f64,
    /// The fixed node it stands on, and its current's factor there.
    pub(crate) base: Option<(usize, f64)>,
    /// The signal that is its current.
    pub(crate) column: Option<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Home {
    /// It never moves while the run is played.
    Still,
    /// Value `1` of part `0`'s points.
    Part(usize, usize),
    Supply(usize),
}

impl Layout {
    pub(crate) fn new(
        parts: Vec<PartLayout>,
        supplies: Vec<SupplyLayout>,
        nodes: usize,
        signals: usize,
    ) -> Self {
        let mut homes = vec![Home::Still; signals];
        for (k, part) in parts.iter().enumerate() {
            for (place, column) in part.columns.iter().enumerate() {
                if let Some(column) = *column {
                    homes[column] = Home::Part(k, place);
                }
            }
        }
        for (k, supply) in supplies.iter().enumerate() {
            if let Some(column) = supply.column {
                homes[column] = Home::Supply(k);
            }
        }
        Self {
            parts,
            supplies,
            nodes,
            homes,
        }
    }

    /// The supplies' currents, given to `each`, from what the fixed nodes draw at `count`
    /// moments, node by node, which this uses up.
    pub(crate) fn currents(
        &self,
        drawn: &mut [f64],
        count: usize,
        mut each: impl FnMut(usize, &[f64]),
    ) {
        for (k, supply) in self.supplies.iter().enumerate() {
            let own = supply.node * count;
            for i in 0..count {
                let current = drawn[own + i] / supply.by;
                drawn[own + i] = current;
                if let Some((base, factor)) = supply.base {
                    drawn[base * count + i] += factor * current;
                }
            }
            each(k, &drawn[own..own + count]);
        }
    }
}

/// Room for [`Journal::write`], used again from stop to stop.
#[derive(Debug, Default)]
pub(crate) struct Scratch {
    places: Vec<Place>,
    drawn: Vec<f64>,
}

/// What happened in the pieces of a run that were played, stop by stop.
#[derive(Debug, Clone, Default)]
pub(crate) struct Journal {
    starts: Vec<Start>,
    pub(crate) stops: Vec<Stop>,
    voices: Vec<Voice>,
    numbers: Vec<f64>,
    shapes: Vec<Arc<Shape>>,
    /// Whether the next stop goes on from the last one here.
    pub(crate) going: bool,
}

/// From where on the stops share a layout and follow one another.
#[derive(Debug, Clone)]
struct Start {
    layout: Arc<Layout>,
    /// Where every signal's value before the first stop is, among the numbers.
    levels: usize,
}

/// A stretch played from the point before it up to a stop, whose moment is its last point.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Stop {
    /// How many solved points come before it.
    pub(crate) after: usize,
    pub(crate) time: f64,
    start: usize,
    /// Its first voice, and how many there are.
    voice: usize,
    voices: usize,
    /// Where its numbers are: what the resting parts draw from each fixed node, and then each
    /// voice's values at the stop.
    numbers: usize,
}

/// A part that moves up to a stop.
#[derive(Debug, Clone, Copy)]
struct Voice {
    part: usize,
    shape: usize,
    /// When its waveform started.
    from: f64,
    /// The points it adds: the shape's recorded ones from `first` up to `end`.
    first: usize,
    end: usize,
}

/// A part that moves up to a stop, as the engine hands it over.
pub(crate) struct Played<'a> {
    pub(crate) part: usize,
    pub(crate) shape: Arc<Shape>,
    pub(crate) from: f64,
    pub(crate) shown: Range<usize>,
    /// Its values at the stop.
    pub(crate) values: &'a [f64],
}

/// What a signal does up to a stop.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Moving {
    /// Which signal it is.
    pub signal: usize,
    /// The smallest and the largest value of its own points before the stop, `[∞, −∞]` for
    /// none. Between these, what it was before and what it is at the stop are all its values,
    /// but for as much as a line between recorded points may miss.
    pub range: [f64; 2],
    /// Its value at the stop.
    pub end: f64,
}

impl Journal {
    /// Begins a stretch of stops: `levels` are the signals' values before the first.
    pub(crate) fn start(&mut self, layout: Arc<Layout>, levels: &[f64]) {
        self.starts.push(Start {
            layout,
            levels: self.numbers.len(),
        });
        self.numbers.extend_from_slice(levels);
        self.going = true;
    }

    /// Adds a stop at `time`, `after` as many solved points, up to which `voices` moved;
    /// `still` is what the other parts draw from each fixed node.
    pub(crate) fn stop<'a>(
        &mut self,
        after: usize,
        time: f64,
        still: &[f64],
        voices: impl Iterator<Item = Played<'a>>,
    ) {
        let (voice, numbers) = (self.voices.len(), self.numbers.len());
        self.numbers.extend_from_slice(still);
        for played in voices {
            self.numbers.extend_from_slice(played.values);
            let known = self.shapes.iter().rev().take(64);
            let place = known
                .enumerate()
                .find(|(_, s)| Arc::ptr_eq(s, &played.shape));
            let shape = match place {
                Some((back, _)) => self.shapes.len() - 1 - back,
                None => {
                    self.shapes.push(played.shape);
                    self.shapes.len() - 1
                }
            };
            self.voices.push(Voice {
                part: played.part,
                shape,
                from: played.from,
                first: played.shown.start,
                end: played.shown.end,
            });
        }
        self.stops.push(Stop {
            after,
            time,
            start: self.starts.len() - 1,
            voice,
            voices: self.voices.len() - voice,
            numbers,
        });
    }

    /// The most points stop `at` stands for, itself included.
    pub(crate) fn most_points(&self, at: usize) -> usize {
        let own = self.voices(at).iter().map(|v| v.end - v.first);
        own.sum::<usize>() + 1
    }

    /// How many numbers it holds, those of the shapes that only it has too.
    pub(crate) fn size(&self) -> usize {
        // (Those that others have too are counted by whoever made them.)
        let own = self.shapes.iter().filter(|s| Arc::strong_count(s) == 1);
        let shapes = own.map(|s| s.size());
        self.numbers.len() + 5 * self.voices.len() + 6 * self.stops.len() + shapes.sum::<usize>()
    }

    /// Whether stop `at` is the first after a start, and the signals' values before it.
    pub(crate) fn levels(&self, at: usize) -> Option<&[f64]> {
        let start = self.stops[at].start;
        let first = at == 0 || self.stops[at - 1].start != start;
        first.then(|| {
            let start = &self.starts[start];
            &self.numbers[start.levels..][..start.layout.homes.len()]
        })
    }

    fn layout(&self, at: usize) -> &Layout {
        &self.starts[self.stops[at].start].layout
    }

    fn voices(&self, at: usize) -> &[Voice] {
        let stop = &self.stops[at];
        &self.voices[stop.voice..][..stop.voices]
    }

    /// What the resting parts draw from each fixed node at stop `at`.
    fn still(&self, at: usize) -> &[f64] {
        &self.numbers[self.stops[at].numbers..][..self.layout(at).nodes]
    }

    /// The voices of stop `at`, each with its values there.
    fn ends(&self, at: usize) -> impl Iterator<Item = (&Voice, &[f64])> {
        let layout = self.layout(at);
        let mut numbers = &self.numbers[self.stops[at].numbers + layout.nodes..];
        self.voices(at).iter().map(move |voice| {
            let (own, rest) = numbers.split_at(layout.parts[voice.part].columns.len());
            numbers = rest;
            (voice, own)
        })
    }

    /// The moments of the points between stop `at` and the point before it, into `times`.
    pub(crate) fn times(&self, at: usize, times: &mut Vec<f64>) {
        times.clear();
        let voices = self.voices(at);
        for voice in voices {
            let shape = &self.shapes[voice.shape];
            let shown = &shape.shown[voice.first..voice.end];
            times.extend(
                shown
                    .iter()
                    .map(|&k| voice.from + shape.times[k as usize - shape.base]),
            );
        }
        if voices.len() > 1 {
            times.sort_unstable_by(f64::total_cmp);
        }
        times.dedup();
    }

    /// The first and the last of [`times`](Self::times), and at most how many they are.
    pub(crate) fn span(&self, at: usize) -> Option<(f64, f64, usize)> {
        let mut span: Option<(f64, f64, usize)> = None;
        for voice in self.voices(at).iter().filter(|v| v.first < v.end) {
            let shape = &self.shapes[voice.shape];
            let time = |i: usize| voice.from + shape.times[shape.shown[i] as usize - shape.base];
            let (a, b, n) = (
                time(voice.first),
                time(voice.end - 1),
                voice.end - voice.first,
            );
            span = Some(span.map_or((a, b, n), |s| (s.0.min(a), s.1.max(b), s.2 + n)));
        }
        span
    }

    /// Where each of `times` falls in a voice's waveform.
    fn places(&self, voice: &Voice, times: &[f64], places: &mut Vec<Place>) {
        places.clear();
        let Some(&first) = times.first() else {
            return;
        };
        let curve = self.shapes[voice.shape].curve();
        let end = curve.base + curve.times.len() - 1;
        let mut own = (curve.before(first - voice.from))
            .saturating_sub(1)
            .max(curve.base);
        places.extend(times.iter().map(|&at| {
            while own < end && voice.from + curve.time(own) < at {
                own += 1;
            }
            if voice.from + curve.time(own) == at {
                Place::Point(own)
            } else {
                curve.place(at - voice.from)
            }
        }));
    }

    /// The value of signal `signal` at each of `times`, which are those of stop `at`: added to
    /// `out`; or `None` if it keeps the value it had.
    pub(crate) fn values(
        &self,
        at: usize,
        signal: usize,
        times: &[f64],
        places: &mut Vec<Place>,
        out: &mut Vec<f64>,
    ) -> Option<()> {
        let layout = self.layout(at);
        match layout.homes[signal] {
            Home::Still => None,
            Home::Part(part, value) => {
                let voice = self.voices(at).iter().find(|v| v.part == part)?;
                self.places(voice, times, places);
                let curve = self.shapes[voice.shape].curve();
                out.extend(places.iter().map(|&place| curve.read(place, value)));
                Some(())
            }
            Home::Supply(supply) => {
                let count = times.len();
                let mut drawn: Vec<f64> = Vec::with_capacity(layout.nodes * count);
                for &still in self.still(at) {
                    drawn.resize(drawn.len() + count, still);
                }
                for voice in self.voices(at) {
                    let part = &layout.parts[voice.part];
                    self.places(voice, times, places);
                    let curve = self.shapes[voice.shape].curve();
                    for (value, &node) in (part.rows..).zip(&part.fixed) {
                        for (sum, &place) in drawn[node * count..].iter_mut().zip(&*places) {
                            *sum += curve.read(place, value);
                        }
                    }
                }
                layout.currents(&mut drawn, count, |k, currents| {
                    if k == supply {
                        out.extend_from_slice(currents);
                    }
                });
                Some(())
            }
        }
    }

    /// Adds the points of stop `at`, which are at `times`, to `tracks`, where they come after
    /// `base` others. `level` is what each signal was before, and becomes what it is after.
    pub(crate) fn write(
        &self,
        at: usize,
        times: &[f64],
        base: usize,
        level: &mut [f64],
        tracks: &mut [Track],
        scratch: &mut Scratch,
    ) {
        let layout = self.layout(at);
        let (inner, count) = (&times[..times.len() - 1], times.len());
        let Scratch { places, drawn } = scratch;
        drawn.clear();
        for &still in self.still(at) {
            drawn.resize(drawn.len() + count, still);
        }
        for (voice, ends) in self.ends(at) {
            let part = &layout.parts[voice.part];
            self.places(voice, inner, places);
            let curve = self.shapes[voice.shape].curve();
            for (value, column) in part.columns.iter().enumerate() {
                let Some(column) = *column else { continue };
                let track = &mut tracks[column];
                track.hold(base, level[column]);
                for &place in &*places {
                    track.push(curve.read(place, value));
                }
                track.push(ends[value]);
                level[column] = ends[value];
            }
            if layout.supplies.is_empty() {
                continue;
            }
            for (value, &node) in (part.rows..).zip(&part.fixed) {
                let sums = &mut drawn[node * count..][..count];
                for (sum, &place) in sums.iter_mut().zip(&*places) {
                    *sum += curve.read(place, value);
                }
                sums[count - 1] += ends[value];
            }
        }
        layout.currents(drawn, count, |supply, currents| {
            if let Some(column) = layout.supplies[supply].column {
                let track = &mut tracks[column];
                track.hold(base, level[column]);
                currents.iter().for_each(|&current| track.push(current));
                level[column] = currents[count - 1];
            }
        });
    }

    /// What every signal that moves up to stop `at` does.
    pub(crate) fn moving(&self, at: usize, mut each: impl FnMut(Moving)) {
        let layout = self.layout(at);
        for (voice, ends) in self.ends(at) {
            let shape = &self.shapes[voice.shape];
            let columns = layout.parts[voice.part].columns.iter().zip(ends);
            for (value, (column, &end)) in columns.enumerate() {
                if let Some(signal) = *column {
                    each(Moving {
                        signal,
                        range: shape.range(value, voice.first..voice.end),
                        end,
                    });
                }
            }
        }
        self.currents_at(at, |supply, end| {
            if let Some(signal) = layout.supplies[supply].column {
                each(Moving {
                    signal,
                    range: self.current_range(at, supply),
                    end,
                });
            }
        });
    }

    /// The smallest and the largest current of a supply at the points of stop `at`.
    fn current_range(&self, at: usize, supply: usize) -> [f64; 2] {
        let layout = self.layout(at);
        let own = &layout.supplies[supply];
        let mut on = self.voices(at).iter().filter_map(|voice| {
            let part = &layout.parts[voice.part];
            let place = part.fixed.iter().position(|&node| node == own.node)?;
            Some((voice, part.rows + place))
        });
        let stands = layout.supplies[..supply].iter();
        let alone = !stands
            .clone()
            .any(|s| s.base.is_some_and(|b| b.0 == own.node));
        match (on.next(), on.next()) {
            (None, _) if alone => [f64::INFINITY, f64::NEG_INFINITY],
            (Some((voice, _)), None) if alone && voice.first == voice.end => {
                [f64::INFINITY, f64::NEG_INFINITY]
            }
            (Some((voice, value)), None) if alone => {
                let still = self.still(at)[own.node];
                let range = self.shapes[voice.shape].range(value, voice.first..voice.end);
                let [a, b] = range.map(|v| (still + v) / own.by);
                [a.min(b), a.max(b)]
            }
            _ => {
                let (mut times, mut places, mut values) = (Vec::new(), Vec::new(), Vec::new());
                self.times(at, &mut times);
                let signal = layout.homes.iter();
                let signal = signal.clone().position(|&h| h == Home::Supply(supply));
                if let Some(signal) = signal {
                    self.values(at, signal, &times, &mut places, &mut values);
                }
                (values.iter()).fold([f64::INFINITY, f64::NEG_INFINITY], |r, &v| join(r, [v, v]))
            }
        }
    }

    /// The current of each supply at stop `at`.
    fn currents_at(&self, at: usize, mut each: impl FnMut(usize, f64)) {
        let layout = self.layout(at);
        if layout.supplies.is_empty() {
            return;
        }
        let mut drawn = self.still(at).to_vec();
        for (voice, ends) in self.ends(at) {
            let part = &layout.parts[voice.part];
            for (value, &node) in ends[part.rows..].iter().zip(&part.fixed) {
                drawn[node] += value;
            }
        }
        layout.currents(&mut drawn, 1, |k, current| each(k, current[0]));
    }

    /// The value of `signal` at stop `at`, if it moved.
    pub(crate) fn end(&self, at: usize, signal: usize) -> Option<f64> {
        let layout = self.layout(at);
        match layout.homes[signal] {
            Home::Still => None,
            Home::Part(part, value) => {
                let mut ends = self.ends(at);
                ends.find(|(voice, _)| voice.part == part)
                    .map(|(_, ends)| ends[value])
            }
            Home::Supply(supply) => {
                let mut found = None;
                self.currents_at(at, |k, current| {
                    if k == supply {
                        found = Some(current);
                    }
                });
                found
            }
        }
    }

    /// Whether `signal` may move up to stop `at`.
    pub(crate) fn moves(&self, at: usize, signal: usize) -> bool {
        match self.layout(at).homes[signal] {
            Home::Still => false,
            Home::Part(part, _) => self.voices(at).iter().any(|v| v.part == part),
            Home::Supply(_) => true,
        }
    }

    /// Adds the stops of `more`, which come after these and `solved` solved points.
    pub(crate) fn join(&mut self, more: Journal, solved: usize) {
        let (starts, numbers) = (self.starts.len(), self.numbers.len());
        let (voices, shapes) = (self.voices.len(), self.shapes.len());
        self.starts
            .extend(more.starts.into_iter().map(|start| Start {
                levels: start.levels + numbers,
                ..start
            }));
        self.stops.extend(more.stops.into_iter().map(|stop| Stop {
            after: stop.after + solved,
            start: stop.start + starts,
            voice: stop.voice + voices,
            numbers: stop.numbers + numbers,
            ..stop
        }));
        self.voices
            .extend(more.voices.into_iter().map(|voice| Voice {
                shape: voice.shape + shapes,
                ..voice
            }));
        self.numbers.extend_from_slice(&more.numbers);
        self.shapes.extend(more.shapes);
        self.going = more.going;
    }

    /// What is here, leaving none.
    pub(crate) fn take(&mut self) -> Self {
        let next = Self {
            stops: Vec::with_capacity(self.stops.len()),
            voices: Vec::with_capacity(self.voices.len()),
            numbers: Vec::with_capacity(self.numbers.len()),
            ..Self::default()
        };
        std::mem::replace(self, next)
    }
}
