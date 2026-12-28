//! Waveform data ready for drawing: the points of one run, and a min/max pyramid per
//! signal, so that a pixel column of a plot can be drawn from the true extremes of the
//! points it covers in O(log n), however many points there are.
//!
//! No egui here: the viewer asks [`Table::extremes`] for each pixel column and draws
//! what it gets.

use std::fmt;
use std::sync::Arc;

/// Points per block of the pyramid's finest level.
pub const BLOCK: usize = 16;

/// The most points a signal has in one piece of a long live run: the pieces come many times a
/// second.
const DENSE: usize = 256;

/// The most points a live run's signal keeps: about two million.
pub const LIVE_BUDGET: usize = 1 << 21;

/// How far a point left out when a table is thinned may lie from the line drawn
/// without it, as a part of the signal's whole range so far: under half a pixel on a
/// plot 1000 pixels high.
pub const THIN_TOLERANCE: f64 = 5e-4;

/// What a kept point stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// A point as it was pushed, with its neighbors still there.
    Raw,
    /// A point as it was pushed; points near it may have been left out, each within
    /// [`THIN_TOLERANCE`] of the line without them.
    Kept,
    /// The start of a merged block: this value and the next are its extremes.
    First,
    /// The end of a merged block.
    Second,
}

impl Kind {
    fn merged(self) -> bool {
        matches!(self, Kind::First | Kind::Second)
    }
}

/// What becomes of the points when a table is thinned, in order.
#[derive(Debug, Clone, Copy)]
enum Piece {
    /// The point stays, as this kind.
    Point(usize, Kind),
    /// The points of the range (two or more) become two: their extremes.
    Block(usize, usize),
}

/// What the drawn line does over an x interval: its value where it enters and where it
/// leaves the interval, and its smallest and largest value inside it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Extremes {
    /// The value at the start of the interval (or where the line starts, if later).
    pub first: f64,
    /// The value at the end of the interval (or where the line ends, if earlier).
    pub last: f64,
    /// The smallest value of the line over the interval.
    pub min: f64,
    /// The largest value of the line over the interval.
    pub max: f64,
}

/// Why points cannot make a table.
#[derive(Debug, Clone, PartialEq)]
pub enum TableError {
    /// A signal has not as many values as there are x values.
    Lengths {
        /// x values.
        x: usize,
        /// The signal's values.
        signal: usize,
    },
    /// The x values go back (or one is not a number): the line would fold over itself.
    Unsorted {
        /// The index of the first x value smaller than the one before it.
        at: usize,
    },
}

impl fmt::Display for TableError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TableError::Lengths { x, signal } => {
                write!(f, "a signal has {signal} values for {x} points")
            }
            TableError::Unsorted { at } => {
                write!(f, "the x values go back at point {}", at + 1)
            }
        }
    }
}

/// The smallest and largest of two pairs.
fn combine(a: [f64; 2], b: [f64; 2]) -> [f64; 2] {
    [a[0].min(b[0]), a[1].max(b[1])]
}

/// The smallest and largest of `values` (`[∞, −∞]` for none; NaNs are skipped).
fn fold(values: &[f64]) -> [f64; 2] {
    values
        .iter()
        .fold([f64::INFINITY, f64::NEG_INFINITY], |m, &v| {
            combine(m, [v, v])
        })
}

/// The value at `t` of the straight line from `(x0, y0)` to `(x1, y1)`, with
/// `x0 < t < x1`. Between a finite and an infinite value (a magnitude of 0 in dB) the
/// line has no value: the nearer end's is taken.
pub(crate) fn interpolate(x0: f64, y0: f64, x1: f64, y1: f64, t: f64) -> f64 {
    if y0 == y1 {
        return y0;
    }
    let fraction = (t - x0) / (x1 - x0);
    if !(y0.is_finite() && y1.is_finite()) {
        return if fraction < 0.5 { y0 } else { y1 };
    }
    y0 + (y1 - y0) * fraction
}

/// One signal's values and their pyramid: level `k` holds the smallest and largest
/// value of each whole block of `BLOCK << k` points.
#[derive(Debug, Clone, Default, PartialEq)]
struct Column {
    y: Vec<f64>,
    levels: Vec<Vec<[f64; 2]>>,
}

impl Column {
    fn new(y: Vec<f64>) -> Self {
        let mut column = Self {
            y,
            levels: Vec::new(),
        };
        column.add_blocks(0);
        column
    }

    /// Leaves it without points, keeping its memory.
    fn clear(&mut self) {
        self.y.clear();
        self.levels.iter_mut().for_each(Vec::clear);
    }

    /// Adds `values` to the end.
    fn extend(&mut self, values: &[f64]) {
        let whole = self.y.len() / BLOCK;
        self.y.extend_from_slice(values);
        self.add_blocks(whole);
    }

    /// Adds the whole blocks from block `from` on, the first not in the pyramid yet.
    fn add_blocks(&mut self, from: usize) {
        for k in from..self.y.len() / BLOCK {
            let block = fold(&self.y[k * BLOCK..(k + 1) * BLOCK]);
            self.push_level(0, block);
        }
    }

    fn push_level(&mut self, k: usize, pair: [f64; 2]) {
        if self.levels.len() == k {
            self.levels.push(Vec::new());
        }
        let level = &mut self.levels[k];
        level.push(pair);
        let len = level.len();
        if len.is_multiple_of(2) {
            let up = combine(level[len - 2], level[len - 1]);
            self.push_level(k + 1, up);
        }
    }

    /// The smallest and largest of `y[i..j]` (`[∞, −∞]` when empty).
    fn range(&self, i: usize, j: usize) -> [f64; 2] {
        if i >= j {
            return fold(&[]);
        }
        let head_end = j.min(i.next_multiple_of(BLOCK));
        let mut m = fold(&self.y[i..head_end]);
        if head_end < j {
            let (mut lo, mut hi) = (head_end / BLOCK, j / BLOCK);
            let tail = hi * BLOCK;
            let mut k = 0;
            while lo < hi {
                let level = &self.levels[k];
                if lo & 1 == 1 {
                    m = combine(m, level[lo]);
                    lo += 1;
                }
                if hi & 1 == 1 {
                    hi -= 1;
                    m = combine(m, level[hi]);
                }
                lo >>= 1;
                hi >>= 1;
                k += 1;
            }
            m = combine(m, fold(&self.y[tail.max(head_end)..j]));
        }
        m
    }
}

