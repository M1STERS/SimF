//! Where digital pins meet analog nodes: when an input reads a node that an output
//! steps, and the currents of the pins.

use simf_core::Dataset;
use simf_netlist::{Simulation, parse, simulate};

const NS: f64 = 1e-9;

fn simulation(netlist: &str) -> Simulation {
    let netlist = parse(netlist).unwrap_or_else(|e| panic!("{e}"));
    simulate(&netlist).unwrap_or_else(|e| panic!("{e}"))
}

fn run(netlist: &str) -> Dataset {
    simulation(netlist).runs.remove(0).datasets.remove(0)
}

fn signal<'a>(ds: &'a Dataset, name: &str) -> &'a [f64] {
    &ds.signal(name)
        .unwrap_or_else(|| panic!("no {name}"))
        .values
}

fn times(ds: &Dataset) -> &[f64] {
    &ds.axis.as_ref().unwrap().values
}

/// The time of the last point before `name` first reaches `level`: where an output
/// that steps at a time point changes.
fn last_before(ds: &Dataset, name: &str, level: f64) -> f64 {
    let (t, v) = (times(ds), signal(ds, name));
    let k = v
        .iter()
        .position(|&x| x >= level)
        .unwrap_or_else(|| panic!("{name} never reaches {level}"));
    t[k - 1]
}

/// A chain of five buffers, each output on a resistor, so that each is an analog node
/// the next buffer watches.
fn chain(params: &str) -> String {
    let mut netlist = String::from("chain\nV0 n0 0 PULSE(0 5 10n 1n 1n 49n 100n)\n");
    for k in 1..=5 {
        netlist += &format!(
            "A{k} n{} 0 0 0 0 0 n{k} 0 BUF Vhigh=5 {params}\nR{k} n{k} 0 1k\n",
            k - 1
        );
    }
    netlist + ".tran 0 100n\n"
}

#[test]
fn an_input_reads_a_step_of_an_analog_node_when_it_happens() {
    // The clock crosses 2.5 V at 10.5 ns, so buffer k steps its node at 10.5 + k ns. A
    // node on a resistor follows its driver at once: the next buffer reads it at the
    // step, located like any crossing to 1e-9 of tstop.
    let sim = simulation(&chain("Td=1n"));
    let ds = &sim.runs[0].datasets[0];
    let tolerance = 1e-9 * 100.0 * NS;
    for k in 1..=5 {
        let step = last_before(ds, &format!("V(n{k})"), 2.5);
        let ideal = (10.5 + k as f64) * NS;
        assert!(
            (step - ideal).abs() <= k as f64 * tolerance,
            "n{k} steps at {step:e}, {:e} s from {ideal:e}",
            step - ideal
        );
    }
    // A step that is read where it happens needs no search: the 10 edges of the 5
    // buffers retake no step.
    assert!(
        sim.statistics.rejected_steps <= 10,
        "{} steps retaken",
        sim.statistics.rejected_steps
    );
}

/// Whether a time point is in `(start, start + width]`.
fn has_point_after(ds: &Dataset, start: f64, width: f64) -> bool {
    times(ds).iter().any(|&t| t > start && t <= start + width)
}

#[test]
fn only_an_output_that_jumps_takes_a_short_step() {
    // A step jumps the node it drives, so a point follows the change within 1e-9 of
    // tstop; a ramp moves it continuously, so the steps after it need no such point.
    let tolerance = 1e-9 * 100.0 * NS;
    let step = run(&chain("Td=1n"));
    assert!(has_point_after(&step, 11.5 * NS, tolerance));
    let ramp = run(&chain("Td=1n Trise=1n"));
    assert!(!has_point_after(&ramp, 11.5 * NS, tolerance));
    // A ramp whose resistance changes (Rlow to Rhigh) jumps a loaded node.
    let resistances = run(&chain("Td=1n Trise=1n Rlow=10 Rhigh=100"));
    assert!(has_point_after(&resistances, 11.5 * NS, tolerance));
}

/// The value of `name` at the first time point at or after `time`.
fn after(ds: &Dataset, name: &str, time: f64) -> f64 {
    let k = times(ds).partition_point(|&t| t < time);
    signal(ds, name)[k]
}

fn close(actual: f64, expected: f64) -> bool {
    (actual - expected).abs() <= 1e-9 * expected.abs().max(1e-6)
}

