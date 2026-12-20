//! Meters on the sheet: DC and AC voltmeters and ammeters, read against arithmetic, the
//! command line's own results, and what their faces show before, during and after a
//! run.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::Vec2;
use egui_kittest::Harness;
use simf_gui::run::{ManualClock, State};
use simf_gui::waves::scale::engineering;
use simf_gui::{MeterFace, SimfApp, TagState};
use std::collections::BTreeSet;

use simf_schematic::{Catalog, Document, ItemId, Point, move_items};

fn folder(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("simf-gui-meters-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn harness(app: SimfApp) -> Harness<'static, SimfApp> {
    let mut h = Harness::builder()
        .with_size(Vec2::new(1400.0, 1000.0))
        .with_step_dt(0.05)
        .build_ui_state(|ui, app: &mut SimfApp| app.show(ui), app);
    h.run();
    h
}

/// A schematic from its text, saved in its own folder.
fn open(test: &str, text: &str) -> Harness<'static, SimfApp> {
    let path = folder(test).join("circuit.simf");
    std::fs::write(&path, text).unwrap();
    harness(SimfApp::new(Document::open(&path).unwrap(), Vec::new()))
}

/// The head of a schematic: its command, and a source V1 at (0, 0) (pins (0, 0) and
/// (0, 4), grounded) whose top is wired to (10, 0).
fn head(command: &str, source: &str) -> String {
    format!(
        "format = 1\n[simulation]\ncommand = \"{command}\"\n\
         [[part]]\nname = \"V1\"\nelement = \"V\"\nat = [0, 0]\nvalue = \"{source}\"\n\
         [[ground]]\nat = [0, 4]\n\
         [[wire]]\nfrom = [0, 0]\nto = [10, 0]\n"
    )
}

/// A part of the schematic text.
fn part(name: &str, what: &str, at: [i32; 2], extra: &str) -> String {
    format!(
        "[[part]]\nname = \"{name}\"\n{what}\nat = [{}, {}]\n{extra}",
        at[0], at[1]
    )
}

fn wire(from: [i32; 2], to: [i32; 2]) -> String {
    format!(
        "[[wire]]\nfrom = [{}, {}]\nto = [{}, {}]\n",
        from[0], from[1], to[0], to[1]
    )
}

fn ground(at: [i32; 2]) -> String {
    format!("[[ground]]\nat = [{}, {}]\n", at[0], at[1])
}

/// The divider: R1 from (10, 0) to (10, 4), R2 from (10, 4) to (10, 8) to ground,
/// the net `mid` between them; a meter `X1` of `component` at (12, 2), its `+` pin
/// (12, 4) wired to `mid` and its `−` pin (20, 4) to ground.
fn divider(command: &str, source: &str, component: &str, parameters: &str) -> String {
    let meter = if parameters.is_empty() {
        String::new()
    } else {
        format!("parameters = {{ {parameters} }}\n")
    };
    head(command, source)
        + &part("R1", "element = \"R\"\nvalue = \"1k\"", [10, 0], "")
        + &part("R2", "element = \"R\"\nvalue = \"1k\"", [10, 4], "")
        + &ground([10, 8])
        + "[[label]]\nname = \"mid\"\nat = [10, 4]\n"
        + &part(
            "X1",
            &format!("component = \"{component}\""),
            [12, 2],
            &meter,
        )
        + &wire([10, 4], [12, 4])
        + &ground([20, 4])
}

/// The series loop: R1 from (10, 0) to (10, 4), an ammeter `X1` of `component` at
/// (10, 2) (or mirrored at (18, 2), its pins the other way round), R2 from (18, 4) to
/// (18, 8) to ground.
fn series(command: &str, source: &str, component: &str, mirrored: bool, extra: &str) -> String {
    let meter = if mirrored {
        part(
            "X1",
            &format!("component = \"{component}\"\nmirror = true"),
            [18, 2],
            extra,
        )
    } else {
        part(
            "X1",
            &format!("component = \"{component}\""),
            [10, 2],
            extra,
        )
    };
    head(command, source)
        + &part("R1", "element = \"R\"\nvalue = \"1k\"", [10, 0], "")
        + &meter
        + &part("R2", "element = \"R\"\nvalue = \"1k\"", [18, 4], "")
        + &ground([18, 8])
}