/// Adds to `to` what a thinning whose pieces are `pieces` leaves of the values `y`.
fn follow(pieces: &[Piece], y: &[f64], to: &mut Vec<f64>) {
    for piece in pieces {
        match *piece {
            Piece::Point(i, _) => to.push(y[i]),
            Piece::Block(i, j) => to.extend(ends(&y[i..j])),
        }
    }
}

/// The points of one run: x values in order, and each signal's values with its
/// pyramid.
///
/// A table fed by a live run has a point budget. Past it, all but the newest points are
/// **thinned**, in two ways:
///
/// - First, of the oldest three quarters, the points the lines do not need are left
///   out: those within
///   [`THIN_TOLERANCE`] of the line without them, for every signal. A square wave
///   keeps its edges where they were.
/// - Only when that leaves more than three quarters of the budget, blocks of [`BLOCK`]
///   points of the oldest half are **merged**, the oldest first: each becomes two, at the block's first
///   and last x, carrying each signal's smallest and largest value over the block in
///   the order they came. The shape inside a block is lost, its extremes are not:
///   [`extremes`](Table::extremes) over any part of it gives its whole height, and
///   [`merged_range`](Table::merged_range) says that a place is inside one. Blocks
///   already merged are merged again only when there is nothing else to merge. A table
///   far over its budget (that of a live run's signal can fall) loses more than the oldest half so,
///   but never the newest points, as many as half its budget.
///
/// The stretch given to [`protect`](Table::protect) (what is being looked at) is left
/// alone.
///
/// A clone shares its points with the original until one of them changes, so that another
/// thread can thin a clone while the window goes on drawing the original.
#[derive(Debug, Clone, PartialEq)]
pub struct Table {
    x: Arc<Vec<f64>>,
    kinds: Arc<Vec<Kind>>,
    columns: Arc<Vec<Column>>,
    budget: Option<usize>,
    protected: Option<(f64, f64)>,
}

impl Table {
    /// A table of the points `(x[i], signals[s][i])`. The x values must not go back
    /// (equal values are allowed: a jump).
    pub fn new(x: Vec<f64>, signals: Vec<Vec<f64>>) -> Result<Self, TableError> {
        if let Some(signal) = signals.iter().find(|s| s.len() != x.len()) {
            return Err(TableError::Lengths {
                x: x.len(),
                signal: signal.len(),
            });
        }
        if x.first().is_some_and(|v| v.is_nan()) {
            return Err(TableError::Unsorted { at: 0 });
        }
        if let Some(at) = x.windows(2).position(|w| w[1] < w[0] || w[1].is_nan()) {
            return Err(TableError::Unsorted { at: at + 1 });
        }
        Ok(Self {
            kinds: Arc::new(vec![Kind::Raw; x.len()]),
            x: Arc::new(x),
            columns: Arc::new(signals.into_iter().map(Column::new).collect()),
            budget: None,
            protected: None,
        })
    }

    /// An empty table of `signals` signals, for points pushed one by one.
    pub fn empty(signals: usize) -> Self {
        Self::new(Vec::new(), vec![Vec::new(); signals]).expect("empty columns")
    }

    /// Has the memory for `points` points at once. (A table that needs more takes twice as
    /// much as it had: tables with different amounts do so at different times.)
    pub(super) fn with_room_for(mut self, points: usize) -> Self {
        Arc::make_mut(&mut self.x).reserve_exact(points);
        Arc::make_mut(&mut self.kinds).reserve_exact(points);
        for column in Arc::make_mut(&mut self.columns) {
            column.y.reserve_exact(points);
        }
        self
    }

    /// Keeps at most `budget` points, thinning the older ones when there would be more
    /// (see the type's documentation). `None`: keep everything.
    ///
    /// # Panics
    /// If the budget is below `4 · BLOCK` points: thinning would not shrink it.
    pub fn with_budget(mut self, budget: Option<usize>) -> Self {
        if let Some(b) = budget {
            assert!(
                b >= 4 * BLOCK,
                "a point budget needs at least {} points",
                4 * BLOCK
            );
        }
        self.budget = budget;
        self.thin_to_budget();
        self
    }

    /// Leaves the points over `a ≤ x ≤ b` (and the one on each side) as they are when
    /// the table is thinned, as long as they are at most a quarter of the budget.
    /// `None`: no stretch is spared.
    pub fn protect(&mut self, stretch: Option<(f64, f64)>) {
        self.protected = stretch;
    }

    /// The stretch given to [`protect`](Table::protect).
    pub fn protected(&self) -> Option<(f64, f64)> {
        self.protected
    }

    /// Whether `thinned`, made from this table, lost points of the stretch that this one
    /// protects now (another may have been when the thinning began).
    pub fn is_spoiled_in(&self, thinned: &Table) -> bool {
        let spared = &self.x[self.spared()];
        match (spared.first(), spared.last()) {
            // A thinning that spares them leaves every one.
            (Some(&a), Some(&b)) => thinned.indices(a, b).len() < spared.len(),
            _ => false,
        }
    }

    /// Number of points.
    pub fn len(&self) -> usize {
        self.x.len()
    }

    /// Whether there are no points.
    pub fn is_empty(&self) -> bool {
        self.x.is_empty()
    }

    /// Number of signals.
    pub fn signals(&self) -> usize {
        self.columns.len()
    }

    /// The x values.
    pub fn x(&self) -> &[f64] {
        &self.x
    }

    /// The values of signal `s`.
    pub fn y(&self, s: usize) -> &[f64] {
        &self.columns[s].y
    }

    /// The first and last x, if there are points.
    pub fn x_range(&self) -> Option<(f64, f64)> {
        Some((*self.x.first()?, *self.x.last()?))
    }

    /// Adds a point: `x` must not be below the last one, and `values` holds one value per
    /// signal. Amortized O(1), thinning included.
    pub fn push(&mut self, x: f64, values: &[f64]) -> Result<(), TableError> {
        if values.len() != self.columns.len() {
            return Err(TableError::Lengths {
                x: self.columns.len(),
                signal: values.len(),
            });
        }
        let columns: Vec<&[f64]> = values.iter().map(std::slice::from_ref).collect();
        self.extend(&[x], &columns)
    }

    /// Adds many points, as pushing them one by one would: `columns[s]` holds signal `s`'s
    /// values at the x values `x`. Nothing is added when they are refused.
    pub fn extend(&mut self, x: &[f64], columns: &[&[f64]]) -> Result<(), TableError> {
        self.check(x, columns)?;
        let mut from = 0;
        while from < x.len() {
            let room = match self.budget {
                // One more than the budget thins the table.
                Some(budget) => (budget + 1).saturating_sub(self.len()).max(1),
                None => usize::MAX,
            };
            let to = from.saturating_add(room).min(x.len());
            self.add(x, columns, from..to);
            self.thin_to_budget();
            from = to;
        }
        Ok(())
    }

