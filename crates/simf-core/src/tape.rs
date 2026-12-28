//! A transient run as the engine notes it: the points it solved, and between them the
//! stretches it played from stored waveforms, as which waveform played when.
//!
//! See [`played`](crate::played) for the second half. Whoever wants the points makes them
//! with [`Tape::into_recording`]; whoever only draws a line can ask how far each signal went
//! up to each stop, and for the points in between only where it matters.

use std::ops::Range;

use crate::played::{Journal, Moving, Scratch};
use crate::{Dataset, Recording, Stretch};

/// Some points of a transient run, not all of them written out.
#[derive(Debug, Clone)]
pub struct Tape {
    pub(crate) solved: Recording,
    pub(crate) journal: Journal,
}

impl From<Recording> for Tape {
    /// Points all written out.
    fn from(points: Recording) -> Self {
        Self::new(points)
    }
}

/// What comes next on a [`Tape`].
#[derive(Debug, Clone, PartialEq)]
pub enum Section {
    /// These points of [`Tape::solved`].
    Solved(Range<usize>),
    /// These stops of the stretches played from waveforms.
    Played(Range<usize>),
}

impl Tape {
    pub(crate) fn new(solved: Recording) -> Self {
        Self {
            solved,
            journal: Journal::default(),
        }
    }

    /// Whether there are no points.
    pub fn is_empty(&self) -> bool {
        self.solved.is_empty() && self.journal.stops.is_empty()
    }

    /// The points the engine solved: some of the tape's, each signal with its values there.
    pub fn solved(&self) -> &Recording {
        &self.solved
    }

    /// How many stops the stretches played from waveforms have.
    pub fn stops(&self) -> usize {
        self.journal.stops.len()
    }

    /// The time of a stop: that of its last point.
    pub fn stop_time(&self, at: usize) -> f64 {
        self.journal.stops[at].time
    }

    /// The first stop at `t` or later (one more than the last, if none is).
    pub fn stop_from(&self, t: f64) -> usize {
        self.journal.stops.partition_point(|stop| stop.time < t)
    }

    /// The most points stop `at` stands for, itself included.
    pub fn points_at(&self, at: usize) -> usize {
        self.journal.most_points(at)
    }

    /// What is on it, in order of time.
    pub fn sections(&self) -> Vec<Section> {
        let mut sections = Vec::new();
        let (mut solved, mut first) = (0, 0);
        for (at, stop) in self.journal.stops.iter().enumerate() {
            if stop.after > solved {
                if first < at {
                    sections.push(Section::Played(first..at));
                    first = at;
                }
                sections.push(Section::Solved(solved..stop.after));
                solved = stop.after;
            }
        }
        if first < self.stops() {
            sections.push(Section::Played(first..self.stops()));
        }
        if solved < self.solved.len() {
            sections.push(Section::Solved(solved..self.solved.len()));
        }
        sections
    }

    /// How many numbers it holds.
    pub fn stored(&self) -> usize {
        self.solved.stored() + self.journal.size()
    }

    /// The values the signals have just before stop `at`, if it is the first of a stretch.
    pub fn levels(&self, at: usize) -> Option<&[f64]> {
        self.journal.levels(at)
    }

    /// What every signal that moves up to stop `at` does.
    pub fn moving(&self, at: usize, each: impl FnMut(Moving)) {
        self.journal.moving(at, each);
    }

    /// The first and the last moment of the points between stop `at` and the point before it,
    /// and at most how many they are.
    pub fn span(&self, at: usize) -> Option<(f64, f64, usize)> {
        self.journal.span(at)
    }

