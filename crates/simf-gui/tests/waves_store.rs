//! The decimation the viewer draws from: every pixel column's values must equal a
//! brute-force scan of the raw points, and thinning must keep the shape of the line
//! where it can and every point inside the band drawn where it cannot.

use simf_gui::waves::{Extremes, THIN_TOLERANCE, Table};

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

#[test]
fn many_points_at_once_equal_points_one_by_one() {
    let mut random = Random(7);
    let x: Vec<f64> = (0..3000).map(|k| f64::from(k / 2)).collect();
    let a: Vec<f64> = x.iter().map(|_| random.unit()).collect();
    let b: Vec<f64> = x.iter().map(|x| (x / 50.0).sin()).collect();
    let empty = || Table::empty(2).with_budget(Some(256));
    let mut one_by_one = empty();
    for ((&x, &a), &b) in x.iter().zip(&a).zip(&b) {
        one_by_one.push(x, &[a, b]).unwrap();
    }
    let mut at_once = empty();
    let mut from = 0;
    while from < x.len() {
        let to = (from + random.below(700)).min(x.len());
        at_once
            .extend(&x[from..to], &[&a[from..to], &b[from..to]])
            .unwrap();
        from = to;
    }
    assert_eq!(at_once, one_by_one);
    // Refused whole: nothing is added.
    assert!(
        at_once
            .extend(&[2e3, 1e3], &[&[0.0; 2], &[0.0; 2]])
            .is_err()
    );
    assert!(at_once.extend(&[2e3, 3e3], &[&[0.0; 2], &[0.0]]).is_err());
    assert_eq!(at_once, one_by_one);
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
    // Every original point lies within what a column as narrow as the point draws, or
    // the tolerance beside it: a merged block shows its lowest and highest value over
    // its whole width.
    for (s, sign) in [(0, 1.0), (1, -1.0)] {
        let y = table.y(s);
        let values = || original.iter().map(|p| p.1);
        let range =
            values().fold(f64::NEG_INFINITY, f64::max) - values().fold(f64::INFINITY, f64::min);
        let tolerance = THIN_TOLERANCE * range * 1.001;
        for &(t, v) in &original {
            let v = v * sign;
            let e = table.extremes(s, t, t).unwrap();
            assert!(
                e.min - tolerance <= v && v <= e.max + tolerance,
                "point ({t}, {v}) of signal {s} is outside the band {e:?}"
            );
        }
        // The highest and lowest points of all survive.
        let highest = original
            .iter()
            .map(|p| p.1 * sign)
            .fold(f64::NEG_INFINITY, f64::max);
        let lowest = original
            .iter()
            .map(|p| p.1 * sign)
            .fold(f64::INFINITY, f64::min);
        let kept_highest = y.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let kept_lowest = y.iter().copied().fold(f64::INFINITY, f64::min);
        assert!((kept_highest - highest).abs() <= tolerance);
        assert!((kept_lowest - lowest).abs() <= tolerance);
    }
    // The newest points were never thinned: exactly the last ones pushed.
    let n = x.len();
    let newest = budget / 4;
    for k in 0..newest {
        let (t, v) = original[total - newest + k];
        assert_eq!((x[n - newest + k], table.y(0)[n - newest + k]), (t, v));
    }
    // The pyramid follows thinning: columns still hold a scan of what is kept, and
    // equal it where nothing was merged.
    let mut plain = 0;
    let (lo, hi) = table.x_range().unwrap();
    for c in 0..500 {
        let ca = lo + (hi - lo) * c as f64 / 500.0;
        let cb = lo + (hi - lo) * (c + 1) as f64 / 500.0;
        let (have, scan) = (
            table.extremes(0, ca, cb).unwrap(),
            brute(x, table.y(0), ca, cb).unwrap(),
        );
        assert!(have.min <= scan.min && scan.max <= have.max);
        if !table.has_merged(ca, cb) {
            assert_eq!(have, scan);
            plain += 1;
        }
    }
    let (a, b) = (x[n - newest], x[n - 1]);
    assert_eq!(table.extremes(0, a, b), brute(x, table.y(0), a, b));
    assert!(plain < 500);
}

/// A chip's PWM at 490 Hz as a run gives it: a point every 112 µs, and after each edge
/// (4 ns wide) points at doubling distances.
fn pwm(periods: std::ops::Range<usize>) -> Vec<(f64, f64)> {
    let mut points = Vec::new();
    for half in periods.start * 2..periods.end * 2 {
        let (t0, high) = (half as f64 * 1.02e-3, half % 2 == 0);
        let v = if high { 4.66 } else { 0.0 };
        let mut dt = 4e-9;
        points.push((t0, 4.66 - v));
        while dt < 1.02e-3 {
            points.push((t0 + dt, v));
            dt += dt.min(112e-6);
        }
        points.push((t0 + 1.02e-3 - 1e-9, v));
    }
    points
}

#[test]
fn a_square_wave_stays_square_long_after_the_table_first_fills() {
    // As the Arduino pot example's V(d9): a stretch shown at 2 s turned into triangles
    // once the table had been thinned twice.
    let budget = 1 << 14;
    let mut table = Table::empty(2).with_budget(Some(budget));
    let points = pwm(0..1200);
    assert!(points.len() > 3 * budget, "{}", points.len());
    for &(t, v) in &points {
        table.push(t, &[v, 5.0]).unwrap();
    }
    assert!(table.len() <= budget);
    let mut worst: f64 = 0.0;
    for &(t, v) in &points {
        worst = worst.max((table.value_leaving(0, t).unwrap() - v).abs());
    }
    assert!(worst <= 4.66 * THIN_TOLERANCE, "{worst} V off");
}

