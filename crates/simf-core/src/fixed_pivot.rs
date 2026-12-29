//! Sparse LU with a pivot order chosen once, for matrices that share one pattern and
//! change little from one to the next: those of an AC sweep, `G + jω·C`, and those of
//! Newton's iterations, from one iterate and one time step to the next.
//!
//! [`SparseLu`] chooses its pivots again in every factorization. [`FixedPivotLu`] chooses
//! them in the first one, balancing fill against size (Markowitz's rule among the
//! entries of at least [`THRESHOLD`] of their column's largest), and writes the
//! elimination down as a list of operations on numbered places. The next factorizations
//! run that list on the new values, with no search and no sorting, as KLU's
//! refactorization does.
//!
//! An order chosen for one frequency or time step may be bad at another, so nothing is
//! taken on trust:
//!
//! 1. each pivot is compared with what is left of its column ([`PIVOT_FLOOR`]) and with
//!    the singular test of the other solvers. If one is too small, a new order is chosen
//!    from the matrix at hand;
//! 2. each solution is put back into the equations, each of which it must satisfy to
//!    within [`RESIDUAL_LIMIT`] of its own terms. If it does not, a correction is solved
//!    for with the same factors, up to [`CORRECTIONS`] times;
//! 3. a system that fails either way is solved by [`SparseLu`], whose errors are then
//!    the ones reported. [`LinearSolver::fallbacks`] counts them.

use std::collections::BTreeSet;

use crate::solver::{LinearSolver, Scalar, SolverError, SparseLu, is_singular_pivot};

/// A pivot is chosen among the entries of at least this fraction of the largest left in
/// their column: smaller ones would let rounding grow.
const THRESHOLD: f64 = 0.1;

/// How many columns the choice of a pivot looks at, those of the fewest entries first
/// (Zlatev's rule: looking at more hardly improves the order).
const SEARCHED: usize = 4;

/// A pivot of the fixed order below this fraction of the largest entry left in its
/// column is refused, and the order chosen again.
const PIVOT_FLOOR: f64 = 1e-3;

/// The largest residual of a solution that is kept, in each equation against the sum of
/// its terms' sizes: `|b − Σ a·x| / (|b| + Σ|a·x|)`. It is compared equation by equation
/// because one with small terms, such as that of a node between large resistances, says
/// all there is to know of its unknown, and is lost in the rounding of the others.
/// Uncorrected, SimF's op-amp macromodel leaves up to 1e-10, most circuits less than
/// 1e-12; `reltol` is 1e-3.
const RESIDUAL_LIMIT: f64 = 1e-9;

/// At most this many corrections are solved for before the system is given up.
const CORRECTIONS: usize = 2;

/// What choosing an order costs of a solver's credit ([`FixedPivotLu::for_newton`]): it is
/// worth about this many factorizations with an order already chosen.
const CHOICE: u32 = 40;

/// The credit it starts with, and the most it saves up, one for each factorization with the
/// order it had. A solver that cannot pay for a new order rests ([`REST`]): ten in a row, or
/// more than one in [`CHOICE`] factorizations for long, cost more than the fixed order saves.
/// TI's LMx58B model asks for one in nearly every factorization of its operating point.
const CREDIT: u32 = 10 * CHOICE;

/// How many matrices a solver out of credit leaves to [`SparseLu`] before it tries again, and
/// the most, as it rests twice as long each time. A live run is long: what refuses the orders may
/// be over in a millisecond, and the other solver takes several times as long.
const REST: u32 = 1000;
const LONGEST_REST: u32 = 64 * REST;

/// The credit after a rest: for one order, and a second if the first does not hold.
const AFTER_REST: u32 = 2 * CHOICE;

/// The larger of two sizes; a NaN is ignored if it is `b`. (`f64::max` ignores either,
/// and is slower.)
fn larger(a: f64, b: f64) -> f64 {
    if b > a { b } else { a }
}

/// One step of the elimination: its pivot, the entries below it, and those right of it.
/// The ranges index [`Order::below`] and [`Order::right`]; its updates are the next
/// `below × right` of [`Order::targets`].
#[derive(Debug, Clone)]
struct Pivot {
    /// The unknown (column) it solves for, and its equation (row).
    column: usize,
    row: usize,
    /// Its place in the factors' values.
    place: usize,
    below: std::ops::Range<usize>,
    right: std::ops::Range<usize>,
}

/// The elimination, as a list: places are indices into the factors' values, where the
/// matrix's own entries come first, in the pattern's order, then those it fills in.
#[derive(Debug, Clone, Default)]
struct Order {
    pivots: Vec<Pivot>,
    /// (place, row) of each entry below a pivot.
    below: Vec<(usize, usize)>,
    /// (place, column) of each entry right of a pivot.
    right: Vec<(usize, usize)>,
    /// The places the updates change: for each entry below a pivot, one for each entry
    /// right of it.
    targets: Vec<usize>,
    /// How many places there are.
    places: usize,
}

