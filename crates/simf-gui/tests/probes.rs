//! Probes on the sheet: placed with the Probe tool, selected, moved, deleted, undone,
//! saved; what the property pane says about one.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{Key, Pos2, Vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use simf_gui::run::LabelKind;
use simf_gui::run::{ManualClock, State};
use simf_gui::waves::scale::engineering;
use simf_gui::{ProbeTag, SimfApp, TagState};
use simf_schematic::{
    Catalog, Document, ItemId, Point, ProbeKind, Rotation, move_items, probe_place,
};

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn harness(app: SimfApp) -> Harness<'static, SimfApp> {
    // Frames of 50 ms, so that two clicks a frame or two apart make a double click
    // (egui's limit is 0.3 s; each queued event takes a frame).
    let mut h = Harness::builder()
        .with_size(Vec2::new(1400.0, 1000.0))
        .with_step_dt(0.05)
        .build_ui_state(|ui, app: &mut SimfApp| app.show(ui), app);
    h.run();
    h
}

/// The RC filter example: R1 across from (4, -4) to (8, -4), a wire on to (10, -4) and
/// down to C1 at (10, 0); the label `out` at (10, -2).
fn rc_filter() -> Harness<'static, SimfApp> {
    let path = repository().join("examples/schematics/rc_filter.simf");
    harness(SimfApp::new(Document::open(&path).unwrap(), Vec::new()))
}

