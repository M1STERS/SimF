//! Live inputs: component parameters marked `live = true` that a caller makes live for
//! a run ([`ParseOptions::live`]) and changes while the transient runs in pieces, and
//! bytes typed into a `uart()` source during the run.

use std::path::{Path, PathBuf};

use simf_core::{Dataset, Progress, SimError, Simulator, Transient, TransientRun};
use simf_netlist::{Netlist, ParseOptions, RunSettings, parse_file_with, prepare};

/// A fresh folder with `files` (name, text) and the netlist `main.cir` in it.
fn folder(test: &str, files: &[(&str, &str)], netlist: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("simf-live-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for (name, text) in files {
        std::fs::write(dir.join(name), text).unwrap();
    }
    std::fs::write(dir.join("main.cir"), netlist).unwrap();
    dir
}

fn read(dir: &Path, live: &[&str]) -> Result<Netlist, String> {
    let options = ParseOptions {
        live: live.iter().map(|s| s.to_string()).collect(),
        ..ParseOptions::default()
    };
    parse_file_with(dir.join("main.cir"), &options).map_err(|e| e.to_string())
}

fn start(netlist: &Netlist) -> (Simulator, TransientRun, Dataset) {
    let mut sim = prepare(netlist, &RunSettings::default()).unwrap();
    let spec = netlist.transient().unwrap();
    let mut run = sim.begin_transient(&spec).unwrap();
    let points = run.take_points();
    (sim, run, points)
}

fn append(into: &mut Dataset, more: Dataset) {
    into.axis
        .as_mut()
        .unwrap()
        .values
        .extend(more.axis.unwrap().values);
    for (signal, other) in into.signals.iter_mut().zip(more.signals) {
        signal.values.extend(other.values);
    }
}

fn advance(sim: &mut Simulator, run: &mut TransientRun, points: &mut Dataset, until: f64) {
    sim.advance(run, until).unwrap();
    append(points, run.take_points());
}

fn signal<'a>(ds: &'a Dataset, name: &str) -> &'a [f64] {
    &ds.signal(name)
        .unwrap_or_else(|| panic!("no {name}"))
        .values
}

fn times(ds: &Dataset) -> &[f64] {
    &ds.axis.as_ref().unwrap().values
}

const DIVIDER: &str = "potentiometer into an RC\n\
     V1 vcc 0 5\n\
     X1 vcc w 0 potentiometer r=10k position=0.25\n\
     R1 w out 10k\n\
     C1 out 0 100n\n\
     .tran 0 30m 0 20u\n";

/// The wiper's voltage at `position`, with `out` at `v_out`: the divider's Thévenin
/// equivalent into R1.
fn wiper(position: f64, v_out: f64) -> f64 {
    let (r, r1) = (10e3, 10e3);
    let (v_th, r_th) = (5.0 * position, r * position * (1.0 - position));
    (v_th * r1 + v_out * r_th) / (r_th + r1)
}

#[test]
fn a_live_potentiometer_left_alone_gives_the_static_results() {
    let dir = folder("alone", &[], DIVIDER);
    let fixed = read(&dir, &[]).unwrap();
    let live = read(&dir, &["x1.position"]).unwrap();
    assert!(fixed.live.is_empty());
    assert_eq!(live.live.len(), 1);
    let parameter = live.live_parameter("X1.Position").unwrap();
    assert_eq!(parameter.state, "x1:position");
    assert_eq!(
        (parameter.min, parameter.max, parameter.initial),
        (Some(0.0), Some(1.0), 0.25)
    );

    let static_run = simf_netlist::simulate(&fixed)
        .unwrap()
        .runs
        .remove(0)
        .datasets
        .remove(0);
    let (mut sim, mut run, mut points) = start(&live);
    advance(&mut sim, &mut run, &mut points, 1.0);
    for name in ["V(w)", "V(out)"] {
        let (a, b) = (signal(&static_run, name), signal(&points, name));
        assert_eq!(a.len(), b.len(), "{name}: the same time points");
        for (x, y) in a.iter().zip(b) {
            assert!(
                (x - y).abs() <= 1e-9 * x.abs().max(1e-3),
                "{name}: {x} vs {y}"
            );
        }
    }
    let out = signal(&points, "V(out)");
    for (&w, &o) in signal(&points, "V(w)").iter().zip(out) {
        assert!((w - wiper(0.25, o)).abs() < 1e-9, "V(w) = {w}");
    }
}

