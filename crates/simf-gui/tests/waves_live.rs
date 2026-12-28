//! A live run's points pushed into the viewer: the same table as all at once, a view
//! that follows the newest points, a bounded memory, and the newest values in the
//! legend.

use eframe::egui::Vec2;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use simf_core::{AnalysisKind, Dataset, Signal, SignalKind};
use simf_gui::waves::load::LIVE_POINTS;
use simf_gui::waves::{LIVE_BUDGET, Table, Viewer, Waves};

/// `V(a) = sin(1000 t)` and `I(b) = t` at the times `t`.
fn points(t: impl Iterator<Item = f64>) -> Dataset {
    let mut time = Signal::new("time", SignalKind::Time);
    time.values = t.collect();
    let mut a = Signal::new("V(a)", SignalKind::Voltage);
    a.values = time.values.iter().map(|t| (1000.0 * t).sin()).collect();
    let mut b = Signal::new("I(b)", SignalKind::Current);
    b.values = time.values.clone();
    Dataset {
        analysis: AnalysisKind::Transient,
        axis: Some(time),
        signals: vec![a, b],
        events: Vec::new(),
    }
}

fn times(from: usize, to: usize) -> impl Iterator<Item = f64> {
    (from..to).map(|k| k as f64 * 1e-5)
}

#[test]
fn points_pushed_in_pieces_equal_points_read_at_once() {
    let whole = Waves::from_dataset(&points(times(0, 1000)), "x");
    let mut live = Waves::live(&points(times(0, 1)), "x");
    for k in (1..1000).step_by(37) {
        live.push(&points(times(k, (k + 37).min(1000)))).unwrap();
    }
    for s in 0..2 {
        let (a, in_a) = whole.plots[0].runs[0].table_of(s);
        let (b, in_b) = live.plots[0].runs[0].table_of(s);
        assert_eq!(a.x(), b.x());
        assert_eq!(a.y(in_a), b.y(in_b));
    }
    // Signals are matched by name, in any order.
    let mut swapped = points(times(1000, 1001));
    swapped.signals.reverse();
    live.push(&swapped).unwrap();
    let (table, column) = live.plots[0].runs[0].table_of(1);
    assert_eq!(table.y(column).last(), Some(&1000e-5));
    // Points without a signal, or going back in time, are refused.
    let mut missing = points(times(1001, 1002));
    missing.signals.pop();
    assert!(live.push(&missing).unwrap_err().contains("I(b)"));
    assert!(live.push(&points(times(5, 6))).is_err());
}

/// Numbers that look random, the same every time (a linear congruential generator).
struct Dice(u64);

impl Dice {
    fn below(&mut self, n: u64) -> u64 {
        self.0 = (self.0.wrapping_mul(6364136223846793005)).wrapping_add(1442695040888963407);
        (self.0 >> 33) % n
    }
}

/// `n` points of signals that rest for longer and shorter stretches (the first never
/// moves), at uneven times.
fn resting(n: usize, seed: u64) -> Dataset {
    let mut dice = Dice(seed);
    let mut data = points(std::iter::empty());
    let mut t = 0.0;
    let mut now = [0.0; 5];
    let mut values = vec![Vec::new(); now.len()];
    for _ in 0..n {
        t += 1e-6 * (1 + dice.below(50)) as f64;
        data.axis.as_mut().unwrap().values.push(t);
        for (s, (level, values)) in now.iter_mut().zip(&mut values).enumerate() {
            // A value in 1, 5, 25 or 125.
            if s > 0 && dice.below(5u64.pow(s as u32 - 1)) == 0 {
                *level = [0.0, -0.0, 5.0, 3.3, 1.0 / 3.0][dice.below(5) as usize];
            }
            values.push(*level);
        }
    }
    let signal = |(s, values)| Signal {
        values,
        ..Signal::new(format!("V({s})"), SignalKind::Voltage)
    };
    data.signals = values.into_iter().enumerate().map(signal).collect();
    data
}