fn file(test: &str, name: &str, text: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("simf-gui-probes-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    std::fs::write(&path, text).unwrap();
    path
}

/// Where the sheet point `p` (grid units, fractions allowed) is on the screen.
fn screen(h: &Harness<'_, SimfApp>, p: [f32; 2]) -> Pos2 {
    let a = h.state().screen_point(Point::new(0, 0)).unwrap();
    let b = h.state().screen_point(Point::new(1, 1)).unwrap();
    a + Vec2::new((b.x - a.x) * p[0], (b.y - a.y) * p[1])
}

fn click_at(h: &mut Harness<'_, SimfApp>, p: [f32; 2]) {
    let pos = screen(h, p);
    h.hover_at(pos);
    h.run();
    h.drag_at(pos);
    h.run();
    h.drop_at(pos);
    h.run();
}

/// A left drag from `from` to `to` on the sheet, in steps.
fn drag(h: &mut Harness<'_, SimfApp>, from: [f32; 2], to: [f32; 2]) {
    let (from, to) = (screen(h, from), screen(h, to));
    h.hover_at(from);
    h.run();
    h.drag_at(from);
    h.run();
    for k in 1..=4 {
        h.hover_at(from + (to - from) * (k as f32 / 4.0));
        h.run();
    }
    h.drop_at(to);
    h.run();
}

fn key(h: &mut Harness<'_, SimfApp>, key: Key) {
    h.key_press(key);
    h.run();
}

/// Takes up the Probe tool (P), with the pointer over the sheet.
fn probe_tool(h: &mut Harness<'_, SimfApp>) {
    let pos = screen(h, [20.0, 20.0]);
    h.hover_at(pos);
    h.run();
    key(h, Key::P);
}

fn probes(h: &Harness<'_, SimfApp>) -> Vec<ProbeKind> {
    h.state()
        .document()
        .schematic()
        .probes
        .iter()
        .map(|p| p.kind.clone())
        .collect()
}

fn selected(h: &Harness<'_, SimfApp>) -> Vec<ItemId> {
    h.state().document().selection().iter().copied().collect()
}

#[test]
fn the_probe_tool_places_a_voltage_probe_on_a_wire_and_a_current_probe_on_a_pin() {
    let mut h = rc_filter();
    probe_tool(&mut h);
    // On the wire from (8, -4) to (10, -4), a little off it: at the nearest grid point.
    click_at(&mut h, [9.1, -3.85]);
    assert_eq!(
        probes(&h),
        [ProbeKind::Voltage {
            at: Point::new(9, -4),
            rotation: Rotation::R0
        }]
    );
    let v = h.state().document().schematic().probes[0].id;
    assert_eq!(selected(&h), [v]);
    assert_eq!(h.state().status(), Some("Placed a voltage probe: V(out)"));
    // On R1's first pin end: its current.
    click_at(&mut h, [4.05, -4.0]);
    let r1 = h
        .state()
        .document()
        .schematic()
        .part_named("R1")
        .unwrap()
        .id;
    assert_eq!(
        probes(&h)[1],
        ProbeKind::Current {
            part: r1,
            pin: "p".into()
        }
    );
    assert_eq!(h.state().status(), Some("Placed a current probe: I(R1)"));
    // A click on a probe's tag selects it and places no other.
    click_at(&mut h, [9.0, -5.5]);
    assert_eq!(probes(&h).len(), 2);
    assert_eq!(selected(&h), [v]);
    // On nothing: nothing.
    click_at(&mut h, [6.0, 2.0]);
    assert_eq!(probes(&h).len(), 2);
    assert_eq!(
        h.state().status(),
        Some("Nothing there: click a wire, or the end of a pin")
    );
    // Each placement is one undo step.
    assert_eq!(h.state().document().undo_label(), Some("Probe"));
    h.state_mut().document_mut().undo();
    assert_eq!(probes(&h).len(), 1);
}

#[test]
fn a_control_pin_and_a_crossing_take_no_probe() {
    // E1's control pins draw no current; the wire from (5, 0) down to ground crosses
    // the one between R1 and R2 at (5, 4) without a junction.
    let text = r#"format = 1

[[part]]
name = "R1"
element = "R"
at = [0, 0]
value = "1k"

[[part]]
name = "R2"
element = "R"
at = [10, 0]
value = "1k"

[[part]]
name = "R3"
element = "R"
at = [5, -4]
value = "1k"

[[part]]
name = "E1"
element = "E"
at = [20, 0]
value = "2"

[[wire]]
from = [0, 4]
to = [10, 4]

[[wire]]
from = [5, 0]
to = [5, 8]

[[ground]]
at = [5, 8]
"#;
    let path = file("control", "sheet.simf", text);
    let mut h = harness(SimfApp::new(Document::open(&path).unwrap(), Vec::new()));
    probe_tool(&mut h);
    click_at(&mut h, [5.0, 4.0]);
    assert!(probes(&h).is_empty());
    let status = h.state().status().unwrap().to_string();
    assert!(
        status.starts_with("Nets ") && status.contains("cross here"),
        "{status}"
    );
    let e1 = h
        .state()
        .document()
        .schematic()
        .part_named("E1")
        .unwrap()
        .clone();
    let cp = Catalog::new(Vec::new()).pins(&e1).unwrap()[2].at;
    click_at(&mut h, [cp.x as f32, cp.y as f32]);
    assert!(probes(&h).is_empty());
    assert_eq!(
        h.state().status(),
        Some("`E1`'s pin cp senses a voltage: no current flows into it")
    );
}

#[test]
fn probes_move_turn_delete_and_save() {
    let mut h = rc_filter();
    probe_tool(&mut h);
    click_at(&mut h, [9.0, -4.0]);
    click_at(&mut h, [4.0, -4.0]);
    key(&mut h, Key::Escape);
    let (v, i) = {
        let s = h.state().document().schematic();
        (s.probes[0].id, s.probes[1].id)
    };
    // Dragged by its tag to the wire down to C1.
    drag(&mut h, [9.0, -5.5], [10.0, -3.5]);
    assert_eq!(
        probes(&h)[0],
        ProbeKind::Voltage {
            at: Point::new(10, -2),
            rotation: Rotation::R0
        }
    );
    // R turns its tag.
    h.state_mut().document_mut().select([v]);
    key(&mut h, Key::R);
    assert!(matches!(
        probes(&h)[0],
        ProbeKind::Voltage {
            rotation: Rotation::R90,
            ..
        }
    ));
    // R1 dragged by its body takes its current probe.
    let catalog = Catalog::for_folder(&repository().join("examples/schematics"), &[]);
    let before = {
        let s = h.state().document().schematic();
        probe_place(s, &catalog, s.probe(i).unwrap()).unwrap().tip
    };
    h.state_mut().document_mut().clear_selection();
    drag(&mut h, [6.0, -4.0], [6.0, -6.0]);
    let after = {
        let s = h.state().document().schematic();
        probe_place(s, &catalog, s.probe(i).unwrap()).unwrap().tip
    };
    assert_eq!((before, after), ([4.0, -4.0], [4.0, -6.0]));
    // Saved and opened again: the same file.
    let path = file("save", "probed.simf", "");
    h.state_mut().document_mut().save_as(&path).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(
        text.contains("[[probe]]\nat = [10, -2]\nrotation = 90\n")
            && text.contains("[[probe]]\npart = \"R1\"\npin = \"p\"\n"),
        "{text}"
    );
    let again = Document::open(&path).unwrap();
    assert_eq!(again.schematic().to_file_text(), text);
    // Del deletes the selected probe; undo brings it back.
    h.state_mut().document_mut().select([i]);
    key(&mut h, Key::Delete);
    assert_eq!(probes(&h).len(), 1);
    h.state_mut().document_mut().undo();
    assert_eq!(probes(&h).len(), 2);
    // Deleting R1 takes its probe.
    let r1 = h
        .state()
        .document()
        .schematic()
        .part_named("R1")
        .unwrap()
        .id;
    h.state_mut().document_mut().select([r1]);
    key(&mut h, Key::Delete);
    assert_eq!(probes(&h).len(), 1);
}

#[test]
fn the_property_pane_says_what_a_probe_reads_and_plots_it() {
    let mut h = rc_filter();
    probe_tool(&mut h);
    click_at(&mut h, [9.0, -4.0]);
    assert!(h.query_by_label("Voltage probe").is_some());
    assert!(h.query_by_label("V(out)").is_some());
    // Before a run there is nothing to plot: the status says how to get one.
    h.get_by_label("Plot in Graphs").click();
    h.run();
    assert_eq!(
        h.state().status(),
        Some("Press Play (F5) and probe while it runs, or Run for… (Shift+F5), to see V(out)")
    );
    h.state_mut().run_for(1e-3);
    h.state_mut().wait_for_run();
    h.run();
    h.get_by_label("Plot in Graphs").click();
    h.run();
    let viewer = h.state().waves().expect("results");
    assert!(viewer.trace_names(0).contains(&"V(out)".to_string()));
    // A probe moved off every wire reads nothing and says why.
    h.state_mut()
        .document_mut()
        .change("move", |s| match &mut s.probes[0].kind {
            ProbeKind::Voltage { at, .. } => *at = Point::new(30, 30),
            ProbeKind::Current { .. } => unreachable!(),
        });
    h.run();
    assert!(
        h.query_by_label("This probe is on no wire or pin of a part")
            .is_some()
    );
    // The current probe's pane.
    click_at(&mut h, [4.0, -4.0]);
    assert!(h.query_by_label("Current probe").is_some());
    assert!(h.query_all_by_label("I(R1)").count() >= 1);
    assert!(h.query_by_label("Turn tag").is_none());
}

// ---- Values (9c2) ----

fn tag(h: &Harness<'_, SimfApp>, id: ItemId) -> ProbeTag {
    h.state().probe_tags()[&id].clone()
}

fn value(text: String) -> ProbeTag {
    ProbeTag {
        text,
        state: TagState::Value,
    }
}

fn idle(text: &str) -> ProbeTag {
    ProbeTag {
        text: text.into(),
        state: TagState::Idle,
    }
}

/// The last value of `name` in the first dataset of the last results.
fn last(h: &Harness<'_, SimfApp>, run: usize, name: &str) -> f64 {
    let d = &h.state().simulation().expect("results").runs[run].datasets[0];
    let s = d
        .signals
        .iter()
        .find(|s| s.name.eq_ignore_ascii_case(name))
        .unwrap_or_else(|| panic!("no {name}"));
    *s.values.last().unwrap()
}

fn run_for(h: &mut Harness<'_, SimfApp>, seconds: f64) {
    h.state_mut().run_for(seconds);
    h.state_mut().wait_for_run();
    h.run();
}

fn run(h: &mut Harness<'_, SimfApp>) {
    h.state_mut().run();
    h.state_mut().wait_for_run();
    h.run();
}

/// The Probe tool's two probes on the RC filter: `V(out)` on the wire at (9, -4), and
/// `I(R1)` at R1's first pin (4, -4).
fn rc_probed() -> (Harness<'static, SimfApp>, ItemId, ItemId) {
    let mut h = rc_filter();
    probe_tool(&mut h);
    click_at(&mut h, [9.0, -4.0]);
    click_at(&mut h, [4.0, -4.0]);
    key(&mut h, Key::Escape);
    let s = h.state().document().schematic();
    let (v, i) = (s.probes[0].id, s.probes[1].id);
    (h, v, i)
}

#[test]
fn after_a_run_tags_show_the_end_or_cursor_1_while_the_circuit_is_the_same() {
    let (mut h, v, i) = rc_probed();
    assert_eq!(tag(&h, v), idle("V"));
    assert_eq!(tag(&h, i), idle("I"));
    run_for(&mut h, 1e-3);
    assert_eq!(tag(&h, v), value(engineering(last(&h, 0, "V(out)"), "V")));
    assert_eq!(tag(&h, i), value(engineering(last(&h, 0, "I(R1)"), "A")));
    // The run's first viewer holds the probes, voltages first.
    let viewer = h.state().waves().unwrap();
    assert_eq!(viewer.trace_names(0), ["V(out)", "I(R1)"]);
    // The pane says where it reads: the end of the run, without a cursor.
    h.state_mut().document_mut().select([v]);
    h.run();
    assert!(h.query_by_label_contains("(the end)").is_some());
    assert!(h.query_by_label_contains("(cursor 1)").is_none());
    // Cursor 1 at 0.4 ms: the tags read there, as hovering does.
    assert!(h.state_mut().waves_mut().unwrap().set_cursor(0, 0.4e-3));
    h.run();
    let at = |h: &Harness<'_, SimfApp>, name: &str| {
        let plot = h.state().waves().unwrap().plot();
        let s = plot.signal(name).unwrap();
        let (table, column) = plot.runs[0].table_of(plot.columns(s).0);
        table.value_entering(column, 0.4e-3).unwrap()
    };
    let out = at(&h, "V(out)");
    assert!(out > 0.2 && out < 0.5, "{out}");
    assert!(h.query_by_label_contains("(cursor 1)").is_some());
    assert_eq!(tag(&h, v), value(engineering(out, "V")));
    assert_eq!(tag(&h, i), value(engineering(at(&h, "I(R1)"), "A")));
    // Moving a probe changes no line of the netlist: the values stay.
    h.state_mut()
        .document_mut()
        .change("move", |s| match &mut s.probes[0].kind {
            ProbeKind::Voltage { at, .. } => *at = Point::new(10, -2),
            ProbeKind::Current { .. } => unreachable!(),
        });
    h.run();
    assert_eq!(tag(&h, v), value(engineering(out, "V")));
    assert!(!h.state().values_stale());
    // A value changed: the results are another circuit's.
    h.state_mut().document_mut().change("value", |s| {
        let r1 = s.part_named("R1").unwrap().id;
        s.part_mut(r1).unwrap().value = "2k".into();
    });
    h.run();
    assert_eq!(tag(&h, v), idle("V"));
    assert!(h.state().values_stale());
    // Undone: the circuit that ran, and its values, are back.
    h.state_mut().document_mut().undo();
    h.run();
    assert_eq!(tag(&h, v), value(engineering(out, "V")));
    // Off every wire, it reads nothing: its tag says so.
    h.state_mut()
        .document_mut()
        .change("off", |s| match &mut s.probes[0].kind {
            ProbeKind::Voltage { at, .. } => *at = Point::new(30, 30),
            ProbeKind::Current { .. } => unreachable!(),
        });
    h.run();
    assert_eq!(tag(&h, v).state, TagState::Broken);
}