/// Sparse LU with a fixed pivot order, for real (`FixedPivotLu<f64>`) or complex matrices
/// that change little from one to the next (see the module's description).
#[derive(Debug, Default)]
pub struct FixedPivotLu<T: Scalar> {
    size: usize,
    pattern: Vec<(usize, usize)>,
    /// The matrix's entries by row, (place, column), and where each row ends in it: the
    /// order in which the residual is worked out.
    by_row: Vec<(usize, usize)>,
    row_ends: Vec<usize>,
    /// The pivot order, once chosen.
    order: Option<Order>,
    /// The matrix last factored, as given.
    matrix: Vec<T>,
    /// Its factors, by place: the multipliers below the pivots, and the pivots and the
    /// rows right of them.
    values: Vec<T>,
    /// One over each pivot.
    inverses: Vec<T>,
    column_max: Vec<f64>,
    /// The solution in the making, by unknown, and the last correction to it.
    solution: Vec<T>,
    work: Vec<T>,
    /// The right-hand side in elimination, or the residual, by equation.
    rows: Vec<T>,
    /// The solver of the systems this one gives up, made when first needed.
    other: Option<SparseLu<T>>,
    /// The last factorization is `other`'s.
    given_up: bool,
    factored: bool,
    fallbacks: u64,
    /// How many orders it has chosen.
    orders_chosen: u64,
    /// What is left to spend on choosing orders ([`CREDIT`]); none counted for a solver
    /// that always chooses.
    credit: Option<u32>,
    /// It could not pay for an order: so many more matrices go to `other`.
    resting: u32,
    /// How long its next rest is.
    rest: u32,
    /// [`RESIDUAL_LIMIT`], which a test lowers.
    residual_limit: f64,
}

impl<T: Scalar> FixedPivotLu<T> {
    /// Creates a solver; [`LinearSolver::analyze`] must be called before use.
    pub fn new() -> Self {
        Self {
            residual_limit: RESIDUAL_LIMIT,
            rest: REST,
            ..Self::default()
        }
    }

    /// Creates a solver for the matrices of Newton's iterations. Where they keep refusing
    /// the order chosen last, it leaves them to [`SparseLu`] for a while (see `CREDIT` and
    /// `REST` in the source).
    pub fn for_newton() -> Self {
        Self {
            credit: Some(CREDIT),
            ..Self::new()
        }
    }

    /// Takes [`CHOICE`] from the credit, or begins a rest if there is not as much left.
    fn spend(&mut self) {
        if let Some(credit) = &mut self.credit {
            match credit.checked_sub(CHOICE) {
                Some(left) => *credit = left,
                None => {
                    self.resting = self.rest;
                    self.rest = LONGEST_REST.min(2 * self.rest);
                }
            }
        }
    }

    /// Chooses an order for the matrix, if there is credit for it.
    fn choose_again(&mut self) {
        self.spend();
        if self.resting > 0 {
            return;
        }
        self.orders_chosen += 1;
        if let Some(order) = choose(self.size, &self.pattern, &self.matrix) {
            self.order = Some(order);
        }
    }

    /// Runs the fixed order on the matrix. False if a pivot is refused (or there is no
    /// order yet).
    fn eliminate(&mut self) -> bool {
        let Some(order) = &self.order else {
            return false;
        };
        let values = &mut self.values;
        values.clear();
        values.extend_from_slice(&self.matrix);
        values.resize(order.places, T::default());
        self.inverses.clear();
        let mut targets = order.targets.iter();
        for pivot in &order.pivots {
            let p = values[pivot.place];
            let below = &order.below[pivot.below.clone()];
            let right = &order.right[pivot.right.clone()];
            let largest = below
                .iter()
                .fold(p.size1(), |m, &(place, _)| larger(m, values[place].size1()));
            // Written so that a NaN is refused.
            let large_enough = p.size1() >= PIVOT_FLOOR * largest;
            if !large_enough
                || is_singular_pivot(p.size1(), self.column_max[pivot.column], self.size)
            {
                return false;
            }
            let inverse = p.inverse();
            self.inverses.push(inverse);
            for &(place, _) in below {
                let factor = values[place] * inverse;
                values[place] = factor;
                for (&(source, _), &target) in right.iter().zip(&mut targets) {
                    let change = factor * values[source];
                    values[target] -= change;
                }
            }
        }
        true
    }

    /// Solves with the fixed order's factors, from `rows` into `work`.
    fn substitute(&mut self) {
        let Some(order) = &self.order else { return };
        let rows = &mut self.rows;
        for pivot in &order.pivots {
            let y = rows[pivot.row];
            for &(place, row) in &order.below[pivot.below.clone()] {
                rows[row] -= self.values[place] * y;
            }
        }
        self.work.clear();
        self.work.resize(self.size, T::default());
        for (pivot, &inverse) in order.pivots.iter().zip(&self.inverses).rev() {
            let mut y = rows[pivot.row];
            for &(place, column) in &order.right[pivot.right.clone()] {
                y -= self.values[place] * self.work[column];
            }
            self.work[pivot.column] = y * inverse;
        }
    }