#[test]
fn a_position_changed_during_the_run_applies_from_that_time() {
    let dir = folder("turned", &[], DIVIDER);
    let netlist = read(&dir, &["x1.position"]).unwrap();
    let (mut sim, mut run, mut points) = start(&netlist);
    advance(&mut sim, &mut run, &mut points, 15e-3);
    let at = run.time();
    let parameter = netlist.live_parameter("x1.position").unwrap();
    parameter.set(&mut sim, &mut run, 0.75).unwrap();
    let events = run.take_events();
    assert_eq!(events.len(), 1, "{events:?}");
    assert!(
        events[0].what.eq_ignore_ascii_case("x1:position = 0.75"),
        "{}",
        events[0].what
    );
    assert_eq!(events[0].time, at);
    advance(&mut sim, &mut run, &mut points, 1.0);

    let t = times(&points);
    let (w, out) = (signal(&points, "V(w)"), signal(&points, "V(out)"));
    let k = t.iter().position(|&x| x == at).unwrap();
    // Each point is solved with the position it had: 0.25 up to the change (its own
    // point included), 0.75 after it.
    for i in 0..t.len() {
        let position = if i <= k { 0.25 } else { 0.75 };
        assert!(
            (w[i] - wiper(position, out[i])).abs() < 1e-9,
            "V(w) at {}",
            t[i]
        );
    }
    // From the change on, out follows the new Thévenin source exponentially.
    let (v2, tau) = (3.75, (10e3 * 0.75 * 0.25 + 10e3) * 100e-9);
    let mut worst: f64 = 0.0;
    for i in k..t.len() {
        let expected = v2 + (out[k] - v2) * (-(t[i] - at) / tau).exp();
        worst = worst.max((out[i] - expected).abs());
    }
    // The integration's error, with steps of at most 20 µs (a sixtieth of tau),
    // against a step of 2.5 V.
    assert!(worst < 5e-4, "worst error after the change: {worst}");
}

const BUTTON: &str = "format = 1\n\
     [component]\n\
     name = \"tactile\"\n\
     pins = [\"a\", \"b\"]\n\
     [parameters]\n\
     pressed = { default = 0, min = 0, max = 1, live = true }\n\
     [[switch]]\n\
     name = \"contact\"\n\
     between = [\"a\", \"b\"]\n\
     closed = \"pressed\"\n\
     ron = 0.1\n";

#[test]
fn a_live_switch_closes_when_set() {
    let dir = folder(
        "switch",
        &[("tactile.toml", BUTTON)],
        "button\nV1 a 0 5\nX1 a b tactile\nR1 b 0 1k\n.tran 0 3m\n",
    );
    let netlist = read(&dir, &["x1.pressed"]).unwrap();
    let (mut sim, mut run, mut points) = start(&netlist);
    advance(&mut sim, &mut run, &mut points, 1e-3);
    let at = run.time();
    netlist
        .live_parameter("x1.pressed")
        .unwrap()
        .set(&mut sim, &mut run, 1.0)
        .unwrap();
    advance(&mut sim, &mut run, &mut points, 1.0);
    let t = times(&points);
    for (&time, &v) in t.iter().zip(signal(&points, "V(b)")) {
        if time <= at {
            assert!(v.abs() < 1e-6, "open at {time}: V(b) = {v}");
        } else {
            assert!(
                (v - 5.0 * 1e3 / 1000.1).abs() < 1e-9,
                "closed at {time}: V(b) = {v}"
            );
        }
    }
}