#[test]
fn a_slow_curve_stays_within_the_tolerance_of_every_point_left_out() {
    // Between two points a sine of 5000 points a period is a straight line: the error
    // of leaving out one after the other must not add up.
    let budget = 1 << 12;
    let mut table = Table::empty(1).with_budget(Some(budget));
    let wave = |k: usize| (k as f64 * std::f64::consts::TAU / 5000.0).sin();
    for k in 0..50_000 {
        table.push(k as f64, &[wave(k)]).unwrap();
    }
    assert!(table.len() <= budget && !table.has_merged(0.0, 5e4));
    for k in 0..50_000 {
        let off = (table.value_entering(0, k as f64).unwrap() - wave(k)).abs();
        assert!(off <= 2.0 * THIN_TOLERANCE * 1.001, "{off} at {k}");
    }
}

#[test]
fn a_view_that_moves_back_leaves_no_larger_error_behind() {
    // The points at the ends of the spared stretch have lines hanging from them.
    let budget = 1 << 12;
    let mut table = Table::empty(1).with_budget(Some(budget));
    let wave = |k: usize| (k as f64 * std::f64::consts::TAU / 5000.0).sin();
    let (mut last, mut at) = (0, 1200.0);
    for k in 0..30_000 {
        table.protect(Some((at, at + 100.0)));
        table.push(k as f64, &[wave(k)]).unwrap();
        if table.len() < last {
            at -= 12.0;
        }
        last = table.len();
    }
    assert!(!table.has_merged(0.0, 3e4));
    for k in 0..30_000 {
        let off = (table.value_entering(0, k as f64).unwrap() - wave(k)).abs();
        assert!(off <= 2.0 * THIN_TOLERANCE * 1.001, "{off} at {k}");
    }
}

#[test]
fn small_ripple_on_a_large_value_keeps_its_shape() {
    let budget = 1 << 12;
    let mut table = Table::empty(1).with_budget(Some(budget));
    let wave = |k: usize| 5.0 + 4e-6 * (k as f64 * std::f64::consts::TAU / 5000.0).sin();
    for k in 0..30_000 {
        table.push(k as f64, &[wave(k)]).unwrap();
    }
    assert!(!table.has_merged(0.0, 3e4));
    for k in 0..30_000 {
        let off = (table.value_entering(0, k as f64).unwrap() - wave(k)).abs();
        assert!(off <= 8e-6 * THIN_TOLERANCE * 1.3, "{off} at {k}");
    }
}

#[test]
fn values_that_are_not_numbers_are_never_left_out() {
    let budget = 256;
    let mut table = Table::empty(1).with_budget(Some(budget));
    for k in 0..=budget {
        let v = match k {
            50 => f64::NAN,
            90 => f64::INFINITY,
            _ => 1.0,
        };
        table.push(k as f64, &[v]).unwrap();
    }
    assert!(table.len() < budget && !table.has_merged(0.0, 1e3));
    let at = |t: f64| {
        table
            .x()
            .iter()
            .position(|&x| x == t)
            .map(|k| table.y(0)[k])
    };
    assert!(at(50.0).unwrap().is_nan());
    assert_eq!(at(90.0), Some(f64::INFINITY));
}

#[test]
fn the_protected_stretch_keeps_every_point() {
    let budget = 1 << 12;
    let mut table = Table::empty(1).with_budget(Some(budget));
    let mut r = Random(5);
    let points: Vec<(f64, f64)> = (0..100_000).map(|k| (k as f64, r.unit())).collect();
    // Noise: everything that is not protected has to be merged.
    table.protect(Some((1000.0, 1500.0)));
    for &(t, v) in &points {
        table.push(t, &[v]).unwrap();
        assert!(table.len() <= budget);
    }
    let inside = table.indices(1000.0, 1500.0);
    let kept: Vec<(f64, f64)> = inside.map(|k| (table.x()[k], table.y(0)[k])).collect();
    assert_eq!(kept, points[1000..=1500]);
    assert!(!table.has_merged(1000.0, 1500.0));
    assert!(table.has_merged(0.0, 900.0) && table.has_merged(1600.0, 2000.0));
    // More than a quarter of the budget cannot be spared.
    table.protect(Some((0.0, 1e9)));
    for k in 100_000..120_000 {
        table.push(k as f64, &[r.unit()]).unwrap();
        assert!(table.len() <= budget);
    }
    assert!(table.has_merged(1000.0, 1500.0));
}

#[test]
fn a_table_far_over_its_budget_keeps_its_newest_points() {
    // Noise: no point can be left out, so all that goes is merged.
    let mut random = Random(11);
    let x: Vec<f64> = (0..10_000).map(f64::from).collect();
    let y: Vec<f64> = x.iter().map(|_| random.unit()).collect();
    for budget in [1024, 2048, 4096] {
        let table = Table::new(x.clone(), vec![y.clone()])
            .unwrap()
            .with_budget(Some(budget));
        assert!(table.len() <= budget, "{} of {budget}", table.len());
        assert!(table.has_merged(0.0, 1000.0));
        let half = budget / 2;
        assert_eq!(table.x()[table.len() - half..], x[x.len() - half..]);
        assert_eq!(table.y(0)[table.len() - half..], y[y.len() - half..]);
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