    /// Adds a live run's next points of the one signal of this table, one after another.
    /// They must come after those there are ([`check_times`](Table::check_times)).
    pub(super) fn adder(&mut self) -> Adder<'_> {
        let column = &mut Arc::make_mut(&mut self.columns)[0];
        Adder {
            x: Arc::make_mut(&mut self.x),
            kinds: Arc::make_mut(&mut self.kinds),
            whole: column.y.len() / BLOCK,
            column,
        }
    }

    /// Adds the points of `more`, a table made with [`adder`](Table::adder), one or more after
    /// those there are.
    pub(super) fn join(&mut self, more: &Table) {
        let mut adder = self.adder();
        let raw = more.kinds.iter().take(2);
        // (The first points may go on with the value of the last one here.)
        let one_by_one = raw.take_while(|&&kind| kind == Kind::Raw).count();
        for k in 0..one_by_one {
            adder.point(more.x[k], more.y(0)[k]);
        }
        adder.x.extend_from_slice(&more.x[one_by_one..]);
        adder.kinds.extend_from_slice(&more.kinds[one_by_one..]);
        (adder.column.y).extend_from_slice(&more.y(0)[one_by_one..]);
    }

    /// Whether points at the x values `x` can come after those there are.
    pub(super) fn check_times(&self, x: &[f64]) -> Result<(), TableError> {
        let mut last = self.x.last().copied().unwrap_or(f64::NEG_INFINITY);
        for (k, &v) in x.iter().enumerate() {
            if v.is_nan() || v < last {
                return Err(TableError::Unsorted {
                    at: self.x.len() + k,
                });
            }
            last = v;
        }
        Ok(())
    }

    /// Whether the points `x`, `columns` can be added.
    fn check(&self, x: &[f64], columns: &[&[f64]]) -> Result<(), TableError> {
        if columns.len() != self.columns.len() {
            return Err(TableError::Lengths {
                x: self.columns.len(),
                signal: columns.len(),
            });
        }
        if let Some(column) = columns.iter().find(|c| c.len() != x.len()) {
            return Err(TableError::Lengths {
                x: x.len(),
                signal: column.len(),
            });
        }
        self.check_times(x)
    }

    fn add(&mut self, x: &[f64], columns: &[&[f64]], these: std::ops::Range<usize>) {
        let kinds = Arc::make_mut(&mut self.kinds);
        kinds.resize(kinds.len() + these.len(), Kind::Raw);
        Arc::make_mut(&mut self.x).extend_from_slice(&x[these.clone()]);
        for (column, values) in Arc::make_mut(&mut self.columns).iter_mut().zip(columns) {
            column.extend(&values[these.clone()]);
        }
    }

    /// Sets the most points it keeps without thinning it yet.
    pub(super) fn set_budget(&mut self, budget: usize) {
        self.budget = Some(budget.max(4 * BLOCK));
    }

    /// The most points it keeps, if there is a limit.
    pub fn budget(&self) -> Option<usize> {
        self.budget
    }

    /// Thins the table if it holds more points than its budget (see the type's
    /// documentation).
    pub fn thin_to_budget(&mut self) {
        self.thin_reusing(None);
    }

    /// As [`thin_to_budget`](Table::thin_to_budget), using the memory of `old`, a table no
    /// longer needed, if there is one that nobody else shares: asking the system for this
    /// much memory slows down the whole program.
    pub fn thin_reusing(&mut self, old: Option<Table>) {
        let Some(budget) = self.budget else {
            return;
        };
        if self.x.len() <= budget {
            return;
        }
        let goal = budget / 4 * 3;
        // What becomes of the points is known from few values; the many are then moved once.
        let mut steps = vec![self.leave_out(self.x.len() / 4 * 3)];
        steps.extend(self.merge(self.x.len() / 2, goal, |kind| !kind.merged()));
        steps.extend(self.merge(self.x.len() / 2, goal, Kind::merged));
        let spare = old.and_then(|old| Arc::try_unwrap(old.columns).ok());
        self.rewrite(&steps, spare.unwrap_or_default());
        // Still too many (points came faster than its share allows now): all but the newest,
        // still the oldest first, and still without the stretch in view.
        // (Each merging makes the table shorter, so where the newest start is asked every time.)
        let newest = |table: &Self| table.x.len().saturating_sub(budget / 2);
        let mut steps = Vec::new();
        while self.x.len() > budget {
            let before = steps.len();
            steps.extend(self.merge(newest(self), goal, |kind| !kind.merged()));
            steps.extend(self.merge(newest(self), goal, Kind::merged));
            if steps.len() == before {
                let any = self.merge(newest(self), goal, |_| true);
                let Some(any) = any else { break };
                steps.push(any);
            }
        }
        if !steps.is_empty() {
            self.rewrite(&steps, Vec::new());
        }
        // Still too many (a budget of a few blocks): anything goes.
        while self.x.len() > budget {
            let half = self.x.len() / 2 / BLOCK * BLOCK;
            let blocks = (0..half).step_by(BLOCK);
            let mut pieces: Vec<Piece> = blocks.map(|i| Piece::Block(i, i + BLOCK)).collect();
            pieces.extend((half..self.x.len()).map(|i| Piece::Point(i, self.kinds[i])));
            self.outline(&pieces);
            self.rewrite(&[pieces], Vec::new());
        }
    }

    /// The points thinning leaves alone (see [`protect`](Self::protect)).
    fn spared(&self) -> std::ops::Range<usize> {
        let (Some((a, b)), Some(budget)) = (self.protected, self.budget) else {
            return 0..0;
        };
        let inside = self.indices(a, b);
        let spared = inside.start.saturating_sub(1)..(inside.end + 1).min(self.x.len());
        if spared.len() > budget / 4 {
            0..0
        } else {
            spared
        }
    }

    /// Leaves out the raw points before point `end` that no line needs (see the type's
    /// documentation): the pieces to [`rewrite`](Self::rewrite) the signals' values with.
    fn leave_out(&mut self, end: usize) -> Vec<Piece> {
        // The signals that change, with how far off the line a point may be. Below a
        // billionth of the largest value, or 1e-15, a change is rounding.
        let signals: Vec<(&[f64], f64)> = self
            .columns
            .iter()
            .filter_map(|column| {
                let [min, max] = column.range(0, column.y.len());
                let size = min.abs().max(max.abs());
                let tolerance = ((max - min) * THIN_TOLERANCE).max(size * 1e-9).max(1e-15);
                // Constant (a NaN is skipped by `range`, so it is looked for).
                let constant = min == max && !column.y.iter().any(|v| v.is_nan());
                (!constant).then_some((
                    column.y.as_slice(),
                    if tolerance.is_finite() {
                        tolerance
                    } else {
                        0.0
                    },
                ))
            })
            .collect();
        let spared = self.spared();
        let mut pieces = Vec::with_capacity(self.x.len());
        // Per signal, the slopes of the lines from the last kept point that pass within
        // the tolerance of every point left out since.
        let mut slopes = vec![(f64::NEG_INFINITY, f64::INFINITY); signals.len()];
        let mut kept = 0;
        for k in 0..self.x.len() {
            let free = |i: usize| {
                // (A point beside a merged block says where the unknown ends.)
                let beside = |i: usize| self.kinds[i].merged();
                i < end
                    && self.kinds[i] == Kind::Raw
                    && !spared.contains(&i)
                    && i + 1 < end
                    && !beside(i + 1)
                    && !(i > 0 && beside(i - 1))
            };
            if !free(k) {
                // The end of a line that points were left out of stays from now on: the
                // next time, nothing would know of them.
                let kind = match self.kinds[k] {
                    Kind::Raw if k > kept + 1 => Kind::Kept,
                    kind => kind,
                };
                pieces.push(Piece::Point(k, kind));
                kept = k;
                slopes.fill((f64::NEG_INFINITY, f64::INFINITY));
                continue;
            }
            // Point k goes if the line from the last kept point to the next point
            // passes near it and near those left out before it.
            let dt = self.x[k] - self.x[kept];
            let next = self.x[k + 1] - self.x[kept];
            let goes = k > 0
                && dt > 0.0
                && next > dt
                && signals
                    .iter()
                    .zip(&mut slopes)
                    .all(|(&(y, tolerance), slope)| {
                        let rise = y[k] - y[kept];
                        if !rise.is_finite() {
                            return false;
                        }
                        slope.0 = slope.0.max((rise - tolerance) / dt);
                        slope.1 = slope.1.min((rise + tolerance) / dt);
                        let to_next = (y[k + 1] - y[kept]) / next;
                        slope.0 <= to_next && to_next <= slope.1
                    });
            if goes {
                // So does the start of the line it hangs from.
                if let Some(Piece::Point(_, kind @ Kind::Raw)) = pieces.last_mut() {
                    *kind = Kind::Kept;
                }
            } else {
                pieces.push(Piece::Point(k, Kind::Kept));
                kept = k;
                slopes.fill((f64::NEG_INFINITY, f64::INFINITY));
            }
        }
        self.outline(&pieces);
        pieces
    }

    /// Merges blocks of points before point `end` whose kinds are `which`, the oldest
    /// first, until at most `goal` points are left: the pieces to
    /// [`rewrite`](Self::rewrite) the signals' values with, if there is anything to merge.
    fn merge(
        &mut self,
        end: usize,
        goal: usize,
        which: impl Fn(Kind) -> bool,
    ) -> Option<Vec<Piece>> {
        let n = self.x.len();
        if n <= goal {
            return None;
        }
        let spared = self.spared();
        let mut left = n;
        let mut pieces: Vec<Piece> = Vec::with_capacity(n);
        let mut i = 0;
        while i < n {
            // (Not between the two points of a merged block.)
            let cuts = self.kinds.get(i + BLOCK - 1) == Some(&Kind::First);
            let block = i..i + BLOCK + usize::from(cuts);
            if left > goal
                && block.end <= end
                && (block.end <= spared.start || block.start >= spared.end)
                && self.kinds[block.clone()].iter().all(|&kind| which(kind))
            {
                pieces.push(Piece::Block(block.start, block.end));
                left -= block.len() - 2;
                i = block.end;
            } else {
                // A merged block's two points stay together.
                let points = if self.kinds[i] == Kind::First { 2 } else { 1 };
                for k in i..(i + points).min(n) {
                    pieces.push(Piece::Point(k, self.kinds[k]));
                }
                i += points;
            }
        }
        if left == n {
            return None;
        }
        self.outline(&pieces);
        Some(pieces)
    }

    /// Merges the points, block by block, until there are no more than [`DENSE`]: all but the
    /// last few.
    pub(super) fn condense(&mut self) {
        while self.x.len() > DENSE {
            // (A goal it does not reach: every block is merged once.)
            let Some(pieces) = self.merge(self.x.len() - 1, 1, |_| true) else {
                return;
            };
            self.rewrite(&[pieces], Vec::new());
        }
    }

    /// Makes the x values and the kinds what `pieces` say. The signals' values follow with
    /// [`rewrite`](Self::rewrite).
    fn outline(&mut self, pieces: &[Piece]) {
        let mut x = Vec::with_capacity(self.room());
        let mut kinds = Vec::with_capacity(self.room());
        for piece in pieces {
            match *piece {
                Piece::Point(i, kind) => {
                    x.push(self.x[i]);
                    kinds.push(kind);
                }
                Piece::Block(i, j) => {
                    x.extend([self.x[i], self.x[j - 1]]);
                    kinds.extend([Kind::First, Kind::Second]);
                }
            }
        }
        (self.x, self.kinds) = (Arc::new(x), Arc::new(kinds));
    }

    /// The points a table just thinned has the memory for: its budget and half as many more.
    /// (A live run's tables pass their budgets until all of them together have too many
    /// points: this is about as far as they go, so that adding points moves nothing.)
    fn room(&self) -> usize {
        self.budget.map_or(0, |budget| budget + budget / 2)
    }

    /// Makes the signals' values what `steps` say, one after another: each the pieces of a
    /// thinning of what the one before left. Clones keep what they had: the values go to the
    /// memory of `spare`, and to new memory where there is none.
    fn rewrite(&mut self, steps: &[Vec<Piece>], spare: Vec<Column>) {
        let room = self.room();
        let values = self.x.len() * self.columns.len();
        let mut spare = spare.into_iter();
        let mut work: Vec<(&Column, Column)> = (self.columns.iter())
            .map(|column| (column, spare.next().unwrap_or_default()))
            .collect();
        let rewrite = |share: &mut [(&Column, Column)]| {
            let (mut from, mut to) = (Vec::new(), Vec::new());
            for (column, new) in share {
                let Some((last, before)) = steps.split_last() else {
                    continue;
                };
                let mut y = &column.y;
                for step in before {
                    to.clear();
                    follow(step, y, &mut to);
                    std::mem::swap(&mut from, &mut to);
                    y = &from;
                }
                new.clear();
                new.y.reserve(room);
                follow(last, y, &mut new.y);
                new.add_blocks(0);
                new.levels.retain(|level| !level.is_empty());
            }
        };
        if values < 1 << 20 {
            rewrite(&mut work);
        } else {
            // Many values: several threads share them.
            let threads = std::thread::available_parallelism().map_or(1, |n| n.get() / 2);
            let each = work.len().div_ceil(threads.clamp(1, 8));
            std::thread::scope(|scope| {
                for share in work.chunks_mut(each) {
                    scope.spawn(|| rewrite(share));
                }
            });
        }
        let columns = work.into_iter().map(|(_, new)| new).collect();
        self.columns = Arc::new(columns);
    }

    /// The points around the segment from point `k − 1` to point `k` whose values bound
    /// what the signals did over it, when it is inside or between merged blocks: the
    /// original points are gone, and the line between the two is not what was there.
    fn hidden(&self, k: usize) -> Option<std::ops::Range<usize>> {
        if k == 0 || k >= self.x.len() {
            return None;
        }
        match (self.kinds[k - 1], self.kinds[k]) {
            (Kind::First, _) => Some(k - 1..k + 1),
            // From a block's last point, or to one's first: they are no longer where
            // the block's extremes say.
            (Kind::Second, Kind::First) => Some(k - 2..(k + 2).min(self.x.len())),
            (Kind::Second, _) => Some(k - 2..k + 1),
            (_, Kind::First) => Some(k - 1..(k + 2).min(self.x.len())),
            _ => None,
        }
    }

    /// The smallest and largest value signal `s` had around x = `t`, if its points
    /// there were merged (see the type's documentation): where in between it was at `t`
    /// is no longer known.
    pub fn merged_range(&self, s: usize, t: f64) -> Option<[f64; 2]> {
        let k = self.x.partition_point(|&v| v < t);
        // At a point itself: the block it bounds.
        let k = if self.kinds.get(k) == Some(&Kind::First) && self.x[k] == t {
            k + 1
        } else {
            k
        };
        self.hidden(k)
            .map(|points| fold(&self.columns[s].y[points]))
    }

    /// Whether any point with `a ≤ x ≤ b`, or the one on each side, was merged.
    pub fn has_merged(&self, a: f64, b: f64) -> bool {
        let inside = self.indices(a, b);
        let end = (inside.end + 1).min(self.x.len());
        self.kinds[inside.start.saturating_sub(1).min(end)..end]
            .iter()
            .any(|kind| kind.merged())
    }

    /// The value of signal `s`'s line where it enters x = `t` (the first of several
    /// points at `t`), or `None` outside the x range.
    pub fn value_entering(&self, s: usize, t: f64) -> Option<f64> {
        let (lo, hi) = self.x_range()?;
        if !(lo..=hi).contains(&t) {
            return None;
        }
        let k = self.x.partition_point(|&v| v < t);
        Some(self.entering(&self.columns[s].y, k, t))
    }

    /// The value of signal `s`'s line where it leaves x = `t` (the last of several
    /// points at `t`), or `None` outside the x range.
    pub fn value_leaving(&self, s: usize, t: f64) -> Option<f64> {
        let (lo, hi) = self.x_range()?;
        if !(lo..=hi).contains(&t) {
            return None;
        }
        let upto = self.x.partition_point(|&v| v <= t);
        Some(self.leaving(&self.columns[s].y, upto, t))
    }

    /// The value entering `t`, `k` being the first point with `x ≥ t` (`t` within the
    /// x range).
    fn entering(&self, y: &[f64], k: usize, t: f64) -> f64 {
        if self.x[k] == t {
            y[k]
        } else {
            interpolate(self.x[k - 1], y[k - 1], self.x[k], y[k], t)
        }
    }

    /// The value leaving `t`, `upto` being the first point with `x > t` (`t` within
    /// the x range).
    fn leaving(&self, y: &[f64], upto: usize, t: f64) -> f64 {
        let k = upto - 1;
        if self.x[k] == t {
            y[k]
        } else {
            interpolate(self.x[k], y[k], self.x[k + 1], y[k + 1], t)
        }
    }

    /// The indices of the points with `a ≤ x ≤ b`.
    pub fn indices(&self, a: f64, b: f64) -> std::ops::Range<usize> {
        let i = self.x.partition_point(|&v| v < a);
        let j = self.x.partition_point(|&v| v <= b);
        i..j.max(i)
    }

    /// What signal `s`'s line does over `a ≤ x ≤ b` (clipped to where the line is):
    /// the points inside the interval and the line's values at both of its ends.
    /// Where points were merged, the lowest and highest are those of the whole blocks
    /// the interval touches. `None` if the line has no point in common with the interval.
    pub fn extremes(&self, s: usize, a: f64, b: f64) -> Option<Extremes> {
        let (lo, hi) = self.x_range()?;
        if a.is_nan() || b.is_nan() || a > b || b < lo || a > hi {
            return None;
        }
        let (a, b) = (a.max(lo), b.min(hi));
        let i = self.x.partition_point(|&v| v < a);
        let j = self.x.partition_point(|&v| v <= b);
        Some(self.extremes_at(s, a, i, b, j))
    }

    /// The extremes over `[a, b]` within the x range, `i` being the first point with
    /// `x ≥ a` and `j` the first with `x > b`.
    fn extremes_at(&self, s: usize, a: f64, i: usize, b: f64, j: usize) -> Extremes {
        let y = &self.columns[s].y;
        let first = self.entering(y, i, a);
        let last = self.leaving(y, j, b);
        let [mut min, mut max] = combine(
            self.columns[s].range(i, j.max(i)),
            combine([first, first], [last, last]),
        );
        // The segments the ends of the interval cut, where they stand for more than a
        // line.
        // (At a point as it was pushed, the interval ends right there.)
        let at = |k: usize, t: f64| self.x[k] == t && !self.kinds[k].merged();
        for (k, whole) in [(i, at(i, a)), (j, at(j - 1, b))] {
            if let Some(points) = self.hidden(k).filter(|_| !whole) {
                [min, max] = combine([min, max], fold(&y[points]));
            }
        }
        Extremes {
            first,
            last,
            min,
            max,
        }
    }

    /// Where the edges of a row of columns fall among the points, found once for all
    /// the signals (they share the x values). `edges` must be in increasing order; a
    /// frame's pixel columns are.
    pub fn edges(&self, edges: &[f64]) -> Edges {
        let Some((lo, hi)) = self.x_range() else {
            return Edges {
                edges: edges.to_vec(),
                clipped: edges.to_vec(),
                from: vec![0; edges.len()],
                upto: vec![0; edges.len()],
                lo: f64::NAN,
                hi: f64::NAN,
            };
        };
        let mut clipped = Vec::with_capacity(edges.len());
        let mut from = Vec::with_capacity(edges.len());
        let mut upto = Vec::with_capacity(edges.len());
        let mut start = 0;
        let mut previous = f64::NEG_INFINITY;
        for &e in edges {
            // Out of order: search from the start again (still right, only slower).
            if e < previous || e.is_nan() {
                start = 0;
            }
            previous = e;
            let t = e.clamp(lo, hi);
            let f = gallop(&self.x, start, |v| v < t);
            let u = gallop(&self.x, f, |v| v <= t);
            clipped.push(t);
            from.push(f);
            upto.push(u);
            start = f;
        }
        Edges {
            edges: edges.to_vec(),
            clipped,
            from,
            upto,
            lo,
            hi,
        }
    }

    /// The extremes of signal `s` over column `c` of `edges`: between edges `c` and
    /// `c + 1`. The same as [`extremes`](Self::extremes) over those two values.
    pub fn column(&self, s: usize, edges: &Edges, c: usize) -> Option<Extremes> {
        let (a, b) = (edges.edges[c], edges.edges[c + 1]);
        if self.x.is_empty() || a.is_nan() || b.is_nan() || a > b || b < edges.lo || a > edges.hi {
            return None;
        }
        Some(self.extremes_at(
            s,
            edges.clipped[c],
            edges.from[c],
            edges.clipped[c + 1],
            edges.upto[c + 1],
        ))
    }
}

