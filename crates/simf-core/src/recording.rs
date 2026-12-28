//! The points of a transient run, each signal stored only where it changes.
//!
//! In a circuit with a chip most signals rest most of the time, while a few move. A
//! [`Dataset`] holds every signal at every point; a [`Recording`] holds the times, and of
//! each signal the values that differ from the one before. Nothing else is left out: the
//! dataset made from it is the same, bit for bit.

use std::borrow::Cow;
use std::ops::Range;

use crate::{AnalysisKind, Dataset, Signal, SignalKind};

/// The points of a transient run, or of a piece of one, as its signals' changes.
#[derive(Debug, Clone)]
pub struct Recording {
    analysis: AnalysisKind,
    pub(crate) axis: Signal,
    pub(crate) tracks: Vec<Track>,
}

/// One signal of a [`Recording`].
#[derive(Debug, Clone)]
pub struct Track {
    name: String,
    kind: SignalKind,
    /// The number of points.
    len: usize,
    /// What it is before its first value here: the last one of the pieces taken before.
    before: f64,
    /// The values, each but the first of a span with the point after that of the one before.
    values: Vec<f64>,
    /// Where the values are: from point `at` on, those from `from` on, up to the next span's.
    /// At the points after them, until the next span, the signal keeps the last one.
    spans: Vec<Span>,
}

#[derive(Debug, Clone, Copy)]
struct Span {
    at: usize,
    from: usize,
}

/// What a signal does over some points in a row ([`Track::stretches`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Stretch<'a> {
    /// It has these values, one per point.
    Values(&'a [f64]),
    /// It keeps the value it had, this one, at every point.
    Held(f64),
}

impl Track {
    fn new(name: String, kind: SignalKind) -> Self {
        Self {
            name,
            kind,
            len: 0,
            // Never read: the first point gives a value, or is this very one.
            before: f64::NAN,
            values: Vec::new(),
            spans: Vec::new(),
        }
    }

    /// The signal's name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// What it measures.
    pub fn kind(&self) -> SignalKind {
        self.kind
    }

    /// The last value, or before any point of this piece, the one of the pieces before.
    fn level(&self) -> f64 {
        self.values.last().copied().unwrap_or(self.before)
    }

    /// Its value at the last point, if there are points.
    pub fn last(&self) -> Option<f64> {
        (self.len > 0).then(|| self.level())
    }

    /// The end of the last span: the first point that only repeats its last value.
    fn told(&self) -> usize {
        self.spans
            .last()
            .map_or(0, |s| s.at + self.values.len() - s.from)
    }

    /// Its value at the next point.
    pub(crate) fn push(&mut self, value: f64) {
        // (By the bits: −0 is not 0, and a NaN is itself.)
        if value.to_bits() != self.level().to_bits() {
            if self.spans.is_empty() || self.told() != self.len {
                self.spans.push(Span {
                    at: self.len,
                    from: self.values.len(),
                });
            }
            self.values.push(value);
        }
        self.len += 1;
    }

    /// Makes it have `count` points, the new ones with the value `level`.
    pub(crate) fn hold(&mut self, count: usize, level: f64) {
        if self.len < count {
            self.push(level);
            self.len = count;
        }
    }

    /// What it does, in order: its values where it moves, and the stretches where it keeps
    /// one.
    pub fn stretches(&self) -> impl Iterator<Item = (Range<usize>, Stretch<'_>)> {
        let first = self.spans.first().map_or(self.len, |s| s.at);
        let start = (first > 0).then_some((0..first, Stretch::Held(self.before)));
        let spans = self.spans.iter().enumerate().flat_map(|(k, span)| {
            let next = self.spans.get(k + 1);
            let values = &self.values[span.from..next.map_or(self.values.len(), |n| n.from)];
            let (told, end) = (span.at + values.len(), next.map_or(self.len, |n| n.at));
            let last = values[values.len() - 1];
            [
                Some((span.at..told, Stretch::Values(values))),
                (told < end).then_some((told..end, Stretch::Held(last))),
            ]
        });
        start.into_iter().chain(spans.flatten())
    }

