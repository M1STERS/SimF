//! A live run's points pushed into the viewer: the same table as all at once, a view
//! that follows the newest points, a bounded memory, and the newest values in the
//! legend.

use eframe::egui::Vec2;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use simf_core::{AnalysisKind, Dataset, Signal, SignalKind};
use simf_gui::waves::load::{LIVE_VALUES, live_budget};
use simf_gui::waves::{LIVE_BUDGET, Viewer, Waves};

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
    let (a, b) = (&whole.plots[0].runs[0].table, &live.plots[0].runs[0].table);
    assert_eq!(a.x(), b.x());
    for s in 0..2 {
        assert_eq!(a.y(s), b.y(s));
    }
    // Signals are matched by name, in any order.
    let mut swapped = points(times(1000, 1001));
    swapped.signals.reverse();
    live.push(&swapped).unwrap();
    let table = &live.plots[0].runs[0].table;
    assert_eq!(table.y(1).last(), Some(&1000e-5));
    // Points without a signal, or going back in time, are refused.
    let mut missing = points(times(1001, 1002));
    missing.signals.pop();
    assert!(live.push(&missing).unwrap_err().contains("I(b)"));
    assert!(live.push(&points(times(5, 6))).is_err());
}

#[test]
fn a_live_table_keeps_a_bounded_number_of_points() {
    // Two signals: the whole budget.
    assert_eq!(live_budget(2), LIVE_BUDGET);
    // Many signals: fewer points, so the values stay under LIVE_VALUES.
    let many = live_budget(99);
    assert!(
        many * 100 <= LIVE_VALUES && many > LIVE_VALUES / 100 - 100,
        "{many}"
    );
    assert_eq!(live_budget(1 << 30), 64);
    let mut live = Waves::live(&points(times(0, 1)), "x");
    for k in 0..(LIVE_BUDGET / 4096 + 2) {
        let from = 1 + k * 4096;
        live.push(&points(times(from, from + 4096))).unwrap();
    }
    let table = &live.plots[0].runs[0].table;
    assert!(table.len() <= LIVE_BUDGET, "{}", table.len());
    // The newest points are all there.
    let last = 1 + (LIVE_BUDGET / 4096 + 2) * 4096 - 1;
    assert_eq!(table.x().last(), Some(&(last as f64 * 1e-5)));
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
