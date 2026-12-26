//! The waveform viewer in the window, driven headless with `egui_kittest` (no GPU).

mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use eframe::egui::{
    self, Event, Key, Modifiers, MouseWheelSource, MouseWheelUnit, PointerButton, Pos2, Rect,
    Shape, TouchPhase, Vec2,
};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use simf_core::{AnalysisKind, Dataset, Signal, SignalKind};
use simf_gui::SimfApp;
use simf_gui::waves::Waves;
use simf_schematic::Document;

use common::raw as case;

fn harness(app: SimfApp) -> Harness<'static, SimfApp> {
    Harness::builder()
        .with_size(Vec2::new(1400.0, 1000.0))
        .build_ui_state(|ui, app: &mut SimfApp| app.show(ui), app)
}

/// `V(a) = 2·t` from 0 to 1 ms.
fn ramp() -> Waves {
    let mut time = Signal::new("time", SignalKind::Time);
    time.values = (0..=100).map(|i| f64::from(i) * 1e-5).collect();
    let mut a = Signal::new("V(a)", SignalKind::Voltage);
    a.values = time.values.iter().map(|t| 2.0 * t).collect();
    Waves::from_dataset(
        &Dataset {
            analysis: AnalysisKind::Transient,
            axis: Some(time),
            signals: vec![a],
            events: Vec::new(),
        },
        "ramp",
    )
}

fn wheel(h: &Harness<'_, SimfApp>, dy: f32) {
    h.event(Event::MouseWheel {
        unit: MouseWheelUnit::Point,
        delta: Vec2::new(0.0, dy),
        phase: TouchPhase::Move,
        source: MouseWheelSource::Unknown,
        modifiers: Modifiers::NONE,
    });
}

fn click_at(h: &Harness<'_, SimfApp>, pos: Pos2) {
    h.hover_at(pos);
    for pressed in [true, false] {
        h.event(Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        });
    }
}

#[test]
fn a_raw_file_opens_in_a_window_that_is_only_the_viewer() {
    let app = SimfApp::from_path(&case("ac_linear_elements"), Vec::new()).unwrap();
    assert!(app.is_waves_only());
    let mut h = harness(app);
    h.run();
    assert!(h.query_by_label("Parts").is_none());
    h.get_by_label("AC Analysis");
    // Pick V(x) in the list and add it: one trace, in dB and degrees.
    h.get_by_label("V(x)").click();
    h.run();
    h.get_by_label("Add").click();
    h.run();
    let viewer = h.state().waves().unwrap();
    assert_eq!(viewer.trace_names(0), ["V(x)"]);
    assert_eq!(viewer.pane_units(0), ["dB", "°"]);
    // A schematic file still opens as a schematic.
    let schematic =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/schematics/rc_filter.simf");
    let app = SimfApp::from_path(&schematic, Vec::new()).unwrap();
    assert!(!app.is_waves_only() && app.waves().is_none());
    assert!(SimfApp::from_path(Path::new("missing.raw"), Vec::new()).is_err());
}

#[test]
fn the_wheel_zooms_about_the_pointer_and_f_fits() {
    let mut h = harness(SimfApp::from_path(&case("tran_rc_step"), Vec::new()).unwrap());
    h.state_mut().waves_mut().unwrap().add("V(out)").unwrap();
    h.run();
    let full = h.state().waves().unwrap().x_scale();
    let rect = h.state().waves().unwrap().plot_rect(0).unwrap();
    // A quarter of the way along.
    let pointer = Pos2::new(rect.left() + rect.width() * 0.25, rect.center().y);
    let before = full.value(0.25);
    h.hover_at(pointer);
    h.run_steps(8);
    wheel(&h, 200.0);
    // The hover tooltip keeps asking for frames: run a fixed number.
    h.run_steps(8);
    let zoomed = h.state().waves().unwrap().x_scale();
    assert!(
        zoomed.hi - zoomed.lo < 0.8 * (full.hi - full.lo),
        "{zoomed:?}"
    );
    // The value under the pointer stays under it.
    assert!((zoomed.value(0.25) - before).abs() < 1e-6 * (full.hi - full.lo));
    h.key_press(Key::F);
    h.run_steps(8);
    assert_eq!(h.state().waves().unwrap().x_scale(), full);
}

