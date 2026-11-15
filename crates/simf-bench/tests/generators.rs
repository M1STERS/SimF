//! Each generated circuit, at a small size, against a property it must have.

use simf_bench::{
    VDD, behavioral_chain, digital_chain, diode_ladder, inverter_chain, opamp_chain, rc_ladder,
    resistor_grid, ring_oscillator,
};
use simf_core::{Dataset, SolverKind};
use simf_netlist::RunSettings;

fn run(netlist: &str) -> Dataset {
    run_with(netlist, SolverKind::default())
}

fn run_with(netlist: &str, solver: SolverKind) -> Dataset {
    let parsed = simf_netlist::parse(netlist).unwrap_or_else(|e| panic!("{e}\n{netlist}"));
    let settings = RunSettings {
        solver,
        ..RunSettings::default()
    };
    let mut simulation = simf_netlist::simulate_with(&parsed, &settings)
        .unwrap_or_else(|e| panic!("{solver:?}: {e}"));
    assert_eq!(simulation.runs.len(), 1);
    let mut datasets = simulation.runs.remove(0).datasets;
    assert_eq!(datasets.len(), 1);
    datasets.remove(0)
}

fn last(dataset: &Dataset, name: &str) -> f64 {
    let signal = dataset.signal(name).unwrap_or_else(|| panic!("no {name}"));
    *signal.values.last().unwrap()
}

#[test]
fn the_resistor_grid_is_antisymmetric() {
    let n = 7;
    let op = run(&resistor_grid(n));
    let v = |i: usize, j: usize| {
        if (i, j) == (n - 1, n - 1) {
            0.0
        } else {
            last(&op, &format!("V(g{i}_{j})"))
        }
    };
    for i in 0..n {
        for j in 0..n {
            let sum = v(i, j) + v(n - 1 - i, n - 1 - j);
            assert!((sum - 1.0).abs() < 1e-12, "({i},{j}): {sum}");
        }
    }
    assert!((v(n / 2, n / 2) - 0.5).abs() < 1e-12);
    assert_eq!(v(0, 0), 1.0);
}

#[test]
fn a_grid_of_ten_thousand_unknowns_is_solved_exactly() {
    // 100x100 nodes, with the default (sparse) solver. The dense one would need 800 MB.
    let n = 100;
    let op = run(&resistor_grid(n));
    for (i, j) in [(0, 1), (3, 70), (50, 50), (99, 0), (12, 99)] {
        let v = |i: usize, j: usize| {
            if (i, j) == (n - 1, n - 1) {
                0.0
            } else {
                last(&op, &format!("V(g{i}_{j})"))
            }
        };
        let sum = v(i, j) + v(n - 1 - i, n - 1 - j);
        assert!((sum - 1.0).abs() < 1e-11, "({i},{j}): {sum}");
    }
}

#[test]
fn the_rc_ladder_settles_at_the_input() {
    let n = 20;
    let tran = run(&rc_ladder(n));
    let end = last(&tran, &format!("V(r{n})"));
    assert!((end - 1.0).abs() < 1e-3, "V(r{n}) = {end}");
    // A diffusion line: at every time, each node is below the one before it.
    for k in 1..n {
        let a = &tran.signal(&format!("V(r{k})")).unwrap().values;
        let b = &tran.signal(&format!("V(r{})", k + 1)).unwrap().values;
        assert!(a.iter().zip(b).all(|(a, b)| a >= b), "r{k}");
    }
}

#[test]
fn the_diode_ladder_falls_along_the_chain() {
    let n = 10;
    let dc = run(&diode_ladder(n));
    assert_eq!(dc.axis.as_ref().unwrap().values.len(), 101);
    let v: Vec<f64> = (1..=n).map(|k| last(&dc, &format!("V(d{k})"))).collect();
    assert!(v[0] > 0.6 && v[0] < 0.75, "first diode at {}", v[0]);
    assert!(v.windows(2).all(|w| w[0] > w[1]), "{v:?}");
    // Kirchhoff's current law at every node, at 5 V. A diode's current is its model's
    // current at the final solution, which Newton found from the linearization before
    // it, so the law holds to what is left of Newton's last step (2e-9 at d1).
    for k in 1..n {
        let into = last(&dc, &format!("I(R{k})"));
        let out = last(&dc, &format!("I(D{k})")) + last(&dc, &format!("I(R{})", k + 1));
        assert!(
            (into - out).abs() <= 1e-6 * into.abs() + 1e-15,
            "node d{k}: {into} in, {out} out"
        );
    }
}

