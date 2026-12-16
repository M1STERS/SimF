//! Running simulations from the window, driven headless with `egui_kittest`: the
//! command dialog, Run and Stop, problems that point at parts and wires, operating point
//! values on the schematic, probes, and netlists edited as text.

mod common;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eframe::egui::{Event, Key, Modifiers, PointerButton, Pos2, Vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use simf_gui::SimfApp;
use simf_gui::run::{Analysis, LabelKind};
use simf_schematic::{Catalog, Document, Point};

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// A folder of its own for a test, with `name` holding `text`.
fn file(test: &str, name: &str, text: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("simf-gui-running-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    std::fs::write(&path, text).unwrap();
    path
}

fn harness(app: SimfApp) -> Harness<'static, SimfApp> {
    let mut h = Harness::builder()
        .with_size(Vec2::new(1400.0, 1000.0))
        .build_ui_state(|ui, app: &mut SimfApp| app.show(ui), app);
    h.run();
    h
}

fn schematic(test: &str, text: &str) -> Harness<'static, SimfApp> {
    let path = file(test, "sheet.simf", text);
    harness(SimfApp::new(Document::open(&path).unwrap(), Vec::new()))
}

/// Draws frames until the run has ended (as the window does, by polling).
fn until_done(h: &mut Harness<'_, SimfApp>) {
    let start = Instant::now();
    while h.state().is_running() {
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "the run never ended"
        );
        std::thread::sleep(Duration::from_millis(5));
        h.step();
    }
    h.run();
}

fn screen(h: &Harness<'_, SimfApp>, p: [f32; 2]) -> Pos2 {
    let a = h.state().screen_point(Point::new(0, 0)).unwrap();
    let b = h.state().screen_point(Point::new(1, 1)).unwrap();
    a + Vec2::new((b.x - a.x) * p[0], (b.y - a.y) * p[1])
}

fn click_at(h: &mut Harness<'_, SimfApp>, pos: Pos2, modifiers: Modifiers) {
    h.hover_at(pos);
    h.run();
    // Held keys are read from the frame's modifiers, as a window reports them.
    h.event(Event::ModifiersChanged(modifiers));
    for pressed in [true, false] {
        h.event(Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers,
        });
    }
    h.run();
    h.event(Event::ModifiersChanged(Modifiers::NONE));
}

/// 10 V over 1 kΩ and 2 kΩ: `out` is at 6.66667 V, 3.33333 mA flows.
const DIVIDER: &str = r#"format = 1
title = "divider"

[simulation]
command = ".op"

[[part]]
name = "V1"
element = "V"
at = [0, 0]
value = "10"

[[part]]
name = "R1"
element = "R"
at = [6, 0]
value = "1k"

[[part]]
name = "R2"
element = "R"
at = [6, 4]
value = "2k"

[[wire]]
from = [0, 0]
to = [6, 0]

[[label]]
name = "out"
at = [6, 4]

[[ground]]
at = [0, 4]

[[ground]]
at = [6, 8]
"#;

#[test]
fn f5_runs_an_operating_point_whose_values_go_on_the_schematic() {
    let mut h = schematic("op", DIVIDER);
    h.key_press(Key::F5);
    h.step();
    until_done(&mut h);
    let app = h.state();
    assert!(app.problems().is_empty(), "{:?}", app.problems());
    let texts: Vec<(LabelKind, &str)> = app
        .values()
        .iter()
        .map(|l| (l.kind, l.text.as_str()))
        .collect();
    for wanted in [
        (LabelKind::Voltage, "10 V"),
        (LabelKind::Voltage, "6.66667 V"),
        (LabelKind::Current, "3.33333 mA"),
        (LabelKind::Current, "-3.33333 mA"),
    ] {
        assert!(texts.contains(&wanted), "{wanted:?} not in {texts:?}");
    }
    // `out`'s value sits on its net, at R2's top pin (it has no wire).
    let out = app.values().iter().find(|l| l.text == "6.66667 V").unwrap();
    assert_eq!(out.at, [6.0, 4.0]);
    // The input's value sits at the middle of its wire, (0, 0) to (6, 0).
    let input = app.values().iter().find(|l| l.text == "10 V").unwrap();
    assert_eq!(input.at, [3.0, 0.0]);
    assert!(!app.values_stale());
    // A probe on the wire says the operating point's value.
    h.state_mut().probe_at([3.0, 0.0]);
    assert_eq!(h.state().status(), Some("V(n1) = 10 V"));
    // An edit makes them stale until the next run.
    h.state_mut()
        .document_mut()
        .change("value", |s| s.parts[1].value = "2k".into());
    h.run();
    assert!(h.state().values_stale());
}