    /// Solves for `rhs` into `solution`, corrected as long as an equation is not
    /// satisfied. False if one still is not.
    fn solve_fixed(&mut self, rhs: &[T]) -> bool {
        self.rows.clear();
        self.rows.extend_from_slice(rhs);
        self.substitute();
        self.solution.clone_from(&self.work);
        for _ in 0..CORRECTIONS {
            if self.satisfied(rhs) {
                return true;
            }
            self.substitute();
            for (x, &correction) in self.solution.iter_mut().zip(&self.work) {
                *x += correction;
            }
        }
        self.satisfied(rhs)
    }

    /// Whether `solution` satisfies every equation for `rhs`; leaves the residual in
    /// `rows`.
    fn satisfied(&mut self, rhs: &[T]) -> bool {
        let mut satisfied = true;
        let mut start = 0;
        for ((&end, &b), row) in self.row_ends.iter().zip(rhs).zip(&mut self.rows) {
            let (mut left, mut terms) = (b, b.size1());
            for &(place, column) in &self.by_row[start..end] {
                let term = self.matrix[place] * self.solution[column];
                left -= term;
                terms += term.size1();
            }
            start = end;
            *row = left;
            // Written so that a NaN does not satisfy. An infinity would: the terms are
            // infinite with it.
            satisfied &= terms.is_finite() && left.size1() <= self.residual_limit * terms;
        }
        satisfied
    }

    /// Factors the matrix with the other solver.
    fn give_up(&mut self) -> Result<(), SolverError> {
        let matrix = std::mem::take(&mut self.matrix);
        let handed = self.hand_over(&matrix);
        self.matrix = matrix;
        handed
    }

    /// Factors the matrix with these values with the other solver.
    fn hand_over(&mut self, values: &[T]) -> Result<(), SolverError> {
        let other = match &mut self.other {
            Some(other) => other,
            None => {
                let mut other = SparseLu::new();
                other.analyze(self.size, &self.pattern)?;
                self.other.insert(other)
            }
        };
        self.fallbacks += 1;
        other.factor(values)?;
        self.given_up = true;
        Ok(())
    }
}

impl<T: Scalar> LinearSolver<T> for FixedPivotLu<T> {
    fn analyze(&mut self, size: usize, pattern: &[(usize, usize)]) -> Result<(), SolverError> {
        let mut places: Vec<usize> = (0..pattern.len()).collect();
        places.sort_by_key(|&k| pattern[k]);
        let ends = (0..size).map(|r| places.partition_point(|&k| pattern[k].0 <= r));
        *self = Self {
            size,
            pattern: pattern.to_vec(),
            row_ends: ends.collect(),
            by_row: places.iter().map(|&k| (k, pattern[k].1)).collect(),
            residual_limit: self.residual_limit,
            rest: REST,
            credit: self.credit.map(|_| CREDIT),
            ..Self::default()
        };
        Ok(())
    }

    fn factor(&mut self, values: &[T]) -> Result<(), SolverError> {
        assert_eq!(
            values.len(),
            self.pattern.len(),
            "one value per pattern entry"
        );
        self.factored = false;
        self.given_up = false;
        if self.resting > 0 {
            self.resting -= 1;
            if self.resting == 0 {
                self.credit = Some(AFTER_REST);
            }
            self.hand_over(values)?;
            self.factored = true;
            return Ok(());
        }
        self.matrix.clear();
        self.matrix.extend_from_slice(values);
        self.column_max.clear();
        self.column_max.resize(self.size, 0.0);
        for (&(_, column), &value) in self.pattern.iter().zip(values) {
            self.column_max[column] = larger(self.column_max[column], value.size1());
        }
        if self.eliminate() {
            self.credit = self.credit.map(|c| CREDIT.min(c + 1));
            if self.credit == Some(CREDIT) {
                self.rest = REST;
            }
        } else {
            // The first matrix, or one that the order does not suit.
            self.choose_again();
            if self.resting > 0 || !self.eliminate() {
                self.give_up()?;
            }
        }
        self.factored = true;
        Ok(())
    }

    fn solve(&mut self, rhs: &mut [T]) -> Result<(), SolverError> {
        assert_eq!(rhs.len(), self.size, "right-hand side has the wrong length");
        if !self.factored {
            return Err(SolverError::NotFactored);
        }
        if !self.given_up {
            if self.solve_fixed(rhs) {
                rhs.copy_from_slice(&self.solution);
                return Ok(());
            }
            // As dear as an order: this solver's work is lost, and the other's added.
            self.spend();
            self.give_up()?;
        }
        match &mut self.other {
            Some(other) => other.solve(rhs),
            None => Err(SolverError::NotFactored),
        }
    }