    /// Its value at every point.
    pub fn values(&self) -> Cow<'_, [f64]> {
        if self.values.len() == self.len {
            return Cow::Borrowed(&self.values);
        }
        let mut all = Vec::with_capacity(self.len);
        for (points, stretch) in self.stretches() {
            match stretch {
                Stretch::Values(values) => all.extend_from_slice(values),
                Stretch::Held(value) => all.resize(points.end, value),
            }
        }
        Cow::Owned(all)
    }

    fn into_values(self) -> Vec<f64> {
        if self.values.len() == self.len {
            return self.values;
        }
        self.values().into_owned()
    }

    /// What it does over the points `points`, in order. `place` is a span at or before the one
    /// they start in (0 always is), and becomes the one they end in.
    pub fn stretches_in<'a>(
        &'a self,
        points: Range<usize>,
        place: &'a mut usize,
    ) -> impl Iterator<Item = (Range<usize>, Stretch<'a>)> {
        let mut at = points.start;
        std::iter::from_fn(move || {
            if at >= points.end {
                return None;
            }
            let from = at;
            while self.spans.get(*place + 1).is_some_and(|s| s.at <= at) {
                *place += 1;
            }
            let Some(span) = self.spans.get(*place).filter(|s| s.at <= at) else {
                // Before its first value.
                let end = self.spans.first().map_or(points.end, |s| s.at);
                at = end.min(points.end);
                return Some((from..at, Stretch::Held(self.before)));
            };
            let next = self.spans.get(*place + 1);
            let values = &self.values[span.from..next.map_or(self.values.len(), |n| n.from)];
            let told = span.at + values.len();
            if from < told {
                at = told.min(points.end);
                let values = &values[from - span.at..at - span.at];
                return Some((from..at, Stretch::Values(values)));
            }
            at = next.map_or(points.end, |n| n.at).min(points.end);
            Some((from..at, Stretch::Held(values[values.len() - 1])))
        })
    }

    /// Adds the points `points` of `from`, which come right after its own; for `place` see
    /// [`stretches_in`](Self::stretches_in).
    pub(crate) fn copy(&mut self, from: &Track, points: Range<usize>, place: &mut usize) {
        for (points, stretch) in from.stretches_in(points, place) {
            match stretch {
                Stretch::Values(values) => values.iter().for_each(|&v| self.push(v)),
                Stretch::Held(value) => self.hold(self.len + points.len(), value),
            }
        }
    }

    /// Adds the points of `more`, which come right after its own.
    fn join(&mut self, more: &Track) {
        for (points, stretch) in more.stretches() {
            match stretch {
                Stretch::Values(values) => {
                    // The first may repeat the last one here. From the second on, each
                    // differs from the one before, and goes to the span of the second.
                    let (one_by_one, rest) = values.split_at(values.len().min(2));
                    one_by_one.iter().for_each(|&v| self.push(v));
                    self.values.extend_from_slice(rest);
                    self.len += rest.len();
                }
                Stretch::Held(value) => self.hold(self.len + points.len(), value),
            }
        }
    }

    /// The points so far, leaving none, but what the signal is now.
    fn take(&mut self) -> Track {
        // The next piece is about as large.
        let next = Track {
            name: self.name.clone(),
            kind: self.kind,
            len: 0,
            before: self.level(),
            values: Vec::with_capacity(self.values.len()),
            spans: Vec::with_capacity(self.spans.len()),
        };
        std::mem::replace(self, next)
    }
}

impl Recording {
    /// The points of `dataset`: `None` unless it has an axis, and each of its signals is real
    /// and has a value at every point.
    pub fn from_dataset(dataset: &Dataset) -> Option<Self> {
        let axis = dataset.axis.clone()?;
        let track = |signal: &Signal| {
            let whole = signal.values.len() == axis.values.len() && !signal.is_complex();
            whole.then(|| {
                let mut track = Track::new(signal.name.clone(), signal.kind);
                signal.values.iter().for_each(|&v| track.push(v));
                track
            })
        };
        Some(Self {
            analysis: dataset.analysis,
            tracks: dataset.signals.iter().map(track).collect::<Option<_>>()?,
            axis,
        })
    }

    /// The number of points.
    pub fn len(&self) -> usize {
        self.axis.values.len()
    }

    /// Whether there are no points.
    pub fn is_empty(&self) -> bool {
        self.axis.values.is_empty()
    }

    /// The time of each point, in seconds.
    pub fn times(&self) -> &[f64] {
        &self.axis.values
    }

    /// The signals, in the order of [`Simulator::transient`](crate::Simulator::transient)'s
    /// results.
    pub fn tracks(&self) -> &[Track] {
        &self.tracks
    }

    /// Finds a signal by name, ignoring case.
    pub fn track(&self, name: &str) -> Option<&Track> {
        self.tracks
            .iter()
            .find(|t| t.name.eq_ignore_ascii_case(name))
    }

    /// The numbers it holds: the times, and the values of the signals. (Where each stretch
    /// of values starts takes room too, as much as two numbers.)
    pub fn stored(&self) -> usize {
        self.len() + self.tracks.iter().map(|t| t.values.len()).sum::<usize>()
    }

    /// Adds the points of `more`, the next piece of the same run, to the end.
    pub fn join(&mut self, more: Recording) {
        self.axis.values.extend_from_slice(&more.axis.values);
        for (track, more) in self.tracks.iter_mut().zip(&more.tracks) {
            track.join(more);
        }
    }

    /// A piece with no points yet, from where this one starts.
    pub(crate) fn next_piece(&self) -> Recording {
        let track = |track: &Track| Track {
            before: track.before,
            ..Track::new(track.name.clone(), track.kind)
        };
        Recording {
            analysis: self.analysis,
            axis: Signal::new(self.axis.name.clone(), self.axis.kind),
            tracks: self.tracks.iter().map(track).collect(),
        }
    }

    /// Gives every signal a value at every time: those that have none yet keep their `level`.
    pub(crate) fn hold(&mut self, level: &[f64]) {
        let count = self.len();
        for (track, &level) in self.tracks.iter_mut().zip(level) {
            track.hold(count, level);
        }
    }

    /// The points so far, leaving none: those added after them are the next piece.
    pub fn take(&mut self) -> Recording {
        let next = Vec::with_capacity(self.axis.values.len());
        Recording {
            analysis: self.analysis,
            axis: Signal {
                values: std::mem::replace(&mut self.axis.values, next),
                ..Signal::new(self.axis.name.clone(), self.axis.kind)
            },
            tracks: self.tracks.iter_mut().map(Track::take).collect(),
        }
    }

    /// Every signal at every point.
    pub fn into_dataset(self) -> Dataset {
        let signal = |mut track: Track| Signal {
            name: std::mem::take(&mut track.name),
            kind: track.kind,
            values: track.into_values(),
            imaginary: None,
        };
        Dataset {
            analysis: self.analysis,
            axis: Some(self.axis),
            signals: self.tracks.into_iter().map(signal).collect(),
            events: Vec::new(),
        }
    }
}