#[test]
fn op_values_follow_a_moved_part_and_saving_keeps_the_results() {
    let mut h = rc_filter();
    h.state_mut().document_mut().change("op", |s| {
        s.command = ".op".into();
        s.title.clear();
    });
    h.run();
    run(&mut h);
    let currents = |h: &Harness<'_, SimfApp>| -> Vec<[f32; 2]> {
        h.state()
            .values()
            .iter()
            .filter(|l| l.kind == LabelKind::Current)
            .map(|l| l.at)
            .collect()
    };
    // C1's current is written between its pins, (10, 0) and (10, 4).
    assert!(currents(&h).contains(&[10.0, 2.0]), "{:?}", currents(&h));
    // C1 moved right: its wire stretches, no net changes, and its value goes with it.
    let c1 = h
        .state()
        .document()
        .schematic()
        .part_named("C1")
        .unwrap()
        .id;
    h.state_mut().document_mut().change("move", |s| {
        let ids = [c1].into_iter().collect();
        assert!(move_items(
            s,
            &Catalog::new(Vec::new()),
            &ids,
            Point::new(6, 0)
        ));
    });
    h.run();
    assert!(!h.state().values_stale());
    assert!(currents(&h).contains(&[16.0, 2.0]), "{:?}", currents(&h));
    assert!(!currents(&h).contains(&[10.0, 2.0]));
    // Saved under another name, an untitled schematic's title line changes: not its
    // circuit.
    let path = file("saved", "renamed.simf", "");
    h.state_mut().document_mut().save_as(&path).unwrap();
    h.run();
    assert!(!h.state().values_stale());
}