#[test]
fn the_pins_of_outputs_on_analog_nodes_report_their_currents() {
    // A1's Q (pin 7) drives R1 through Rout = 50 Ω; its /Q (pin 6) is pulled to 2.5 V
    // through R2. A pin's current flows into it, as LTspice reports `I7(A1)`; the
    // common (pin 8) carries what the outputs give out.
    let ds = run("t
V1 in 0 PULSE(0 5 10n 1n 1n 39n 100n)
A1 in 0 0 0 0 nq q 0 BUF Vhigh=5 Td=1n Rout=50
R1 q 0 50
Vh h 0 2.5
R2 nq h 100
A2 in 0 0 0 0 0 mid 0 BUF Vhigh=5 Td=1n
A3 mid 0 0 0 0 0 out 0 BUF Vhigh=5 Td=1n
.tran 0 100n
");
    let (i6, i7, i8) = ("I6(A1)", "I7(A1)", "I8(A1)");
    // Before the input rises: Q low, /Q high (4.17 V at the pin, between 5 V behind
    // 50 Ω and 2.5 V behind 100 Ω).
    assert!(close(signal(&ds, i7)[0], 0.0));
    let high = 2.5 / 150.0;
    assert!(close(signal(&ds, i6)[0], -high), "{}", signal(&ds, i6)[0]);
    assert!(close(signal(&ds, i8)[0], high));
    // From 11.5 ns: Q high gives 50 mA to R1; /Q low takes 2.5/150 A from R2.
    assert!(close(after(&ds, i7, 20.0 * NS), -0.05));
    assert!(close(after(&ds, i6, 20.0 * NS), high));
    assert!(close(after(&ds, i8, 20.0 * NS), 0.05 - high));
    // Inputs draw no current, and an output on a digital net (`mid`) or with nothing
    // on it (`out` only has a gate's output) drives no analog node: none is reported.
    for name in ["I1(A1)", "I2(A1)", "I7(A2)", "I8(A2)", "I1(A3)", "I7(A3)"] {
        assert!(ds.signal(name).is_none(), "{name} is reported");
    }
}

#[test]
fn an_outputs_capacitance_is_inside_its_pin() {
    // Cout is part of the output, from pin 7 to the common: while it charges, with up to
    // 5 mA, the pin gives out only what the load takes (here R1, 1 µA at most). Right
    // after a change, a step of 5e-17 s leaves the capacitance's current with rounding
    // of about 1e-11 A.
    let ds = run("t
V1 in 0 PULSE(0 5 10n 1n 1n 39n 100n)
A1 in 0 0 0 0 0 q 0 BUF Vhigh=5 Td=1n Rout=1k Cout=1p
R1 q 0 5Meg
A2 q 0 0 0 0 0 out 0 BUF Vhigh=5 Td=1n
.tran 0 100n
");
    let (v, i7, i8) = (
        signal(&ds, "V(q)"),
        signal(&ds, "I7(A1)"),
        signal(&ds, "I8(A1)"),
    );
    let t = times(&ds);
    for k in 0..v.len() {
        let load = v[k] / 5e6;
        let error = (i7[k] + load).abs();
        assert!(
            error < 1e-8 * 5e-3,
            "{} against {} at {:e}",
            i7[k],
            -load,
            t[k]
        );
        assert_eq!(i8[k], -i7[k]);
    }
}

#[test]
fn pin_currents_at_an_operating_point_and_in_an_ac_analysis() {
    // At the operating point Q is high behind 100 Ω, into R1 to 0 V: 25 mA. Small
    // signals see the output as 100 Ω and Cout = 1 nF to the common.
    let netlist = "t
V1 in 0 5
A1 in 0 0 0 0 0 q 0 BUF Vhigh=5 Rout=100 Cout=1n
Vs s 0 0 AC 1
R1 s q 100
.op
";
    let ds = run(netlist);
    assert!(close(signal(&ds, "I7(A1)")[0], -0.025));
    assert!(close(signal(&ds, "I8(A1)")[0], 0.025));
    // At 1/(2π) MHz (ω = 1e6 rad/s), the current R1 brings into Q is what pin 7 takes.
    let ds = run(&netlist.replace(".op", ".ac lin 1 159154.94309189535 159154.94309189535"));
    let (i7, i8, ir) = (
        ds.signal("I7(A1)").unwrap().complex(0),
        ds.signal("I8(A1)").unwrap().complex(0),
        ds.signal("I(R1)").unwrap().complex(0),
    );
    let v = ds.signal("V(q)").unwrap().complex(0);
    let expected = v * simf_core::Complex64::new(0.01, 1e-3);
    assert!((i7 - expected).norm() < 1e-12, "{i7} against {expected}");
    assert!((i7 - ir).norm() < 1e-12, "{i7} against I(R1) = {ir}");
    assert!((i8 + i7).norm() < 1e-15);
}