/// Adds points to a live run's table of one signal ([`Table::adder`]). The pyramid follows when
/// it is dropped.
pub(super) struct Adder<'a> {
    x: &'a mut Vec<f64>,
    kinds: &'a mut Vec<Kind>,
    column: &'a mut Column,
    /// The blocks the pyramid has.
    whole: usize,
}

impl Adder<'_> {
    /// The value of the last point.
    pub(super) fn last(&self) -> Option<f64> {
        self.column.y.last().copied()
    }

    /// Adds a point. Of a stretch with one value, only the first and the last point are kept:
    /// the line is the same at every x, and the table always ends where the run does.
    pub(super) fn point(&mut self, t: f64, value: f64) {
        let n = self.x.len();
        // (By the bits: −0 is not 0, and a NaN is itself. A merged block's end is not its value
        // there.)
        let y = &self.column.y;
        let repeats = |k: usize| self.kinds[k] == Kind::Raw && y[k].to_bits() == value.to_bits();
        if n >= 2 && repeats(n - 1) && repeats(n - 2) {
            self.x[n - 1] = t;
        } else {
            self.push(t, value, Kind::Raw);
        }
    }

    /// The signal keeps its value up to `t`.
    pub(super) fn hold(&mut self, t: f64) {
        if let (Some(&last), Some(value)) = (self.x.last(), self.last())
            && last < t
        {
            self.point(t, value);
        }
    }

    /// The points from `a` to `b`, whose smallest and largest values are `range`, as a merged
    /// block.
    pub(super) fn block(&mut self, a: f64, b: f64, range: [f64; 2]) {
        let [mut first, mut second] = range;
        // The one the line comes to first is likely nearer.
        if (self.last()).is_some_and(|last| (last - first).abs() > (last - second).abs()) {
            std::mem::swap(&mut first, &mut second);
        }
        self.push(a, first, Kind::First);
        self.push(b, second, Kind::Second);
    }

    fn push(&mut self, t: f64, value: f64, kind: Kind) {
        self.x.push(t);
        self.kinds.push(kind);
        self.column.y.push(value);
    }
}