fn run(h: &mut Harness<'_, SimfApp>) {
    h.state_mut().run();
    h.state_mut().wait_for_run();
    h.run();
    assert!(
        h.state().problems().is_empty(),
        "{:?}",
        h.state().problems()
    );
}

fn run_for(h: &mut Harness<'_, SimfApp>, seconds: f64) {
    h.state_mut().run_for(seconds);
    h.state_mut().wait_for_run();
    h.run();
    assert!(
        h.state().problems().is_empty(),
        "{:?}",
        h.state().problems()
    );
}

/// The reading of meter `name`, which must have one.
fn reading(h: &Harness<'_, SimfApp>, name: &str) -> (f64, String) {
    h.state()
        .meter_reading(name)
        .expect("a meter")
        .unwrap_or_else(|why| panic!("{name} has no reading: {why}"))
}

/// Why meter `name` has no reading.
fn no_reading(h: &Harness<'_, SimfApp>, name: &str) -> String {
    match h.state().meter_reading(name).expect("a meter") {
        Ok(r) => panic!("{name} reads {r:?}"),
        Err(why) => why,
    }
}

fn id(h: &Harness<'_, SimfApp>, name: &str) -> ItemId {
    h.state()
        .document()
        .schematic()
        .part_named(name)
        .unwrap()
        .id
}

fn face(h: &Harness<'_, SimfApp>, name: &str) -> MeterFace {
    h.state().meter_faces()[&id(h, name)].clone()
}

fn assert_close(value: f64, expected: f64, tolerance: f64) {
    assert!(
        (value - expected).abs() <= tolerance,
        "{value} is not {expected} (±{tolerance})"
    );
}

/// The values of `name` in the first dataset of the first run.
fn signal(h: &Harness<'_, SimfApp>, name: &str) -> (Vec<f64>, Vec<f64>) {
    let d = &h.state().simulation().expect("results").runs[0].datasets[0];
    let s = d.signal(name).unwrap_or_else(|| panic!("no {name}"));
    (d.axis.as_ref().unwrap().values.clone(), s.values.clone())
}

#[test]
fn a_dc_voltmeter_reads_a_divider_before_and_after_a_run() {
    let mut h = open("divider", &divider(".op", "5", "dc_voltmeter", ""));
    // Before a run: dashes, weak, and the reason.
    assert_eq!(
        face(&h, "X1"),
        MeterFace {
            text: "– – –".into(),
            state: TagState::Idle,
            display: [[1.5, 0.5], [6.5, 2.5]],
        }
    );
    assert_eq!(no_reading(&h, "X1"), "Press Play (F5) to see its reading");
    // The operating point.
    run(&mut h);
    let (value, over) = reading(&h, "X1");
    assert_close(value, 2.5, 1e-9);
    assert_eq!(over, "at the operating point");
    assert_eq!(face(&h, "X1").text, engineering(value, "V"));
    assert_eq!(face(&h, "X1").state, TagState::Value);
    // A transient: the mean over the last 100 ms, at the end and at cursor 1.
    run_for(&mut h, 0.3);
    h.state_mut().waves_mut().unwrap().add("V(mid)").unwrap();
    let (value, over) = reading(&h, "X1");
    assert_close(value, 2.5, 1e-9);
    assert_eq!(
        over,
        "mean over the last 100 ms, ending at 300 ms (the end)"
    );
    assert!(h.state_mut().waves_mut().unwrap().set_cursor(0, 0.15));
    let (value, over) = reading(&h, "X1");
    assert_close(value, 2.5, 1e-9);
    assert_eq!(
        over,
        "mean over the last 100 ms, ending at 150 ms (cursor 1)"
    );
    // A cursor before 100 ms: the window is cut at the start, and says so.
    assert!(h.state_mut().waves_mut().unwrap().set_cursor(0, 0.04));
    let (_, over) = reading(&h, "X1");
    assert_eq!(
        over,
        "mean over the 40 ms from the start (shorter than its window, 100 ms), ending at 40 ms (cursor 1)"
    );
}