/// Points `from..to` of `data`.
fn part(data: &Dataset, from: usize, to: usize) -> Dataset {
    let mut part = data.clone();
    for signal in part.axis.iter_mut().chain(&mut part.signals) {
        signal.values = signal.values[from..to].to_vec();
    }
    part
}

/// A live run keeps of a stretch at one value only the ends, and nothing it shows is
/// different from what every point would show.
#[test]
fn a_signal_reads_the_same_at_every_recorded_time() {
    const POINTS: usize = 1500;
    for seed in 0..20 {
        let data = resting(POINTS, seed);
        let whole = Waves::from_dataset(&data, "x");
        let mut dice = Dice(seed + 100);
        let mut live = Waves::live(&part(&data, 0, 1), "x");
        let mut from = 1;
        while from < POINTS {
            let to = (from + 1 + dice.below(60) as usize).min(POINTS);
            live.push(&part(&data, from, to)).unwrap();
            from = to;
            // Every table ends where the run does, at every moment.
            let end = data.axis.as_ref().unwrap().values[to - 1];
            for table in live.plots[0].runs[0].tables() {
                assert_eq!(table.x().last(), Some(&end));
            }
        }
        let times = &data.axis.as_ref().unwrap().values;
        for (s, signal) in data.signals.iter().enumerate() {
            let (table, column) = live.plots[0].runs[0].table_of(s);
            for (&t, &value) in times.iter().zip(&signal.values) {
                let read = table.value_entering(column, t).unwrap();
                assert_eq!(
                    read.to_bits(),
                    value.to_bits(),
                    "V({s}) at {t}, seed {seed}"
                );
            }
            // Anywhere else too: over any stretch, the same line.
            let (all, in_all) = whole.plots[0].runs[0].table_of(s);
            let end = times[POINTS - 1];
            for _ in 0..200 {
                let at = |dice: &mut Dice| dice.below(1 << 30) as f64 / f64::from(1 << 30) * end;
                let (a, b) = (at(&mut dice), at(&mut dice));
                let (a, b) = (a.min(b), a.max(b));
                assert_eq!(
                    table.extremes(column, a, b),
                    all.extremes(in_all, a, b),
                    "V({s}) over {a}..{b}, seed {seed}"
                );
            }
        }
        // The one that never moves is two points; the last one moves some 10 times.
        let lengths: Vec<usize> = (live.plots[0].runs[0].tables().iter().map(Table::len)).collect();
        assert_eq!(lengths[0], 2);
        assert!(lengths[4] < 100 && lengths[1] > 1000, "{lengths:?}");
    }
}

#[test]
fn a_live_run_keeps_a_bounded_number_of_points() {
    let mut live = Waves::live(&points(times(0, 1)), "x");
    for k in 0..(LIVE_BUDGET / 4096 + 2) {
        let from = 1 + k * 4096;
        live.push(&points(times(from, from + 4096))).unwrap();
    }
    let last = 1 + (LIVE_BUDGET / 4096 + 2) * 4096 - 1;
    for table in live.plots[0].runs[0].tables() {
        assert!(table.len() <= LIVE_BUDGET, "{}", table.len());
        // The newest points are all there.
        assert_eq!(table.x().last(), Some(&(last as f64 * 1e-5)));
    }
}