#[test]
fn the_inverter_chain_passes_the_step_on() {
    for n in [3, 4] {
        let tran = run(&inverter_chain(n));
        let end = last(&tran, &format!("V(c{n})"));
        let expected = if n % 2 == 0 { VDD } else { 0.0 };
        assert!((end - expected).abs() < 0.01 * VDD, "{n} stages: {end}");
    }
}

/// A regression test. From 12 stages on, the second Newton iteration linearizes every
/// inverter at its switching point, where each has a gain of about 50, and the matrix
/// is numerically singular. That used to end the simulation; now, as in SPICE3, the
/// operating point is found with gmin stepping.
#[test]
fn a_long_inverter_chain_has_an_operating_point() {
    let n = 20;
    let netlist = inverter_chain(n).replace(".tran", ".op\n* .tran");
    let op = run(&netlist);
    for k in 1..=n {
        let v = last(&op, &format!("V(c{k})"));
        // The input is at 0 V: odd stages high, even stages low.
        let expected = if k % 2 == 1 { VDD } else { 0.0 };
        assert!((v - expected).abs() < 1e-3, "V(c{k}) = {v}");
    }
}

/// A regression test. The first time step used to be `1e-5·tmax`: 6e-16 s for a 3 ns
/// run. There a gate capacitance is a conductance of about 10 S, which turns the
/// rounding of the node voltages into picoamperes of noise in the input source's
/// current, more than `abstol`; Newton never converged and every cut of the step made
/// the noise larger. Which stop times failed depended on rounding (2 and 4 ns worked).
#[test]
fn a_sixteen_stage_inverter_chain_runs_to_short_stop_times() {
    let n = 16;
    for stop in ["3e-9", "5e-9"] {
        let netlist = inverter_chain(n).replace(".tran 0 ", &format!(".tran 0 {stop}\n* "));
        let tran = run(&netlist);
        // The input rises at 1 to 1.2 ns, so by 3 ns the first output is low.
        let first = last(&tran, "V(c1)");
        assert!(first.abs() < 0.01 * VDD, "stop {stop}: V(c1) = {first}");
    }
}

/// A regression test. A `tstep` of 0.1 ps or less makes the first step about 1e-16 s.
/// There the gate capacitances are conductances of tens of siemens, and the rounding of
/// the solution put more noise into the input source's current than Newton's tolerance:
/// Newton never converged, and every cut of the step made the noise larger. Which runs
/// failed depended on rounding (16 stages failed at 0.1 ps with the sparse solver, 24
/// stages at both sizes). An explicit `tmax` keeps the run short.
#[test]
fn a_twenty_four_stage_inverter_chain_runs_with_tiny_output_steps() {
    let n = 24;
    for tstep in ["1e-13", "1e-14"] {
        let netlist =
            inverter_chain(n).replace(".tran 0 ", &format!(".tran {tstep} 3e-9 0 1e-10\n* "));
        for solver in [SolverKind::Dense, SolverKind::Sparse] {
            let tran = run_with(&netlist, solver);
            let first = last(&tran, "V(c1)");
            assert!(
                first.abs() < 0.01 * VDD,
                "tstep {tstep}, {solver:?}: V(c1) = {first}"
            );
        }
    }
}