    fn fallbacks(&self) -> u64 {
        self.fallbacks
    }
}

/// The matrix left to eliminate, while the order is chosen.
struct Left<T> {
    /// Each column's entries: (row, place).
    columns: Vec<Vec<(usize, usize)>>,
    /// Each row's columns.
    rows: Vec<Vec<usize>>,
    values: Vec<T>,
    /// The columns left, by their number of entries.
    by_count: BTreeSet<(usize, usize)>,
}

impl<T: Scalar> Left<T> {
    /// The best pivot among the first columns of `by_count`: (row, column, place). The
    /// fewest entries it may fill in, (entries in its row − 1) × (in its column − 1),
    /// then the largest against its column. None if a column looked at is zero, so that
    /// the matrix is singular, or not finite.
    fn pivot(&self) -> Option<(usize, usize, usize)> {
        let mut best = None;
        let (mut least, mut size) = (usize::MAX, 0.0);
        for &(count, column) in self.by_count.iter().take(SEARCHED) {
            if least == 0 {
                break;
            }
            let entries = &self.columns[column];
            let largest = entries
                .iter()
                .fold(0.0_f64, |m, &(_, place)| m.max(self.values[place].size1()));
            if !(largest > 0.0 && largest.is_finite()) {
                return None;
            }
            for &(row, place) in entries {
                let relative = self.values[place].size1() / largest;
                if relative < THRESHOLD {
                    continue;
                }
                let fill = (self.rows[row].len() - 1) * (count - 1);
                if fill < least || fill == least && relative > size {
                    (least, size) = (fill, relative);
                    best = Some((row, column, place));
                }
            }
        }
        best
    }
}

/// The pivot order for the matrix with these values; None if it is singular.
fn choose<T: Scalar>(size: usize, pattern: &[(usize, usize)], values: &[T]) -> Option<Order> {
    let mut left = Left {
        columns: vec![Vec::new(); size],
        rows: vec![Vec::new(); size],
        values: values.to_vec(),
        by_count: BTreeSet::new(),
    };
    for (place, &(row, column)) in pattern.iter().enumerate() {
        left.columns[column].push((row, place));
        left.rows[row].push(column);
    }
    for (column, entries) in left.columns.iter().enumerate() {
        if entries.is_empty() {
            return None;
        }
        left.by_count.insert((entries.len(), column));
    }
    let mut order = Order::default();
    // Where a row's entry is in the column being updated.
    let mut at: Vec<Option<usize>> = vec![None; size];
    for _ in 0..size {
        let (row, column, place) = left.pivot()?;
        let entries = std::mem::take(&mut left.columns[column]);
        left.by_count.remove(&(entries.len(), column));
        let first_below = order.below.len();
        let first_right = order.right.len();
        for &(r, p) in &entries {
            left.rows[r].retain(|&c| c != column);
            if r != row {
                order.below.push((p, r));
            }
        }
        let inverse = left.values[place].inverse();
        for &(p, _) in &order.below[first_below..] {
            left.values[p] *= inverse;
        }
        let others = std::mem::take(&mut left.rows[row]);
        let width = others.len();
        let base = order.targets.len();
        let height = order.below.len() - first_below;
        order.targets.resize(base + height * width, 0);
        for (k, &c) in others.iter().enumerate() {
            let entries = &mut left.columns[c];
            left.by_count.remove(&(entries.len(), c));
            let i = entries.iter().position(|&(r, _)| r == row)?;
            let source = entries.swap_remove(i).1;
            order.right.push((source, c));
            for (i, &(r, _)) in entries.iter().enumerate() {
                at[r] = Some(i);
            }
            for (j, &(p, r)) in order.below[first_below..].iter().enumerate() {
                let target = match at[r] {
                    Some(i) => entries[i].1,
                    None => {
                        let target = left.values.len();
                        left.values.push(T::default());
                        entries.push((r, target));
                        left.rows[r].push(c);
                        target
                    }
                };
                let change = left.values[p] * left.values[source];
                left.values[target] -= change;
                order.targets[base + j * width + k] = target;
            }
            for &(r, _) in entries.iter() {
                at[r] = None;
            }
            if entries.is_empty() {
                return None;
            }
            left.by_count.insert((entries.len(), c));
        }
        order.pivots.push(Pivot {
            column,
            row,
            place,
            below: first_below..order.below.len(),
            right: first_right..order.right.len(),
        });
    }
    order.places = left.values.len();
    Some(order)
}

#[cfg(test)]
mod tests {
    use num_complex::Complex64;

    use super::*;
    use crate::solver::DenseLu;

    fn c(re: f64, im: f64) -> Complex64 {
        Complex64::new(re, im)
    }