/// An RC filter run for 5 ms: `out` follows 1 − e^(−t/1 ms).
fn rc_filter() -> Harness<'static, SimfApp> {
    let path = repository().join("examples/schematics/rc_filter.simf");
    harness(SimfApp::new(Document::open(&path).unwrap(), Vec::new()))
}

#[test]
fn a_probe_click_on_a_wire_plots_its_voltage_as_the_cli_computes_it() {
    let mut h = rc_filter();
    h.state_mut().run();
    until_done(&mut h);
    // The Probe tool (key P), then a click on the wire of `out`.
    h.hover_at(screen(&h, [20.0, 20.0]));
    h.key_press(Key::P);
    h.run();
    let pos = screen(&h, [10.0, -2.0]);
    click_at(&mut h, pos, Modifiers::NONE);
    let viewer = h.state().waves().expect("results in the viewer");
    assert_eq!(
        viewer.trace_names(0),
        ["V(out)"],
        "{:?}",
        h.state().status()
    );
    let plot = viewer.plot();
    let s = plot.signal("V(out)").unwrap();
    let gui_last = *plot.runs[0].table.y(s).last().unwrap();
    // The same schematic through the command line's path.
    let path = repository().join("examples/schematics/rc_filter.simf");
    let document = Document::open(&path).unwrap();
    let dir = document.folder();
    let catalog = Catalog::for_folder(&dir, &[]);
    let parsed = simf_schematic::parse(
        document.schematic(),
        &catalog,
        &dir,
        "rc_filter.simf",
        &Default::default(),
    )
    .unwrap();
    let cli = simf_netlist::simulate(&parsed.netlist).unwrap();
    let cli_last = *cli.runs[0].datasets[0]
        .signal("V(out)")
        .unwrap()
        .values
        .last()
        .unwrap();
    assert_eq!(gui_last.to_bits(), cli_last.to_bits());
    assert!(
        (gui_last - (1.0 - (-5.0f64).exp())).abs() < 2e-3,
        "{gui_last}"
    );
    // Alt+click with the Select tool probes too: C1's top pin gives its current.
    h.key_press(Key::S);
    h.run();
    let pos = screen(&h, [10.0, 0.0]);
    click_at(&mut h, pos, Modifiers::ALT);
    let viewer = h.state().waves().unwrap();
    let names: Vec<String> = (0..viewer.pane_count())
        .flat_map(|p| viewer.trace_names(p))
        .collect();
    assert!(
        names.contains(&"I(C1)".to_string()),
        "{names:?} {:?}",
        h.state().status()
    );
    // Hovering the wire after a transient tells its value at the end, or at cursor 1.
    h.hover_at(screen(&h, [10.0, -3.0]));
    h.run();
    assert!(
        h.query_all_by_label_contains("V(out) = 993.")
            .next()
            .is_some()
    );
    assert!(
        h.query_all_by_label_contains("at 5 ms (the end)")
            .next()
            .is_some()
    );
    assert!(h.state_mut().waves_mut().unwrap().set_cursor(0, 1e-3));
    h.hover_at(screen(&h, [10.0, -3.5]));
    h.run();
    // 1 − e^(−1) = 632.1 mV; the run gives 631.9 mV there.
    assert!(
        h.query_all_by_label_contains("V(out) = 631.9")
            .next()
            .is_some()
    );
    assert!(
        h.query_all_by_label_contains("at 1 ms (cursor 1)")
            .next()
            .is_some()
    );
}