#[test]
fn a_loaded_voltmeter_changes_the_circuit_it_reads() {
    // rin = 1k across R2: 5 · 500 / 1500.
    let mut h = open(
        "loaded",
        &divider(".op", "5", "dc_voltmeter", "rin = \"1k\""),
    );
    run(&mut h);
    assert_close(reading(&h, "X1").0, 5.0 / 3.0, 1e-9);
}

#[test]
fn an_ideal_voltmeter_adds_nothing_to_the_circuit() {
    let mut h = open(
        "ideal",
        &divider(
            ".tran 0 10m",
            "PULSE(0 5 0 1u 1u 2m 4m)",
            "dc_voltmeter",
            "",
        ),
    );
    run(&mut h);
    let with = signal(&h, "V(mid)");
    let x1 = id(&h, "X1");
    h.state_mut().document_mut().change("remove", |s| {
        s.remove(x1);
    });
    run(&mut h);
    let without = signal(&h, "V(mid)");
    let bits = |v: &[f64]| v.iter().map(|x| x.to_bits()).collect::<Vec<_>>();
    assert_eq!(bits(&with.0), bits(&without.0));
    assert_eq!(bits(&with.1), bits(&without.1));
}

#[test]
fn a_dc_ammeter_reads_the_current_in_at_plus() {
    let mut h = open("series", &series(".op", "5", "dc_ammeter", false, ""));
    run(&mut h);
    assert_close(reading(&h, "X1").0, 2.5e-3, 1e-12);
    assert_eq!(face(&h, "X1").text, engineering(reading(&h, "X1").0, "A"));
    // Turned round, it reads the current going in at −.
    let mut h = open("reversed", &series(".op", "5", "dc_ammeter", true, ""));
    run(&mut h);
    assert_close(reading(&h, "X1").0, -2.5e-3, 1e-12);
    // rin = 1k in series: 5 V over 3k.
    let mut h = open(
        "shunt",
        &series(
            ".op",
            "5",
            "dc_ammeter",
            false,
            "parameters = { rin = \"1k\" }\n",
        ),
    );
    run(&mut h);
    assert_close(reading(&h, "X1").0, 5.0 / 3e3, 1e-12);
}

#[test]
fn ac_meters_read_the_rms_of_a_sine_and_dc_meters_its_offset() {
    // 1 V amplitude at 50 Hz on 2 V, steps of at most 20 µs; an AC and a DC voltmeter
    // on `mid` (half of it).
    // X2 at (12, 6): its + pin (12, 8) wired up to X1's (12, 4), its − pin (20, 8)
    // to X1's, on ground.
    let mut text = divider(".tran 0 0.2 0 20u", "SIN(2 2 50)", "ac_voltmeter", "");
    text += &part("X2", "component = \"dc_voltmeter\"", [12, 6], "");
    text += &wire([12, 8], [12, 4]);
    text += &wire([20, 8], [20, 4]);
    let mut h = open("sine", &text);
    run(&mut h);
    // mid = 1 + 1·sin: AC reads 1/√2, DC reads 1.
    let (ac, over) = reading(&h, "X1");
    assert_close(ac, std::f64::consts::FRAC_1_SQRT_2, 1e-3);
    assert_eq!(
        over,
        "RMS of the AC part over the last 100 ms, ending at 200 ms (the end)"
    );
    assert_close(reading(&h, "X2").0, 1.0, 1e-3);
    assert_eq!(face(&h, "X1").text, engineering(ac, "V"));
    // At cursor 1, 150 ms: five whole periods again.
    h.state_mut().waves_mut().unwrap().add("V(mid)").unwrap();
    assert!(h.state_mut().waves_mut().unwrap().set_cursor(0, 0.15));
    assert_close(reading(&h, "X1").0, std::f64::consts::FRAC_1_SQRT_2, 1e-3);
    // An AC ammeter in series with 2k: 0.5 mA amplitude → 0.35355 mA.
    let mut h = open(
        "sine-current",
        &series(".tran 0 0.2 0 20u", "SIN(0 1 50)", "ac_ammeter", false, ""),
    );
    run(&mut h);
    assert_close(
        reading(&h, "X1").0,
        0.5e-3 * std::f64::consts::FRAC_1_SQRT_2,
        1e-6,
    );
}