#[test]
fn keys_place_two_cursors_and_the_readout_follows() {
    let mut app = SimfApp::new_waves_only(Vec::new());
    app.show_waves(ramp());
    app.waves_mut().unwrap().add("V(a)").unwrap();
    let mut h = harness(app);
    h.run();
    let rect = h.state().waves().unwrap().plot_rect(0).unwrap();
    let x = h.state().waves().unwrap().x_scale();
    let pixel = (x.hi - x.lo) / f64::from(rect.width());
    for (fraction, key) in [(0.25, Key::Num1), (0.75, Key::Num2)] {
        h.hover_at(Pos2::new(
            rect.left() + rect.width() * fraction,
            rect.center().y,
        ));
        h.run();
        h.key_press(key);
        h.run();
    }
    let viewer = h.state().waves().unwrap();
    let (c1, c2) = (viewer.cursor_x(0).unwrap(), viewer.cursor_x(1).unwrap());
    assert!((c1 - 0.25e-3).abs() <= pixel, "{c1}");
    assert!((c2 - 0.75e-3).abs() <= pixel, "{c2}");
    let readout = viewer.readout();
    assert_eq!(readout.len(), 3);
    assert!(
        readout[0].starts_with("Cursor 1: V(a) at "),
        "{}",
        readout[0]
    );
    h.get_by_label_contains("Δx = ");
}

#[test]
fn a_click_on_a_trace_selects_it_and_delete_removes_it() {
    let mut app = SimfApp::new_waves_only(Vec::new());
    app.show_waves(ramp());
    app.waves_mut().unwrap().add("V(a)").unwrap();
    let mut h = harness(app);
    h.run();
    let viewer = h.state().waves().unwrap();
    let rect = viewer.plot_rect(0).unwrap();
    let (x, y) = (viewer.x_scale(), viewer.y_scales(0)[0]);
    // The line at t = 0.5 ms is at 1 mV.
    let on_line = Pos2::new(
        rect.left() + x.fraction(0.5e-3) as f32 * rect.width(),
        rect.bottom() - y.fraction(1e-3) as f32 * rect.height(),
    );
    // A click beside it selects nothing: Delete keeps the trace.
    click_at(&h, on_line + Vec2::new(0.0, 40.0));
    h.run();
    h.key_press(Key::Delete);
    h.run();
    assert_eq!(h.state().waves().unwrap().trace_names(0), ["V(a)"]);
    click_at(&h, on_line);
    h.run();
    h.key_press(Key::Delete);
    h.run();
    assert!(h.state().waves().unwrap().trace_names(0).is_empty());
}

#[test]
fn a_new_pane_takes_the_next_traces() {
    let mut h = harness(SimfApp::from_path(&case("tran_rc_step"), Vec::new()).unwrap());
    h.run();
    h.get_by_label("V(out)").click();
    h.run();
    h.get_by_label("Add").click();
    h.run();
    h.get_by_label("Add pane").click();
    h.run();
    assert_eq!(h.state().waves().unwrap().pane_count(), 2);
    h.get_by_label("V(in)").click();
    h.run();
    h.get_by_label("Add").click();
    h.run();
    let viewer = h.state().waves().unwrap();
    assert_eq!(viewer.trace_names(0), ["V(out)"]);
    assert_eq!(viewer.trace_names(1), ["V(in)"]);
}