/// divider_pot (5 V over R1 1k and a 10k potentiometer at 0.25) with a voltage probe on
/// `out` (the wiper, at (12, 6)), a current probe on the potentiometer's pin `a`, and
/// `extra` added to the directives (with R1 as `{rr}` when it has one).
fn pot(test: &str, command: &str, extra: &[&str]) -> (Harness<'static, SimfApp>, ItemId, ItemId) {
    let mut document =
        Document::open(repository().join("examples/schematics/divider_pot.simf")).unwrap();
    let path = file(test, "pot.simf", "");
    document.save_as(&path).unwrap();
    let (mut v, mut i) = (None, None);
    document.change("setup", |s| {
        s.command = command.into();
        s.directives.extend(extra.iter().map(|d| d.to_string()));
        if !extra.is_empty() {
            let r1 = s.part_named("R1").unwrap().id;
            s.part_mut(r1).unwrap().value = "{rr}".into();
        }
        let x1 = s.part_named("X1").unwrap().id;
        v = Some(s.add_voltage_probe(Point::new(12, 6), Rotation::R0));
        i = Some(s.add_current_probe(x1, "a"));
    });
    (
        harness(SimfApp::new(document, Vec::new())),
        v.unwrap(),
        i.unwrap(),
    )
}

#[test]
fn an_operating_point_its_first_step_and_a_component_pin_probed_before_the_run() {
    let (mut h, v, i) = pot("op", ".op", &[]);
    run(&mut h);
    // The pin's current was recorded because the probe was there before the run.
    let into_a = last(&h, 0, "I(X1:a)");
    assert!((into_a - 5.0 / 11e3).abs() < 1e-12, "{into_a}");
    assert_eq!(tag(&h, i), value(engineering(into_a, "A")));
    let out = last(&h, 0, "V(out)");
    assert!((out - 5.0 * 2.5e3 / 11e3).abs() < 1e-9, "{out}");
    assert_eq!(tag(&h, v), value(engineering(out, "V")));
    // A probe on a pin no run recorded: no value, and no run starts by itself.
    let x1 = h
        .state()
        .document()
        .schematic()
        .part_named("X1")
        .unwrap()
        .id;
    let mut b = None;
    h.state_mut().document_mut().change("probe", |s| {
        b = Some(s.add_current_probe(x1, "b"));
    });
    h.run();
    assert_eq!(tag(&h, b.unwrap()), idle("I"));
    assert!(!h.state().is_running());
    // A .step: the first run's values, as the operating point's labels.
    let (mut h, v, _) = pot(
        "step",
        ".op",
        &[".param rr=1k", ".step param rr list 1k 3k"],
    );
    run(&mut h);
    let first = last(&h, 0, "V(out)");
    assert!((first - out).abs() < 1e-9, "{first}");
    assert!((last(&h, 1, "V(out)") - first).abs() > 0.1);
    assert_eq!(tag(&h, v), value(engineering(first, "V")));
    // An AC analysis has no single value: the tags stay idle.
    let (mut h, v, i) = pot("ac", ".ac dec 2 1 10", &[]);
    run(&mut h);
    assert!(h.state().simulation().is_some());
    assert_eq!(tag(&h, v), idle("V"));
    assert_eq!(tag(&h, i), idle("I"));
    // The pane says why.
    h.state_mut().document_mut().select([v]);
    h.run();
    assert!(
        h.query_by_label_contains("An AC analysis gives no single value")
            .is_some()
    );
}