#[test]
fn running_again_keeps_the_traces_on_screen() {
    let mut h = rc_filter();
    h.state_mut().run();
    until_done(&mut h);
    h.state_mut().waves_mut().unwrap().add("V(out)").unwrap();
    h.state_mut()
        .document_mut()
        .change("value", |s| s.parts[2].value = "2u".into());
    h.state_mut().run();
    until_done(&mut h);
    let viewer = h.state().waves().unwrap();
    assert_eq!(viewer.trace_names(0), ["V(out)"]);
    // With 2 µF the output is lower at the end: the new results are shown.
    let plot = viewer.plot();
    let last = *plot.runs[0]
        .table
        .y(plot.signal("V(out)").unwrap())
        .last()
        .unwrap();
    assert!((last - (1.0 - (-2.5f64).exp())).abs() < 2e-3, "{last}");
}

#[test]
fn escape_stops_a_long_run_and_the_window_goes_on() {
    let mut h = rc_filter();
    h.state_mut()
        .document_mut()
        .change("command", |s| s.command = ".tran 1n 100".into());
    h.run();
    h.state_mut().run();
    let start = Instant::now();
    while h.state().is_running() && start.elapsed() < Duration::from_millis(300) {
        h.step();
    }
    assert!(h.state().is_running(), "it should still run");
    // The progress bar shows the transient's time.
    assert!(h.query_by_label_contains(".tran: ").is_some());
    h.key_press(Key::Escape);
    h.step();
    until_done(&mut h);
    let status = h.state().status().unwrap().to_string();
    assert!(status.starts_with("Stopped after"), "{status}");
    assert!(h.state().simulation().is_none());
    // The window still runs a simulation.
    h.state_mut()
        .document_mut()
        .change("command", |s| s.command = ".tran 1m".into());
    h.state_mut().run();
    until_done(&mut h);
    assert!(h.state().simulation().is_some());
}

#[test]
fn a_part_with_a_bad_value_is_named_highlighted_and_shown() {
    let text = DIVIDER.replace("value = \"2k\"", "value = \"2kk ohms\"");
    let mut h = schematic("bad", &text);
    h.state_mut().run();
    until_done(&mut h);
    let problems = h.state().problems().to_vec();
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(
        problems[0].message.starts_with("part `R2`: "),
        "{}",
        problems[0].message
    );
    let r2 = h
        .state()
        .document()
        .schematic()
        .part_named("R2")
        .unwrap()
        .id;
    assert!(problems[0].items.contains(&r2));
    // Its line in the Problems list selects it.
    h.get_by_label_contains("error: part `R2`").click();
    h.run();
    assert_eq!(
        h.state()
            .document()
            .selection()
            .iter()
            .copied()
            .collect::<Vec<_>>(),
        [r2]
    );
}

#[test]
fn a_warning_about_a_line_says_what_is_written_there() {
    // In a schematic: the directive, by its number.
    let text = DIVIDER.replace(
        "command = \".op\"",
        "command = \".op\"\ndirectives = [\".options method=modtrap\"]",
    );
    let mut h = schematic("warning", &text);
    h.state_mut().run();
    until_done(&mut h);
    let problems = h.state().problems().to_vec();
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].warning);
    assert!(
        problems[0]
            .message
            .starts_with("directive 1: `method=modtrap`"),
        "{}",
        problems[0].message
    );
    // In a netlist edited as text: its line, to jump to.
    let path = file(
        "warning",
        "w.cir",
        "warning\nV1 a 0 1\nR1 a 0 1k\n.options method=modtrap\n.op\n",
    );
    let mut h = harness(SimfApp::from_path(&path, Vec::new()).unwrap());
    h.state_mut().run();
    until_done(&mut h);
    let problems = h.state().problems().to_vec();
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].warning);
    assert_eq!(problems[0].line, Some(4), "{problems:?}");
}