#[test]
fn a_dc_voltmeter_reads_the_mean_of_a_pwm() {
    // 0 to 5 V, 1 ms period, high 0.249 ms + half of each 1 µs edge: 25 %, 1.25 V.
    let mut h = open(
        "pwm",
        &divider(
            ".tran 0 0.2 0 10u",
            "PULSE(0 5 0 1u 1u 0.249m 1m)",
            "dc_voltmeter",
            "",
        )
        .replace(
            "[[wire]]\nfrom = [10, 4]\nto = [12, 4]\n",
            "[[wire]]\nfrom = [10, 0]\nto = [12, 0]\n[[wire]]\nfrom = [12, 0]\nto = [12, 4]\n",
        ),
    );
    run(&mut h);
    assert_close(reading(&h, "X1").0, 1.25, 1e-9);
}

#[test]
fn a_voltmeter_on_a_net_of_its_own_says_so() {
    // X1's + pin is wired to nothing.
    let text = divider(".op", "5", "dc_voltmeter", "")
        .replace("[[wire]]\nfrom = [10, 4]\nto = [12, 4]\n", "");
    let mut h = open("alone", &text);
    assert_eq!(face(&h, "X1").state, TagState::Broken);
    assert_eq!(no_reading(&h, "X1"), "Its + pin connects to nothing");
    // The circuit still runs, and the meter still says why it reads nothing.
    run(&mut h);
    assert_eq!(no_reading(&h, "X1"), "Its + pin connects to nothing");
}

#[test]
fn readings_go_stale_with_the_circuit_not_with_a_move() {
    let mut h = open("stale", &divider(".op", "5", "dc_voltmeter", ""));
    run(&mut h);
    // A move of the meter and its ground, its wire following, changes nothing in the
    // circuit.
    let x1 = id(&h, "X1");
    let earth = h
        .state()
        .document()
        .schematic()
        .grounds
        .iter()
        .find(|g| g.at == Point::new(20, 4))
        .unwrap()
        .id;
    let catalog = Catalog::new(Vec::new());
    h.state_mut().document_mut().change("move", |s| {
        assert!(move_items(
            s,
            &catalog,
            &BTreeSet::from([x1, earth]),
            Point::new(4, 6)
        ));
    });
    h.run();
    assert_close(reading(&h, "X1").0, 2.5, 1e-9);
    // A value changes it: stale until it runs again.
    let r2 = id(&h, "R2");
    h.state_mut().document_mut().change("value", |s| {
        s.part_mut(r2).unwrap().value = "3k".into();
    });
    h.run();
    assert_eq!(
        no_reading(&h, "X1"),
        "The circuit changed since the last run: run it again"
    );
    assert_eq!(face(&h, "X1").state, TagState::Idle);
    run(&mut h);
    assert_close(reading(&h, "X1").0, 3.75, 1e-9);
}