/// Many signals that move: together they keep to the run's limit, and one that rests
/// loses nothing to them.
#[test]
fn signals_that_move_do_not_take_the_points_of_one_that_rests() {
    const MOVING: usize = 40;
    const PIECE: usize = 1 << 14;
    let data = |from: usize, to: usize| {
        let mut data = points(times(from, to));
        // Noise, of which no point can be left out.
        let noise = |s: usize| (from..to).map(move |k| ((k * (s + 7)) as f64 * 1.7).sin());
        data.signals = (0..MOVING)
            .map(|s| Signal {
                values: noise(s).collect(),
                ..Signal::new(format!("V({s})"), SignalKind::Voltage)
            })
            .collect();
        // One that changes every 1000 points.
        data.signals.push(Signal {
            values: (from..to).map(|k| (k / 1000) as f64).collect(),
            ..Signal::new("V(rests)", SignalKind::Voltage)
        });
        data
    };
    let mut live = Waves::live(&data(0, 1), "x");
    let pieces = LIVE_POINTS / MOVING / PIECE + 5;
    for k in 0..pieces {
        live.push(&data(1 + k * PIECE, 1 + (k + 1) * PIECE))
            .unwrap();
    }
    let run = &live.plots[0].runs[0];
    let total: usize = run.tables().iter().map(Table::len).sum();
    assert!(total <= LIVE_POINTS && total > LIVE_POINTS / 2, "{total}");
    let end = pieces * PIECE;
    // (The end of each step, and the start of the next.)
    let rests = &run.tables()[MOVING];
    assert_eq!(rests.len(), 2 * (end / 1000) + 2);
    assert!(!rests.has_merged(0.0, 1e9));
    for t in (0..=end).step_by(97) {
        let read = rests.value_entering(0, t as f64 * 1e-5).unwrap();
        assert_eq!(read, (t / 1000) as f64, "at point {t}");
    }
    for table in &run.tables()[..MOVING] {
        assert!(table.has_merged(0.0, 1e9), "the noise was thinned");
        assert_eq!(table.x().last(), Some(&(end as f64 * 1e-5)));
    }
}

#[test]
fn the_view_follows_the_newest_points_until_it_is_moved() {
    let mut viewer = Viewer::new(Waves::live(&points(times(0, 1)), "x"));
    viewer.add("V(a)").unwrap();
    viewer.follow(7e-3);
    viewer.push(&points(times(1, 100))).unwrap();
    // Less than the width: all of it.
    let x = viewer.x_scale();
    assert_eq!((x.lo, x.hi), (0.0, 99e-5));
    viewer.push(&points(times(100, 1000))).unwrap();
    let x = viewer.x_scale();
    assert!(
        (x.lo - (999e-5 - 7e-3)).abs() < 1e-15 && x.hi == 999e-5,
        "{x:?}"
    );
    assert!(viewer.is_following());
    // The y axis follows what is visible: a whole period of the sine.
    let y = viewer.y_scales(0)[0];
    assert!(y.lo <= -0.99 && y.hi >= 0.99, "{y:?}");
    // A zoom: the view stays where it was put.
    viewer.set_x(1e-3, 2e-3);
    viewer.push(&points(times(1000, 1100))).unwrap();
    assert!(!viewer.is_following());
    let x = viewer.x_scale();
    assert_eq!((x.lo, x.hi), (1e-3, 2e-3));
    // Following again.
    viewer.follow(1e-3);
    let x = viewer.x_scale();
    assert!((x.hi - 1099e-5).abs() < 1e-15, "{x:?}");
    assert_eq!(
        viewer.newest("v(A)"),
        Some((1000.0 * (1099.0f64 * 1e-5)).sin())
    );
    assert_eq!(viewer.newest("nope"), None);
}

#[test]
fn the_legend_shows_each_trace_s_newest_value() {
    let mut viewer = Viewer::new(Waves::live(&points(times(0, 1)), "x"));
    viewer.add("I(b)").unwrap();
    let mut h = Harness::builder()
        .with_size(Vec2::new(900.0, 500.0))
        .build_ui_state(|ui, viewer: &mut Viewer| viewer.show(ui), viewer);
    h.run();
    // Before any push: the name alone (a file's waves are not live).
    assert!(h.query_by_label_contains("I(b) = ").is_none());
    h.state_mut().push(&points(times(1, 251))).unwrap();
    h.run();
    assert!(
        h.query_by_label_contains("I(b) = 2.5 mA").is_some(),
        "{:?}",
        h.state().trace_names(0)
    );
}