#[test]
fn a_floating_net_highlights_its_wires() {
    // `mid` reaches ground only through capacitors.
    let text = r#"format = 1

[simulation]
command = ".op"

[[part]]
name = "V1"
element = "V"
at = [0, 0]
value = "1"

[[part]]
name = "C1"
element = "C"
at = [6, 0]
value = "1u"

[[part]]
name = "C2"
element = "C"
at = [10, 4]
value = "1u"

[[wire]]
from = [0, 0]
to = [6, 0]

[[wire]]
from = [6, 4]
to = [10, 4]

[[label]]
name = "mid"
at = [8, 4]

[[ground]]
at = [0, 4]

[[ground]]
at = [10, 8]
"#;
    let mut h = schematic("floating", text);
    h.state_mut().run();
    until_done(&mut h);
    let problems = h.state().problems();
    assert_eq!(problems.len(), 1);
    assert!(
        problems[0].message.contains("`mid`"),
        "{}",
        problems[0].message
    );
    let wire = h.state().document().schematic().wires[1].id;
    assert_eq!(
        problems[0].items.iter().copied().collect::<Vec<_>>(),
        [wire]
    );
}

#[test]
fn the_command_dialog_writes_and_reads_back() {
    let mut h = rc_filter();
    h.state_mut().edit_command();
    h.run();
    let dialog = h.state_mut().command_dialog_mut().unwrap();
    assert_eq!(dialog.fields.analysis, Analysis::Tran);
    assert_eq!(dialog.fields.stop, "5m");
    h.get_by_label("AC sweep").click();
    h.run();
    h.get_by_label("oct").click();
    h.run();
    h.get_by_label("OK").click();
    h.run();
    assert!(h.state_mut().command_dialog_mut().is_none());
    assert_eq!(
        h.state().document().schematic().command,
        ".ac oct 20 1 1meg"
    );
    // Undo takes it back, as any edit.
    h.state_mut().document_mut().undo();
    assert_eq!(h.state().document().schematic().command, ".tran 0 5m");
    // A form the fields do not write is edited as text.
    h.state_mut()
        .document_mut()
        .change("command", |s| s.command = ".tran 0 5m startup".into());
    h.state_mut().edit_command();
    h.run();
    let dialog = h.state_mut().command_dialog_mut().unwrap();
    assert_eq!(dialog.text.as_deref(), Some(".tran 0 5m startup"));
    h.get_by_label("Cancel").click();
    h.run();
    assert!(h.state_mut().command_dialog_mut().is_none());
    // The command dialog's error: a field that is not a number keeps OK disabled.
    h.state_mut().edit_command();
    h.state_mut().command_dialog_mut().unwrap().text = None;
    h.state_mut().command_dialog_mut().unwrap().fields.stop = "soon".into();
    h.run();
    assert!(h.query_by_label_contains("is not a number").is_some());
}

#[test]
fn a_stepped_run_shows_a_family_of_curves() {
    let text = DIVIDER
        .replace("command = \".op\"", "command = \".dc V1 0 10 1\"")
        .replace("value = \"2k\"", "value = \"{r}\"")
        .replace(
            "[[part]]\nname = \"V1\"",
            "directives = [\".param r=2k\", \".step param r list 1k 2k 3k\"]\n\n[[part]]\nname = \"V1\"",
        );
    let mut h = schematic("stepped", &text);
    h.state_mut().run();
    until_done(&mut h);
    assert!(
        h.state().problems().is_empty(),
        "{:?}",
        h.state().problems()
    );
    let plot = h.state().waves().unwrap().plot();
    let labels: Vec<&str> = plot.runs.iter().map(|r| r.label.as_str()).collect();
    assert_eq!(labels, ["r=1000", "r=2000", "r=3000"]);
}

