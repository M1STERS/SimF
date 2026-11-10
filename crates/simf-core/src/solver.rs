//! Linear solvers for the MNA system.
//!
//! The engine only talks to the [`LinearSolver`] trait, so the dense solver used now
//! can be replaced by a sparse one (Phase 4) or by our own implementation later
//! without touching devices or analyses.

use std::fmt;

use faer::Mat;
use faer::col::ColMut;
use faer::linalg::solvers::{PartialPivLu, Solve};

/// Why a linear solve failed.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum SolverError {
    /// The matrix has no unique solution. `unknown` is the row where elimination found
    /// a zero pivot, which usually points at the part of the circuit that is wrong.
    #[error("matrix is singular (zero pivot for unknown {unknown})")]
    Singular {
        /// Index of the unknown where the zero pivot appeared.
        unknown: usize,
    },
    /// The solve produced infinities or NaNs.
    #[error("the linear solve produced a non-finite value")]
    NonFinite,
    /// [`LinearSolver::solve`] was called before a successful [`LinearSolver::factor`].
    #[error("solve called before a successful factorization")]
    NotFactored,
}

/// Factors and solves `A·x = b` for a matrix whose sparsity pattern is fixed.
pub trait LinearSolver: fmt::Debug + Send {
    /// Called once with the matrix size and the (row, col) of every entry. Entry `k` of
    /// the `values` passed to [`factor`](LinearSolver::factor) belongs to `pattern[k]`.
    fn analyze(&mut self, size: usize, pattern: &[(usize, usize)]) -> Result<(), SolverError>;

    /// Factors the matrix with the given entry values.
    fn factor(&mut self, values: &[f64]) -> Result<(), SolverError>;

    /// Solves with the last factorization, replacing `rhs` by the solution.
    fn solve(&mut self, rhs: &mut [f64]) -> Result<(), SolverError>;
}

/// Dense LU with partial pivoting, backed by `faer`.
///
/// Fine for circuits up to a few hundred unknowns and the simplest solver to debug.
/// Its cost grows with the cube of the size, so large circuits need the sparse solver.
pub struct DenseLu {
    size: usize,
    pattern: Vec<(usize, usize)>,
    matrix: Mat<f64>,
    lu: Option<PartialPivLu<f64>>,
}

impl fmt::Debug for DenseLu {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DenseLu")
            .field("size", &self.size)
            .field("entries", &self.pattern.len())
            .field("factored", &self.lu.is_some())
            .finish()
    }
}

impl Default for DenseLu {
    fn default() -> Self {
        Self::new()
    }
}

impl DenseLu {
    /// Creates a solver; [`LinearSolver::analyze`] must be called before use.
    pub fn new() -> Self {
        Self {
            size: 0,
            pattern: Vec::new(),
            matrix: Mat::zeros(0, 0),
            lu: None,
        }
    }
}

impl LinearSolver for DenseLu {
    fn analyze(&mut self, size: usize, pattern: &[(usize, usize)]) -> Result<(), SolverError> {
        self.size = size;
        self.pattern = pattern.to_vec();
        self.matrix = Mat::zeros(size, size);
        self.lu = None;
        Ok(())
    }

    fn factor(&mut self, values: &[f64]) -> Result<(), SolverError> {
        assert_eq!(
            values.len(),
            self.pattern.len(),
            "one value per pattern entry"
        );
        self.lu = None;
        if self.size == 0 {
            return Ok(());
        }
        // Only pattern entries can be non-zero, so overwriting them resets the matrix.
        let mut column_max = vec![0.0_f64; self.size];
        for (&(row, col), &value) in self.pattern.iter().zip(values) {
            self.matrix[(row, col)] = value;
            column_max[col] = column_max[col].max(value.abs());
        }
        let lu = PartialPivLu::new(self.matrix.as_ref());
        // A pivot this small relative to the largest entry of its column means the
        // equations are linearly dependent: rounding noise, not information. Partial
        // pivoting only exchanges rows, so column i of U belongs to unknown i. Comparing
        // per column keeps the test independent of each unknown's scale: in MNA,
        // conductance columns can be 1e10 while a branch-current column holds ±1.
        let u = lu.U();
        for (i, &max) in column_max.iter().enumerate() {
            let pivot = u[(i, i)];
            if !pivot.is_finite() || pivot.abs() <= max * self.size as f64 * f64::EPSILON {
                return Err(SolverError::Singular { unknown: i });
            }
        }
        self.lu = Some(lu);
        Ok(())
    }