    type Pattern<'a> = &'a [(usize, usize)];

    /// A small deterministic generator (xorshift64*).
    struct Random(u64);

    impl Random {
        fn next(&mut self) -> f64 {
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            let bits = self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11;
            bits as f64 / (1u64 << 53) as f64
        }

        fn below(&mut self, n: usize) -> usize {
            (self.next() * n as f64) as usize % n
        }
    }

    /// The equations of a random circuit of `nodes` nodes and `sources` branches, voltage
    /// sources and inductors by turns: (pattern, G, C), conductances, transconductances
    /// and capacitances over many decades.
    #[allow(clippy::type_complexity)]
    fn circuit(
        random: &mut Random,
        nodes: usize,
        sources: usize,
    ) -> (Vec<(usize, usize)>, Vec<f64>, Vec<f64>) {
        let mut entries = std::collections::BTreeMap::new();
        let mut add = |r: usize, c: usize, g: f64, f: f64| {
            let e = entries.entry((r, c)).or_insert((0.0, 0.0));
            e.0 += g;
            e.1 += f;
        };
        for node in 0..nodes {
            add(node, node, 1e-3 * (1.0 + random.next()), 0.0);
        }
        for _ in 0..3 * nodes {
            let (a, b) = (random.below(nodes), random.below(nodes));
            if a != b {
                let g = 10f64.powf(-6.0 + 6.0 * random.next());
                let f = 10f64.powf(-12.0 + 6.0 * random.next());
                add(a, a, g, f);
                add(b, b, g, f);
                add(a, b, -g, -f);
                add(b, a, -g, -f);
            }
        }
        for _ in 0..nodes / 4 {
            // A controlled current source, from one node's voltage into another.
            let g = 10f64.powf(-6.0 + 4.0 * random.next());
            add(random.below(nodes), random.below(nodes), g, 0.0);
        }
        for k in 0..sources {
            // Distinct nodes: two sources on one would be a loop.
            add(k, nodes + k, 1.0, 0.0);
            add(nodes + k, k, 1.0, 0.0);
            if k % 2 == 1 {
                let l = 10f64.powf(-6.0 + 4.0 * random.next());
                add(nodes + k, nodes + k, 0.0, -l);
            }
        }
        let pattern = entries.keys().copied().collect();
        let g = entries.values().map(|e| e.0).collect();
        let f = entries.values().map(|e| e.1).collect();
        (pattern, g, f)
    }

    #[test]
    fn it_agrees_with_the_sparse_solver_over_a_sweep() {
        let mut random = Random(0x5EED_1234_ABCD_0013);
        let mut chosen_again = 0;
        for round in 0..200 {
            let nodes = 3 + random.below(55);
            let sources = random.below(nodes.min(6));
            let size = nodes + sources;
            let (pattern, g, f) = circuit(&mut random, nodes, sources);
            let mut fixed = FixedPivotLu::new();
            let mut sparse = SparseLu::<Complex64>::new();
            fixed.analyze(size, &pattern).unwrap();
            sparse.analyze(size, &pattern).unwrap();
            let rhs: Vec<_> = (0..size)
                .map(|_| c(random.next() - 0.5, random.next() - 0.5))
                .collect();
            let mut first = None;
            for decade in 0..8 {
                let omega = 10f64.powi(decade);
                let a: Vec<_> = g.iter().zip(&f).map(|(&g, &f)| c(g, omega * f)).collect();
                let (mut x, mut y) = (rhs.clone(), rhs.clone());
                fixed.factor(&a).unwrap();
                fixed.solve(&mut x).unwrap();
                let steps: Vec<_> = fixed
                    .order
                    .as_ref()
                    .unwrap()
                    .pivots
                    .iter()
                    .map(|p| p.place)
                    .collect();
                if first.as_ref().is_some_and(|f| *f != steps) {
                    chosen_again += 1;
                }
                first = Some(steps);
                sparse.factor(&a).unwrap();
                sparse.solve(&mut y).unwrap();
                let scale = y.iter().fold(0.0_f64, |m, v| m.max(v.norm()));
                for (i, (x, y)) in x.iter().zip(&y).enumerate() {
                    assert!(
                        (x - y).norm() <= 1e-10 * scale,
                        "round {round}, ω = {omega}: x[{i}] is {x}, not {y}"
                    );
                }
            }
            assert_eq!(fixed.fallbacks(), 0, "round {round}");
        }
        assert!(chosen_again > 10, "chosen again {chosen_again} times");
    }