#[test]
fn the_step_after_a_live_change_is_backward_euler() {
    // The switch closes a 0.1 ohm path onto 1 uF (tau = 0.1 us), far shorter than the
    // steps. From V(b) = 0 with no current in C1 before the change, one step h of
    // Backward Euler gives h / (h + tau); the trapezoidal rule would give
    // (h / 2tau) / (1 + h / 2tau), about 0.82 against 0.90 here.
    let dir = folder(
        "euler",
        &[("tactile.toml", BUTTON)],
        "euler\nV1 a 0 1\nX1 a b tactile\nC1 b 0 1u\nR1 b 0 1Meg\n.tran 0 3m\n",
    );
    let netlist = read(&dir, &["x1.pressed"]).unwrap();
    let (mut sim, mut run, mut points) = start(&netlist);
    advance(&mut sim, &mut run, &mut points, 1e-3);
    let at = run.time();
    netlist
        .live_parameter("x1.pressed")
        .unwrap()
        .set(&mut sim, &mut run, 1.0)
        .unwrap();
    advance(&mut sim, &mut run, &mut points, 1.0);
    let t = times(&points);
    let k = t.iter().position(|&x| x == at).unwrap();
    let v = signal(&points, "V(b)");
    assert!(v[k].abs() < 1e-6, "open until the change: {}", v[k]);
    let (h, tau) = (t[k + 1] - t[k], 0.1 * 1e-6);
    let euler = h / (h + tau);
    assert!(
        (v[k + 1] - euler).abs() < 1e-3,
        "the first step (h = {h:e}) gives {}, Backward Euler {euler}",
        v[k + 1]
    );
    assert!(
        (v[v.len() - 1] - 1.0).abs() < 1e-2,
        "V(b) ends at {}",
        v[v.len() - 1]
    );
}

const LATCH: &str = "format = 1\n\
     [component]\n\
     name = \"latch\"\n\
     pins = [\"a\", \"b\"]\n\
     [parameters]\n\
     level = { default = 0, min = 0, max = 1, live = true }\n\
     [state]\n\
     latched = false\n\
     [[resistor]]\n\
     name = \"r\"\n\
     between = [\"a\", \"b\"]\n\
     value = \"1k / (1 + 999 * latched)\"\n\
     [[when]]\n\
     name = \"catch\"\n\
     if = \"level > 0.5\"\n\
     set = { latched = true }\n";

#[test]
fn a_rule_reading_a_live_parameter_fires_when_it_is_set() {
    let dir = folder(
        "latch",
        &[("latch.toml", LATCH)],
        "latch\nV1 a 0 1\nX1 a 0 latch\n.tran 0 3m\n",
    );
    let netlist = read(&dir, &["x1.level"]).unwrap();
    let (mut sim, mut run, mut points) = start(&netlist);
    advance(&mut sim, &mut run, &mut points, 1e-3);
    let at = run.time();
    let level = netlist.live_parameter("x1.level").unwrap();
    level.set(&mut sim, &mut run, 0.7).unwrap();
    let what: Vec<String> = run
        .take_events()
        .into_iter()
        .map(|e| e.what.to_lowercase())
        .collect();
    assert_eq!(what, ["x1:level = 0.7", "x1:catch"]);
    // Higher still: the trigger already held, so the rule does not fire again.
    level.set(&mut sim, &mut run, 0.8).unwrap();
    let what: Vec<String> = run
        .take_events()
        .into_iter()
        .map(|e| e.what.to_lowercase())
        .collect();
    assert_eq!(what, ["x1:level = 0.8"]);
    // Back below: the state stays latched (the rule only sets it).
    level.set(&mut sim, &mut run, 0.1).unwrap();
    advance(&mut sim, &mut run, &mut points, 1.0);
    let t = times(&points);
    for (&time, &i) in t.iter().zip(signal(&points, "I(V1)")) {
        let expected = if time <= at { -1e-3 } else { -1.0 };
        assert!((i - expected).abs() < 1e-9, "I(V1) = {i} at {time}");
    }
}

