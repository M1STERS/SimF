//! Linear solvers for the MNA system.
//!
//! The engine only talks to the [`LinearSolver`] trait, so solvers can be swapped
//! without touching devices or analyses. There are three:
//!
//! - [`DenseLu`] stores the whole matrix. It is the simplest, and the reference
//!   the others are checked against, but its cost grows with the cube of
//!   the number of unknowns.
//! - [`SparseLu`] stores only the entries a circuit can make non-zero, and orders the
//!   columns so that elimination creates few new ones. Circuit matrices have a few
//!   entries per row, so its cost grows roughly in proportion to the size.
//! - [`FixedPivotLu`] is a sparse solver for many matrices that change little from one to
//!   the next, those of an AC sweep or of Newton's iterations: it keeps the pivots it chose
//!   while they suit, and checks every result.
//!
//! [`SolverKind`] chooses between them. By default that is [`FixedPivotLu`], which hands
//! the matrices that do not suit it to [`SparseLu`]. The sparse one was never measured
//! slower than the dense one, and is far faster on large circuits.
//!
//! The solvers work on real numbers (DC and transient analyses) or on complex numbers
//! (AC analysis): see [`Scalar`].

use std::fmt;
use std::ops::{Add, AddAssign, Mul, Sub, SubAssign};

use faer::col::ColMut;
use faer::dyn_stack::{MemBuffer, MemStack};
use faer::linalg::solvers::{PartialPivLu, Solve};
use faer::perm::{Perm, PermRef};
use faer::sparse::linalg::lu::simplicial::{self, SimplicialLu};
use faer::sparse::linalg::{LuError, colamd};
use faer::sparse::{SparseColMatRef, SymbolicSparseColMat};
use faer::traits::ComplexField;
use faer::{Conj, Mat, MatMut, Par};
use num_complex::Complex64;

pub use crate::fixed_pivot::FixedPivotLu;

/// A number a [`LinearSolver`] works with: `f64` or [`Complex64`].
pub trait Scalar:
    ComplexField
    + Copy
    + Default
    + fmt::Debug
    + Send
    + 'static
    + Add<Output = Self>
    + Sub<Output = Self>
    + Mul<Output = Self>
    + AddAssign
    + SubAssign
{
    /// The absolute value (the modulus of a complex number). NaN or infinite if any
    /// part is.
    fn magnitude(self) -> f64;

    /// Its size without a square root: `|re| + |im|`, between the absolute value and √2
    /// times it.
    fn size1(self) -> f64;

    /// One over it.
    fn inverse(self) -> Self;
}

impl Scalar for f64 {
    fn magnitude(self) -> f64 {
        self.abs()
    }

    fn size1(self) -> f64 {
        self.abs()
    }

    fn inverse(self) -> Self {
        self.recip()
    }
}

impl Scalar for Complex64 {
    fn magnitude(self) -> f64 {
        // `norm` is a hypot, which returns infinity for (inf, NaN).
        if self.re.is_nan() || self.im.is_nan() {
            f64::NAN
        } else {
            self.norm()
        }
    }

    fn size1(self) -> f64 {
        self.re.abs() + self.im.abs()
    }

    fn inverse(self) -> Self {
        self.inv()
    }
}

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
    /// The solver's own library failed, for example for lack of memory.
    #[error("the linear solver failed: {0}")]
    Internal(String),
}

/// Factors and solves `A·x = b` for a matrix whose sparsity pattern is fixed. `T` is
/// the kind of number: `f64` (the default) or [`Complex64`].
pub trait LinearSolver<T: Scalar = f64>: fmt::Debug + Send {
    /// Called once with the matrix size and the (row, col) of every entry; no entry
    /// may appear twice. Entry `k` of the `values` passed to
    /// [`factor`](LinearSolver::factor) belongs to `pattern[k]`.
    fn analyze(&mut self, size: usize, pattern: &[(usize, usize)]) -> Result<(), SolverError>;

    /// Factors the matrix with the given entry values.
    fn factor(&mut self, values: &[T]) -> Result<(), SolverError>;