#[test]
fn a_component_pin_current_is_recorded_after_a_probe_asks_for_it() {
    let path = repository().join("examples/schematics/divider_pot.simf");
    let mut h = harness(SimfApp::new(Document::open(&path).unwrap(), Vec::new()));
    h.state_mut().run();
    until_done(&mut h);
    // X1 (the potentiometer) at (10, 4): its pin `a` is at its position, where R1's pin
    // `b` is too; a click a little below it is on X1's side.
    h.state_mut().probe_at([10.0, 4.1]);
    assert!(
        h.state().probed_pins().contains("X1.a"),
        "{:?}",
        h.state().status()
    );
    assert!(h.state().is_running(), "{:?}", h.state().status());
    until_done(&mut h);
    let op = &h.state().simulation().unwrap().runs[0].datasets[0];
    let into_a = op.signal("I(X1:a)").unwrap().values[0];
    // It is R1's current: R1 feeds the potentiometer's top.
    let r1 = op.signal("I(R1)").unwrap().values[0];
    assert!((into_a - r1).abs() < 1e-12, "{into_a} vs {r1}");
    // The run the probe started ends by saying the value (an operating point's).
    let said = h.state().status().unwrap().to_string();
    assert!(said.starts_with("I(X1:a) = "), "{said}");
    // Probing it again says it again, without a run.
    h.state_mut().probe_at([0.0, 6.0]);
    assert_eq!(h.state().status(), Some("That is ground: 0 V"));
    h.state_mut().probe_at([10.0, 4.1]);
    assert!(!h.state().is_running());
    assert_eq!(h.state().status(), Some(said.as_str()));
}

#[test]
fn a_probe_on_a_component_pin_plots_its_current_once_recorded() {
    // The potentiometer of divider_pot under a transient: the probe's run ends with
    // I(X1:a) in the viewer.
    let path = repository().join("examples/schematics/divider_pot.simf");
    let mut document = Document::open(&path).unwrap();
    document.change("command", |s| s.command = ".tran 0 1m".into());
    let mut h = harness(SimfApp::new(document, Vec::new()));
    h.state_mut().run();
    until_done(&mut h);
    h.state_mut().probe_at([10.0, 4.1]);
    until_done(&mut h);
    let viewer = h.state().waves().unwrap();
    let names: Vec<String> = (0..viewer.pane_count())
        .flat_map(|p| viewer.trace_names(p))
        .collect();
    assert!(names.contains(&"I(X1:a)".to_string()), "{names:?}");
}

#[test]
fn a_netlist_opens_as_text_runs_and_marks_its_error_line() {
    let case = repository().join("tests/circuits/tran_rc_step/circuit.cir");
    let mut h = harness(SimfApp::from_path(&case, Vec::new()).unwrap());
    assert!(h.state().text_netlist().is_some());
    h.key_press(Key::F5);
    h.step();
    until_done(&mut h);
    let cli = simf_netlist::simulate(&simf_netlist::parse_file(&case).unwrap()).unwrap();
    let plot = h.state().waves().unwrap().plot();
    assert_eq!(plot.signals.len(), cli.runs[0].datasets[0].signals.len());
    // A mistake on line 3 is marked there.
    let text = "broken\nV1 a 0 1\nR1 a 0\n.op\n";
    h.state_mut().text_netlist_mut().unwrap().text = text.into();
    h.state_mut().run();
    until_done(&mut h);
    let problems = h.state().problems();
    assert_eq!(problems[0].line, Some(3), "{problems:?}");
    assert_eq!(h.state().text_netlist().unwrap().mark, Some(3));
    // The window's title says the text changed.
    assert!(h.state().text_netlist().unwrap().is_dirty());
}

#[test]
fn results_are_saved_as_the_command_line_saves_them() {
    let mut h = rc_filter();
    h.state_mut().run();
    until_done(&mut h);
    let base = file("save", "x.txt", "").with_file_name("results.raw");
    let written = h.state_mut().save_results(&base).unwrap();
    assert_eq!(written, std::slice::from_ref(&base));
    let raw = simf_io::read_raw_file(&base).unwrap();
    assert_eq!(raw.len(), 1);
    assert!(raw[0].plotname.contains("Transient"));
}

