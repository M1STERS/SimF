//! Linear solver benchmarks: factoring and solving the nodal matrix of an `n`×`n`
//! grid, `n²` unknowns, each coupled to its four neighbours, with the dense and the
//! sparse solver. They chose `SolverKind::Auto`: the dense solver is faster at no
//! size, so the sparse one is used at every size.

use std::hint::black_box;

use criterion::{BatchSize, BenchmarkId, Criterion, criterion_group, criterion_main};
use simf_core::solver::SolverKind;

/// The pattern and values of the nodal matrix of an `n`×`n` grid of 1 S conductances,
/// with every node on the edge also tied to ground through 1 S, and a right-hand side.
fn grid_matrix(n: usize) -> (Vec<(usize, usize)>, Vec<f64>, Vec<f64>) {
    let index = |i: usize, j: usize| i * n + j;
    let mut pattern = Vec::new();
    let mut values = Vec::new();
    for i in 0..n {
        for j in 0..n {
            let mut neighbours = Vec::new();
            if i > 0 {
                neighbours.push(index(i - 1, j));
            }
            if i + 1 < n {
                neighbours.push(index(i + 1, j));
            }
            if j > 0 {
                neighbours.push(index(i, j - 1));
            }
            if j + 1 < n {
                neighbours.push(index(i, j + 1));
            }
            let edge = usize::from(neighbours.len() < 4);
            pattern.push((index(i, j), index(i, j)));
            values.push((neighbours.len() + edge) as f64);
            for k in neighbours {
                pattern.push((index(i, j), k));
                values.push(-1.0);
            }
        }
    }
    let rhs = (0..n * n).map(|k| (k % 7) as f64 - 3.0).collect();
    (pattern, values, rhs)
}

/// Grid sides: the dense solver up to 2,025 unknowns, the sparse one up to 40,000.
const DENSE_SIDES: [usize; 9] = [2, 3, 4, 6, 8, 10, 20, 30, 45];
const SPARSE_SIDES: [usize; 11] = [2, 3, 4, 6, 8, 10, 20, 30, 45, 100, 200];

fn solvers(c: &mut Criterion) {
    let kinds = [
        ("dense", SolverKind::Dense, &DENSE_SIDES[..]),
        ("sparse", SolverKind::Sparse, &SPARSE_SIDES[..]),
    ];
    let mut factor = c.benchmark_group("factor");
    factor.sample_size(10);
    for (name, kind, sides) in kinds {
        for &n in sides {
            let (pattern, values, _) = grid_matrix(n);
            let mut lu = kind.create::<f64>();
            lu.analyze(n * n, &pattern).unwrap();
            factor.bench_with_input(BenchmarkId::new(name, n * n), &values, |b, values| {
                b.iter(|| lu.factor(black_box(values)).unwrap());
            });
        }
    }
    factor.finish();

    let mut solve = c.benchmark_group("solve");
    solve.sample_size(10);
    for (name, kind, sides) in kinds {
        for &n in sides {
            let (pattern, values, rhs) = grid_matrix(n);
            let mut lu = kind.create::<f64>();
            lu.analyze(n * n, &pattern).unwrap();
            lu.factor(&values).unwrap();
            solve.bench_with_input(BenchmarkId::new(name, n * n), &rhs, |b, rhs| {
                b.iter_batched_ref(
                    || rhs.clone(),
                    |x| lu.solve(x).unwrap(),
                    BatchSize::SmallInput,
                );
            });
        }
    }
    solve.finish();
}

criterion_group!(benches, solvers);
criterion_main!(benches);
