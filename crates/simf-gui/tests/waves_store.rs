//! The decimation the viewer draws from: every pixel column's values must equal a
//! brute-force scan of the raw points, and thinning must keep every point inside the
//! band between the two kept points around it.

use simf_gui::waves::{Extremes, Table};

/// A small seeded generator (SplitMix64), so the tests need no extra crate and fail the
/// same way every time.
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// A number in [0, 1).
    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

/// The straight line between two points, written out again here (not the crate's).
fn line(x0: f64, y0: f64, x1: f64, y1: f64, t: f64) -> f64 {
    if y0 == y1 {
        y0
    } else {
        y0 + (y1 - y0) * ((t - x0) / (x1 - x0))
    }
}

/// What the column `[a, b]` should hold, by scanning every point.
fn brute(x: &[f64], y: &[f64], a: f64, b: f64) -> Option<Extremes> {
    let (lo, hi) = (*x.first()?, *x.last()?);
    if a > b || b < lo || a > hi {
        return None;
    }
    let (a, b) = (a.max(lo), b.min(hi));
    // Entering at a: the first point at a, else the line through a.
    let first = match x.iter().position(|&v| v >= a) {
        Some(k) if x[k] == a => y[k],
        Some(k) => line(x[k - 1], y[k - 1], x[k], y[k], a),
        None => unreachable!(),
    };
    let last = match x.iter().rposition(|&v| v <= b) {
        Some(k) if x[k] == b => y[k],
        Some(k) => line(x[k], y[k], x[k + 1], y[k + 1], b),
        None => unreachable!(),
    };
    let mut min = first.min(last);
    let mut max = first.max(last);
    for (&xv, &yv) in x.iter().zip(y) {
        if a <= xv && xv <= b {
            min = min.min(yv);
            max = max.max(yv);
        }
    }
    Some(Extremes {
        first,
        last,
        min,
        max,
    })
}

/// Uneven x values (with some repeated: jumps), and values with one-point spikes, flat
/// stretches and noise.
fn random_points(r: &mut Random, n: usize) -> (Vec<f64>, Vec<f64>) {
    let mut x = Vec::with_capacity(n);
    let mut t = r.unit() * 10.0 - 5.0;
    for _ in 0..n {
        x.push(t);
        match r.below(10) {
            0 => {}                     // a jump: the same x again
            1 => t += r.unit() * 1e-6,  // a tiny step
            2 => t += r.unit() * 100.0, // a long one
            _ => t += r.unit(),
        }
    }
    let mut y = Vec::with_capacity(n);
    let mut v = 0.0;
    for _ in 0..n {
        match r.below(20) {
            0 => y.push(r.unit() * 1e3 - 500.0), // a spike, one point wide
            1..=4 => y.push(v),                  // flat
            _ => {
                v += r.unit() - 0.5;
                y.push(v);
            }
        }
    }
    (x, y)
}

#[test]
fn every_column_equals_a_scan_of_the_points() {
    let mut r = Random(0x5EED_8E01);
    let sizes = [1, 2, 3, 15, 16, 17, 31, 32, 33, 100, 1000, 4097, 20_000];
    for &n in &sizes {
        let (x, y) = random_points(&mut r, n);
        let table = Table::new(x.clone(), vec![y.clone()]).unwrap();
        let (lo, hi) = (x[0], x[n - 1]);
        let span = (hi - lo).max(1e-3);
        for _ in 0..40 {
            // A view somewhere around the data (also partly or wholly outside it),
            // split into columns as a plot would.
            let a = lo - 0.2 * span + r.unit() * 1.2 * span;
            let width = span * 10f64.powf(-6.0 * r.unit());
            let columns = 1 + r.below(300);
            for c in 0..columns {
                let ca = a + width * c as f64 / columns as f64;
                let cb = a + width * (c + 1) as f64 / columns as f64;
                assert_eq!(
                    table.extremes(0, ca, cb),
                    brute(&x, &y, ca, cb),
                    "n = {n}, column [{ca}, {cb}]"
                );
            }
        }
        // Columns that start or end exactly on points, and the whole line.
        for _ in 0..200 {
            let i = r.below(n);
            let j = i + r.below(n - i);
            assert_eq!(table.extremes(0, x[i], x[j]), brute(&x, &y, x[i], x[j]));
        }
        assert_eq!(table.extremes(0, lo, hi), brute(&x, &y, lo, hi));
    }
}

#[test]
fn a_million_points_still_scan_exactly() {
    let mut r = Random(77);
    let (x, y) = random_points(&mut r, 1_000_000);
    let table = Table::new(x.clone(), vec![y.clone(), y.iter().map(|v| -v).collect()]).unwrap();
    let (lo, hi) = (x[0], *x.last().unwrap());
    // 2000 columns over everything: each covers ~500 points, mostly from the pyramid.
    // Every 20th is checked (the scan is slow in a debug build).
    let columns = 2000;
    for c in (0..columns).step_by(20) {
        let ca = lo + (hi - lo) * c as f64 / columns as f64;
        let cb = lo + (hi - lo) * (c + 1) as f64 / columns as f64;
        let want = brute(&x, &y, ca, cb).unwrap();
        assert_eq!(table.extremes(0, ca, cb), Some(want), "column {c}");
        let negated = table.extremes(1, ca, cb).unwrap();
        assert_eq!((negated.min, negated.max), (-want.max, -want.min));
    }
}