#[test]
fn results_of_another_schematic_are_neither_probed_nor_hovered() {
    let mut h = rc_filter();
    h.state_mut().run();
    until_done(&mut h);
    // An edit: the net names may have changed, so the old results are not used.
    h.state_mut()
        .document_mut()
        .change("value", |s| s.parts[2].value = "2u".into());
    h.run();
    h.state_mut().probe_at([10.0, -2.0]);
    let viewer = h.state().waves().unwrap();
    assert!(
        viewer.trace_names(0).is_empty(),
        "{:?}",
        viewer.trace_names(0)
    );
    let said = h.state().status().unwrap();
    assert!(said.contains("changed since the last run"), "{said}");
    h.hover_at(screen(&h, [10.0, -3.0]));
    h.run();
    assert!(h.query_all_by_label_contains("V(out) = ").next().is_none());
    // Another schematic, with a net `out` too: the viewer stays, its values are not
    // this schematic's.
    let other = repository().join("examples/schematics/divider_pot.simf");
    h.state_mut().open(&other);
    h.run();
    assert!(h.state().waves().is_some());
    h.state_mut().probe_at([12.0, 6.0]);
    assert!(h.state().waves().unwrap().trace_names(0).is_empty());
    h.hover_at(screen(&h, [12.0, 6.0]));
    h.run();
    assert!(h.query_all_by_label_contains("V(out) = ").next().is_none());
}

#[test]
fn undo_in_a_text_netlist_takes_back_the_typing() {
    let path = file("undo", "u.cir", "undo\nV1 a 0 1\nR1 a 0 1k\n.op\n");
    let mut h = harness(SimfApp::from_path(&path, Vec::new()).unwrap());
    h.get_by_role(eframe::egui::accesskit::Role::MultilineTextInput)
        .click();
    h.run();
    h.get_by_role(eframe::egui::accesskit::Role::MultilineTextInput)
        .type_text("x");
    h.run();
    assert!(h.state().text_netlist().unwrap().text.contains('x'));
    h.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    h.run();
    assert_eq!(
        h.state().text_netlist().unwrap().text,
        "undo\nV1 a 0 1\nR1 a 0 1k\n.op\n"
    );
}

#[test]
fn a_probed_pin_the_part_no_longer_has_is_forgotten() {
    let path = repository().join("examples/schematics/divider_pot.simf");
    let mut h = harness(SimfApp::new(Document::open(&path).unwrap(), Vec::new()));
    h.state_mut().run();
    until_done(&mut h);
    // The potentiometer's wiper, at (12, 6).
    h.state_mut().probe_at([12.0, 6.0]);
    until_done(&mut h);
    assert!(
        h.state().probed_pins().contains("X1.wiper"),
        "{:?}",
        h.state().status()
    );
    // X1 becomes a thermistor, which has no pin `wiper`: the run goes on without it.
    h.state_mut().document_mut().change("component", |s| {
        let x1 = s.parts.iter_mut().find(|p| p.name == "X1").unwrap();
        x1.kind = simf_schematic::PartKind::Component("ntc".into());
        x1.parameters.clear();
    });
    h.state_mut().run();
    until_done(&mut h);
    let errors: Vec<_> = h.state().problems().iter().filter(|p| !p.warning).collect();
    assert!(errors.is_empty(), "{errors:?}");
}

#[test]
fn a_probe_says_so_when_nothing_could_run() {
    let path = repository().join("examples/schematics/divider_pot.simf");
    let mut h = harness(SimfApp::new(Document::open(&path).unwrap(), Vec::new()));
    h.state_mut().run();
    until_done(&mut h);
    // A second label on `out`: the schematic has a mistake, so nothing can run.
    h.state_mut().document_mut().change("label", |s| {
        s.add_label("vout", Point::new(12, 6));
    });
    h.state_mut().probe_at([10.0, 4.1]);
    assert!(!h.state().is_running());
    let said = h.state().status().unwrap();
    assert!(!said.starts_with("Running again"), "{said}");
}

#[test]
fn values_are_placed_on_the_schematic_that_ran() {
    let mut h = schematic("snapshot", DIVIDER);
    h.state_mut().run();
    // Edited while it runs, then taken back once it has ended.
    h.state_mut()
        .document_mut()
        .change("delete", |s| s.wires.clear());
    until_done(&mut h);
    assert!(h.state().values_stale());
    h.state_mut().document_mut().undo();
    h.run();
    assert!(!h.state().values_stale());
    let input = h
        .state()
        .values()
        .iter()
        .find(|l| l.text == "10 V")
        .unwrap();
    assert_eq!(input.at, [3.0, 0.0]);
}

