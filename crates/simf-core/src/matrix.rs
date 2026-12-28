use std::cell::RefCell;
use std::collections::HashMap;

use crate::{Slot, Stamper};

/// Collects the matrix entries devices reserve during setup and numbers them.
#[derive(Debug, Default)]
pub(crate) struct PatternBuilder {
    entries: Vec<(usize, usize)>,
    lookup: HashMap<(usize, usize), Slot>,
    /// The entries reserved, and the unknowns used without one, since the last
    /// [`take_use`](Self::take_use).
    used: Use,
}

/// What of the equations one device uses: the entries it reserved, by index, and the
/// unknowns it uses without an entry (see [`crate::SetupContext::uses`]), and the states
/// it reads.
#[derive(Debug, Default, Clone)]
pub(crate) struct Use {
    pub(crate) entries: Vec<usize>,
    pub(crate) unknowns: Vec<usize>,
    pub(crate) states: RefCell<Vec<usize>>,
}

impl PatternBuilder {
    /// The device looked up the state variable `state`.
    pub(crate) fn reads_state(&self, state: Option<usize>) {
        self.used.states.borrow_mut().extend(state);
    }

    pub(crate) fn slot(&mut self, row: Option<usize>, col: Option<usize>) -> Slot {
        let (Some(row), Some(col)) = (row, col) else {
            return Slot::NONE;
        };
        let entries = &mut self.entries;
        let slot = *self.lookup.entry((row, col)).or_insert_with(|| {
            entries.push((row, col));
            Slot::from_index(entries.len() - 1)
        });
        self.used.entries.extend(slot.index());
        slot
    }

    pub(crate) fn uses(&mut self, unknown: Option<usize>) {
        self.used.unknowns.extend(unknown);
    }

    /// What was used since the last call, each entry and unknown once.
    pub(crate) fn take_use(&mut self) -> Use {
        let mut used = std::mem::take(&mut self.used);
        for list in [&mut used.entries, &mut used.unknowns, used.states.get_mut()] {
            list.sort_unstable();
            list.dedup();
        }
        used
    }

    pub(crate) fn into_entries(self) -> Vec<(usize, usize)> {
        self.entries
    }
}

/// The MNA system `A·x = b` in slot form: one value per reserved entry.
#[derive(Debug)]
pub(crate) struct MnaSystem {
    pub(crate) size: usize,
    pub(crate) pattern: Vec<(usize, usize)>,
    pub(crate) values: Vec<f64>,
    pub(crate) rhs: Vec<f64>,
}

impl MnaSystem {
    pub(crate) fn new(size: usize, pattern: Vec<(usize, usize)>) -> Self {
        Self {
            size,
            values: vec![0.0; pattern.len()],
            rhs: vec![0.0; size],
            pattern,
        }
    }

    pub(crate) fn clear(&mut self) {
        self.values.fill(0.0);
        self.rhs.fill(0.0);
    }