#[test]
fn a_stepped_file_lists_its_runs_and_an_operating_point_its_values() {
    let mut h = harness(SimfApp::from_path(&case("step_tran_dec"), Vec::new()).unwrap());
    h.run();
    h.get_by_label("5 runs");
    let mut h = harness(SimfApp::from_path(&case("step_op_list"), Vec::new()).unwrap());
    h.run();
    h.get_by_label("point 1: rl=100");
    h.get_by_label("V(out)");
}

#[test]
fn a_damaged_file_says_why() {
    let dir = std::env::temp_dir().join(format!("simf-waves-window-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let bad = dir.join("bad.raw");
    std::fs::write(&bad, "Title: x\nPlotname: Transient Analysis\n").unwrap();
    let mut app = SimfApp::new_waves_only(Vec::new());
    app.open_waves(&bad);
    assert!(app.waves().is_none());
    let mut h = harness(app);
    h.run();
    h.get_by_label_contains("invalid raw file");
    std::fs::remove_dir_all(&dir).ok();
}

#[derive(Debug)]
struct Dropped(PathBuf);

impl egui::DroppedFile for Dropped {
    fn path(&self) -> &Path {
        &self.0
    }

    fn bytes(&self) -> Result<Vec<u8>, String> {
        std::fs::read(&self.0).map_err(|e| e.to_string())
    }
}

#[test]
fn a_dropped_raw_file_opens_below_the_schematic() {
    let schematic =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/schematics/rc_filter.simf");
    let mut h = harness(SimfApp::new(
        Document::open(&schematic).unwrap(),
        Vec::new(),
    ));
    h.run();
    h.input_mut()
        .dropped_files
        .push(Arc::new(Dropped(case("tran_rc_step"))));
    h.run();
    let app = h.state();
    assert!(!app.is_waves_only());
    let viewer = app.waves().unwrap().rect().unwrap();
    let canvas = app.canvas_rect().unwrap();
    assert!(
        viewer.top() >= canvas.bottom() - 1.0,
        "{viewer:?} {canvas:?}"
    );
    // Any other file is a schematic or a netlist, and opens in place of the sheet (with
    // nothing unsaved, without a question): a netlist as text.
    let netlist = common::circuit("tran_rc_step");
    h.input_mut()
        .dropped_files
        .push(Arc::new(Dropped(netlist.clone())));
    h.run();
    let text = h
        .state()
        .text_netlist()
        .expect("the netlist opened as text");
    assert_eq!(text.path.as_deref(), Some(netlist.as_path()));
}

#[test]
fn keys_over_the_viewer_leave_the_schematic_alone() {
    let schematic =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/schematics/rc_filter.simf");
    let mut app = SimfApp::new(Document::open(&schematic).unwrap(), Vec::new());
    app.open_waves(&case("tran_rc_step"));
    let mut h = harness(app);
    h.run();
    let parts = h.state().document().schematic().parts.len();
    let canvas = h.state().canvas_rect().unwrap();
    let viewer = h.state().waves().unwrap().rect().unwrap();
    // Select everything on the sheet.
    h.hover_at(canvas.center());
    h.run();
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.run();
    assert!(!h.state().document().selection().is_empty());
    // Delete over the viewer: the sheet keeps its parts.
    h.hover_at(viewer.center());
    h.run();
    h.key_press(Key::Delete);
    h.run();
    assert_eq!(h.state().document().schematic().parts.len(), parts);
    // Over the sheet, Delete deletes.
    h.hover_at(canvas.center());
    h.run();
    h.key_press(Key::Delete);
    h.run();
    assert!(h.state().document().schematic().parts.is_empty());
}

/// A drag with `button` from `from` to `to`, in steps.
fn drag_with(h: &mut Harness<'_, SimfApp>, button: PointerButton, from: Pos2, to: Pos2) {
    h.hover_at(from);
    h.run_steps(3);
    h.event(Event::PointerButton {
        pos: from,
        button,
        pressed: true,
        modifiers: Modifiers::NONE,
    });
    h.run_steps(3);
    for k in 1..=4 {
        h.hover_at(from + (to - from) * (k as f32 / 4.0));
        h.run_steps(3);
    }
    h.event(Event::PointerButton {
        pos: to,
        button,
        pressed: false,
        modifiers: Modifiers::NONE,
    });
    h.run_steps(3);
}

fn ramp_window() -> Harness<'static, SimfApp> {
    let mut app = SimfApp::new_waves_only(Vec::new());
    app.show_waves(ramp());
    app.waves_mut().unwrap().add("V(a)").unwrap();
    let mut h = harness(app);
    h.run_steps(3);
    h
}

#[test]
fn a_zoom_box_shows_what_it_holds_and_a_flat_one_zooms_x_only() {
    let mut h = ramp_window();
    let viewer = h.state().waves().unwrap();
    let rect = viewer.plot_rect(0).unwrap();
    let (x, y) = (viewer.x_scale(), viewer.y_scales(0)[0]);
    let at = |fx: f32, fy: f32| {
        Pos2::new(
            rect.left() + fx * rect.width(),
            rect.bottom() - fy * rect.height(),
        )
    };
    drag_with(&mut h, PointerButton::Primary, at(0.25, 0.8), at(0.75, 0.2));
    let viewer = h.state().waves().unwrap();
    let (zx, zy) = (viewer.x_scale(), viewer.y_scales(0)[0]);
    let px = (x.hi - x.lo) / f64::from(rect.width());
    let py = (y.hi - y.lo) / f64::from(rect.height());
    assert!((zx.lo - x.value(0.25)).abs() <= px && (zx.hi - x.value(0.75)).abs() <= px);
    assert!((zy.lo - y.value(0.2)).abs() <= py && (zy.hi - y.value(0.8)).abs() <= py);
    // Back, then a flat box: x only, y still following what is visible.
    h.hover_at(rect.center());
    h.run_steps(3);
    h.key_press(Key::Backspace);
    h.run_steps(3);
    assert_eq!(h.state().waves().unwrap().x_scale(), x);
    drag_with(&mut h, PointerButton::Primary, at(0.5, 0.5), at(1.0, 0.5));
    let viewer = h.state().waves().unwrap();
    assert!((viewer.x_scale().lo - x.value(0.5)).abs() <= px);
    // Fitted to V(a) from 0.5 ms to 1 ms: 1 mV to 2 mV, with its 5 % margin.
    let fitted = viewer.y_scales(0)[0];
    assert!((fitted.lo - 0.95e-3).abs() < 0.01e-3, "{fitted:?}");
    assert!((fitted.hi - 2.05e-3).abs() < 0.01e-3, "{fitted:?}");
}

#[test]
fn a_right_drag_pans_and_ctrl_wheel_zooms_y() {
    let mut h = ramp_window();
    let viewer = h.state().waves().unwrap();
    let rect = viewer.plot_rect(0).unwrap();
    let (x, y) = (viewer.x_scale(), viewer.y_scales(0)[0]);
    let from = rect.center();
    let to = from - Vec2::new(rect.width() * 0.1, 0.0);
    drag_with(&mut h, PointerButton::Secondary, from, to);
    let panned = h.state().waves().unwrap().x_scale();
    let shift = 0.1 * (x.hi - x.lo);
    assert!(
        (panned.lo - (x.lo + shift)).abs() < 1e-3 * shift,
        "{panned:?}"
    );
    assert!(
        (panned.hi - (x.hi + shift)).abs() < 1e-3 * shift,
        "{panned:?}"
    );

    h.hover_at(rect.center());
    h.run_steps(3);
    h.event_modifiers(
        Event::MouseWheel {
            unit: MouseWheelUnit::Point,
            delta: Vec2::new(0.0, 120.0),
            phase: TouchPhase::Move,
            source: MouseWheelSource::Unknown,
            modifiers: Modifiers::CTRL,
        },
        Modifiers::CTRL,
    );
    h.run_steps(8);
    let viewer = h.state().waves().unwrap();
    let zoomed = viewer.y_scales(0)[0];
    assert!(
        zoomed.hi - zoomed.lo < 0.9 * (y.hi - y.lo),
        "{zoomed:?} vs {y:?}"
    );
    assert_eq!(viewer.x_scale(), panned);
}

#[test]
fn a_cursor_line_can_be_dragged() {
    let mut h = ramp_window();
    let rect = h.state().waves().unwrap().plot_rect(0).unwrap();
    let x = h.state().waves().unwrap().x_scale();
    let at = |f: f32| Pos2::new(rect.left() + f * rect.width(), rect.center().y);
    h.hover_at(at(0.25));
    h.run_steps(3);
    h.key_press(Key::Num1);
    h.run_steps(3);
    drag_with(&mut h, PointerButton::Primary, at(0.25), at(0.5));
    let viewer = h.state().waves().unwrap();
    let pixel = (x.hi - x.lo) / f64::from(rect.width());
    let c = viewer.cursor_x(0).unwrap();
    assert!((c - 0.5e-3).abs() <= 2.0 * pixel, "{c}");
    // Dragging a cursor is not a zoom.
    assert_eq!(viewer.x_scale(), x);
}

#[test]
fn a_trace_dragged_by_its_name_moves_to_another_pane() {
    let mut h = harness(SimfApp::from_path(&case("tran_rc_step"), Vec::new()).unwrap());
    {
        let viewer = h.state_mut().waves_mut().unwrap();
        viewer.add("V(out)").unwrap();
        viewer.add_pane();
        viewer.add("V(in)").unwrap();
    }
    h.run_steps(3);
    let pane = h.state().waves().unwrap().plot_rect(1).unwrap();
    let picker_right = pane.left() - 60.0;
    // The legend's `V(out)`, not the picker's.
    let name = h
        .get_all_by_label("V(out)")
        .map(|n| n.rect())
        .find(|r| r.left() > picker_right)
        .unwrap();
    drag_with(&mut h, PointerButton::Primary, name.center(), pane.center());
    let viewer = h.state().waves().unwrap();
    assert!(viewer.trace_names(0).is_empty());
    assert_eq!(viewer.trace_names(1), ["V(in)", "V(out)"]);
}

#[test]
fn every_signal_of_every_circuits_raw_file_becomes_a_drawn_trace() {
    use simf_gui::waves::{PlotKind, Viewer};
    let mut drawn = 0;
    for name in common::circuits() {
        let path = common::raw(&name);
        let waves = Waves::open(&path).unwrap();
        let plots = waves.plots.len();
        let mut h = Harness::builder()
            .with_size(Vec2::new(1200.0, 900.0))
            .build_ui_state(|ui, v: &mut Viewer| v.show(ui), Viewer::new(waves));
        for index in 0..plots {
            h.state_mut().select_plot(index);
            let plot = h.state().plot();
            if plot.kind == PlotKind::OperatingPoint {
                h.run_steps(2);
                continue;
            }
            let count = plot.signals.len();
            for s in 0..count {
                h.state_mut().add_signal(s);
            }
            let v = h.state();
            let traces: usize = (0..v.pane_count()).map(|p| v.trace_names(p).len()).sum();
            assert_eq!(traces, count, "{}", path.display());
            h.run_steps(2);
            drawn += traces;
        }
    }
    assert!(drawn > 300, "{drawn}");
}

#[test]
fn a_waveform_file_s_empty_pane_says_to_pick_a_signal() {
    // A waveform file in a window of its own: only the list on the left can plot.
    let mut app = SimfApp::new_waves_only(Vec::new());
    app.open_waves(&case("tran_rc_step"));
    let mut h = harness(app);
    h.run();
    h.get_by_label(simf_gui::waves::LIST_HINT);
    assert!(h.query_by_label(simf_gui::waves::SHEET_HINT).is_none());
}

/// Every text of the last frame and where it stands.
fn texts(h: &Harness<'_, SimfApp>) -> Vec<(String, Rect)> {
    let shapes = &h.output().shapes;
    let text = |s: &eframe::egui::epaint::ClippedShape| match &s.shape {
        Shape::Text(t) => Some((
            t.galley.text().to_owned(),
            t.galley.rect.translate(t.pos.to_vec2()),
        )),
        _ => None,
    };
    shapes.iter().filter_map(text).collect()
}

/// The AC example's window, `size` pixels at `scale`, with a trace of each kind.
fn ac_window(size: Vec2, scale: f32) -> Harness<'static, SimfApp> {
    let mut h = Harness::builder()
        .with_size(size)
        .with_pixels_per_point(scale)
        .build_ui_state(
            |ui, app: &mut SimfApp| app.show(ui),
            SimfApp::from_path(&case("ac_rc_lowpass"), Vec::new()).unwrap(),
        );
    h.run();
    let viewer = h.state_mut().waves_mut().unwrap();
    for s in 0..viewer.plot().signals.len().min(4) {
        viewer.add_signal(s);
    }
    h.run();
    h
}

