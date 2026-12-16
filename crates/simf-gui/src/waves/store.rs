//! Waveform data ready for drawing: the points of one run, and a min/max pyramid per
//! signal, so that a pixel column of a plot can be drawn from the true extremes of the
//! points it covers in O(log n), however many points there are.
//!
//! No egui here: the viewer asks [`Table::extremes`] for each pixel column and draws
//! what it gets.

use std::fmt;

/// Points per block of the pyramid's finest level.
pub const BLOCK: usize = 16;

/// The point budget of a table fed by a live run (per table, all its signals sharing
/// the x values): about two million points.
pub const LIVE_BUDGET: usize = 1 << 21;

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
#[derive(Debug, Clone, PartialEq)]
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
        column.rebuild();
        column
    }

    fn rebuild(&mut self) {
        self.levels.clear();
        let mut level: Vec<[f64; 2]> = self
            .y
            .as_chunks::<BLOCK>()
            .0
            .iter()
            .map(|b| fold(b))
            .collect();
        while !level.is_empty() {
            let next = level
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| combine(pair[0], pair[1]))
                .collect();
            self.levels.push(level);
            level = next;
        }
    }

    fn push(&mut self, value: f64) {
        self.y.push(value);
        let n = self.y.len();
        if n.is_multiple_of(BLOCK) {
            let block = fold(&self.y[n - BLOCK..]);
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

/// The points of one run: x values in order, and each signal's values with its
/// pyramid.
///
/// A table fed by a live run has a point budget: past it, the oldest half is
/// **thinned**. Each block of [`BLOCK`] points becomes two, at the block's first and
/// last x, carrying each signal's smallest and largest value over the block in the
/// order they came. So every point that was there stays within the band the kept
/// line spans between the two kept points around its time: a column covering the
/// block still shows its full height. The times of a block's extremes move to the
/// block's ends. Thinning again later merges thinned blocks in the same way, so the
/// oldest data is the coarsest, and a smaller peak sharing a block with a larger one
/// is no longer drawn on its own.
#[derive(Debug, Clone, PartialEq)]
pub struct Table {
    x: Vec<f64>,
    columns: Vec<Column>,
    budget: Option<usize>,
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
            x,
            columns: signals.into_iter().map(Column::new).collect(),
            budget: None,
        })
    }

    /// An empty table of `signals` signals, for points pushed one by one.
    pub fn empty(signals: usize) -> Self {
        Self::new(Vec::new(), vec![Vec::new(); signals]).expect("empty columns")
    }

    /// Keeps at most `budget` points, thinning the oldest half when there would be more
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
        if x.is_nan() || self.x.last().is_some_and(|&last| x < last) {
            return Err(TableError::Unsorted { at: self.x.len() });
        }
        self.x.push(x);
        for (column, &v) in self.columns.iter_mut().zip(values) {
            column.push(v);
        }
        self.thin_to_budget();
        Ok(())
    }

    fn thin_to_budget(&mut self) {
        let Some(budget) = self.budget else {
            return;
        };
        while self.x.len() > budget {
            self.thin_oldest_half();
        }
    }

    /// Thins the oldest half (whole blocks) of the points.
    fn thin_oldest_half(&mut self) {
        let half = self.x.len() / 2 / BLOCK * BLOCK;
        let mut x = Vec::with_capacity(half / BLOCK * 2 + self.x.len() - half);
        for block in self.x[..half].as_chunks::<BLOCK>().0 {
            x.extend([block[0], block[BLOCK - 1]]);
        }
        x.extend_from_slice(&self.x[half..]);
        for column in &mut self.columns {
            let mut y = Vec::with_capacity(x.len());
            for block in column.y[..half].as_chunks::<BLOCK>().0 {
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
                let (a, b) = if lowest <= highest {
                    (block[lowest], block[highest])
                } else {
                    (block[highest], block[lowest])
                };
                y.extend([a, b]);
            }
            y.extend_from_slice(&column.y[half..]);
            *column = Column::new(y);
        }
        self.x = x;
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
    /// `None` if the line has no point in common with the interval.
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
        let [min, max] = combine(
            self.columns[s].range(i, j.max(i)),
            combine([first, first], [last, last]),
        );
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
            pushed.push(v);
        }
        assert_eq!(built, pushed);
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
        // 65 points > 64: the oldest 32 points (2 blocks) became 4.
        assert_eq!(table.len(), 4 + 33);
        assert_eq!(&table.x()[..5], &[0.0, 15.0, 16.0, 31.0, 32.0]);
        assert_eq!(&table.y(0)[..5], &[9.0, -2.0, -7.0, 4.0, 0.0]);
    }

    #[test]
    fn thinning_a_block_that_starts_with_nan_keeps_its_real_extremes() {
        let mut table = Table::empty(1).with_budget(Some(4 * BLOCK));
        let mut y = vec![0.0; 4 * BLOCK + 1];
        y[0] = f64::NAN; // a diverging live run
        y[5] = -3.0;
        y[9] = 6.0;
        for (i, &v) in y.iter().enumerate() {
            table.push(i as f64, &[v]).unwrap();
        }
        assert_eq!(&table.y(0)[..2], &[-3.0, 6.0]);
    }
}