    /// The values of `signals` over `from ≤ t ≤ to`, as the points where one of them may move
    /// and those needed to draw a line to them: a time for each, and for each signal its values.
    /// The line between two of the points, at least one of them within the interval or on
    /// each side of it, is what the signal does there.
    pub fn series(&self, signals: &[usize], from: f64, to: f64) -> (Vec<f64>, Vec<Vec<f64>>) {
        let mut out = Series {
            times: Vec::new(),
            values: vec![Vec::new(); signals.len()],
            level: vec![f64::NAN; signals.len()],
            since: f64::NAN,
        };
        let mut spans = vec![0; signals.len()];
        let mut places = Vec::new();
        let mut times = Vec::new();
        for section in self.sections() {
            if out.since >= to {
                break;
            }
            match section {
                Section::Solved(points) => {
                    let all = &self.solved.times()[points.clone()];
                    // One more on each side, where the line comes from and goes to.
                    let first = all.partition_point(|&t| t < from).max(1) - 1;
                    let end = (all.partition_point(|&t| t <= to) + 1).min(all.len());
                    let some = points.start + first..points.start + end;
                    out.rest();
                    out.times.extend_from_slice(&all[first..end]);
                    let of = signals.iter().zip(&mut spans).zip(&mut out.values);
                    for ((&signal, place), values) in of {
                        let track = &self.solved.tracks()[signal];
                        for (points, stretch) in track.stretches_in(some.clone(), place) {
                            match stretch {
                                Stretch::Values(more) => values.extend_from_slice(more),
                                Stretch::Held(value) => {
                                    values.resize(values.len() + points.len(), value);
                                }
                            }
                        }
                    }
                    for (level, values) in out.level.iter_mut().zip(&out.values) {
                        *level = values[values.len() - 1];
                    }
                    out.since = all[end - 1];
                }
                Section::Played(stops) => {
                    // From the first stop within, but knowing what each signal was before it.
                    let inside = &self.journal.stops[stops.clone()];
                    let first = stops.start + inside.partition_point(|s| s.time < from);
                    if first == stops.end {
                        out.skip_to(self, stops.end - 1, stops.start, signals);
                        continue;
                    }
                    if first > stops.start {
                        out.skip_to(self, first - 1, stops.start, signals);
                    }
                    for at in first..stops.end {
                        if let Some(levels) = self.journal.levels(at) {
                            let levels = signals.iter().map(|&s| levels[s]);
                            if !levels.clone().eq(out.level.iter().copied()) {
                                out.rest();
                                out.level.clear();
                                out.level.extend(levels);
                                // From the first point on, which may be the stop's own.
                                let stop = self.journal.stops[at].time;
                                out.since = self.span(at).map_or(stop, |span| span.0);
                                out.rest();
                            }
                        }
                        let time = self.journal.stops[at].time;
                        if signals.iter().any(|&s| self.journal.moves(at, s)) {
                            out.rest();
                            self.journal.times(at, &mut times);
                            for (k, &signal) in signals.iter().enumerate() {
                                let values = &mut out.values[k];
                                let moved =
                                    self.journal.values(at, signal, &times, &mut places, values);
                                if moved.is_none() {
                                    values.resize(values.len() + times.len(), out.level[k]);
                                }
                                if let Some(end) = self.journal.end(at, signal) {
                                    out.level[k] = end;
                                }
                                values.push(out.level[k]);
                            }
                            out.times.extend_from_slice(&times);
                            out.times.push(time);
                        }
                        out.since = time;
                        if time >= to {
                            break;
                        }
                    }
                }
            }
        }
        out.rest();
        (out.times, out.values)
    }

    /// The points of `signal` between stop `at` and the point before it: their times, and its
    /// values there; none if it does not move.
    pub fn between(&self, at: usize, signal: usize) -> (Vec<f64>, Vec<f64>) {
        let (mut times, mut values) = (Vec::new(), Vec::new());
        self.journal.times(at, &mut times);
        let mut places = Vec::new();
        if (self.journal)
            .values(at, signal, &times, &mut places, &mut values)
            .is_none()
        {
            times.clear();
        }
        (times, values)
    }

    /// The time of its last point.
    pub fn end(&self) -> Option<f64> {
        let solved = self.solved.times().last().copied();
        let stop = self.journal.stops.last();
        match stop {
            Some(stop) if stop.after == self.solved.len() => Some(stop.time),
            _ => solved,
        }
    }