    #[test]
    fn it_agrees_with_the_dense_solver_as_the_time_step_changes() {
        // The matrices of Backward Euler, `G + C/h`, from the shortest steps to long ones
        // and back: the conductances of the capacitances go from the largest entries to
        // the smallest.
        let mut random = Random(0x5EED_1234_ABCD_0019);
        for round in 0..200 {
            let nodes = 3 + random.below(55);
            let sources = random.below(nodes.min(6));
            let size = nodes + sources;
            let (pattern, g, f) = circuit(&mut random, nodes, sources);
            let mut fixed = FixedPivotLu::<f64>::new();
            let mut dense = DenseLu::<f64>::new();
            fixed.analyze(size, &pattern).unwrap();
            dense.analyze(size, &pattern).unwrap();
            let rhs: Vec<f64> = (0..size).map(|_| random.next() - 0.5).collect();
            for decade in (-12..=-3).chain((-12..-3).rev()) {
                let h = 10f64.powi(decade);
                let a: Vec<f64> = g.iter().zip(&f).map(|(&g, &f)| g + f / h).collect();
                let (mut x, mut y) = (rhs.clone(), rhs.clone());
                fixed.factor(&a).unwrap();
                fixed.solve(&mut x).unwrap();
                dense.factor(&a).unwrap();
                dense.solve(&mut y).unwrap();
                let scale = y.iter().fold(0.0_f64, |m, v| m.max(v.abs()));
                // At short steps the capacitances' conductances dwarf the others, whose
                // rounding then tells more and more: in proportion to 1/h, whatever the
                // solver (`SparseLu` is as far from the dense one there).
                let limit = 1e-9 * (1e-8 / h).max(1.0) * scale;
                for (i, (x, y)) in x.iter().zip(&y).enumerate() {
                    assert!(
                        (x - y).abs() <= limit,
                        "round {round}, h = {h}: x[{i}] is {x}, not {y}"
                    );
                }
            }
        }
    }

    #[test]
    fn matrices_that_suit_no_order_go_to_the_sparse_solver() {
        // Two matrices by turns, each refusing the other's first pivot.
        let matrices = [[1.0, 1e-9, 1e-9, 1.0], [1e-9, 1.0, 1.0, 1e-9]];
        let chosen = |mut solver: FixedPivotLu<f64>| {
            solver.analyze(2, &FULL_2X2).unwrap();
            for k in 0..10_000 {
                let a = matrices[k % 2];
                let mut x = [2.0, 1.0];
                solver.factor(&a).unwrap();
                solver.solve(&mut x).unwrap();
                let determinant = a[0] * a[3] - a[1] * a[2];
                let expected = [
                    (2.0 * a[3] - a[1]) / determinant,
                    (a[0] - 2.0 * a[2]) / determinant,
                ];
                for (x, e) in x.iter().zip(expected) {
                    assert!((x - e).abs() < 1e-12, "{k}: {x} instead of {e}");
                }
            }
            (solver.orders_chosen, solver.fallbacks())
        };
        // An AC sweep's goes on choosing.
        assert_eq!(chosen(FixedPivotLu::new()), (10_000, 0));
        let (orders, fallbacks) = chosen(FixedPivotLu::for_newton());
        assert!(orders < 20, "{orders}");
        assert!(fallbacks > 9_900, "{fallbacks}");
    }

    #[test]
    fn solutions_refused_again_and_again_stop_it_too() {
        let mut solver = FixedPivotLu::<f64>::for_newton();
        solver.residual_limit = -1.0;
        solver.analyze(2, &FULL_2X2).unwrap();
        for _ in 0..20 {
            assert!(solver.resting == 0);
            solver.factor(&[2.0, 1.0, 1.0, 3.0]).unwrap();
            let mut x = [5.0, 10.0];
            solver.solve(&mut x).unwrap();
            assert!((x[0] - 1.0).abs() < 1e-12 && (x[1] - 3.0).abs() < 1e-12);
            if solver.resting > 0 {
                return;
            }
        }
        panic!("it goes on");
    }

    /// A bad moment in a long run: what comes after it has the fixed order again.
    #[test]
    fn it_tries_again_after_matrices_that_suited_no_order() {
        let matrices = [[1.0, 1e-9, 1e-9, 1.0], [1e-9, 1.0, 1.0, 1e-9]];
        let mut solver = FixedPivotLu::<f64>::for_newton();
        solver.analyze(2, &FULL_2X2).unwrap();
        for k in 0..100 {
            solver.factor(&matrices[k % 2]).unwrap();
        }
        assert!(solver.fallbacks() > 50, "{}", solver.fallbacks());
        for _ in 0..100_000 {
            solver.factor(&matrices[0]).unwrap();
        }
        assert!(solver.fallbacks() < 1_100, "{}", solver.fallbacks());
        // And after so long in peace, a second bad moment costs no more than the first.
        assert_eq!(solver.rest, REST);
    }

    #[test]
    fn a_new_order_now_and_then_is_no_reason_to_stop() {
        // The same, but each matrix comes a hundred times in a row.
        let matrices = [[1.0, 1e-9, 1e-9, 1.0], [1e-9, 1.0, 1.0, 1e-9]];
        let mut solver = FixedPivotLu::<f64>::for_newton();
        solver.analyze(2, &FULL_2X2).unwrap();
        for k in 0..10_000 {
            solver.factor(&matrices[k / 100 % 2]).unwrap();
        }
        assert_eq!((solver.orders_chosen, solver.fallbacks()), (100, 0));
    }