impl Drop for Adder<'_> {
    fn drop(&mut self) {
        self.column.add_blocks(self.whole);
    }
}

/// The first index from `start` on where `before` stops holding (`before` holds for
/// a first stretch of `x` and then never again), found by galloping from `start`: cheap
/// when the answer is near, as it is from one pixel column to the next.
fn gallop(x: &[f64], start: usize, before: impl Fn(f64) -> bool) -> usize {
    let n = x.len();
    if start >= n || !before(x[start]) {
        return start.min(n);
    }
    // x[start] holds: find a step that does not.
    let mut lo = start;
    let mut step = 1;
    let hi = loop {
        let probe = lo + step;
        if probe >= n {
            break n;
        }
        if !before(x[probe]) {
            break probe;
        }
        lo = probe;
        step *= 2;
    };
    // Holds at lo, not at hi (or hi = n).
    lo + 1 + x[lo + 1..hi].partition_point(|&v| before(v))
}

/// The smallest and largest of `block`, in the order they came.
fn ends(block: &[f64]) -> [f64; 2] {
    // From the first number: a NaN compares false with everything.
    let first = block.iter().position(|v| !v.is_nan()).unwrap_or(0);
    let mut lowest = first;
    let mut highest = first;
    for (i, &v) in block.iter().enumerate() {
        if v < block[lowest] {
            lowest = i;
        }
        if v > block[highest] {
            highest = i;
        }
    }
    [block[lowest.min(highest)], block[lowest.max(highest)]]
}

