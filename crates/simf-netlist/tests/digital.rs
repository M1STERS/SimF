//! LTspice's digital `A` lines: pins, parameters and errors, and their simulation with
//! the analog circuit.

use simf_core::Dataset;
use simf_netlist::{DigitalModel, DigitalSpec, ElementKind, parse, simulate};

const NS: f64 = 1e-9;

/// The first dataset of `netlist`.
fn run(netlist: &str) -> Dataset {
    let netlist = parse(netlist).unwrap_or_else(|e| panic!("{e}"));
    simulate(&netlist)
        .unwrap_or_else(|e| panic!("{e}"))
        .runs
        .remove(0)
        .datasets
        .remove(0)
}

fn signal<'a>(ds: &'a Dataset, name: &str) -> &'a [f64] {
    &ds.signal(name)
        .unwrap_or_else(|| panic!("no {name}"))
        .values
}

fn times(ds: &Dataset) -> &[f64] {
    &ds.axis.as_ref().unwrap().values
}

/// The value of `name` at `time`, interpolated linearly.
fn at(ds: &Dataset, name: &str, time: f64) -> f64 {
    let (t, v) = (times(ds), signal(ds, name));
    let k = t.partition_point(|&x| x < time).clamp(1, t.len() - 1);
    v[k - 1] + (v[k] - v[k - 1]) * (time - t[k - 1]) / (t[k] - t[k - 1])
}

/// When `name` first crosses `level` after `after`, interpolated linearly.
fn crossing(ds: &Dataset, name: &str, level: f64, after: f64) -> f64 {
    let (t, v) = (times(ds), signal(ds, name));
    (1..t.len())
        .find(|&k| t[k] > after && (v[k - 1] - level) * (v[k] - level) <= 0.0 && v[k] != v[k - 1])
        .map(|k| t[k - 1] + (level - v[k - 1]) / (v[k] - v[k - 1]) * (t[k] - t[k - 1]))
        .unwrap_or_else(|| panic!("{name} never crosses {level} after {after}"))
}

/// Whether a time point is at `time`, to rounding.
fn has_point(ds: &Dataset, time: f64) -> bool {
    times(ds).iter().any(|&t| (t - time).abs() < 1e-18)
}

/// The value of `name` at the time point at `time`, to rounding.
fn at_point(ds: &Dataset, name: &str, time: f64) -> f64 {
    let k = times(ds)
        .iter()
        .position(|&t| (t - time).abs() < 1e-18)
        .unwrap_or_else(|| panic!("no time point at {time}"));
    signal(ds, name)[k]
}