#[test]
fn graphs_keep_what_the_user_arranged_and_a_double_click_plots_a_probe() {
    // No probes: the first viewer opens empty, as before.
    let mut h = rc_filter();
    run_for(&mut h, 1e-3);
    assert!(h.state().waves().unwrap().trace_names(0).is_empty());
    // A current probe placed first: voltages still come first.
    let mut h = rc_filter();
    probe_tool(&mut h);
    click_at(&mut h, [4.0, -4.0]);
    click_at(&mut h, [9.0, -4.0]);
    key(&mut h, Key::Escape);
    run_for(&mut h, 1e-3);
    assert_eq!(
        h.state().waves().unwrap().trace_names(0),
        ["V(out)", "I(R1)"]
    );
    // One probe: it is in the first viewer.
    let mut h = rc_filter();
    probe_tool(&mut h);
    click_at(&mut h, [9.0, -4.0]);
    key(&mut h, Key::Escape);
    run_for(&mut h, 1e-3);
    assert_eq!(h.state().waves().unwrap().trace_names(0), ["V(out)"]);
    // A second probe, and a second run: the viewer keeps what it shows.
    probe_tool(&mut h);
    click_at(&mut h, [4.0, -4.0]);
    key(&mut h, Key::Escape);
    run_for(&mut h, 1e-3);
    assert_eq!(h.state().waves().unwrap().trace_names(0), ["V(out)"]);
    // A double click on the new probe's tag (above its pin) plots it.
    let pos = screen(&h, [4.0, -5.5]);
    h.hover_at(pos);
    h.run();
    // Clicks within 0.3 s of the placing ones would count as a triple click.
    for _ in 0..40 {
        h.step();
    }
    for pressed in [true, false, true, false] {
        h.event(eframe::egui::Event::PointerButton {
            pos,
            button: eframe::egui::PointerButton::Primary,
            pressed,
            modifiers: eframe::egui::Modifiers::NONE,
        });
    }
    h.run();
    assert_eq!(
        h.state().waves().unwrap().trace_names(0),
        ["V(out)", "I(R1)"],
        "{:?}",
        h.state().status()
    );
}