    const FULL_2X2: [(usize, usize); 4] = [(0, 0), (0, 1), (1, 0), (1, 1)];

    #[test]
    fn an_arrow_is_eliminated_without_fill() {
        // A full first row and column, and a smaller diagonal: taken first, the corner would
        // fill in the whole matrix; taken last, nothing.
        let n = 12;
        let pattern: Vec<_> = (0..n)
            .flat_map(|k| [(k, k), (0, k), (k, 0)])
            .skip(2)
            .collect();
        let values: Vec<_> = pattern
            .iter()
            .map(|&(r, k)| c(if r == k { 1.0 } else { 4.0 }, 0.5))
            .collect();
        let order = choose(n, &pattern, &values).unwrap();
        assert_eq!(order.places, pattern.len());
    }

    #[test]
    fn a_small_unknown_beside_a_large_one_is_right() {
        // The first order still passes the pivots' check, but the first unknown, 1e15
        // times smaller than the terms it comes from, would come out 55 times too large
        // and of the wrong sign, with a residual far below the largest entries.
        let mut solver = FixedPivotLu::new();
        solver.analyze(2, &FULL_2X2).unwrap();
        solve2(&mut solver, [1.0, 1e9, 1.0, 1e-6], [1.0, 0.0]).unwrap();
        let x = solve2(&mut solver, [2e-3, 1e9, 1.0, 1e-6], [1.0, 0.0]).unwrap();
        assert!((x[0] / -1e-15 - 1.0).abs() < 1e-9, "{x:?}");
        assert!((x[1] / 1e-9 - 1.0).abs() < 1e-9, "{x:?}");
    }

    #[test]
    fn a_slightly_wrong_factor_is_corrected_and_a_wrong_one_given_up() {
        let expected = [1.0, 3.0];
        for (error, fallbacks) in [(1e-6, 0), (0.5, 1)] {
            let mut solver = FixedPivotLu::new();
            solver.analyze(2, &FULL_2X2).unwrap();
            solver
                .factor(&[2.0, 1.0, 1.0, 3.0].map(|v| c(v, 0.0)))
                .unwrap();
            for inverse in &mut solver.inverses {
                *inverse *= 1.0 + error;
            }
            let mut x = [c(5.0, 0.0), c(10.0, 0.0)];
            solver.solve(&mut x).unwrap();
            for (x, e) in x.iter().zip(expected) {
                assert!((x - e).norm() < 1e-11, "{error}: {x}");
            }
            assert_eq!(solver.fallbacks(), fallbacks, "{error}");
        }
    }

    /// Solves `[[a, b], [c, d]]·x = rhs` for real numbers with `solver`.
    fn solve2(
        solver: &mut FixedPivotLu<Complex64>,
        a: [f64; 4],
        rhs: [f64; 2],
    ) -> Result<[f64; 2], SolverError> {
        solver.factor(&a.map(|v| c(v, 0.0)))?;
        let mut x = rhs.map(|v| c(v, 0.0));
        solver.solve(&mut x)?;
        Ok(x.map(|z| z.re))
    }

    #[test]
    fn a_pivot_that_becomes_small_is_chosen_again() {
        let mut solver = FixedPivotLu::new();
        solver.analyze(2, &FULL_2X2).unwrap();
        let x = solve2(&mut solver, [1.0, 1.0, 1.0, 2.0], [2.0, 3.0]).unwrap();
        assert!((x[0] - 1.0).abs() < 1e-14 && (x[1] - 1.0).abs() < 1e-14);
        let first = solver.order.clone().unwrap().pivots[0].place;
        // The place of the first pivot is now tiny, whichever it was.
        let mut a = [1.0, 1.0, 1.0, 2.0];
        a[first] = 1e-9;
        let determinant = a[0] * a[3] - a[1] * a[2];
        let expected = [
            (2.0 * a[3] - 3.0 * a[1]) / determinant,
            (3.0 * a[0] - 2.0 * a[2]) / determinant,
        ];
        let x = solve2(&mut solver, a, [2.0, 3.0]).unwrap();
        for (x, e) in x.iter().zip(expected) {
            assert!((x - e).abs() < 1e-12, "{x} instead of {e}");
        }
        let now = solver.order.clone().unwrap().pivots[0].place;
        assert_ne!(now, first, "the order was not chosen again");
        assert_eq!(solver.fallbacks(), 0);
    }