    /// Solves with the last factorization, replacing `rhs` by the solution.
    fn solve(&mut self, rhs: &mut [T]) -> Result<(), SolverError>;

    /// How many times this solver handed a matrix to another one, because its own
    /// method did not suit it, or no longer suits the circuit. Zero for the solvers that never do.
    fn fallbacks(&self) -> u64 {
        0
    }
}

/// Dense LU with partial pivoting, backed by `faer`, for real (`DenseLu`) or complex
/// (`DenseLu<Complex64>`) matrices.
///
/// Fine for circuits up to a few hundred unknowns and the simplest solver to debug.
/// Its cost grows with the cube of the size, so large circuits need the sparse solver.
pub struct DenseLu<T: Scalar = f64> {
    size: usize,
    pattern: Vec<(usize, usize)>,
    matrix: Mat<T>,
    lu: Option<PartialPivLu<T>>,
}

impl<T: Scalar> fmt::Debug for DenseLu<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DenseLu")
            .field("size", &self.size)
            .field("entries", &self.pattern.len())
            .field("factored", &self.lu.is_some())
            .finish()
    }
}

impl<T: Scalar> Default for DenseLu<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: Scalar> DenseLu<T> {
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

impl<T: Scalar> LinearSolver<T> for DenseLu<T> {
    fn analyze(&mut self, size: usize, pattern: &[(usize, usize)]) -> Result<(), SolverError> {
        self.size = size;
        self.pattern = pattern.to_vec();
        self.matrix = Mat::zeros(size, size);
        self.lu = None;
        Ok(())
    }

    fn factor(&mut self, values: &[T]) -> Result<(), SolverError> {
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
            column_max[col] = column_max[col].max(value.magnitude());
        }
        let lu = PartialPivLu::new(self.matrix.as_ref());
        // Partial pivoting only exchanges rows, so column i of U belongs to unknown i.
        let u = lu.U();
        for (i, &max) in column_max.iter().enumerate() {
            if is_singular_pivot(u[(i, i)].magnitude(), max, self.size) {
                return Err(SolverError::Singular { unknown: i });
            }
        }
        self.lu = Some(lu);
        Ok(())
    }

    fn solve(&mut self, rhs: &mut [T]) -> Result<(), SolverError> {
        assert_eq!(rhs.len(), self.size, "right-hand side has the wrong length");
        if self.size == 0 {
            return Ok(());
        }
        let lu = self.lu.as_ref().ok_or(SolverError::NotFactored)?;
        lu.solve_in_place(ColMut::from_slice_mut(rhs));
        finite(rhs)
    }
}

/// Whether a pivot is too small to carry information: at most `size·ε` of the largest
/// entry of its column, or not a number. The equations are then linearly dependent and
/// the pivot is rounding noise. Comparing per column keeps the test independent of each
/// unknown's scale: in MNA, conductance columns can hold 1e10 while a branch-current
/// column holds ±1.
pub(crate) fn is_singular_pivot(pivot: f64, column_max: f64, size: usize) -> bool {
    !pivot.is_finite() || pivot <= column_max * size as f64 * f64::EPSILON
}

fn finite<T: Scalar>(x: &[T]) -> Result<(), SolverError> {
    if x.iter().all(|v| v.magnitude().is_finite()) {
        Ok(())
    } else {
        Err(SolverError::NonFinite)
    }
}