#[test]
fn a_legend_has_room_and_nothing_of_a_pane_overlaps() {
    let sizes = [(1400.0, 1000.0), (1000.0, 700.0), (800.0, 500.0)];
    for (size, scale) in sizes
        .iter()
        .flat_map(|s| [0.8, 1.0, 2.0].map(|scale| (Vec2::new(s.0, s.1), scale)))
    {
        let h = ac_window(size, scale);
        let viewer = h.state().waves().unwrap();
        let plot = viewer.plot_rect(0).unwrap();
        let names = viewer.trace_names(0);
        assert!(names.len() >= 2, "{names:?}");
        let mut last: Option<Rect> = None;
        for name in &names {
            let cross = h.get_by_label(&format!("Remove {name}")).rect();
            assert!(cross.bottom() <= plot.top() - 2.0, "{cross} {plot}");
            assert!(cross.right() <= plot.right() + 1.0, "{cross} {plot}");
            assert!(last.is_none_or(|l| !l.intersects(cross)));
            last = Some(cross);
        }
        // The labels under the plot: apart from each other, and inside the window.
        let texts = texts(&h);
        let below: Vec<_> = texts
            .iter()
            .filter(|(_, r)| (r.top() - plot.bottom() - 3.0).abs() < 1.0)
            .filter(|(_, r)| r.left() > plot.left() - 40.0)
            .collect();
        assert!(below.len() >= 3, "{below:?}");
        assert!(below.iter().any(|(t, _)| t == "frequency"));
        for (k, (a, at)) in below.iter().enumerate() {
            assert!(at.right() <= size.x, "{a} {at}");
            for (b, other) in &below[k + 1..] {
                assert!(!at.intersects(*other), "{a} and {b} in {size} at {scale}");
            }
        }
    }
}