    #[test]
    fn a_pivot_keeps_the_order_while_it_is_large_enough() {
        let mut solver = FixedPivotLu::new();
        solver.analyze(2, &FULL_2X2).unwrap();
        solve2(&mut solver, [1.0, 1.0, 1.0, 2.0], [2.0, 3.0]).unwrap();
        let first = solver.order.clone().unwrap().pivots[0].place;
        // Kept above 1/1000 of its column's largest entry, not below.
        for (small, kept) in [(2e-3, true), (5e-4, false)] {
            let mut a = [1.0, 1.0, 1.0, 2.0];
            a[first] = small;
            solve2(&mut solver, a, [2.0, 3.0]).unwrap();
            let now = solver.order.clone().unwrap().pivots[0].place;
            assert_eq!(now == first, kept, "{small}");
        }
    }

    #[test]
    fn a_zero_diagonal_needs_no_help() {
        let mut solver = FixedPivotLu::new();
        solver.analyze(2, &[(0, 1), (1, 0)]).unwrap();
        solver.factor(&[c(1.0, 0.0), c(1.0, 0.0)]).unwrap();
        let mut x = [c(4.0, 0.0), c(7.0, 0.0)];
        solver.solve(&mut x).unwrap();
        assert_eq!(x, [c(7.0, 0.0), c(4.0, 0.0)]);
        assert_eq!(solver.fallbacks(), 0);
    }

    #[test]
    fn a_singular_matrix_gives_the_sparse_solvers_error() {
        let noise = 1.0 + f64::EPSILON;
        let cases: [(Pattern<'_>, &[f64]); 4] = [
            (&FULL_2X2, &[1.0, 1.0, 2.0, 2.0]),
            // Singular but for rounding: the last pivot is not zero, it is noise.
            (&FULL_2X2, &[1.0, 1.0, 1.0, noise]),
            (&FULL_2X2, &[1.0, 0.0, 2.0, 0.0]),
            // Unknown 1 appears in no equation.
            (&[(0, 0), (1, 0)], &[1.0, 1.0]),
        ];
        for (pattern, a) in cases {
            let a: Vec<_> = a.iter().map(|&v| c(v, 0.0)).collect();
            let mut sparse = SparseLu::<Complex64>::new();
            sparse.analyze(2, pattern).unwrap();
            let expected = sparse.factor(&a).unwrap_err();
            assert!(matches!(expected, SolverError::Singular { .. }));
            let mut solver = FixedPivotLu::new();
            solver.analyze(2, pattern).unwrap();
            assert_eq!(solver.factor(&a), Err(expected), "{a:?}");
            // Nothing is left to solve with.
            assert_eq!(
                solver.solve(&mut [c(0.0, 0.0); 2]),
                Err(SolverError::NotFactored)
            );
        }
    }

    #[test]
    fn a_matrix_that_is_not_finite_is_an_error() {
        let mut solver = FixedPivotLu::new();
        solver.analyze(2, &FULL_2X2).unwrap();
        for bad in [f64::NAN, f64::INFINITY] {
            // Before an order is chosen, and after.
            assert!(solve2(&mut solver, [bad, 1.0, 1.0, 2.0], [1.0, 1.0]).is_err());
            solve2(&mut solver, [1.0, 1.0, 1.0, 2.0], [1.0, 1.0]).unwrap();
            assert!(solve2(&mut solver, [1.0, 1.0, 1.0, bad], [1.0, 1.0]).is_err());
        }
    }

    #[test]
    fn a_solution_that_overflows_is_an_error() {
        // 1e-6·x = 1e306: a sound matrix, and no double is its solution.
        for mut solver in [FixedPivotLu::new(), FixedPivotLu::for_newton()] {
            solver.analyze(1, &[(0, 0)]).unwrap();
            solver.factor(&[1e-6]).unwrap();
            assert_eq!(solver.solve(&mut [1e306]), Err(SolverError::NonFinite));
        }
    }

    #[test]
    fn a_bad_residual_is_solved_by_the_sparse_solver() {
        let mut solver = FixedPivotLu::new();
        // No residual is below this: every solution is refused.
        solver.residual_limit = -1.0;
        solver.analyze(2, &FULL_2X2).unwrap();
        for k in 1..=3 {
            let x = solve2(&mut solver, [2.0, 1.0, 1.0, 3.0], [5.0, 10.0]).unwrap();
            assert!((x[0] - 1.0).abs() < 1e-12 && (x[1] - 3.0).abs() < 1e-12);
            assert_eq!(solver.fallbacks(), k);
        }
    }

    #[test]
    fn an_empty_system_and_a_solve_before_a_factorization() {
        let mut solver = FixedPivotLu::new();
        solver.analyze(0, &[]).unwrap();
        solver.factor(&[]).unwrap();
        assert_eq!(solver.solve(&mut []), Ok(()));
        solver.analyze(1, &[(0, 0)]).unwrap();
        assert_eq!(
            solver.solve(&mut [c(0.0, 0.0)]),
            Err(SolverError::NotFactored)
        );
    }
}