#[test]
fn an_inverter_and_a_buffer_between_analog_nodes() {
    // The input crosses 2.5 V at 100.5 ns. The inverter's output `mid` only connects
    // digital pins, so it is a digital net, reported from its level; the buffer drives
    // R1 through its 1 Ω output.
    let ds = run("t
V1 in 0 PULSE(0 5 100n 1n 1n 200n 400n)
A1 in 0 0 0 0 mid 0 0 BUF Vhigh=5 Td=10n
A2 mid 0 0 0 0 0 out 0 BUF Vhigh=5 Td=10n
R1 out 0 1k
.tran 0 500n 0 1n
");
    assert_eq!(signal(&ds, "V(mid)")[0], 5.0);
    assert!((signal(&ds, "V(out)")[0] - 5e3 / 1001.0).abs() < 1e-12);
    // The changes are breakpoints; the point at a change is solved before it.
    assert!(has_point(&ds, 110.5 * NS) && has_point(&ds, 120.5 * NS));
    assert_eq!(at_point(&ds, "V(mid)", 110.5 * NS), 5.0);
    assert_eq!(at(&ds, "V(mid)", 111.0 * NS), 0.0);
    let fall = crossing(&ds, "V(out)", 2.5, 0.0);
    assert!(fall > 120.5 * NS && fall < 120.6 * NS, "{fall}");
    // Back up: the input falls at 301.5 ns.
    let rise = crossing(&ds, "V(out)", 2.5, 200.0 * NS);
    assert!(rise > 321.5 * NS && rise < 321.6 * NS, "{rise}");
}

#[test]
fn an_output_that_jumps_on_an_analog_node_is_drawn_as_a_vertical_edge() {
    // The output drives a slow RC, so the steps are long; after the jump at 110.5 ns
    // the next point comes almost at once, so the drawn edge crosses 2.5 V there. The
    // same goes for the digital net `dig`, which changes at 130.5 ns.
    let ds = run("t
V1 in 0 PULSE(0 5 100n 1n 1n 200n 400n)
A1 in 0 0 0 0 0 out 0 BUF Vhigh=5 Td=10n
R1 out o 10k
C1 o 0 1n
A2 in 0 0 0 0 0 dig 0 BUF Vhigh=5 Td=30n
.tran 0 1u 0 10n
");
    let t = times(&ds);
    for (name, change) in [("V(out)", 110.5), ("V(dig)", 130.5)] {
        let k = t
            .iter()
            .position(|&x| (x - change * NS).abs() < 1e-18)
            .expect("a point at the change");
        assert!(
            t[k + 1] - t[k] < 2e-3 * NS,
            "{name}: next point after {}",
            t[k + 1] - t[k]
        );
        let rise = crossing(&ds, name, 2.5, 100.0 * NS);
        assert!((rise - change * NS).abs() < 2e-3 * NS, "{name}: {rise}");
    }
    // Then the steps grow back as after any corner.
    assert!(t.len() < 400, "{} points", t.len());
}

#[test]
fn a_ramp_on_a_digital_net_is_read_at_each_inputs_threshold() {
    // `mid` falls from 5 V to 0 over 10 ns from 110.5 ns. A2 reads it at 2.5 V, at
    // 115.5 ns; A3, whose threshold is 1 V, at 118.5 ns. Each changes 10 ns later.
    let ds = run("t
V1 in 0 PULSE(0 5 100n 1n 1n 200n 400n)
A1 in 0 0 0 0 mid 0 0 BUF Vhigh=5 Td=10n Trise=10n
A2 mid 0 0 0 0 0 o2 0 BUF Vhigh=5 Td=10n
A3 mid 0 0 0 0 0 o3 0 BUF Vhigh=5 Td=10n Ref=1
.tran 0 300n 0 1n
");
    // The ramp's corners are time points, so the interpolation is exact.
    assert!(has_point(&ds, 110.5 * NS) && has_point(&ds, 120.5 * NS));
    assert!((at(&ds, "V(mid)", 113.0 * NS) - 3.75).abs() < 1e-9);
    assert!(has_point(&ds, 125.5 * NS) && has_point(&ds, 128.5 * NS));
    assert_eq!(at_point(&ds, "V(o2)", 125.5 * NS), 5.0);
    assert_eq!(at(&ds, "V(o2)", 125.6 * NS), 0.0);
    assert_eq!(at_point(&ds, "V(o3)", 128.5 * NS), 5.0);
    assert_eq!(at(&ds, "V(o3)", 128.6 * NS), 0.0);
}

#[test]
fn a_ramp_on_an_analog_node_has_its_corners_as_time_points() {
    // A 10 ns rise from 110.5 ns and a 20 ns fall from 311.5 ns, across the 1 Ω output
    // into 1 kΩ.
    let ds = run("t
V1 in 0 PULSE(0 5 100n 1n 1n 200n 400n)
A1 in 0 0 0 0 0 out 0 BUF Vhigh=5 Td=10n Trise=10n Tfall=20n
R1 out 0 1k
.tran 0 400n 0 1n
");
    let high = 5.0 * 1e3 / 1001.0;
    for corner in [110.5, 120.5, 311.5, 331.5] {
        assert!(has_point(&ds, corner * NS), "{corner} ns");
    }
    assert!((at(&ds, "V(out)", 115.5 * NS) - 0.5 * high).abs() < 1e-9);
    assert!((at(&ds, "V(out)", 326.5 * NS) - 0.25 * high).abs() < 1e-9);
}

#[test]
fn outputs_with_cout_or_tau_drive_analog_nodes_that_inputs_watch() {
    // A1 charges Cout = 10 pF through Rout = 100 Ω: τ = 1 ns, so `n1` falls through
    // 2.5 V τ·ln 2 after 110.5 ns, and A2, reading it, changes 10 ns after that. A3's
    // level itself follows Tau = 1 ns, across a 1 kΩ load.
    let ds = run("t
V1 in 0 PULSE(0 5 100n 1n 1n 200n 400n)
A1 in 0 0 0 0 n1 0 0 BUF Vhigh=5 Td=10n Rout=100 Cout=10p
A2 n1 0 0 0 0 0 o2 0 BUF Vhigh=5 Td=10n
A3 in 0 0 0 0 n3 0 0 BUF Vhigh=5 Td=10n Tau=1n
R3 n3 0 1k
.tran 0 300n 0 10p
");
    let half = 110.5 * NS + 1.0 * NS * 2f64.ln();
    let n1 = crossing(&ds, "V(n1)", 2.5, 0.0);
    assert!((n1 - half).abs() < 5e-12, "{n1} vs {half}");
    // A2 reads the crossing where the transient located it.
    let o2 = crossing(&ds, "V(o2)", 2.5, 0.0);
    assert!((o2 - (n1 + 10.0 * NS)).abs() < 1e-12, "{o2} vs {n1}");
    let high = 5.0 * 1e3 / 1001.0;
    assert!((at(&ds, "V(n3)", 111.5 * NS) - high * (-1.0f64).exp()).abs() < 1e-3);
}

#[test]
fn levels_and_thresholds_are_relative_to_the_common_terminal() {
    // The common is at 1 V: the output swings from 1 to 6 V, and the input switches at
    // 1 + 2.5 V, which the 5 V/µs ramp from 100 ns reaches at 800 ns.
    let ds = run("t
Vc c 0 1
V1 in 0 PWL(0 0 100n 0 1.1u 5)
A1 in c c c c c out c BUF Vhigh=5
R1 out 0 1Meg
A2 in c c c c c dig c BUF Vhigh=5
A3 dig c c c c c o3 c BUF Vhigh=5
R3 o3 0 1Meg
.tran 0 1.2u 0 1n
");
    let out = signal(&ds, "V(out)");
    assert!((out[0] - 1.0).abs() < 1e-5, "{}", out[0]);
    assert!((out.last().unwrap() - 6.0).abs() < 1e-5);
    // With no delay, the output steps at the crossing: the first step after it shows
    // the new level.
    let rise = crossing(&ds, "V(out)", 3.5, 0.0);
    assert!(rise > 800.0 * NS && rise < 800.1 * NS, "{rise}");
    // A digital net: its level plus the common's voltage.
    assert_eq!(signal(&ds, "V(dig)")[0], 1.0);
    assert_eq!(*signal(&ds, "V(dig)").last().unwrap(), 6.0);
}

#[test]
fn the_operating_point_of_gates() {
    let ds = run("t
V1 a 0 5
V2 b 0 0
A1 a b 0 0 0 nand and 0 AND Vhigh=5
A2 a b 0 0 0 0 xor 0 XOR Vhigh=5
A3 and 0 0 0 0 0 out 0 BUF Vhigh=5 Rout=1k
R1 out 0 1k
R2 nand 0 1Meg
.op
");
    let v = |n: &str| signal(&ds, n)[0];
    assert_eq!((v("V(and)"), v("V(xor)")), (0.0, 5.0));
    assert!((v("V(nand)") - 5.0 * 1e6 / (1e6 + 1.0)).abs() < 1e-9);
    assert!(v("V(out)").abs() < 1e-12);
}

#[test]
fn a_d_flip_flop_divides_a_clock() {
    // Q drives D through /Q: it toggles 5 ns after each rising edge, at 2.5 V on the
    // clock's 1 ns edges.
    let ds = run("t
Vclk clk 0 PULSE(0 5 100n 1n 1n 99n 200n)
A1 nq 0 clk 0 0 nq q 0 DFLOP Vhigh=5 Td=5n
R1 q 0 1Meg
.tran 0 1u 0 1n
");
    for (k, edge) in [100.5, 300.5, 500.5, 700.5].into_iter().enumerate() {
        let toggle = crossing(&ds, "V(q)", 2.5, (edge - 1.0) * NS);
        assert!(
            toggle > (edge + 5.0) * NS && toggle < (edge + 5.1) * NS,
            "toggle {k}: {toggle}"
        );
    }
    assert!(at(&ds, "V(q)", 200.0 * NS) > 4.9 && at(&ds, "V(q)", 400.0 * NS) < 0.1);
}

#[test]
fn a_dc_sweep_clocks_a_flip_flop_where_its_clock_rises() {
    // A sweep moves the clock slowly, so where it crosses 2.5 V, D is clocked in, and
    // the edge ripples through a divider at the same point. The first point is an
    // operating point, where a clock that is already high is no edge.
    let netlist = |sweep: &str| {
        format!(
            "t
V1 clk 0 0
V2 d 0 5
A1 d 0 clk 0 0 0 q 0 DFLOP Vhigh=5
R1 q 0 1k
A2 nq2 0 clk 0 0 nq2 q2 0 DFLOP Vhigh=5
A3 nq3 0 q2 0 0 nq3 q3 0 DFLOP Vhigh=5
.dc V1 {sweep}
"
        )
    };
    let up = run(&netlist("0.25 5 0.5"));
    for (k, &clk) in times(&up).iter().enumerate() {
        let (q, q2, q3) = (
            signal(&up, "V(q)")[k],
            signal(&up, "V(q2)")[k],
            signal(&up, "V(q3)")[k],
        );
        if clk < 2.5 {
            assert_eq!((q, q2, q3), (0.0, 0.0, 0.0), "at {clk}");
        } else {
            assert!((q - 5e3 / 1001.0).abs() < 1e-12, "at {clk}: {q}");
            assert_eq!((q2, q3), (5.0, 5.0), "at {clk}");
        }
    }
    let down = run(&netlist("4.75 0 -0.5"));
    for name in ["V(q)", "V(q2)", "V(q3)"] {
        assert!(signal(&down, name).iter().all(|&v| v == 0.0), "{name}");
    }
}

#[test]
fn a_dc_sweep_carries_a_schmitts_state_from_point_to_point() {
    // The source's own value, 2.5 V, is inside the band (2 to 3 V), where the operating
    // point reads low; the sweep from 5 V down reads high, and keeps it to 2 V.
    let ds = run("t
V1 in 0 2.5
A1 in 0 0 0 0 0 q 0 SCHMITT Vhigh=5 Vt=2.5 Vh=0.5
.dc V1 5 0 -0.25
");
    for (&v, &q) in times(&ds).iter().zip(signal(&ds, "V(q)")) {
        assert_eq!(q, if v > 2.0 { 5.0 } else { 0.0 }, "at {v}");
    }
    let op = run("t\nV1 in 0 2.5\nA1 in 0 0 0 0 0 q 0 SCHMITT Vhigh=5 Vt=2.5 Vh=0.5\n.op\n");
    assert_eq!(signal(&op, "V(q)")[0], 0.0);
}

#[test]
fn gates_pass_no_signal_in_an_ac_analysis() {
    // A gate's output is its level behind Rhigh or Rlow, as at the operating point, so
    // V(s) divides across R1 and the output resistance; V(in) does not get through.
    let ds = run("t
V1 in 0 3 AC 1
V2 s 0 0 AC 1
A1 in 0 0 0 0 nq q 0 BUF Vhigh=5 Rhigh=300 Rlow=30
R1 s q 1k
R2 s nq 1k
.ac lin 1 1k 1k
");
    let ac = |name: &str| ds.signal(name).unwrap().complex(0);
    assert!((ac("V(q)").re - 300.0 / 1300.0).abs() < 1e-12);
    assert!((ac("V(nq)").re - 30.0 / 1030.0).abs() < 1e-12);
    assert!(ac("V(q)").im.abs() < 1e-15);
}

#[test]
fn a_ring_of_inverters_starts_from_ic_on_one_node_from_uic_or_from_power_on() {
    let ring = "t
A1 n1 0 0 0 0 n2 0 0 BUF Vhigh=5 Td=10n
A2 n2 0 0 0 0 n3 0 0 BUF Vhigh=5 Td=10n
A3 n3 0 0 0 0 n1 0 0 BUF Vhigh=5 Td=10n
";
    // `.ic` holds n1 at the operating point, which the other two settle around; once
    // it is released, the ring runs with a period of 6 Td.
    let ds = run(&format!("{ring}.ic V(n1)=0\n.tran 0 300n 0 1n\n"));
    let first = crossing(&ds, "V(n2)", 2.5, 50.0 * NS);
    let second = crossing(&ds, "V(n2)", 2.5, first + 35.0 * NS);
    assert!(
        ((second - first) / NS - 60.0).abs() < 1e-3,
        "{first} {second}"
    );
    // With uic, every node starts at 0 V and every inverter switches Td later: all
    // three together, so the ring runs in phase, with a period of 2 Td.
    let ds = run(&format!("{ring}.tran 0 100n 0 1n uic\n"));
    for name in ["V(n1)", "V(n2)", "V(n3)"] {
        assert_eq!(signal(&ds, name)[0], 0.0, "{name}");
        for (time, level) in [(5.0, 0.0), (15.0, 5.0), (25.0, 0.0), (35.0, 5.0)] {
            assert_eq!(at(&ds, name, time * NS), level, "{name} at {time} ns");
        }
    }
    // With neither, the ring has no operating point, so it starts from power-on: as
    // with uic, and saying so.
    let simulation = simulate(&parse(&format!("{ring}.tran 0 100n 0 1n\n")).unwrap())
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(simulation.runs[0].datasets[0], ds);
    assert_eq!(simulation.warnings.len(), 1, "{:?}", simulation.warnings);
    assert!(
        simulation.warnings[0].starts_with(
            "the circuit has no operating point (the digital loop through A1, A2, A3 has no consistent state"
        ),
        "{}",
        simulation.warnings[0]
    );
}

#[test]
fn digital_parts_inside_subcircuits() {
    let ds = run("t
.subckt pair a b
A1 a 0 0 0 0 m 0 0 BUF Vhigh=5 Td=1n
A2 m 0 0 0 0 b 0 0 BUF Vhigh=5 Td=1n
.ends
V1 in 0 5
X1 in out pair
R1 out 0 1k
.op
");
    assert_eq!(signal(&ds, "V(X1:m)")[0], 0.0);
    assert!((signal(&ds, "V(out)")[0] - 5e3 / 1001.0).abs() < 1e-12);
}

#[test]
fn digital_circuits_that_cannot_run_are_errors_naming_their_parts() {
    let error = |netlist: &str| simulate(&parse(netlist).unwrap()).unwrap_err().to_string();
    // A free ring of three inverters, with an unrelated analog part.
    let ring = "t\nA1 n1 0 0 0 0 n2 0 0 BUF Td=1n\nA2 n2 0 0 0 0 n3 0 0 BUF Td=1n\nA3 n3 0 0 0 0 n1 0 0 BUF Td=1n\n";
    let oscillates = "the circuit has no operating point; a transient starts it from power-on";
    let message = error(&format!("{ring}V1 x 0 1\nR1 x 0 1k\n.op\n"));
    assert!(
        message.contains("the digital loop through A1, A2, A3 has no consistent state")
            && message.ends_with(oscillates),
        "{message}"
    );
    // The same ring through an analog node: A3 keeps changing what it drives.
    let through = format!("{ring}R1 n1 0 1k\n");
    let message = error(&format!("{through}.op\n"));
    assert!(
        message.contains("the digital parts `A3` keep changing at the operating point")
            && message.ends_with(oscillates),
        "{message}"
    );
    // A transient of either starts from power-on, and says why.
    for (netlist, cause) in [
        (
            format!("{ring}V1 x 0 1\nR1 x 0 1k\n"),
            "(the digital loop through A1, A2, A3 has no consistent state",
        ),
        (through, "(the digital parts `A3` keep changing)"),
    ] {
        let simulation = simulate(&parse(&format!("{netlist}.tran 0 10n\n")).unwrap())
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(simulation.warnings.len(), 1, "{:?}", simulation.warnings);
        assert!(
            simulation.warnings[0].contains(cause),
            "{}",
            simulation.warnings[0]
        );
    }
    // A net that only inputs connect.
    let message = error("t\nV1 a 0 1\nA1 a x 0 0 0 0 y 0 AND\nR1 y 0 1k\n.op\n");
    assert!(
        message.starts_with("line 3:") && message.contains("`x` connects only inputs"),
        "{message}"
    );
    let message = error("t\nV1 a 0 1\nA1 a 0 0 0 0 0 y 0 BUF Rout=0\nR1 y 0 1k\n.op\n");
    assert!(
        message.starts_with("line 3:") && message.contains("Rout must be positive"),
        "{message}"
    );
}

fn spec_of(netlist: &str, name: &str) -> DigitalSpec {
    let netlist = parse(netlist).unwrap_or_else(|e| panic!("{e}"));
    let element = netlist
        .elements
        .iter()
        .find(|e| e.name == name)
        .unwrap_or_else(|| panic!("no {name}"));
    match &element.kind {
        ElementKind::Digital(spec) => spec.clone(),
        other => panic!("{other:?}"),
    }
}

fn spec(line: &str) -> DigitalSpec {
    let name = line.split_whitespace().next().unwrap().to_string();
    spec_of(&format!("t\n{line}\n"), &name)
}

fn nodes(names: &[Option<&str>]) -> Vec<Option<String>> {
    names.iter().map(|n| n.map(str::to_string)).collect()
}

#[test]
fn gate_pins_and_the_unused_ones() {
    // Pins 1-5 are inputs, 6 is /Q, 7 is Q, 8 the common. A pin tied to the common is
    // unused.
    let and = spec("A1 a b 0 0 0 nq q 0 AND Vhigh=5 Td=10n");
    assert_eq!(and.model, DigitalModel::And);
    assert_eq!(and.inputs, nodes(&[Some("a"), Some("b"), None, None, None]));
    assert_eq!(
        (and.q.as_deref(), and.q_bar.as_deref()),
        (Some("q"), Some("nq"))
    );
    assert_eq!(and.com, "0");
    assert_eq!((and.params.vhigh, and.params.td), (5.0, 10e-9));
    // An inverter is a buffer through /Q.
    let inv = spec("A2 in 0 0 0 0 out 0 0 BUF");
    assert_eq!((inv.q, inv.q_bar.as_deref()), (None, Some("out")));
    // With a common other than ground, an input on ground is used.
    let shifted = spec("A3 x 0 c c c c y c AND");
    assert_eq!(
        shifted.inputs,
        nodes(&[Some("x"), Some("0"), None, None, None])
    );
    assert_eq!(shifted.com, "c");
    // Node names are not case-sensitive.
    let upper = spec("A4 a COM com Com com com y com OR");
    assert_eq!(upper.inputs, nodes(&[Some("a"), None, None, None, None]));
}

#[test]
fn flip_flop_and_schmitt_pins() {
    let d = spec("A1 d 0 clk pre clr nq q 0 DFLOP Td=5n");
    assert_eq!(d.model, DigitalModel::DFlop);
    // D, CLK, PRE, CLR: pins 1, 3, 4 and 5.
    assert_eq!(
        d.inputs,
        nodes(&[Some("d"), Some("clk"), Some("pre"), Some("clr")])
    );
    assert!(!d.params.start_high);
    let high = spec("A2 d 0 clk 0 0 nq q 0 DFLOP ic=1");
    assert_eq!(high.inputs, nodes(&[Some("d"), Some("clk"), None, None]));
    assert!(high.params.start_high);
    let sr = spec("A3 s r 0 0 0 nq q 0 SRFLOP");
    assert_eq!(sr.inputs, nodes(&[Some("s"), Some("r")]));
    let schmitt = spec("A4 in 0 0 0 0 nq q 0 SCHMITT Vt=2.5 Vh=0.5");
    assert_eq!(schmitt.inputs, nodes(&[Some("in")]));
    assert_eq!(
        (schmitt.params.vt, schmitt.params.vh),
        (Some(2.5), Some(0.5))
    );
}

#[test]
fn parameters_and_their_defaults() {
    let all = spec(
        "A1 a 0 0 0 0 0 q 0 BUF Vlow=1 Vhigh=5 Ref=2 Trise=4n Tfall=8n Rout=100 Rhigh=50 Rlow=200 Cout=1p Td=1n tripdt=1n",
    );
    let p = &all.params;
    assert_eq!((p.vlow, p.vhigh, p.reference), (1.0, 5.0, Some(2.0)));
    assert_eq!((p.trise, p.tfall), (4e-9, Some(8e-9)));
    assert_eq!((p.rout, p.rhigh, p.rlow), (100.0, Some(50.0), Some(200.0)));
    assert_eq!((p.cout, p.td, p.tau), (1e-12, 1e-9, 0.0));
    // LTspice's defaults: 0/1 V, 1 ohm, no delay, no ramps.
    let plain = spec("A2 a 0 0 0 0 0 q 0 BUF");
    let p = &plain.params;
    assert_eq!(
        (p.vlow, p.vhigh, p.rout, p.td, p.trise),
        (0.0, 1.0, 1.0, 0.0, 0.0)
    );
    assert_eq!(
        (p.reference, p.tfall, p.rhigh, p.rlow),
        (None, None, None, None)
    );
    // Expressions, and names in any case.
    let expr = spec_of(
        "t\n.param d=3n\na3 a 0 0 0 0 0 q 0 buf td={2*d} TAU=5n\n",
        "a3",
    );
    assert_eq!((expr.params.td, expr.params.tau), (6e-9, 5e-9));
}

#[test]
fn errors_name_the_line_and_what_to_change() {
    for (line, needle) in [
        (
            "A1 a b q AND",
            "expected `Annn n1 n2 n3 n4 n5 n6 n7 n8 model [name=value ...]`",
        ),
        (
            "A1 a 0 0 0 0 0 q 0 COUNTER",
            "`COUNTER` is not supported: LTspice does not document its behavior",
        ),
        (
            "A1 a 0 0 0 0 q 0 0 INV",
            "`INV` is a symbol, not a model: use BUF with the output on pin 6 (/Q)",
        ),
        ("A1 a 0 0 0 0 0 q 0 FOO", "`FOO` is not a digital model"),
        (
            "A1 a 0 0 0 0 0 q 0 AND Vhi=5",
            "`Vhi` is not a parameter of AND; expected one of Vhigh, Vlow, Ref, Trise, Tfall, Tau, Cout, Rout, Rhigh, Rlow, Td, tripdt",
        ),
        (
            "A1 a 0 0 0 0 0 q 0 AND Vt=1",
            "`Vt` is not a parameter of AND",
        ),
        (
            "A1 a 0 0 0 0 0 q 0 SCHMITT Ref=1",
            "`Ref` is not a parameter of SCHMITT",
        ),
        (
            "A1 a 0 0 0 0 0 q 0 BUF Trise=1n Tau=1n",
            "give Trise/Tfall or Tau, not both",
        ),
        (
            "A1 a 0 0 0 0 0 0 0 BUF",
            "neither output is connected (pin 6 is /Q, pin 7 is Q)",
        ),
        ("A1 0 0 0 0 0 0 q 0 AND", "no input is connected"),
        (
            "A1 d x clk 0 0 0 q 0 DFLOP",
            "pin 2 of a DFLOP is not used; tie it to the common (pin 8)",
        ),
        (
            "A1 s r x 0 0 0 q 0 SRFLOP",
            "pin 3 of a SRFLOP is not used; tie it to the common (pin 8)",
        ),
        (
            "A1 a 0 0 0 0 0 q 0 AND ic=1",
            "`ic` is not a parameter of AND",
        ),
        ("A1 d 0 c 0 0 0 q 0 DFLOP ic=2", "`ic` must be 0 or 1"),
        (
            "A1 a 0 0 0 0 0 q 0 BUF Td=x",
            "expected a number for Td, found `x`",
        ),
    ] {
        let error = parse(&format!("t\n{line}\n")).unwrap_err().to_string();
        assert!(
            error.starts_with("line 2: ") && error.contains(needle),
            "{line}: `{error}` should mention `{needle}`"
        );
    }
}

#[test]
fn parts_inside_a_subcircuit_are_renamed() {
    let netlist =
        "t\n.subckt pair a b\nA1 a 0 0 0 0 0 m 0 BUF\nA2 m 0 0 0 0 b 0 0 BUF\n.ends\nX1 p q pair\n";
    let first = spec_of(netlist, "X1:A1");
    assert_eq!(first.inputs[0].as_deref(), Some("p"));
    assert_eq!(first.q.as_deref(), Some("X1:m"));
    let second = spec_of(netlist, "X1:A2");
    assert_eq!(second.inputs[0].as_deref(), Some("X1:m"));
    assert_eq!(second.q_bar.as_deref(), Some("q"));
    assert_eq!(second.com, "0");
}

/// A digital output drives an LED (`IS=1e-20 N=2`, about 1.9 V when lit) through 330 Ω,
/// with no capacitance anywhere: the LED's voltage jumps with the output, by as much
/// however short the time step is, and Newton needs more iterations for the jump than a
/// time point usually gets. The LED's current is then the resistor's.
#[test]
fn an_led_without_capacitance_follows_a_jump() {
    let ds = run(
        "led\nV1 in 0 PULSE(0 5 10u 1n 1n 20u 100u)\nA1 in 0 0 0 0 0 pin 0 BUF Vhigh=3.3 Td=1u\nR1 pin a 330\nD1 a 0 LED\n.model LED D(IS=1e-20 N=2)\n.tran 0 50u\n.end\n",
    );
    let lit = at(&ds, "V(a)", 20e-6);
    assert!((1.7..2.3).contains(&lit), "{lit} V");
    let current = (at(&ds, "V(pin)", 20e-6) - lit) / 330.0;
    let vt = 1.380649e-23 * 300.15 / 1.602176634e-19;
    let diode = 1e-20 * (lit / (2.0 * vt)).exp();
    assert!(
        (diode / current - 1.0).abs() < 1e-2,
        "{diode} A, {current} A"
    );
    assert!(at(&ds, "V(a)", 5e-6).abs() < 1e-3);
    assert!(at(&ds, "V(a)", 45e-6).abs() < 1e-3);
}