#[test]
fn both_axes_have_their_labels_at_the_same_grid_lines() {
    for zoom in [1.0, 1.3, 1.7, 2.6, 4.0] {
        let mut h = ac_window(Vec2::new(1200.0, 800.0), 1.0);
        let plot = h.state().waves().unwrap().plot_rect(0).unwrap();
        if zoom != 1.0 {
            h.hover_at(plot.center());
            h.run();
            let before = texts(&h);
            h.event(Event::Zoom(zoom));
            h.run();
            assert_ne!(texts(&h), before, "zoomed");
        }
        let texts = texts(&h);
        let heights = |unit: &str| {
            let of = texts.iter().filter(|(t, r)| {
                let beside = r.right() < plot.left() || r.left() > plot.right();
                t.ends_with(unit) && beside && plot.y_range().contains(r.center().y)
            });
            of.map(|(_, r)| r.center().y.round() as i32)
                .collect::<Vec<_>>()
        };
        let (left, right) = (heights(" dB"), heights("°"));
        assert!(left.len() >= 2, "{left:?}");
        assert_eq!(left, right);
        // Round values: no more than three digits.
        for (t, _) in texts
            .iter()
            .filter(|(t, _)| t.ends_with('°') && !t.contains(':'))
        {
            assert!(t.trim_matches(['-', '°']).len() <= 4, "{t}");
        }
    }
}