#[test]
fn a_live_value_must_be_in_the_parameters_range() {
    let dir = folder("range", &[], DIVIDER);
    let netlist = read(&dir, &["x1.position"]).unwrap();
    let (mut sim, mut run, _) = start(&netlist);
    sim.advance(&mut run, 1e-3).unwrap();
    let parameter = netlist.live_parameter("x1.position").unwrap();
    // The ends of the range are in it: a knob turned fully either way.
    parameter.set(&mut sim, &mut run, 1.0).unwrap();
    parameter.set(&mut sim, &mut run, 0.0).unwrap();
    assert_eq!(run.take_events().len(), 2);
    for (value, words) in [
        (1.5, "at most 1"),
        (-0.1, "at least 0"),
        (f64::NAN, "finite"),
    ] {
        let error = parameter.set(&mut sim, &mut run, value).unwrap_err();
        assert!(
            matches!(&error, SimError::LiveInput { reason, .. } if reason.contains(words)),
            "{value}: {error}"
        );
    }
    assert!(run.take_events().is_empty());
}

#[test]
fn a_live_parameter_inside_a_subcircuit_is_named_by_its_path() {
    let netlist = "knob in a subcircuit
         .subckt knob top bottom
         X1 top w bottom potentiometer r=10k position=0.25
         R1 w bottom 10k
         .ends
         V1 vcc 0 5
         XK vcc 0 knob
         .tran 0 3m
";
    let dir = folder("subcircuit", &[], netlist);
    let live = read(&dir, &["xk:x1.position"]).unwrap();
    let parameter = live.live_parameter("XK:X1.position").unwrap();
    assert_eq!(parameter.state.to_lowercase(), "xk:x1:position");
    let (mut sim, mut run, mut points) = start(&live);
    advance(&mut sim, &mut run, &mut points, 1e-3);
    parameter.set(&mut sim, &mut run, 0.75).unwrap();
    advance(&mut sim, &mut run, &mut points, 1.0);
    // Before the change and at the end, the supply's current is that of the same
    // subcircuit with the knob fixed at each position.
    let fixed = |position: &str| {
        let dir = folder(
            &format!("subcircuit-{position}"),
            &[],
            &netlist.replace("position=0.25", &format!("position={position}")),
        );
        let ds = simf_netlist::simulate(&read(&dir, &[]).unwrap())
            .unwrap()
            .runs
            .remove(0)
            .datasets
            .remove(0);
        *signal(&ds, "I(V1)").last().unwrap()
    };
    let (before, after) = (fixed("0.25"), fixed("0.75"));
    let current = signal(&points, "I(V1)");
    assert!(
        (current[0] - before).abs() < 1e-12,
        "{} vs {before}",
        current[0]
    );
    let last = current[current.len() - 1];
    assert!((last - after).abs() < 1e-12, "{last} vs {after}");
    assert!(
        (before - after).abs() > 1e-5,
        "the position changes the current"
    );
}