    /// The time of its first point.
    pub fn start(&self) -> Option<f64> {
        match self.journal.stops.first() {
            Some(stop) if stop.after == 0 => {
                Some(self.span(0).map_or(stop.time, |span| span.0.min(stop.time)))
            }
            _ => self.solved.times().first().copied(),
        }
    }

    /// The value of `signal` at stop `at`, one of those from `first` on.
    fn value_at(&self, at: usize, first: usize, signal: usize) -> f64 {
        for at in (first..at + 1).rev() {
            if let Some(value) = self.journal.end(at, signal) {
                return value;
            }
            if let Some(levels) = self.journal.levels(at) {
                return levels[signal];
            }
        }
        f64::NAN
    }

    /// Adds the points of `more`, the next piece of the same run, to the end.
    pub fn join(&mut self, more: Tape) {
        let solved = self.solved.len();
        self.solved.join(more.solved);
        self.journal.join(more.journal, solved);
    }

    /// The points so far, leaving none: those added after them are the next piece.
    pub(crate) fn take(&mut self) -> Self {
        Self {
            solved: self.solved.take(),
            journal: self.journal.take(),
        }
    }

    /// Every point.
    pub fn into_recording(self) -> Recording {
        if self.journal.stops.is_empty() {
            return self.solved;
        }
        let mut out = self.solved.next_piece();
        let mut level: Vec<f64> = Vec::new();
        let mut places = vec![0; out.tracks.len()];
        let mut times = Vec::new();
        let mut scratch = Scratch::default();
        for section in self.sections() {
            match section {
                Section::Solved(points) => {
                    // (Those that did not move while it was played.)
                    out.hold(&level);
                    out.axis
                        .values
                        .extend_from_slice(&self.solved.times()[points.clone()]);
                    for ((track, from), place) in out
                        .tracks
                        .iter_mut()
                        .zip(&self.solved.tracks)
                        .zip(&mut places)
                    {
                        track.copy(from, points.clone(), place);
                    }
                }
                Section::Played(stops) => {
                    for at in stops {
                        if let Some(levels) = self.journal.levels(at) {
                            out.hold(&level);
                            level.clear();
                            level.extend_from_slice(levels);
                        }
                        self.journal.times(at, &mut times);
                        times.push(self.journal.stops[at].time);
                        let base = out.len();
                        out.axis.values.extend_from_slice(&times);
                        (self.journal).write(
                            at,
                            &times,
                            base,
                            &mut level,
                            &mut out.tracks,
                            &mut scratch,
                        );
                    }
                }
            }
        }
        out.hold(&level);
        out
    }

    /// Every signal at every point.
    pub fn into_dataset(self) -> Dataset {
        self.into_recording().into_dataset()
    }
}

/// The points of some signals being gathered ([`Tape::series`]).
struct Series {
    times: Vec<f64>,
    values: Vec<Vec<f64>>,
    /// The signals' values at the last point looked at, and its time.
    level: Vec<f64>,
    since: f64,
}

impl Series {
    /// Adds the last point looked at, if it is not there: from the one before it the signals
    /// kept their values.
    fn rest(&mut self) {
        let last = self.times.last().copied().unwrap_or(f64::NEG_INFINITY);
        // (Before any point there is no time.)
        if self.since > last {
            self.times.push(self.since);
            for (values, &level) in self.values.iter_mut().zip(&self.level) {
                values.push(level);
            }
        }
    }

    /// Passes the stops of `tape` up to `at`, those from `first` on being together.
    fn skip_to(&mut self, tape: &Tape, at: usize, first: usize, signals: &[usize]) {
        for (level, &signal) in self.level.iter_mut().zip(signals) {
            *level = tape.value_at(at, first, signal);
        }
        self.since = tape.stop_time(at);
        // (Whatever came before is not needed: this is the point before the interval.)
        self.times.clear();
        self.values.iter_mut().for_each(Vec::clear);
        self.rest();
    }
}