/// In a plot too narrow for all of them, some of the labels under it are left out.
#[test]
fn labels_that_have_no_room_under_a_plot_are_left_out() {
    let h = ac_window(Vec2::new(480.0, 480.0), 1.0);
    let plot = h.state().waves().unwrap().plot_rect(0).unwrap();
    assert!(plot.width() < 150.0, "{plot}");
    let mut under: Vec<_> = texts(&h);
    under.retain(|(t, r)| {
        (r.top() - plot.bottom() - 3.0).abs() < 1.0 && (t.ends_with("Hz") || t == "frequency")
    });
    under.sort_by(|a, b| a.1.left().total_cmp(&b.1.left()));
    assert!(under.len() >= 2, "{under:?}");
    for pair in under.windows(2) {
        assert!(pair[0].1.right() <= pair[1].1.left(), "{pair:?}");
    }
}

/// A legend too long for its row goes on in the next, each name with its cross.
#[test]
fn a_name_and_its_cross_stay_in_one_row_of_the_legend() {
    let mut rows = Vec::new();
    for width in (520..=940).step_by(30) {
        let h = ac_window(Vec2::new(width as f32, 480.0), 1.0);
        let viewer = h.state().waves().unwrap();
        let plot = viewer.plot_rect(0).unwrap();
        let texts = texts(&h);
        let mut tops = Vec::new();
        for name in viewer.trace_names(0) {
            let cross = h.get_by_label(&format!("Remove {name}")).rect();
            let beside = |(t, r): &&(String, Rect)| {
                *t == name
                    && (r.center().y - cross.center().y).abs() < 3.0
                    && (0.0..30.0).contains(&(cross.left() - r.right()))
            };
            assert!(
                texts.iter().any(|t| beside(&t)),
                "{name} at {width}: {cross}"
            );
            assert!(cross.bottom() < plot.top(), "{cross} {plot}");
            tops.push(cross.top().round() as i32);
        }
        tops.dedup();
        rows.push(tops.len());
    }
    assert!(rows.contains(&1) && rows.contains(&2), "{rows:?}");
}