#[test]
fn the_follow_box_follows_again_after_a_zoom() {
    let mut viewer = Viewer::new(Waves::live(&points(times(0, 1)), "x"));
    viewer.add("V(a)").unwrap();
    let mut h = Harness::builder()
        .with_size(Vec2::new(900.0, 500.0))
        .build_ui_state(|ui, viewer: &mut Viewer| viewer.show(ui), viewer);
    h.run();
    // A viewer that never followed has no such box.
    assert!(h.query_by_label("Follow").is_none());
    h.state_mut().follow(7e-3);
    h.state_mut().push(&points(times(1, 1000))).unwrap();
    h.run();
    assert!(h.state().is_following());
    // Unticked: the view stays as it is.
    h.get_by_label("Follow").click();
    h.run();
    assert!(!h.state().is_following());
    h.state_mut().push(&points(times(1000, 1100))).unwrap();
    assert!((h.state().x_scale().hi - 999e-5).abs() < 1e-15);
    // Ticked again: the newest 7 ms, the width it followed.
    h.get_by_label("Follow").click();
    h.run();
    assert!(h.state().is_following());
    let x = h.state().x_scale();
    assert!(
        (x.hi - 1099e-5).abs() < 1e-15 && (x.lo - (1099e-5 - 7e-3)).abs() < 1e-15,
        "{x:?}"
    );
}

/// The names stay where they are while their values change in length.
#[test]
fn a_live_legend_does_not_move_with_its_values() {
    for width in (620..=1000).step_by(60) {
        let mut h = Harness::builder()
            .with_size(Vec2::new(width as f32, 400.0))
            .build_ui_state(
                |ui, v: &mut Viewer| v.show(ui),
                Viewer::new(Waves::live(&points(times(0, 1)), "x")),
            );
        simf_gui::apply_theme(&h.ctx);
        h.state_mut().add_signal(0);
        h.state_mut().add_signal(1);
        let mut places = Vec::new();
        // t = 1 ms (I = 1 mA) and others of up to six digits.
        for (from, to) in [(1, 101), (101, 124), (124, 201), (201, 334)] {
            h.state_mut().push(&points(times(from, to))).unwrap();
            h.run();
            let cross = |h: &Harness<'_, Viewer>, name: &str| h.get_by_label(name).rect();
            places.push((
                cross(&h, "Remove V(a)"),
                cross(&h, "Remove I(b)"),
                h.state().plot_rect(0).unwrap(),
            ));
        }
        places.dedup();
        assert_eq!(places.len(), 1, "{width}: {places:?}");
    }
}

/// A steady trace on the right axis stays where it is while the left one's grows, until
/// it has to move.
#[test]
fn a_steady_trace_on_the_right_axis_does_not_jump_with_the_left_one() {
    let data = |from: usize, to: usize| {
        let mut data = points(times(from, to));
        // The left axis's trace grows without an end; the right one's goes between 0 and 5.
        let t = data.axis.as_ref().unwrap().values.clone();
        data.signals[0].values = t.iter().map(|t| 100.0 * t).collect();
        data.signals[1].values = (from..to).map(|k| (k % 2) as f64 * 5.0).collect();
        data
    };
    let mut h = Harness::builder()
        .with_size(Vec2::new(800.0, 400.0))
        .build_ui_state(
            |ui, v: &mut Viewer| v.show(ui),
            Viewer::new(Waves::live(&data(0, 2), "x")),
        );
    simf_gui::apply_theme(&h.ctx);
    h.state_mut().add_signal(0);
    h.state_mut().add_signal(1);
    let mut before: Option<f64> = None;
    let mut jumps = 0;
    for k in 1..400 {
        h.state_mut().push(&data(5 * k, 5 * (k + 1))).unwrap();
        h.step();
        let scale = h.state().y_scale(0, 1).unwrap();
        let (low, high) = (scale.fraction(0.0), scale.fraction(5.0));
        assert!(
            low >= 0.0 && high <= 1.0,
            "all of it is shown: {low} {high}"
        );
        // At least 40 % of the height is the trace's.
        assert!(high - low >= 0.4, "{low} {high} at {k}");
        if before.is_some_and(|b| (high - b).abs() > 0.05) {
            jumps += 1;
        }
        before = Some(high);
    }
    // The left axis grows from 0.05 to 2, forty times: five steps of 1, 2 and 5.
    assert!(jumps <= 6, "{jumps} jumps");
}