#[test]
fn during_a_live_run_tags_show_the_newest_values_and_a_click_plots() {
    let clock = Arc::new(ManualClock::new());
    let (h, v, _) = pot("live", ".tran 0 10m", &[]);
    let mut h = h;
    h.state_mut().set_live_clock(clock.clone());
    h.state_mut().play();
    h.step();
    let start = Instant::now();
    let reached = |h: &Harness<'_, SimfApp>, t: f64| {
        h.state()
            .live_status()
            .is_some_and(|s| s.state == State::Running && s.time >= t)
    };
    // (The run's time starts at the clock's when it begins: only then does the clock go on.)
    for t in [0.0, 1e-3] {
        clock.set(t);
        while !reached(&h, t) {
            assert!(
                start.elapsed() < Duration::from_secs(60),
                "never reached {t} s"
            );
            std::thread::sleep(Duration::from_millis(2));
            h.step();
        }
    }
    for _ in 0..3 {
        std::thread::sleep(Duration::from_millis(5));
        h.step();
    }
    let newest = |h: &Harness<'_, SimfApp>, name: &str| {
        h.state().waves().and_then(|w| w.newest(name)).unwrap()
    };
    assert_eq!(tag(&h, v), value(engineering(newest(&h, "V(out)"), "V")));
    // The first points' viewer holds the probes.
    assert_eq!(
        h.state().waves().unwrap().trace_names(0),
        ["V(out)", "I(X1:a)"]
    );
    // A probe added while the run goes on (the sheet is locked to the pointer, not to
    // the program): a click on it plots it.
    let r1 = h
        .state()
        .document()
        .schematic()
        .part_named("R1")
        .unwrap()
        .id;
    h.state_mut().document_mut().change("probe", |s| {
        s.add_current_probe(r1, "p");
    });
    h.step();
    // R1 stands upright from (10, 0): the tag of its first pin is to the left.
    let pos = screen(&h, [8.5, 0.0]);
    h.hover_at(pos);
    h.step();
    for pressed in [true, false] {
        h.event(eframe::egui::Event::PointerButton {
            pos,
            button: eframe::egui::PointerButton::Primary,
            pressed,
            modifiers: eframe::egui::Modifiers::NONE,
        });
    }
    h.step();
    h.step();
    assert!(
        h.state()
            .waves()
            .unwrap()
            .trace_names(0)
            .contains(&"I(R1)".to_string()),
        "{:?}",
        h.state().status()
    );
    h.state_mut().stop();
    h.state_mut().wait_for_live();
}