#[test]
fn an_ac_analysis_and_a_sweep_and_a_step() {
    // .ac: no single value.
    let mut h = open("ac", &divider(".ac dec 5 1 1k", "AC 1", "dc_voltmeter", ""));
    run(&mut h);
    assert!(no_reading(&h, "X1").starts_with("An AC analysis gives no single value"));
    assert_eq!(face(&h, "X1").state, TagState::Idle);
    // .dc: a DC meter reads at the end of the sweep, an AC meter needs a transient.
    let mut text = divider(".dc V1 0 4 1", "0", "dc_voltmeter", "");
    text += &part("X2", "component = \"ac_voltmeter\"", [12, 6], "");
    text += &wire([12, 8], [12, 4]);
    text += &ground([20, 8]);
    let mut h = open("dc", &text);
    run(&mut h);
    let (value, at) = reading(&h, "X1");
    assert_close(value, 2.0, 1e-9);
    assert!(at.ends_with("(the end)"), "{at}");
    assert!(no_reading(&h, "X2").starts_with("An AC meter reads a run in time"));
    // .step: the first run's value.
    let text = divider(".op", "5", "dc_voltmeter", "")
        .replace(
            "value = \"1k\"\nat = [10, 4]",
            "value = \"{rr}\"\nat = [10, 4]",
        )
        .replace(
            "[simulation]\n",
            "[simulation]\ndirectives = [\".step param rr list 3k 1k\"]\n",
        );
    let mut h = open("step", &text);
    run(&mut h);
    assert_close(reading(&h, "X1").0, 3.75, 1e-9);
}

#[test]
fn during_a_live_run_faces_show_the_window_and_go_idle_after_stop() {
    let clock = Arc::new(ManualClock::new());
    let mut h = open(
        "live",
        &divider(
            ".tran 0 1",
            "PULSE(0 5 0 1u 1u 0.249m 1m)",
            "dc_voltmeter",
            "",
        )
        .replace(
            "[[wire]]\nfrom = [10, 4]\nto = [12, 4]\n",
            "[[wire]]\nfrom = [10, 0]\nto = [12, 0]\n[[wire]]\nfrom = [12, 0]\nto = [12, 4]\n",
        ),
    );
    h.state_mut().set_live_clock(clock.clone());
    h.state_mut().play();
    running(&mut h);
    let start = Instant::now();
    let mut t = 0.0;
    while t < 0.12 {
        t += 0.004;
        clock.set(t);
        while !h
            .state()
            .live_status()
            .is_some_and(|s| s.state == State::Running && s.time >= t)
        {
            assert!(start.elapsed() < Duration::from_secs(120), "stuck at {t}");
            std::thread::sleep(Duration::from_millis(1));
            h.step();
        }
    }
    for _ in 0..3 {
        std::thread::sleep(Duration::from_millis(5));
        h.step();
    }
    let (value, over) = reading(&h, "X1");
    assert_eq!(over, "mean over the last 100 ms");
    // The window ends wherever the run is, mid-period: within a period's share.
    assert_close(value, 1.25, 5.0 * 1e-3 / 0.1);
    assert_eq!(face(&h, "X1").text, engineering(value, "V"));
    assert_eq!(face(&h, "X1").state, TagState::Value);
    // A click on it plots what it reads: its + net (its − is ground).
    assert!(h.state().waves().unwrap().trace_names(0).is_empty());
    let pos = screen(&h, [16.0, 3.5]);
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
    let traces = h.state().waves().unwrap().trace_names(0);
    assert_eq!(traces.len(), 1, "{traces:?} {:?}", h.state().status());
    assert!(traces[0].starts_with("V("), "{traces:?}");
    h.state_mut().stop();
    h.state_mut().wait_for_live();
    h.run();
    assert_eq!(face(&h, "X1").state, TagState::Idle);
    assert_eq!(no_reading(&h, "X1"), "Press Play (F5) to see its reading");
}