/// Sparse LU with partial pivoting, backed by `faer`'s simplicial LU, for real
/// (`SparseLu`) or complex (`SparseLu<Complex64>`) matrices.
///
/// [`analyze`](LinearSolver::analyze) does the work that depends only on the pattern,
/// once:
///
/// - it builds the column-compressed structure of the matrix;
/// - it maps every pattern entry to its place in that structure;
/// - it chooses a column order that keeps elimination from filling in the matrix
///   (COLAMD).
///
/// Each [`factor`](LinearSolver::factor) then refills the values and eliminates in that
/// column order, choosing every pivot row by partial pivoting. The buffers of the
/// factors are reused from one factorization to the next. The singular-matrix test is
/// [`DenseLu`]'s: column `j` of U belongs to the unknown the column order put `j`th.
pub struct SparseLu<T: Scalar = f64> {
    size: usize,
    /// Structure of the matrix, in compressed columns.
    structure: SymbolicSparseColMat<usize>,
    /// For pattern entry `k`, its place in `values`.
    position: Vec<usize>,
    /// For pattern entry `k`, its column.
    column: Vec<usize>,
    /// Values in the order of `structure`.
    values: Vec<T>,
    /// Largest magnitude in each column, for the singular test.
    column_max: Vec<f64>,
    /// The fill-reducing column order.
    col_perm: Perm<usize>,
    row_perm: Vec<usize>,
    row_perm_inv: Vec<usize>,
    lu: SimplicialLu<usize, T>,
    factor_scratch: MemBuffer,
    solve_scratch: MemBuffer,
    factored: bool,
}

impl<T: Scalar> fmt::Debug for SparseLu<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SparseLu")
            .field("size", &self.size)
            .field("entries", &self.position.len())
            .field("factored", &self.factored)
            .finish()
    }
}

impl<T: Scalar> Default for SparseLu<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: Scalar> SparseLu<T> {
    /// Creates a solver; [`LinearSolver::analyze`] must be called before use.
    pub fn new() -> Self {
        Self {
            size: 0,
            structure: SymbolicSparseColMat::new_checked(0, 0, vec![0], None, Vec::new()),
            position: Vec::new(),
            column: Vec::new(),
            values: Vec::new(),
            column_max: Vec::new(),
            col_perm: Perm::new_checked(Box::new([]), Box::new([]), 0),
            row_perm: Vec::new(),
            row_perm_inv: Vec::new(),
            lu: SimplicialLu::new(),
            factor_scratch: MemBuffer::new(faer::dyn_stack::StackReq::EMPTY),
            solve_scratch: MemBuffer::new(faer::dyn_stack::StackReq::EMPTY),
            factored: false,
        }
    }

    /// Entries of the L and U factors of the last factorization: what elimination
    /// filled in, against the matrix's own entries.
    pub fn factor_entries(&self) -> usize {
        if self.factored {
            self.lu.l_factor_unsorted().compute_nnz() + self.lu.u_factor_unsorted().compute_nnz()
        } else {
            0
        }
    }
}

impl<T: Scalar> LinearSolver<T> for SparseLu<T> {
    fn analyze(&mut self, size: usize, pattern: &[(usize, usize)]) -> Result<(), SolverError> {
        // Sort the entries by column, then row: the compressed-column order.
        let mut order: Vec<usize> = (0..pattern.len()).collect();
        order.sort_unstable_by_key(|&k| (pattern[k].1, pattern[k].0));
        let mut col_ptr = vec![0usize; size + 1];
        let mut row_idx = Vec::with_capacity(pattern.len());
        let mut position = vec![0usize; pattern.len()];
        for (place, &k) in order.iter().enumerate() {
            let (row, col) = pattern[k];
            assert!(
                row < size && col < size,
                "entry ({row}, {col}) is outside the matrix"
            );
            if place > 0 && pattern[order[place - 1]] == (row, col) {
                panic!("entry ({row}, {col}) appears twice in the pattern");
            }
            col_ptr[col + 1] += 1;
            row_idx.push(row);
            position[k] = place;
        }
        for col in 0..size {
            col_ptr[col + 1] += col_ptr[col];
        }
        let structure = SymbolicSparseColMat::new_checked(size, size, col_ptr, None, row_idx);

        let internal = |e: faer::sparse::FaerError| SolverError::Internal(format!("{e:?}"));
        let mut forward = vec![0usize; size];
        let mut inverse = vec![0usize; size];
        let mut scratch = MemBuffer::new(colamd::order_scratch::<usize>(size, size, pattern.len()));
        colamd::order(
            &mut forward,
            &mut inverse,
            structure.as_ref(),
            colamd::Control::default(),
            MemStack::new(&mut scratch),
        )
        .map_err(internal)?;

        self.size = size;
        self.structure = structure;
        self.position = position;
        self.column = pattern.iter().map(|&(_, col)| col).collect();
        self.values = vec![T::zero_impl(); pattern.len()];
        self.column_max = vec![0.0; size];
        self.col_perm =
            Perm::new_checked(forward.into_boxed_slice(), inverse.into_boxed_slice(), size);
        self.row_perm = vec![0; size];
        self.row_perm_inv = vec![0; size];
        self.lu = SimplicialLu::new();
        self.factor_scratch =
            MemBuffer::new(simplicial::factorize_simplicial_numeric_lu_scratch::<
                usize,
                T,
            >(size, size));
        self.solve_scratch = MemBuffer::new(simplicial::solve_in_place_scratch::<usize, T>(
            size,
            1,
            Par::Seq,
        ));
        self.factored = false;
        Ok(())
    }