    pub(crate) fn stamper(&mut self) -> Stamper<'_> {
        Stamper::new(&mut self.values, &mut self.rhs)
    }

    /// The residual `r = b − A·x`, computed more precisely than in plain double
    /// precision: each product is split exactly into its rounded value and its rounding
    /// error (`mul_add`), and each row is summed with compensated arithmetic (TwoSum),
    /// the errors collected separately and added at the end.
    ///
    /// Returns the componentwise backward error: the largest `|rᵢ|` relative to the
    /// magnitudes of its row's terms, `Σⱼ|aᵢⱼ·xⱼ| + |bᵢ|`. It says how far `x` is from
    /// satisfying each equation exactly, measured against that equation's own scale: a
    /// solution correctly rounded to double precision has a backward error of about `ε`
    /// or less.
    ///
    /// Iterative refinement needs both (see `Simulator::refine`). For an approximate
    /// solution of a badly conditioned system, `b − A·x` is a small difference of large
    /// terms; summed in plain double precision it is mostly rounding noise, and a
    /// correction computed from it cannot improve `x`.
    ///
    /// `scratch` is work space, resized as needed, so repeated calls do not allocate.
    pub(crate) fn residual(&self, x: &[f64], r: &mut [f64], scratch: &mut Vec<f64>) -> f64 {
        r.copy_from_slice(&self.rhs);
        scratch.clear();
        scratch.resize(self.size, 0.0);
        scratch.extend(self.rhs.iter().map(|b| b.abs()));
        let (errors, magnitudes) = scratch.split_at_mut(self.size);
        for (&(row, col), &a) in self.pattern.iter().zip(&self.values) {
            let product = a * x[col];
            let product_error = a.mul_add(x[col], -product);
            let (sum, sum_error) = two_sum(r[row], -product);
            r[row] = sum;
            errors[row] += sum_error - product_error;
            magnitudes[row] += product.abs();
        }
        let mut backward_error = 0.0_f64;
        for ((r, error), magnitude) in r.iter_mut().zip(errors.iter()).zip(magnitudes.iter()) {
            *r += error;
            if *magnitude > 0.0 {
                backward_error = backward_error.max(r.abs() / magnitude);
            }
        }
        backward_error
    }
}

/// `a + b` as the rounded sum and its exact rounding error (Knuth's TwoSum).
fn two_sum(a: f64, b: f64) -> (f64, f64) {
    let sum = a + b;
    let b_part = sum - a;
    let error = (a - (sum - b_part)) + (b - b_part);
    (sum, error)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slots_are_shared_and_ground_is_discarded() {
        let mut p = PatternBuilder::default();
        let a = p.slot(Some(0), Some(1));
        let b = p.slot(Some(1), Some(1));
        assert_eq!(p.slot(Some(0), Some(1)), a);
        assert_ne!(a, b);
        assert_eq!(p.slot(None, Some(1)), Slot::NONE);
        assert_eq!(p.slot(Some(1), None), Slot::NONE);
        assert_eq!(p.into_entries(), vec![(0, 1), (1, 1)]);
    }

    /// In row 0 the two products cancel down to `1e16·2⁻⁵²` ≈ 2.22, but double
    /// precision rounds the first product to the nearest multiple of 2: a plain sum
    /// gives a residual of 0 or -1 instead of `1 − 2.22`.
    #[test]
    fn the_residual_is_computed_beyond_double_precision() {
        let mut system = MnaSystem::new(2, vec![(0, 0), (0, 1), (1, 1)]);
        system.values.copy_from_slice(&[1e16, -1e16, 1.0]);
        system.rhs.copy_from_slice(&[1.0, 0.0]);
        let x = [1.0 + f64::EPSILON, 1.0];
        let mut r = [0.0; 2];
        let backward_error = system.residual(&x, &mut r, &mut Vec::new());
        // Exact in double precision: 1e16·2⁻⁵² and 1 − it both fit in 53 bits.
        let exact = 1.0 - 1e16 * f64::EPSILON;
        assert!(
            (r[0] - exact).abs() <= 4.0 * f64::EPSILON * exact.abs(),
            "{} vs {exact}",
            r[0]
        );
        assert_eq!(r[1], -1.0);
        // Row 1 says x₁ = 0, and x₁ is 1: its residual is as large as its terms.
        assert_eq!(backward_error, 1.0);
    }

    /// The solution of the system above, rounded to double precision, satisfies each
    /// equation to within the rounding of its own terms.
    #[test]
    fn a_rounded_solution_has_a_backward_error_of_about_epsilon() {
        let mut system = MnaSystem::new(2, vec![(0, 0), (0, 1), (1, 1)]);
        system.values.copy_from_slice(&[1e16, -1e16, 1.0]);
        system.rhs.copy_from_slice(&[1.0, 0.0]);
        let mut r = [0.0; 2];
        let backward_error = system.residual(&[1e-16, 0.0], &mut r, &mut Vec::new());
        assert!(backward_error <= f64::EPSILON, "{backward_error:e}");
    }
}