#[test]
fn a_meter_saves_and_its_export_reads_the_same_in_the_cli() {
    // X1 a DC and X2 an AC voltmeter on `mid`, both over 50 ms.
    let mut text = divider(
        ".tran 0 0.2 0 20u",
        "SIN(2 2 50)",
        "dc_voltmeter",
        "window = \"50m\"",
    );
    text += &part(
        "X2",
        "component = \"ac_voltmeter\"",
        [12, 6],
        "parameters = { window = \"50m\" }\n",
    );
    text += &wire([12, 8], [12, 4]);
    text += &ground([20, 8]);
    let mut h = open("export", &text);
    // Saved and opened again: the same part and parameters.
    let path = folder("export-saved").join("saved.simf");
    h.state_mut().document_mut().save_as(&path).unwrap();
    let again = Document::open(&path).unwrap();
    let x1 = again.schematic().part_named("X1").unwrap();
    assert_eq!(x1.parameters.get("window").map(String::as_str), Some("50m"));
    run(&mut h);
    let (value, over) = reading(&h, "X1");
    assert_eq!(over, "mean over the last 50 ms, ending at 200 ms (the end)");
    let (rms, _) = reading(&h, "X2");
    // The exported netlist, run as `simf run` runs a file (`simf_netlist::simulate`, in
    // this process); its mean and AC RMS over the last 50 ms, worked out here.
    let cir = folder("export-cir").join("circuit.cir");
    h.state_mut().export_netlist_to(&cir).unwrap();
    let text = std::fs::read_to_string(&cir).unwrap();
    assert!(text.contains("dc_voltmeter window=50m"), "{text}");
    let cli = simf_netlist::simulate(&simf_netlist::parse_file(&cir).unwrap()).unwrap();
    let d = &cli.runs[0].datasets[0];
    let t = &d.axis.as_ref().unwrap().values;
    let v = &d.signal("V(mid)").unwrap().values;
    let end = *t.last().unwrap();
    let start = end - 50e-3;
    // The straight pieces inside the window, the first cut at its start.
    let pieces: Vec<(f64, f64, f64)> = (1..t.len())
        .filter(|&k| t[k] > start)
        .map(|k| {
            let (t0, t1) = (t[k - 1], t[k]);
            if t0 < start {
                let va = v[k - 1] + (v[k] - v[k - 1]) * (start - t0) / (t1 - t0);
                (t1 - start, va, v[k])
            } else {
                (t1 - t0, v[k - 1], v[k])
            }
        })
        .collect();
    let mean = pieces
        .iter()
        .map(|(h, a, b)| 0.5 * (a + b) * h)
        .sum::<f64>()
        / 50e-3;
    let square = pieces
        .iter()
        .map(|(h, a, b)| {
            let (a, b) = (a - mean, b - mean);
            h * (a * a + a * b + b * b) / 3.0
        })
        .sum::<f64>()
        / 50e-3;
    assert_close(value, mean, 1e-12);
    assert_close(rms, square.sqrt(), 1e-12);
    // 2.5 periods of the sine on 1 V: not 1, as a window of whole periods would read.
    assert!((value - 1.0).abs() > 1e-3, "{value}");
}

#[test]
fn hover_and_the_property_pane_say_what_a_meter_reads_and_a_double_click_plots_it() {
    let mut h = open(
        "pane",
        &divider(".tran 0 0.2 0 20u", "5", "dc_voltmeter", ""),
    );
    run(&mut h);
    let x1 = id(&h, "X1");
    h.state_mut().document_mut().select([x1]);
    h.run();
    use egui_kittest::kittest::Queryable;
    assert!(h.query_by_label("Reading").is_some());
    assert!(
        h.query_by_label_contains("mean over the last 100 ms, ending at 200 ms (the end)")
            .is_some()
    );
    h.get_by_label("Plot in Graphs").click();
    h.run();
    assert_eq!(
        h.state().waves().unwrap().trace_names(0),
        ["V(mid)"],
        "{:?}",
        h.state().status()
    );
    // The pointer over its display says what it reads.
    h.state_mut().document_mut().clear_selection();
    let pos = screen(&h, [16.0, 3.5]);
    h.hover_at(pos);
    h.run();
    assert!(
        h.query_all_by_label_contains(
            "DC voltmeter X1: 2.5 V, mean over the last 100 ms, ending at 200 ms (the end)"
        )
        .next()
        .is_some()
    );
    // A double click on it plots it in an emptied viewer.
    h.state_mut().waves_mut().unwrap().remove_trace(0, 0);
    for _ in 0..10 {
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
        ["V(mid)"],
        "{:?}",
        h.state().status()
    );
}