    fn solve(&mut self, rhs: &mut [f64]) -> Result<(), SolverError> {
        assert_eq!(rhs.len(), self.size, "right-hand side has the wrong length");
        if self.size == 0 {
            return Ok(());
        }
        let lu = self.lu.as_ref().ok_or(SolverError::NotFactored)?;
        lu.solve_in_place(ColMut::from_slice_mut(rhs));
        if rhs.iter().all(|v| v.is_finite()) {
            Ok(())
        } else {
            Err(SolverError::NonFinite)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solve(
        size: usize,
        entries: &[((usize, usize), f64)],
        rhs: &[f64],
    ) -> Result<Vec<f64>, SolverError> {
        let pattern: Vec<_> = entries.iter().map(|e| e.0).collect();
        let values: Vec<_> = entries.iter().map(|e| e.1).collect();
        let mut solver = DenseLu::new();
        solver.analyze(size, &pattern)?;
        solver.factor(&values)?;
        let mut x = rhs.to_vec();
        solver.solve(&mut x)?;
        Ok(x)
    }

    #[test]
    fn solves_a_small_system() {
        // 2x + y = 5, x + 3y = 10  =>  x = 1, y = 3
        let x = solve(
            2,
            &[((0, 0), 2.0), ((0, 1), 1.0), ((1, 0), 1.0), ((1, 1), 3.0)],
            &[5.0, 10.0],
        )
        .unwrap();
        assert!(
            (x[0] - 1.0).abs() < 1e-12 && (x[1] - 3.0).abs() < 1e-12,
            "{x:?}"
        );
    }

    #[test]
    fn needs_pivoting() {
        // Zero on the first diagonal entry: only works with row exchanges.
        let x = solve(2, &[((0, 1), 1.0), ((1, 0), 1.0)], &[4.0, 7.0]).unwrap();
        assert_eq!(x, vec![7.0, 4.0]);
    }

    #[test]
    fn reports_singular_matrices() {
        let err = solve(
            2,
            &[((0, 0), 1.0), ((0, 1), 1.0), ((1, 0), 2.0), ((1, 1), 2.0)],
            &[1.0, 2.0],
        )
        .unwrap_err();
        assert!(matches!(err, SolverError::Singular { .. }), "{err:?}");
    }

    #[test]
    fn badly_scaled_columns_are_not_singular() {
        // A 1 V source driving 1 F + 3 F in series at a 1e-10 s step: conductances of
        // 1e10 next to the source's ±1 entries. The last pivot is about 1e-10, which is
        // legitimate for the branch-current column.
        let (g1, g2) = (1e10, 3e10);
        let x = solve(
            3,
            &[
                ((0, 0), g1),
                ((0, 1), -g1),
                ((0, 2), 1.0),
                ((1, 0), -g1),
                ((1, 1), g1 + g2),
                ((2, 0), 1.0),
            ],
            &[0.0, 0.0, 1.0],
        )
        .unwrap();
        assert!((x[1] - 0.25).abs() < 1e-12, "{x:?}");
    }

    #[test]
    fn solve_before_factor_fails() {
        let mut solver = DenseLu::new();
        solver.analyze(1, &[(0, 0)]).unwrap();
        assert_eq!(solver.solve(&mut [1.0]), Err(SolverError::NotFactored));
    }
}