    fn factor(&mut self, values: &[T]) -> Result<(), SolverError> {
        assert_eq!(
            values.len(),
            self.position.len(),
            "one value per pattern entry"
        );
        self.factored = false;
        if self.size == 0 {
            self.factored = true;
            return Ok(());
        }
        self.column_max.fill(0.0);
        for ((&value, &place), &col) in values.iter().zip(&self.position).zip(&self.column) {
            self.values[place] = value;
            self.column_max[col] = self.column_max[col].max(value.magnitude());
        }
        let matrix = SparseColMatRef::new(self.structure.as_ref(), &self.values);
        let col_perm = self.col_perm.as_ref();
        simplicial::factorize_simplicial_numeric_lu(
            &mut self.row_perm,
            &mut self.row_perm_inv,
            &mut self.lu,
            matrix,
            col_perm,
            MemStack::new(&mut self.factor_scratch),
        )
        .map_err(|e| match e {
            // No row was left to pivot on: the column's unknown is undetermined.
            LuError::SymbolicSingular { index } => SolverError::Singular {
                unknown: col_perm.arrays().0[index],
            },
            LuError::Generic(e) => SolverError::Internal(format!("{e:?}")),
        })?;
        // Column j of U holds the j-th column of the order; its pivot is its last entry.
        let u = self.lu.u_factor_unsorted();
        for (j, &unknown) in col_perm.arrays().0.iter().enumerate() {
            let pivot = u.val_of_col(j).last().map_or(0.0, |p| p.magnitude());
            if is_singular_pivot(pivot, self.column_max[unknown], self.size) {
                return Err(SolverError::Singular { unknown });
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
        if self.size == 0 {
            return Ok(());
        }
        let row_perm = PermRef::new_checked(&self.row_perm, &self.row_perm_inv, self.size);
        let size = self.size;
        self.lu.solve_in_place_with_conj(
            row_perm,
            self.col_perm.as_ref(),
            Conj::No,
            MatMut::from_column_major_slice_mut(rhs, size, 1),
            Par::Seq,
            MemStack::new(&mut self.solve_scratch),
        );
        finite(rhs)
    }
}

/// Which linear solver factors a circuit's equations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SolverKind {
    /// The engine's choice, the default: today [`FixedPivotLu`] for the equations of every
    /// analysis (see [`create_newton`](Self::create_newton) and
    /// [`create_ac`](Self::create_ac)), and [`SparseLu`] at every size for matrices with
    /// nothing in common but their pattern. On the
    /// grid matrices of `simf-bench` it factors as fast as [`DenseLu`] from 9 to 36
    /// unknowns and faster at every other size; on the test circuits it is
    /// faster at every size (see `docs/src/performance.md`). A solver added later can
    /// take over here where it is faster, without users changing anything.
    #[default]
    Auto,
    /// Always [`DenseLu`].
    Dense,
    /// Always [`SparseLu`].
    Sparse,
}

impl SolverKind {
    /// A new solver of this kind, for matrices with nothing in common but their pattern.
    pub fn create<T: Scalar>(self) -> Box<dyn LinearSolver<T>> {
        match self {
            SolverKind::Auto | SolverKind::Sparse => Box::new(SparseLu::<T>::new()),
            SolverKind::Dense => Box::new(DenseLu::<T>::new()),
        }
    }