#[test]
fn pushed_points_give_the_same_columns_as_a_built_table() {
    let mut r = Random(4242);
    let (x, y) = random_points(&mut r, 5000);
    let built = Table::new(x.clone(), vec![y.clone()]).unwrap();
    let mut pushed = Table::empty(1);
    for (&t, &v) in x.iter().zip(&y) {
        pushed.push(t, &[v]).unwrap();
    }
    assert_eq!(built, pushed);
}

#[test]
fn thinning_bounds_memory_and_keeps_every_point_inside_the_band() {
    let budget = 1 << 12;
    let mut table = Table::empty(2).with_budget(Some(budget));
    let mut r = Random(99);
    // Noise with one-point spikes; the second signal is the first upside down.
    let total = 400_000;
    let mut original = Vec::with_capacity(total);
    let mut most = 0;
    let mut v = 0.0;
    for i in 0..total {
        let t = i as f64 * 1e-3;
        let y = if r.below(997) == 0 {
            r.unit() * 200.0 - 100.0
        } else {
            v += r.unit() - 0.5;
            v
        };
        original.push((t, y));
        table.push(t, &[y, -y]).unwrap();
        most = most.max(table.len());
    }
    assert!(most <= budget, "held {most} points, budget {budget}");
    let x = table.x();
    // Every original point lies within the band the kept line spans between the two
    // kept points around its time: a thinned block keeps its lowest and highest value
    // at its ends, so a column covering the block shows every point it had.
    for (s, sign) in [(0, 1.0), (1, -1.0)] {
        let y = table.y(s);
        let inside = |k: usize, t: f64, v: f64| {
            k + 1 < x.len()
                && x[k] <= t
                && t <= x[k + 1]
                && y[k].min(y[k + 1]) <= v
                && v <= y[k].max(y[k + 1])
        };
        for &(t, v) in &original {
            let v = v * sign;
            let k = x.partition_point(|&xv| xv <= t) - 1;
            let kept = x[k] == t && y[k] == v;
            assert!(
                kept || inside(k, t, v) || (k > 0 && inside(k - 1, t, v)),
                "point ({t}, {v}) of signal {s} is outside the kept line's band"
            );
        }
        // So the highest and lowest points of all survive exactly.
        let highest = original
            .iter()
            .map(|p| p.1 * sign)
            .fold(f64::NEG_INFINITY, f64::max);
        let lowest = original
            .iter()
            .map(|p| p.1 * sign)
            .fold(f64::INFINITY, f64::min);
        assert_eq!(y.iter().copied().fold(f64::NEG_INFINITY, f64::max), highest);
        assert_eq!(y.iter().copied().fold(f64::INFINITY, f64::min), lowest);
    }
    // The newest points were never thinned: exactly the last ones pushed.
    let n = x.len();
    let newest = budget / 4;
    for k in 0..newest {
        let (t, v) = original[total - newest + k];
        assert_eq!((x[n - newest + k], table.y(0)[n - newest + k]), (t, v));
    }
    // The pyramid follows thinning: columns still match a scan of what is kept.
    let (lo, hi) = table.x_range().unwrap();
    for c in 0..500 {
        let ca = lo + (hi - lo) * c as f64 / 500.0;
        let cb = lo + (hi - lo) * (c + 1) as f64 / 500.0;
        assert_eq!(table.extremes(0, ca, cb), brute(x, table.y(0), ca, cb));
    }
}

#[test]
fn columns_from_shared_edges_equal_extremes() {
    let mut r = Random(2026);
    for &n in &[0, 1, 2, 17, 1000, 50_000] {
        let (x, y) = if n == 0 {
            (Vec::new(), Vec::new())
        } else {
            random_points(&mut r, n)
        };
        let table = Table::new(
            x.clone(),
            vec![y.clone(), y.iter().map(|v| v * 3.0).collect()],
        )
        .unwrap();
        let (lo, hi) = table.x_range().unwrap_or((0.0, 1.0));
        let span = (hi - lo).max(1e-3);
        for _ in 0..30 {
            let a = lo - 0.2 * span + r.unit() * 1.2 * span;
            let width = span * 10f64.powf(-5.0 * r.unit());
            let columns = 1 + r.below(400);
            let mut cuts: Vec<f64> = (0..=columns)
                .map(|c| a + width * c as f64 / columns as f64)
                .collect();
            // Now and then an edge exactly on a point.
            if n > 0 && r.below(2) == 0 {
                let k = r.below(n);
                let c = r.below(columns + 1);
                cuts[c] = x[k];
                cuts.sort_by(f64::total_cmp);
            }
            let edges = table.edges(&cuts);
            assert_eq!(edges.columns(), columns);
            for c in 0..columns {
                for s in 0..2 {
                    assert_eq!(
                        table.column(s, &edges, c),
                        table.extremes(s, cuts[c], cuts[c + 1]),
                        "n = {n}, column {c}"
                    );
                }
            }
        }
        // Edges out of order still give the right columns.
        let cuts = [hi, lo, hi];
        let edges = table.edges(&cuts);
        assert_eq!(table.column(0, &edges, 1), table.extremes(0, lo, hi));
    }
}