#[test]
fn ground_named_in_a_message_is_not_highlighted() {
    // V2 on top of V1: a loop of voltage sources between `n1` and `0`.
    let text = DIVIDER.replace(
        "[[part]]\nname = \"R1\"",
        "[[part]]\nname = \"V2\"\nelement = \"V\"\nat = [0, 0]\nvalue = \"5\"\n\n[[part]]\nname = \"R1\"",
    );
    let mut h = schematic("loop", &text);
    h.state_mut().run();
    until_done(&mut h);
    let problems = h.state().problems().to_vec();
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(
        problems[0].message.contains("`0`"),
        "{}",
        problems[0].message
    );
    // R2 is only on ground (and `out`): it is not what the message is about.
    let r2 = h
        .state()
        .document()
        .schematic()
        .part_named("R2")
        .unwrap()
        .id;
    assert!(!problems[0].items.contains(&r2), "{problems:?}");
}

#[test]
fn a_waveform_file_opened_after_a_run_is_not_probed() {
    let mut h = rc_filter();
    h.state_mut().run();
    until_done(&mut h);
    // A file with a `V(out)` of its own, from another circuit.
    let raw = common::raw("tran_rc_step");
    h.state_mut().open_waves(&raw);
    h.run();
    h.state_mut().probe_at([10.0, -2.0]);
    assert!(h.state().waves().unwrap().trace_names(0).is_empty());
    let said = h.state().status().unwrap();
    assert!(said.contains("shows a waveform file"), "{said}");
    h.hover_at(screen(&h, [10.0, -3.0]));
    h.run();
    assert!(h.query_all_by_label_contains("V(out) = ").next().is_none());
}

/// A PWM source driving a red LED through 220 Ω.
const LED_PWM: &str = r#"format = 1

[simulation]
command = ".tran 0 4m"

[[part]]
name = "V1"
element = "V"
at = [0, 0]
value = "PULSE(0 5 0 1u 1u 0.5m 1m)"

[[part]]
name = "R1"
element = "R"
at = [4, -4]
rotation = 270
value = "220"

[[part]]
name = "XLED"
component = "led"
at = [10, -4]

[[wire]]
from = [0, 0]
to = [4, -4]

[[wire]]
from = [8, -4]
to = [10, -4]

[[ground]]
at = [0, 4]

[[ground]]
at = [10, 0]
"#;

#[test]
fn an_led_s_current_is_recorded_without_a_probe() {
    let mut h = schematic("led", LED_PWM);
    h.state_mut().run();
    until_done(&mut h);
    let gui = h.state().simulation().expect("results");
    let gui = gui.runs[0].datasets[0]
        .signal("I(XLED:a)")
        .expect("recorded");
    // The command line records it when asked to.
    let path = file("led", "sheet.simf", LED_PWM);
    let document = Document::open(&path).unwrap();
    let dir = document.folder();
    let catalog = Catalog::for_folder(&dir, &[]);
    let options = simf_netlist::ParseOptions {
        pin_currents: vec!["XLED.a".into()],
        ..Default::default()
    };
    let parsed =
        simf_schematic::parse(document.schematic(), &catalog, &dir, "sheet.simf", &options)
            .unwrap();
    let cli = simf_netlist::simulate(&parsed.netlist).unwrap();
    let cli = cli.runs[0].datasets[0].signal("I(XLED:a)").unwrap();
    assert_eq!(gui.values.len(), cli.values.len());
    assert!(
        gui.values
            .iter()
            .zip(&cli.values)
            .all(|(a, b)| a.to_bits() == b.to_bits())
    );
    // On: about (5 − 1.85) / 220 = 14 mA into the anode; off: nothing.
    let peak = gui.values.iter().copied().fold(f64::MIN, f64::max);
    assert!((12e-3..16e-3).contains(&peak), "{peak}");
    // A click on the anode's pin plots it at once: no run again.
    h.state_mut().probe_at([10.0, -4.0]);
    assert!(!h.state().is_running());
    let names = h.state().waves().unwrap().trace_names(0);
    assert!(names.contains(&"I(XLED:a)".to_string()), "{names:?}");
}