/// A legend with more names than its share of the pane can hold is scrolled.
#[test]
fn every_name_of_a_long_legend_can_be_reached() {
    let mut h = Harness::builder()
        .with_size(Vec2::new(620.0, 420.0))
        .build_ui_state(
            |ui, app: &mut SimfApp| app.show(ui),
            SimfApp::from_path(&case("ac_mos_common_source"), Vec::new()).unwrap(),
        );
    h.run();
    let viewer = h.state_mut().waves_mut().unwrap();
    for s in 0..viewer.plot().signals.len().min(8) {
        viewer.add_signal(s);
    }
    viewer.add_pane();
    h.run();
    let viewer = h.state().waves().unwrap();
    let names = viewer.trace_names(0);
    let plot = viewer.plot_rect(0).unwrap();
    let last = format!("Remove {}", names.last().unwrap());
    let hidden = h.get_by_label(&last).rect();
    assert!(hidden.bottom() > plot.top(), "{hidden} {plot}");
    h.hover_at(Pos2::new(plot.left() + 20.0, plot.top() - 14.0));
    h.run();
    wheel(&h, -300.0);
    h.run();
    let shown = h.get_by_label(&last).rect();
    assert!(shown.bottom() <= plot.top(), "{shown} {plot}");
    h.get_by_label(&last).click();
    h.run();
    let now = h.state().waves().unwrap().trace_names(0);
    assert_eq!(now.len(), names.len() - 1);
}