    /// A new solver of this kind for the matrices of Newton's iterations, at one operating
    /// or time point after another.
    pub fn create_newton(self) -> Box<dyn LinearSolver<f64>> {
        match self {
            SolverKind::Auto => Box::new(FixedPivotLu::<f64>::for_newton()),
            SolverKind::Dense | SolverKind::Sparse => self.create(),
        }
    }

    /// A new solver of this kind for the matrices of an AC sweep, which change little
    /// from one frequency to the next.
    pub fn create_ac(self) -> Box<dyn LinearSolver<Complex64>> {
        match self {
            SolverKind::Auto => Box::new(FixedPivotLu::<Complex64>::new()),
            SolverKind::Dense | SolverKind::Sparse => self.create(),
        }
    }
}

impl std::str::FromStr for SolverKind {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_ascii_lowercase().as_str() {
            "auto" => Ok(Self::Auto),
            "dense" => Ok(Self::Dense),
            "sparse" => Ok(Self::Sparse),
            _ => Err(format!(
                "`{s}` is not a solver; use `auto`, `dense` or `sparse`"
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOTH: [SolverKind; 2] = [SolverKind::Dense, SolverKind::Sparse];

    fn solve_with<T: Scalar>(
        kind: SolverKind,
        size: usize,
        entries: &[((usize, usize), T)],
        rhs: &[T],
    ) -> Result<Vec<T>, SolverError> {
        let pattern: Vec<_> = entries.iter().map(|e| e.0).collect();
        let values: Vec<_> = entries.iter().map(|e| e.1).collect();
        let mut solver = kind.create::<T>();
        solver.analyze(size, &pattern)?;
        solver.factor(&values)?;
        let mut x = rhs.to_vec();
        solver.solve(&mut x)?;
        Ok(x)
    }

    #[test]
    fn solves_a_small_system() {
        // 2x + y = 5, x + 3y = 10  =>  x = 1, y = 3
        for kind in BOTH {
            let x = solve_with(
                kind,
                2,
                &[((0, 0), 2.0), ((0, 1), 1.0), ((1, 0), 1.0), ((1, 1), 3.0)],
                &[5.0, 10.0],
            )
            .unwrap();
            assert!(
                (x[0] - 1.0).abs() < 1e-12 && (x[1] - 3.0).abs() < 1e-12,
                "{kind:?}: {x:?}"
            );
        }
    }

    #[test]
    fn needs_pivoting() {
        // Zero on the first diagonal entry: only works with row exchanges.
        for kind in BOTH {
            let x = solve_with(kind, 2, &[((0, 1), 1.0), ((1, 0), 1.0)], &[4.0, 7.0]).unwrap();
            assert_eq!(x, vec![7.0, 4.0], "{kind:?}");
        }
    }

    #[test]
    fn reports_singular_matrices() {
        for kind in BOTH {
            let err = solve_with(
                kind,
                2,
                &[((0, 0), 1.0), ((0, 1), 1.0), ((1, 0), 2.0), ((1, 1), 2.0)],
                &[1.0, 2.0],
            )
            .unwrap_err();
            assert!(
                matches!(err, SolverError::Singular { .. }),
                "{kind:?}: {err:?}"
            );
        }
    }

    #[test]
    fn a_singular_matrix_names_the_unknown_left_undetermined() {
        // Unknown 1 appears in no equation (an empty column).
        for kind in BOTH {
            let err = solve_with(
                kind,
                3,
                &[((0, 0), 1.0), ((1, 0), 1.0), ((2, 2), 1.0), ((1, 2), 1.0)],
                &[1.0, 2.0, 3.0],
            )
            .unwrap_err();
            assert_eq!(err, SolverError::Singular { unknown: 1 }, "{kind:?}");
        }
    }

    #[test]
    fn badly_scaled_columns_are_not_singular() {
        // A 1 V source driving 1 F + 3 F in series at a 1e-10 s step: conductances of
        // 1e10 next to the source's ±1 entries. The last pivot is about 1e-10, which is
        // legitimate for the branch-current column.
        let (g1, g2) = (1e10, 3e10);
        for kind in BOTH {
            let x = solve_with(
                kind,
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
            assert!((x[1] - 0.25).abs() < 1e-12, "{kind:?}: {x:?}");
        }
    }

    #[test]
    fn solves_a_complex_system() {
        // (1 + j)·x + y = 2j, x - j·y = 0, solved by hand below.
        let j = Complex64::new(0.0, 1.0);
        let one = Complex64::new(1.0, 0.0);
        let pattern = [(0, 0), (0, 1), (1, 0), (1, 1)];
        for kind in BOTH {
            let mut solver = kind.create::<Complex64>();
            solver.analyze(2, &pattern).unwrap();
            solver.factor(&[one + j, one, one, -j]).unwrap();
            let mut x = [2.0 * j, Complex64::new(0.0, 0.0)];
            solver.solve(&mut x).unwrap();
            // From the second equation x = j·y; then ((1 + j)·j + 1)·y = j·y = 2j.
            assert!((x[1] - 2.0 * one).norm() < 1e-12, "{kind:?}: {x:?}");
            assert!((x[0] - 2.0 * j).norm() < 1e-12, "{kind:?}: {x:?}");

            // Rows that differ by a complex factor are singular.
            let err = solver.factor(&[one, j, j, -one]).unwrap_err();
            assert!(
                matches!(err, SolverError::Singular { .. }),
                "{kind:?}: {err:?}"
            );
        }
    }

    #[test]
    fn solve_before_factor_fails() {
        for kind in BOTH {
            let mut solver = kind.create::<f64>();
            solver.analyze(1, &[(0, 0)]).unwrap();
            assert_eq!(
                solver.solve(&mut [1.0]),
                Err(SolverError::NotFactored),
                "{kind:?}"
            );
            // A failed factorization leaves nothing to solve with either.
            assert!(solver.factor(&[0.0]).is_err());
            assert_eq!(
                solver.solve(&mut [1.0]),
                Err(SolverError::NotFactored),
                "{kind:?}"
            );
        }
    }

    #[test]
    fn empty_systems_solve_trivially() {
        for kind in BOTH {
            assert_eq!(solve_with::<f64>(kind, 0, &[], &[]), Ok(vec![]), "{kind:?}");
        }
    }

    /// A small deterministic generator for the random tests (xorshift64*).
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

    /// The node equations of a random circuit: conductances over many decades between
    /// random pairs of nodes, and from every node to ground.
    fn random_circuit(random: &mut Random, nodes: usize) -> Vec<((usize, usize), f64)> {
        let mut entries = std::collections::BTreeMap::new();
        let mut add = |r: usize, c: usize, v: f64| *entries.entry((r, c)).or_insert(0.0) += v;
        for node in 0..nodes {
            // Every node has a path to ground, so the system has a unique solution.
            add(node, node, 1e-3 * (1.0 + random.next()));
        }
        for _ in 0..3 * nodes {
            let (a, b) = (random.below(nodes), random.below(nodes));
            if a != b {
                // Conductances over many decades, as in real circuits.
                let g = 10f64.powf(-6.0 + 9.0 * random.next());
                add(a, a, g);
                add(b, b, g);
                add(a, b, -g);
                add(b, a, -g);
            }
        }
        entries.into_iter().collect()
    }

    #[test]
    fn dense_and_sparse_agree_on_random_circuits() {
        let mut random = Random(0x5EED_1234_ABCD_0001);
        for (nodes, sources) in [(5, 1), (20, 3), (60, 6), (150, 10)] {
            // Voltage sources, each with a branch equation and a zero on its diagonal.
            // They drive distinct nodes, else two of them would form a loop.
            let mut entries = random_circuit(&mut random, nodes);
            let mut driven: Vec<usize> = (0..nodes).collect();
            for k in 0..sources {
                let node = driven.swap_remove(random.below(driven.len()));
                entries.push(((node, nodes + k), 1.0));
                entries.push(((nodes + k, node), 1.0));
            }
            let size = nodes + sources;
            let rhs: Vec<f64> = (0..size).map(|_| random.next() - 0.5).collect();
            let dense = solve_with(SolverKind::Dense, size, &entries, &rhs).unwrap();
            let sparse = solve_with(SolverKind::Sparse, size, &entries, &rhs).unwrap();
            let scale = dense.iter().fold(0.0_f64, |m, v| m.max(v.abs()));
            for (i, (d, s)) in dense.iter().zip(&sparse).enumerate() {
                assert!(
                    (d - s).abs() <= 1e-10 * scale,
                    "{nodes} nodes, x[{i}]: {d} vs {s}"
                );
            }

            // The same system at a frequency: every conductance gets a capacitance.
            let complex: Vec<_> = entries
                .iter()
                .map(|&((r, c), g)| {
                    (
                        (r, c),
                        Complex64::new(
                            g,
                            if r < nodes && c < nodes {
                                1e-3 * g
                            } else {
                                0.0
                            },
                        ),
                    )
                })
                .collect();
            let rhs: Vec<_> = rhs.iter().map(|&v| Complex64::new(v, -v)).collect();
            let dense = solve_with(SolverKind::Dense, size, &complex, &rhs).unwrap();
            let sparse = solve_with(SolverKind::Sparse, size, &complex, &rhs).unwrap();
            let scale = dense.iter().fold(0.0_f64, |m, v| m.max(v.norm()));
            for (i, (d, s)) in dense.iter().zip(&sparse).enumerate() {
                assert!(
                    (d - s).norm() <= 1e-10 * scale,
                    "{nodes} nodes, complex x[{i}]: {d} vs {s}"
                );
            }
        }
    }

    #[test]
    fn the_sparse_solver_refactors_with_new_values() {
        // The same pattern, values that need different row exchanges each time.
        let pattern = [(0, 0), (0, 1), (1, 0), (1, 1)];
        let mut solver = SparseLu::<f64>::new();
        solver.analyze(2, &pattern).unwrap();
        for (values, rhs, expected) in [
            ([2.0, 1.0, 1.0, 3.0], [5.0, 10.0], [1.0, 3.0]),
            ([0.0, 1.0, 1.0, 0.0], [4.0, 7.0], [7.0, 4.0]),
            ([1e-20, 1.0, 1.0, 1.0], [1.0, 2.0], [1.0, 1.0]),
        ] {
            solver.factor(&values).unwrap();
            let mut x = rhs;
            solver.solve(&mut x).unwrap();
            assert!(
                (x[0] - expected[0]).abs() < 1e-12 && (x[1] - expected[1]).abs() < 1e-12,
                "{x:?}"
            );
            assert!(solver.factor_entries() >= 3);
        }
    }

    #[test]
    #[should_panic(expected = "appears twice")]
    fn the_sparse_solver_rejects_a_repeated_entry() {
        let mut solver = SparseLu::<f64>::new();
        let _ = solver.analyze(2, &[(0, 0), (1, 1), (0, 0)]);
    }

    #[test]
    fn auto_chooses_fixed_pivots_for_every_analysis() {
        let name = |kind: SolverKind| format!("{:?}", kind.create::<f64>());
        assert!(name(SolverKind::Auto).starts_with("SparseLu"));
        assert!(name(SolverKind::Dense).starts_with("DenseLu"));
        assert!(name(SolverKind::Sparse).starts_with("SparseLu"));
        let ac = |kind: SolverKind| format!("{:?}", kind.create_ac());
        assert!(ac(SolverKind::Auto).starts_with("FixedPivotLu"));
        let newton = |kind: SolverKind| format!("{:?}", kind.create_newton());
        assert!(newton(SolverKind::Auto).starts_with("FixedPivotLu"));
        assert!(newton(SolverKind::Sparse).starts_with("SparseLu"));
        assert!(newton(SolverKind::Dense).starts_with("DenseLu"));
        assert!(ac(SolverKind::Dense).starts_with("DenseLu"));
        assert!(ac(SolverKind::Sparse).starts_with("SparseLu"));
        assert_eq!("Sparse".parse(), Ok(SolverKind::Sparse));
        assert!(
            "klu"
                .parse::<SolverKind>()
                .unwrap_err()
                .contains("`auto`, `dense` or `sparse`")
        );
    }
}