#[test]
fn typed_bytes_wait_for_the_netlists_own_text() {
    let dir = folder(
        "uart-text",
        &[],
        "text
VRX rx 0 uart(\"A\" baud=9600)
R1 rx 0 10k
.tran 0 5m
",
    );
    let netlist = read(&dir, &[]).unwrap();
    let uart = netlist.uart("VRX").unwrap();
    // "A" is one frame of 10 bits from 0; its stop bit begins at 9 bits.
    let end = 10.0 / 9600.0;
    assert!((uart.text_end() - end).abs() < 1e-18);
    let (frames, _) = uart.frames(b"B", 0.95e-3);
    assert_eq!(
        frames[0],
        (uart.text_end(), 5.0),
        "typed during its stop bit"
    );
    let (frames, _) = uart.frames(b"B", 2e-3);
    assert_eq!(frames[0], (2e-3, 5.0), "typed after it");
}

#[test]
fn only_parameters_marked_live_can_be_made_live() {
    let dir = folder("which", &[], DIVIDER);
    // Alone, and beside one that is found.
    for live in [&["x9.position"][..], &["x1.position", "x9.position"]] {
        let error = read(&dir, live).unwrap_err();
        assert!(
            error.contains("x9") && error.contains("no instance"),
            "{error}"
        );
    }
    let error = read(&dir, &["x1.r"]).unwrap_err();
    assert!(
        error.contains("`r`") && error.contains("live = true"),
        "{error}"
    );
    let error = read(&dir, &["x1.wobble"]).unwrap_err();
    assert!(error.contains("no parameter `wobble`"), "{error}");
    let error = read(&dir, &["x1position"]).unwrap_err();
    assert!(error.contains("instance.parameter"), "{error}");
}

#[test]
fn a_component_file_cannot_mark_live_what_cannot_change() {
    let text_live = BUTTON.replace(
        "[[switch]]",
        "note = { type = \"text\", default = \"\", live = true }\n[[switch]]",
    );
    let dir = folder(
        "texts",
        &[("tactile.toml", &text_live)],
        "t\nX1 a 0 tactile\nR1 a 0 1\n.tran 0 1m\n",
    );
    let error = read(&dir, &[]).unwrap_err();
    assert!(error.contains("note") && error.contains("text"), "{error}");

    // Another parameter's default is computed once: it cannot follow a live one.
    let reads_live = BUTTON.replace(
        "[[switch]]",
        "ron = { default = \"0.1 + pressed\" }\n[[switch]]",
    );
    let dir = folder(
        "reads",
        &[("tactile.toml", &reads_live)],
        "t\nX1 a 0 tactile\nR1 a 0 1\n.tran 0 1m\n",
    );
    let error = read(&dir, &[]).unwrap_err();
    assert!(
        error.contains("ron") && error.contains("pressed"),
        "{error}"
    );
}

#[test]
fn a_chip_sees_a_live_change_on_its_pin() {
    // follow copies port D to port B; the wiper drives PD0. At 0.2 of 5 V PD0 reads
    // low, at 0.9 high: PB0 follows within a few cycles.
    let hex =
        std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/avr/follow.hex")).unwrap();
    let hex = String::from_utf8(hex).unwrap();
    let dir = folder(
        "chip",
        &[("follow.hex", &hex)],
        "chip\nVCC vcc 0 5\n\
         X1 pc6 pd0 pd1 pd2 pd3 pd4 vcc 0 pb6 pb7 pd5 pd6 pd7 pb0 pb1 pb2 pb3 pb4 pb5 \
         vcc aref 0 pc0 pc1 pc2 pc3 pc4 pc5 atmega328p firmware=follow.hex lfuse=0xC0\n\
         X2 vcc pd0 0 potentiometer position=0.2\n\
         R1 pb0 0 100k\n\
         .tran 0 1m\n",
    );
    let netlist = read(&dir, &["x2.position"]).unwrap();
    let (mut sim, mut run, mut points) = start(&netlist);
    advance(&mut sim, &mut run, &mut points, 0.4e-3);
    let at = run.time();
    netlist
        .live_parameter("x2.position")
        .unwrap()
        .set(&mut sim, &mut run, 0.9)
        .unwrap();
    assert_eq!(sim.advance(&mut run, 1.0).unwrap(), Progress::Finished);
    append(&mut points, run.take_points());
    let t = times(&points);
    let pb0 = signal(&points, "V(pb0)");
    let rise = t
        .iter()
        .zip(pb0)
        .find(|&(_, &v)| v > 2.5)
        .map(|(&time, _)| time)
        .expect("PB0 went high");
    // Before the change PB0 is low once the program runs (it starts at 2.5 µs).
    assert!(
        t.iter()
            .zip(pb0)
            .all(|(&time, &v)| time < 5e-6 || time > at || v < 0.5)
    );
    assert!(
        rise > at && rise < at + 2e-6,
        "PB0 rose at {rise}, the change was at {at}"
    );
}

#[test]
fn bytes_typed_during_the_run_reach_the_line_as_a_uart_source_would_send_them() {
    let dir = folder(
        "uart",
        &[],
        "typing\nVRX rx 0 uart(\"\" baud=9600)\nR1 rx 0 10k\n.tran 0 5m\n",
    );
    let netlist = read(&dir, &[]).unwrap();
    let uart = netlist.uart("vrx").expect("VRX is a uart() source");
    let (mut sim, mut run, mut points) = start(&netlist);
    advance(&mut sim, &mut run, &mut points, 1e-3);
    let now = run.time();
    let (frames, end) = uart.frames(b"hi", now);
    assert!(
        (end - (now + 20.0 / 9600.0)).abs() < 1e-15,
        "two frames of 10 bits"
    );
    sim.append_waveform(&mut run, "VRX", &frames).unwrap();
    advance(&mut sim, &mut run, &mut points, 1.0);

    // The same bytes from a uart() source whose delay is the time they were typed.
    let reference = folder(
        "uart-reference",
        &[],
        &format!("ref\nVRX rx 0 uart(\"hi\" baud=9600 delay={now:e})\nR1 rx 0 10k\n.tran 0 5m\n"),
    );
    let reference = read(&reference, &[]).unwrap();
    let (mut ref_sim, mut ref_run, mut ref_points) = start(&reference);
    advance(&mut ref_sim, &mut ref_run, &mut ref_points, 1.0);
    let value = |ds: &Dataset, time: f64| {
        let (t, v) = (times(ds), signal(ds, "V(rx)"));
        let i = t.partition_point(|&x| x < time);
        assert_eq!(t[i], time, "both runs have a point at every edge");
        v[i]
    };
    let edges: Vec<f64> = (0..20)
        .map(|bit| now + bit as f64 / 9600.0)
        .flat_map(|start| [start, start + 10e-9])
        .collect();
    let mut checked = 0;
    for &time in times(&ref_points) {
        if edges.iter().any(|&e| (e - time).abs() < 1e-15) && times(&points).contains(&time) {
            assert!(
                (value(&points, time) - value(&ref_points, time)).abs() < 1e-12,
                "at {time}"
            );
            checked += 1;
        }
    }
    assert!(checked >= 8, "only {checked} edges compared");
    // Before the typing the line idles high.
    assert!(
        times(&points)
            .iter()
            .zip(signal(&points, "V(rx)"))
            .all(|(&time, &v)| time > now || v == 5.0)
    );
}

#[test]
fn a_transient_with_live_parameters_needs_no_other_settings() {
    // The netlist's own transient is what a caller runs live; `open_ended` is the
    // caller's choice.
    let dir = folder("spec", &[], DIVIDER);
    let netlist = read(&dir, &["x1.position"]).unwrap();
    let spec: Transient = netlist.transient().unwrap();
    assert!(!spec.open_ended);
    assert_eq!(spec.tstop, 30e-3);
}

/// An LED with its junction's 20 pF, lit by a digital output: the step after the jump's
/// short one is long again, so the LED's voltage rises all the way in it, and Newton gets
/// the iterations that takes instead of failing until the step is a few nanoseconds.
#[test]
fn an_led_with_capacitance_is_lit_without_a_run_of_failed_steps() {
    let netlist = "led\nV1 in 0 PULSE(0 5 100u 1n 1n 1 2)\nA1 in 0 0 0 0 0 pin 0 BUF Vhigh=5 Td=2m\nR1 pin k 220\nD1 k 0 LED\n.model LED D(IS=1e-20 N=2 CJO=20p)\n.tran 0 10m\n";
    let dir = folder("led-cjo", &[], netlist);
    let netlist = read(&dir, &[]).unwrap();
    let (mut sim, mut run, mut points) = start(&netlist);
    advance(&mut sim, &mut run, &mut points, 1.0);
    let v = signal(&points, "V(k)");
    assert!((1.7..2.3).contains(&v[v.len() - 1]), "{v:?}");
    let rejected = sim.stats().rejected_steps;
    let iterations = sim.stats().newton_iterations;
    // (8 and 366 when the first long step after the jump gets the few iterations.)
    assert!(
        rejected <= 7 && iterations < 340,
        "{rejected} steps rejected, {iterations} iterations"
    );
}

/// An LED of 1.9 V with no capacitance, lit at once by a button pressed during the run
/// or by a rule that fires: its voltage jumps however short the step is, and the point
/// after the jump gets the iterations it needs. (R2 keeps it dark until then: the leak of
/// an open switch alone would hold it at 1.4 V.)
#[test]
fn an_led_without_capacitance_is_lit_by_a_button_or_a_rule() {
    const LED: &str =
        "R1 b k 330\nR2 k 0 10k\nD1 k 0 LED\n.model LED D(IS=1e-20 N=2)\n.tran 0 3m\n";
    let lit = |v: f64| (1.7..2.3).contains(&v);
    let button = format!("button\nV1 a 0 3.3\nX1 a b tactile\n{LED}");
    let dir = folder("button-led", &[("tactile.toml", BUTTON)], &button);
    let netlist = read(&dir, &["x1.pressed"]).unwrap();
    let (mut sim, mut run, mut points) = start(&netlist);
    advance(&mut sim, &mut run, &mut points, 1e-3);
    netlist
        .live_parameter("x1.pressed")
        .unwrap()
        .set(&mut sim, &mut run, 1.0)
        .unwrap();
    advance(&mut sim, &mut run, &mut points, 1.0);
    let v = signal(&points, "V(k)");
    assert!(!lit(v[0]) && lit(v[v.len() - 1]), "{v:?}");

    // The rule fires as a ramp crosses 0.5 V.
    let latch = LATCH
        .replace("pins = [\"a\", \"b\"]", "pins = [\"a\", \"b\", \"c\"]")
        .replace("level > 0.5", "V(c) > 0.5")
        .replace("1k / (1 + 999 * latched)", "1G / (1 + 999999999 * latched)");
    let rule = format!("rule\nV1 a 0 3.3\nV2 c 0 PWL(0 0 2m 1)\nX1 a b c latch\n{LED}");
    let dir = folder("rule-led", &[("latch.toml", &latch)], &rule);
    let netlist = read(&dir, &[]).unwrap();
    let (mut sim, mut run, mut points) = start(&netlist);
    advance(&mut sim, &mut run, &mut points, 1.0);
    let v = signal(&points, "V(k)");
    assert!(!lit(v[0]) && lit(v[v.len() - 1]), "{v:?}");
}

#[test]
fn a_line_typed_into_at_another_baud_has_bits_of_that_length() {
    let netlist =
        simf_netlist::parse("t\nV1 rx 0 uart(\"AB\" baud=9600)\nR1 rx 0 1k\n.tran 0 1m\n").unwrap();
    let uart = netlist.uart("v1").unwrap();
    // The source's own text ends after 20 bits at its own baud.
    assert!((uart.text_end() - 20.0 / 9600.0).abs() < 1e-12);
    let fast = uart.at_baud(2_000_000.0).unwrap();
    let (points, end) = fast.frames(b"U", 5e-3);
    // One frame of 10 bits of 0.5 µs; 0x55 changes at every one, its edges 10 ns long.
    assert!((end - (5e-3 + 5e-6)).abs() < 1e-12, "{end}");
    let falls = points.iter().filter(|p| p.1 == 0.0).count();
    assert_eq!((points[0], falls), ((5e-3, 5.0), 10));
    // A baud whose bit is shorter than the line's edge gets shorter edges.
    assert!(uart.at_baud(200e6).is_ok());
    for bad in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        assert!(uart.at_baud(bad).unwrap_err().contains("baud"), "{bad}");
    }
}