#[test]
fn the_ring_oscillator_oscillates() {
    let n = 5;
    let periods = 6;
    let tran = run(&ring_oscillator(n, periods));
    let v = &tran.signal("V(o1)").unwrap().values;
    // Rising crossings of half the supply.
    let rising = v
        .windows(2)
        .filter(|w| w[0] < VDD / 2.0 && w[1] >= VDD / 2.0)
        .count();
    assert!(rising >= periods / 2, "only {rising} rising edges");
    let (low, high) = v
        .iter()
        .fold((f64::MAX, f64::MIN), |(l, h), &x| (l.min(x), h.max(x)));
    assert!(low < 0.1 * VDD && high > 0.9 * VDD, "swing {low} to {high}");
}

#[test]
fn the_digital_chain_repeats_the_clock_its_delay_later() {
    // The clock is high from 5.05 ns to 15.05 ns of every 20 ns period; each of the n
    // inverters adds 1 ns. Away from the edges, the last net is the clock's value n ns
    // earlier, inverted when n is odd.
    for n in [4, 5] {
        let tran = run(&digital_chain(n, 3));
        let time = &tran.axis.as_ref().unwrap().values;
        let last = &tran.signal(&format!("V(d{n})")).unwrap().values;
        let delay = n as f64 * 1e-9;
        let mut checked = 0;
        for (&t, &v) in time.iter().zip(last) {
            let phase = (t - delay - 5.05e-9).rem_euclid(20e-9);
            if t < delay + 5.05e-9
                || (phase - 10e-9).abs() < 0.5e-9
                || phase < 0.5e-9
                || phase > 19.5e-9
            {
                continue;
            }
            let clock = phase < 10e-9;
            let expected = if clock == (n % 2 == 0) { VDD } else { 0.0 };
            assert_eq!(v, expected, "n = {n}, t = {t}");
            checked += 1;
        }
        assert!(checked > 20, "only {checked} points");
    }
}

#[test]
fn a_stepped_netlist_runs_the_same_circuit_again() {
    let netlist = simf_bench::stepped(&inverter_chain(3), 4);
    assert!(
        netlist.ends_with(".step param run 1 4 1\n.end\n"),
        "{netlist}"
    );
    let parsed = simf_netlist::parse(&netlist).unwrap();
    let simulation = simf_netlist::simulate(&parsed).unwrap();
    assert_eq!(simulation.runs.len(), 4);
    for run in &simulation.runs[1..] {
        assert_eq!(run.datasets, simulation.runs[0].datasets);
    }
}

#[test]
fn the_opamp_chain_has_unity_gain_at_low_frequency() {
    let n = 3;
    let ac = run(&opamp_chain(n));
    let out = ac.signal(&format!("V(b{n})")).unwrap();
    let at_1hz = out.complex(0);
    assert!((at_1hz.norm() - 1.0).abs() < 1e-3, "{at_1hz}");
    assert!(at_1hz.arg().abs() < 1e-3, "{at_1hz}");
}

#[test]
fn the_behavioral_chain_meets_kirchhoffs_law() {
    // At every node, the current in from the left equals the current out to the right
    // plus the formula's current to ground, `1m·tanh(v/0.5) + 0.2m·v³`, to well within
    // the convergence tolerance (currents are about 1 mA).
    let n = 6;
    let dc = run(&behavioral_chain(n));
    let points = dc.axis.as_ref().unwrap().values.len();
    assert_eq!(points, 101);
    let v = |k: usize, i: usize| dc.signal(&format!("V(b{k})")).unwrap().values[i];
    for i in 0..points {
        for k in 1..=n {
            let right = if k < n {
                (v(k, i) - v(k + 1, i)) / 1e3
            } else {
                0.0
            };
            let x = v(k, i);
            let formula = 1e-3 * (x / 0.5).tanh() + 0.2e-3 * x.powi(3);
            let residual = (v(k - 1, i) - x) / 1e3 - right - formula;
            assert!(residual.abs() < 1e-9, "node {k}, point {i}: {residual}");
        }
    }
    // The input sweeps to 5 V and each node is lower than the one before.
    assert!((v(0, points - 1) - 5.0).abs() < 1e-12);
    assert!((1..=n).all(|k| v(k, points - 1) < v(k - 1, points - 1)));
}