#[test]
fn a_click_takes_a_tag_by_the_box_it_was_drawn_in() {
    let (mut h, v, _) = rc_probed();
    // Zoomed out to a quarter: the tag's text keeps its smallest size, so on the sheet
    // the tag grows wider than at the zoom the window opened at.
    let middle = screen(&h, [8.0, -2.0]);
    h.hover_at(middle);
    h.run();
    h.event(eframe::egui::Event::Zoom(0.25));
    h.run();
    // Just past the end of a tag of the default width, along its long side.
    let spot = {
        let app = h.state();
        let s = app.document().schematic();
        let probe = s.probe(v).unwrap();
        let place = probe_place(s, &Catalog::new(Vec::new()), probe).unwrap();
        let (low, high) = place.tag_box(simf_schematic::PROBE_TAG_WIDTH);
        let middle = (low[1] + high[1]) / 2.0;
        if place.out[0] < 0.0 {
            [low[0] - 0.3, middle]
        } else {
            [high[0] + 0.3, middle]
        }
    };
    // Before the run the tag says `V`, narrower than that: the click there takes nothing.
    click_at(&mut h, spot);
    assert_eq!(selected(&h), []);
    // After it, the tag holds a value and is drawn wider: the same click takes the probe.
    run_for(&mut h, 1e-3);
    assert_eq!(tag(&h, v).state, TagState::Value);
    click_at(&mut h, spot);
    assert_eq!(selected(&h), [v]);
}