/// Where the edges of a row of columns fall among a table's points
/// ([`Table::edges`]).
#[derive(Debug, Clone, PartialEq)]
pub struct Edges {
    edges: Vec<f64>,
    clipped: Vec<f64>,
    from: Vec<usize>,
    upto: Vec<usize>,
    lo: f64,
    hi: f64,
}

impl Edges {
    /// The number of columns (one fewer than the edges).
    pub fn columns(&self) -> usize {
        self.edges.len().saturating_sub(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interpolation_by_hand() {
        assert_eq!(interpolate(0.0, 1.0, 2.0, 3.0, 0.5), 1.5);
        assert_eq!(interpolate(1.0, -4.0, 3.0, 4.0, 2.5), 2.0);
        assert_eq!(interpolate(0.0, 7.0, 1.0, 7.0, 0.3), 7.0);
        // Towards −∞ (0 in dB): the nearer end.
        assert_eq!(
            interpolate(0.0, f64::NEG_INFINITY, 1.0, 5.0, 0.2),
            f64::NEG_INFINITY
        );
        assert_eq!(interpolate(0.0, f64::NEG_INFINITY, 1.0, 5.0, 0.7), 5.0);
    }

    #[test]
    fn pushed_pyramid_equals_built_pyramid() {
        let y: Vec<f64> = (0..1000).map(|i| ((i * 37) % 101) as f64 - 50.0).collect();
        let built = Column::new(y.clone());
        let mut pushed = Column::new(Vec::new());
        for &v in &y {
            pushed.extend(&[v]);
        }
        assert_eq!(built, pushed);
        // Many at once, ending inside blocks and on their ends.
        let mut extended = Column::new(Vec::new());
        for part in [&y[..5], &y[5..32], &y[32..32], &y[32..700], &y[700..]] {
            extended.extend(part);
        }
        assert_eq!(built, extended);
        // 1000 points: 62 whole blocks of 16, then 31, 15, 7, 3, 1.
        let lengths: Vec<usize> = built.levels.iter().map(Vec::len).collect();
        assert_eq!(lengths, [62, 31, 15, 7, 3, 1]);
    }

    #[test]
    fn range_is_the_minimum_and_maximum_of_the_slice() {
        let y: Vec<f64> = (0..300).map(|i| ((i * 53) % 97) as f64).collect();
        let column = Column::new(y.clone());
        for i in 0..y.len() {
            for j in (i..=y.len()).step_by(7) {
                assert_eq!(column.range(i, j), fold(&y[i..j]), "{i}..{j}");
            }
        }
    }

    #[test]
    fn unsorted_and_mismatched_points_are_refused() {
        assert_eq!(
            Table::new(vec![0.0, 1.0, 0.5], vec![vec![0.0; 3]]),
            Err(TableError::Unsorted { at: 2 })
        );
        assert_eq!(
            Table::new(vec![0.0, f64::NAN], vec![]),
            Err(TableError::Unsorted { at: 1 })
        );
        assert_eq!(
            Table::new(vec![0.0, 1.0], vec![vec![0.0]]),
            Err(TableError::Lengths { x: 2, signal: 1 })
        );
        let mut table = Table::empty(1);
        table.push(1.0, &[0.0]).unwrap();
        table.push(1.0, &[2.0]).unwrap();
        assert_eq!(table.push(0.5, &[0.0]), Err(TableError::Unsorted { at: 2 }));
        assert_eq!(
            table.push(2.0, &[0.0, 1.0]),
            Err(TableError::Lengths { x: 1, signal: 2 })
        );
    }

    #[test]
    fn a_jump_enters_low_and_leaves_high() {
        // Two points at x = 1: the line jumps from 0 to 5 there.
        let table = Table::new(vec![0.0, 1.0, 1.0, 2.0], vec![vec![0.0, 0.0, 5.0, 5.0]]).unwrap();
        assert_eq!(table.value_entering(0, 1.0), Some(0.0));
        assert_eq!(table.value_leaving(0, 1.0), Some(5.0));
        let e = table.extremes(0, 0.5, 1.5).unwrap();
        assert_eq!((e.first, e.last, e.min, e.max), (0.0, 5.0, 0.0, 5.0));
        assert_eq!(table.extremes(0, 2.5, 3.0), None);
        assert_eq!(table.extremes(0, -1.0, -0.5), None);
        assert_eq!(table.extremes(0, 1.0, 0.5), None);
    }

    /// A wire that changes between 0 V and 5 V every 100 s, `edges` times: each time a block of
    /// 1 s from the value before to the next one, and then it keeps that.
    fn wire(edges: usize) -> Table {
        let mut table = Table::empty(1);
        let mut adder = table.adder();
        adder.point(0.0, 0.0);
        for k in 1..=edges {
            let (t, to) = (100.0 * k as f64, if k % 2 == 1 { 5.0 } else { 0.0 });
            adder.hold(t - 1.0);
            adder.block(t, t + 1.0, [0.0, 5.0]);
            adder.point(t + 2.0, to);
            // (Told in pieces: only the last end counts.)
            adder.hold(t + 50.0);
        }
        drop(adder);
        table
    }

    #[test]
    fn a_wire_at_rest_between_two_blocks_is_known_there() {
        let quiet = |table: &Table, k: usize| {
            let t = 100.0 * k as f64 + 40.0;
            assert_eq!(table.merged_range(0, t), None, "{k}");
            let e = table.extremes(0, t - 38.0, t + 59.0).unwrap();
            assert_eq!((e.min, e.max), (e.first, e.last), "{k}");
            assert_eq!(e.min, if k % 2 == 1 { 5.0 } else { 0.0 });
            // The edge itself shows its whole height.
            let e = table.extremes(0, t - 39.9, t - 39.8).unwrap();
            assert_eq!((e.min, e.max), (0.0, 5.0));
        };
        let table = wire(100);
        (1..100).for_each(|k| quiet(&table, k));
        // Leaving out what the line does not need leaves that as it was.
        let mut thinned = table.clone();
        let pieces = thinned.leave_out(thinned.len());
        thinned.rewrite(&[pieces], Vec::new());
        (1..100).for_each(|k| quiet(&thinned, k));
    }

    #[test]
    fn merging_never_parts_the_two_points_of_a_block() {
        for budget in [64, 100, 333, 1000] {
            // Three points for each change, so that some group of points ends within a block.
            let mut table = Table::empty(1);
            let mut adder = table.adder();
            adder.point(0.0, 0.0);
            for k in 1..=1000 {
                let (t, to) = (100.0 * f64::from(k), if k % 2 == 1 { 5.0 } else { 0.0 });
                adder.block(t, t + 1.0, [0.0, 5.0]);
                adder.point(t + 50.0, to);
            }
            drop(adder);
            let mut table = table.with_budget(Some(budget));
            assert!(table.len() <= budget);
            let kinds = &table.kinds;
            for k in 0..kinds.len() {
                let pair = kinds[k] == Kind::First;
                assert_eq!(
                    pair,
                    kinds.get(k + 1) == Some(&Kind::Second),
                    "{budget}: {k}"
                );
            }
            assert_eq!(table.x_range(), Some((0.0, 100_050.0)));
            table.protect(None);
            let e = table.extremes(0, 0.0, 1e9).unwrap();
            assert_eq!((e.min, e.max), (0.0, 5.0));
        }
    }

    #[test]
    fn a_condensed_piece_keeps_its_ends_and_its_peaks() {
        let all = wire(1000);
        let mut few = all.clone();
        few.condense();
        assert!(few.len() <= DENSE, "{}", few.len());
        assert_eq!(few.x_range(), all.x_range());
        // It goes on from its last value.
        let end = all.x_range().unwrap().1;
        assert_eq!(few.value_leaving(0, end), all.value_leaving(0, end));
        for k in 0..200 {
            let (a, b) = (500.0 * f64::from(k), 500.0 * f64::from(k) + 700.0);
            let (few, all) = (
                few.extremes(0, a, b).unwrap(),
                all.extremes(0, a, b).unwrap(),
            );
            assert!(few.min <= all.min && few.max >= all.max, "{k}");
        }
        // One with few points stays as it is.
        let mut short = wire(10);
        short.condense();
        assert_eq!(short, wire(10));
    }

    #[test]
    fn thinning_keeps_each_blocks_extremes_in_time_order() {
        let mut table = Table::empty(1).with_budget(Some(4 * BLOCK));
        let mut y = vec![0.0; 4 * BLOCK + 1];
        y[3] = 9.0; // first block: the high comes first...
        y[10] = -2.0; // ...then the low
        y[BLOCK + 2] = -7.0; // second block: low first
        y[BLOCK + 12] = 4.0;
        for (i, &v) in y.iter().enumerate() {
            table.push(i as f64, &[v]).unwrap();
        }
        // 65 points > 64: of the oldest 48, the flat ones go and the peaks stay whole.
        // That leaves few enough: nothing is merged.
        assert_eq!(
            &table.x()[..14],
            &[
                0.0, 2.0, 3.0, 4.0, 9.0, 10.0, 11.0, 17.0, 18.0, 19.0, 27.0, 28.0, 29.0, 47.0
            ]
        );
        assert_eq!(table.y(0)[2], 9.0);
        assert_eq!(table.y(0)[5], -2.0);
        assert_eq!(table.len(), 14 + 17);
        assert!(!table.has_merged(0.0, 100.0));
        // Merged on request: the extremes, in the order they came.
        let mut table = Table::new(table.x()[..0].to_vec(), vec![Vec::new()]).unwrap();
        for (i, &v) in y.iter().enumerate() {
            table.push(i as f64, &[v]).unwrap();
        }
        let pieces = table.merge(32, 0, |kind| !kind.merged()).unwrap();
        table.rewrite(&[pieces], Vec::new());
        assert_eq!(&table.x()[..5], &[0.0, 15.0, 16.0, 31.0, 32.0]);
        assert_eq!(&table.y(0)[..5], &[9.0, -2.0, -7.0, 4.0, 0.0]);
        // Any part of a block shows its whole height; the place between the two blocks,
        // both's; the raw points after them, their own.
        assert_eq!(table.merged_range(0, 0.0), Some([-2.0, 9.0]));
        assert_eq!(table.merged_range(0, 7.0), Some([-2.0, 9.0]));
        assert_eq!(table.merged_range(0, 15.5), Some([-7.0, 9.0]));
        assert_eq!(table.merged_range(0, 20.0), Some([-7.0, 4.0]));
        assert_eq!(table.merged_range(0, 33.0), None);
        let e = table.extremes(0, 7.0, 8.0).unwrap();
        assert_eq!((e.min, e.max), (-2.0, 9.0));
        let e = table.extremes(0, 40.0, 41.0).unwrap();
        assert_eq!((e.min, e.max), (0.0, 0.0));
        assert!(table.has_merged(31.5, 60.0) && !table.has_merged(34.0, 60.0));
    }

    #[test]
    fn a_table_thinned_in_the_memory_of_another_is_the_same() {
        // First a line, whose points are left out, then noise, which is merged.
        let filled = |points: usize, seed: f64| {
            let mut table = Table::empty(2);
            for i in 0..points {
                let noise = if i < 200 {
                    0.0
                } else {
                    (i as f64 * seed).sin()
                };
                table.push(i as f64, &[noise, i as f64]).unwrap();
            }
            table.budget = Some(1000);
            table
        };
        let mut fresh = filled(1500, 1.7);
        let (shared, mut reused, mut kept) = (fresh.clone(), fresh.clone(), fresh.clone());
        fresh.thin_to_budget();
        assert!(fresh.len() <= 1000 && fresh.has_merged(200.0, 300.0));
        assert!(fresh.x()[1] > 100.0, "left out: {:?}", &fresh.x()[..4]);
        // Every value is that of a point of its own time, or of its block: 16 points, of
        // which the first may stand for the whole line.
        let whole = filled(1500, 1.7);
        for (k, &x) in fresh.x().iter().enumerate() {
            let block = if fresh.kinds[k].merged() { 216 } else { 0 };
            let near = whole
                .extremes(0, x - block as f64, x + block as f64)
                .unwrap();
            assert!((near.min..=near.max).contains(&fresh.y(0)[k]), "at {x}");
            if !fresh.kinds[k].merged() {
                assert_eq!(fresh.y(1)[k], x);
            }
        }
        // Longer than what comes into it, so that anything left behind would be seen.
        reused.thin_reusing(Some(filled(5000, 2.3)));
        assert_eq!(reused, fresh);
        // One that somebody still has stays as it is.
        let old = filled(5000, 2.3);
        kept.thin_reusing(Some(old.clone()));
        assert_eq!(kept, fresh);
        assert_eq!(old, filled(5000, 2.3));
        assert_eq!(shared, filled(1500, 1.7));
        let e = reused.extremes(0, 0.0, 1500.0).unwrap();
        assert!(e.min < -0.999 && e.max > 0.999);
    }

    #[test]
    fn thinning_a_block_that_starts_with_nan_keeps_its_real_extremes() {
        let mut table = Table::empty(1);
        let mut y = vec![0.0; 4 * BLOCK + 1];
        y[0] = f64::NAN; // a diverging live run
        y[5] = -3.0;
        y[9] = 6.0;
        for (i, &v) in y.iter().enumerate() {
            table.push(i as f64, &[v]).unwrap();
        }
        let mut whole = table.clone().with_budget(Some(4 * BLOCK));
        let pieces = table.merge(32, 0, |kind| !kind.merged()).unwrap();
        table.rewrite(&[pieces], Vec::new());
        assert_eq!(&table.y(0)[..2], &[-3.0, 6.0]);
        // Leaving points out never leaves out a NaN, nor draws over one.
        assert!(whole.y(0)[0].is_nan());
        whole.push(1e3, &[f64::NAN]).unwrap();
        let pieces = whole.leave_out(whole.len());
        whole.rewrite(&[pieces], Vec::new());
        assert!(whole.y(0).last().unwrap().is_nan());
    }
}