/// Where the sheet point `p` (grid units, fractions allowed) is on the screen.
fn screen(h: &Harness<'_, SimfApp>, p: [f32; 2]) -> eframe::egui::Pos2 {
    let a = h.state().screen_point(Point::new(0, 0)).unwrap();
    let b = h.state().screen_point(Point::new(1, 1)).unwrap();
    a + Vec2::new((b.x - a.x) * p[0], (b.y - a.y) * p[1])
}

#[test]
fn a_voltmeter_between_two_nets_an_ac_meter_at_an_operating_point_and_both_pins_on_one_net() {
    // X2 from the top (5 V) to `mid` (2.5 V), by a wire and a label; X3 with both pins
    // on `mid`; X4 an AC voltmeter on `mid`, at an operating point.
    let mut text = divider(".op", "5", "dc_voltmeter", "");
    text += &part("X2", "component = \"dc_voltmeter\"", [12, -4], "");
    text += &wire([10, 0], [12, 0]);
    text += &wire([12, 0], [12, -2]);
    text += "[[label]]\nname = \"mid\"\nat = [20, -2]\n";
    text += &part("X3", "component = \"dc_voltmeter\"", [30, 0], "");
    text += "[[label]]\nname = \"mid\"\nat = [30, 2]\n[[label]]\nname = \"mid\"\nat = [38, 2]\n";
    text += &part("X4", "component = \"ac_voltmeter\"", [30, 6], "");
    text += "[[label]]\nname = \"mid\"\nat = [30, 8]\n";
    text += &ground([38, 8]);
    let mut h = open("between", &text);
    run(&mut h);
    assert_close(reading(&h, "X1").0, 2.5, 1e-9);
    // V(top) − V(mid), not their sum.
    assert_close(reading(&h, "X2").0, 2.5, 1e-9);
    assert_eq!(
        reading(&h, "X3"),
        (0.0, "at the operating point".to_string())
    );
    assert_eq!(
        reading(&h, "X4"),
        (0.0, "at the operating point".to_string())
    );
    // X3 has nothing to plot: both its pins are one net.
    let x3 = id(&h, "X3");
    h.state_mut().plot_meter(x3);
    assert_eq!(
        h.state().status(),
        Some("Both its pins are on the same wire: it reads 0 V")
    );
}

/// What the face and a run say of an ammeter whose wire runs through it.
const SHORTED: &str = "The wire runs through it: both its pins are on the same wire, so no current goes through it. Cut the wire between its pins";

#[test]
fn an_ammeter_dropped_on_a_wire_says_to_cut_it() {
    // A wire from (10, 4) to (18, 4): X1's two pins, on one net.
    let text = series(".op", "5", "dc_ammeter", false, "") + &wire([10, 4], [18, 4]);
    let mut h = open("shorted", &text);
    assert_eq!(face(&h, "X1").state, TagState::Broken);
    assert_eq!(no_reading(&h, "X1"), SHORTED);
    // A run is refused, at the meter, before it starts.
    h.state_mut().run();
    h.state_mut().wait_for_run();
    h.run();
    let problems = h.state().problems();
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].message, format!("X1: {SHORTED}"));
    assert!(problems[0].items.contains(&id(&h, "X1")));
    assert!(h.state().simulation().is_none());
}

#[test]
fn an_ac_meter_on_a_steady_voltage_reads_exactly_0() {
    let mut text = divider(".op", "5", "dc_voltmeter", "");
    text += &part("X2", "component = \"ac_voltmeter\"", [12, 6], "");
    text += &wire([12, 8], [12, 4]);
    text += &ground([20, 8]);
    let mut h = open("steady", &text);
    run_for(&mut h, 0.37);
    assert_eq!(reading(&h, "X2").0, 0.0);
    assert_eq!(reading(&h, "X1").0, 2.5);
}

#[test]
fn a_downward_sweep_ends_where_a_probe_s_does() {
    // `.dc V1 4 0 -1`: the end is the axis's top, 4 V, as for probes.
    let mut h = open("down", &divider(".dc V1 4 0 -1", "0", "dc_voltmeter", ""));
    run(&mut h);
    let (value, at) = reading(&h, "X1");
    assert_close(value, 2.0, 1e-9);
    assert_eq!(at, "at 4 V (the end)");
}

#[test]
fn a_net_only_meters_touch_is_said_to_be_so() {
    // X2's + and X3's + joined by a wire, nothing else on that net.
    let mut text = divider(".op", "5", "dc_voltmeter", "");
    text += &part("X2", "component = \"dc_voltmeter\"", [30, 0], "");
    text += &part("X3", "component = \"dc_voltmeter\"", [30, 6], "");
    text += &wire([30, 2], [30, 8]);
    text += &ground([38, 2]);
    text += &ground([38, 8]);
    let mut h = open("meters-only", &text);
    run(&mut h);
    let why = no_reading(&h, "X2");
    assert!(
        why.ends_with("is not in the circuit: only meters touch that wire"),
        "{why}"
    );
}

#[test]
fn during_a_live_run_a_meter_that_reads_nothing_is_yellow() {
    let clock = Arc::new(ManualClock::new());
    let text = divider(".tran 0 1", "5", "dc_voltmeter", "")
        .replace("[[wire]]\nfrom = [10, 4]\nto = [12, 4]\n", "");
    let mut h = open("live-broken", &text);
    h.state_mut().set_live_clock(clock.clone());
    h.state_mut().play();
    running(&mut h);
    clock.set(1e-3);
    let start = Instant::now();
    while !h
        .state()
        .live_status()
        .is_some_and(|s| s.state == State::Running && s.time >= 1e-3)
    {
        assert!(start.elapsed() < Duration::from_secs(60), "never ran");
        std::thread::sleep(Duration::from_millis(2));
        h.step();
    }
    assert_eq!(face(&h, "X1").state, TagState::Broken);
    assert_eq!(no_reading(&h, "X1"), "Its + pin connects to nothing");
    h.state_mut().stop();
    h.state_mut().wait_for_live();
}

/// Waits until the live run just started is running. It reads its clock as it starts,
/// so a test moves its manual clock only after that: moved before, the run would take
/// the moved time as its start and wait for the clock to move again.
fn running(h: &mut Harness<'_, SimfApp>) {
    let start = Instant::now();
    while !h
        .state()
        .live_status()
        .is_some_and(|s| s.state == State::Running)
    {
        assert!(
            start.elapsed() < Duration::from_secs(120),
            "never started: {:?}",
            h.state().status()
        );
        std::thread::sleep(Duration::from_millis(1));
        h.step();
    }
}

#[test]
fn a_meter_and_a_resistor_with_friendly_names_read_as_before() {
    // AM1 is XAM1 in the netlist, Load is RLoad: the window reads them by those.
    let text = series(".op", "5", "dc_ammeter", false, "")
        .replace("name = \"X1\"", "name = \"AM1\"")
        .replace("name = \"R1\"", "name = \"Load\"");
    let mut h = open("friendly", &text);
    run(&mut h);
    assert_close(reading(&h, "AM1").0, 2.5e-3, 1e-12);
    assert_eq!(face(&h, "AM1").text, engineering(reading(&h, "AM1").0, "A"));
    let labels = h.state().values();
    assert!(
        labels.iter().any(|l| l.text == engineering(2.5e-3, "A")),
        "Load's current is written beside it: {labels:?}"
    );
}
