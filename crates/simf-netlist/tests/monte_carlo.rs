//! Monte Carlo: random functions in netlists, when their values are drawn, and the
//! statistics of a circuit made of parts with tolerances.

use simf_netlist::{RunSettings, Simulation, parse};

fn simulate(source: &str) -> Simulation {
    simf_netlist::simulate(&parse(source).unwrap_or_else(|e| panic!("{e}")))
        .unwrap_or_else(|e| panic!("{e}"))
}

/// The value of `name` at the operating point of each run.
fn op(simulation: &Simulation, name: &str) -> Vec<f64> {
    simulation
        .runs
        .iter()
        .map(|run| run.datasets[0].signal(name).unwrap().values[0])
        .collect()
}

/// The resistance of a resistor across a 1 V source, in each run.
fn resistance(simulation: &Simulation, name: &str) -> Vec<f64> {
    op(simulation, &format!("I({name})"))
        .iter()
        .map(|i| 1.0 / i)
        .collect()
}

fn distinct(values: &[f64]) -> bool {
    values
        .iter()
        .enumerate()
        .all(|(k, a)| values[k + 1..].iter().all(|b| a != b))
}

#[test]
fn a_param_draws_once_per_run_and_its_uses_share_the_value() {
    let simulation = simulate(
        "mc\nV1 in 0 1\nR1 in out {x}\nR2 out 0 {x}\n.param x=mc(1k,0.1)\n.step param run 1 5 1\n.op\n",
    );
    // R1 and R2 are the same resistance in every run, so the divider halves exactly.
    assert_eq!(op(&simulation, "V(out)"), [0.5; 5]);
    // A new value in every run, within 1k ± 10 %.
    let x: Vec<f64> = op(&simulation, "I(R1)").iter().map(|i| 0.5 / i).collect();
    assert!(distinct(&x), "{x:?}");
    assert!(x.iter().all(|r| (900.0..=1100.0).contains(r)), "{x:?}");
}

#[test]
fn each_element_expression_draws_its_own_value() {
    let simulation = simulate("mc\nV1 a 0 1\nR1 a 0 {mc(1k,0.1)}\nR2 a 0 {mc(1k,0.1)}\n.op\n");
    assert_ne!(resistance(&simulation, "R1"), resistance(&simulation, "R2"));
}

#[test]
fn each_subcircuit_instance_draws_its_own_parameters() {
    let simulation = simulate(
        "mc\nV1 a 0 1\nX1 a 0 rr\nX2 a 0 rr\n.subckt rr p n\n.param rv=mc(1k,0.1)\nR1 p n {rv}\n.ends\n.op\n",
    );
    assert_ne!(
        resistance(&simulation, "X1:R1"),
        resistance(&simulation, "X2:R1")
    );
}

const PARTS: &str =
    "mc\nV1 a 0 1\nR1 a 0 {mc(1k,0.1)}\nR2 a 0 {agauss(1k,10,1)}\n.step param run 1 4 1\n.op\n";

#[test]
fn reruns_repeat_and_the_seed_changes_the_values() {
    let first = simulate(PARTS);
    assert_eq!(simulate(PARTS).runs, first.runs);
    // The default seed is 1.
    let one = simulate(&format!("{PARTS}.options seed=1\n"));
    assert_eq!(one.runs, first.runs);
    let two = simulate(&format!("{PARTS}.options seed=2\n"));
    assert_ne!(resistance(&two, "R1"), resistance(&first, "R1"));
    assert_ne!(resistance(&two, "R2"), resistance(&first, "R2"));
}

#[test]
fn a_seed_is_a_whole_number() {
    for seed in ["1.5", "-1", "1e20", "random"] {
        let error = parse(&format!("{PARTS}.options reltol=1e-4 seed={seed}\n"))
            .unwrap_err()
            .to_string();
        assert_eq!(
            error,
            format!("line 7: `seed` must be a whole number from 0 to 2^53, found `{seed}`")
        );
    }
}

#[test]
fn the_runs_do_not_depend_on_the_number_of_threads() {
    let source = PARTS.replace("run 1 4 1", "run 1 50 1");
    let netlist = parse(&source).unwrap();
    let with = |jobs| {
        let settings = RunSettings {
            jobs: Some(jobs),
            ..RunSettings::default()
        };
        simf_netlist::simulate_with(&netlist, &settings).unwrap()
    };
    let one = with(1);
    assert_eq!(one.runs.len(), 50);
    assert!(distinct(&resistance(&one, "R1")));
    assert_eq!(with(16).runs, one.runs);
}

#[test]
fn the_runs_of_an_ac_analysis_do_not_depend_on_the_number_of_threads() {
    // Each run chooses its own pivots, whichever run its thread did before.
    let source = "mc\nV1 a 0 AC 1\nR1 a b {mc(1k,0.5)}\nL1 b c {mc(1m,0.5)}\nC1 c 0 {mc(1u,0.5)}\nR2 c 0 {mc(1k,0.5)}\nE1 d 0 c 0 {mc(100,0.5)}\nR3 d c 1Meg\n.step param run 1 50 1\n.ac dec 5 1 100Meg\n";
    let netlist = parse(source).unwrap();
    let with = |jobs| {
        let settings = RunSettings {
            jobs: Some(jobs),
            ..RunSettings::default()
        };
        simf_netlist::simulate_with(&netlist, &settings).unwrap()
    };
    let one = with(1);
    assert_eq!(one.runs.len(), 50);
    assert_ne!(one.runs[0].datasets, one.runs[1].datasets);
    assert_eq!(with(16).runs, one.runs);
}

#[test]
fn stepping_only_a_source_still_draws_new_values_in_each_run() {
    let simulation = simulate("mc\nV1 a 0 1\nR1 a 0 {mc(1k,0.1)}\n.step V1 list 1 2 3 4\n.op\n");
    let r: Vec<f64> = op(&simulation, "V(a)")
        .iter()
        .zip(op(&simulation, "I(R1)"))
        .map(|(v, i)| v / i)
        .collect();
    assert!(distinct(&r), "{r:?}");
}

#[test]
fn the_first_run_draws_what_the_netlist_without_step_draws() {
    let stepped = simulate(PARTS);
    let alone = simulate(&PARTS.replace(".step param run 1 4 1\n", ""));
    assert_eq!(stepped.runs[0].datasets, alone.runs[0].datasets);
}

/// A divider of two equal resistors with independent tolerances: by error
/// propagation, `σ(V(out)) = Vin·√2·σ_R / (4R)`.
#[test]
fn a_divider_of_1_percent_resistors_spreads_as_error_propagation_predicts() {
    const RUNS: usize = 2000;
    let uniform = 10.0 / 3f64.sqrt();
    for (part, sigma_r) in [("mc(1k, 0.01)", uniform), ("agauss(1k, 10, 3)", 10.0 / 3.0)] {
        let simulation = simulate(&format!(
            "divider\nV1 in 0 1\nR1 in out {{{part}}}\nR2 out 0 {{{part}}}\n.step param run 1 {RUNS} 1\n.op\n"
        ));
        let out = op(&simulation, "V(out)");
        let n = out.len() as f64;
        let mean = out.iter().sum::<f64>() / n;
        let sigma = (out.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / (n - 1.0)).sqrt();
        let expected = 2f64.sqrt() * sigma_r / 4e3;
        // The standard error of a sample's sigma is about σ/√(2n): 1.6 % here. 5 % is
        // about three of them.
        assert!(
            (sigma / expected - 1.0).abs() < 0.05,
            "{part}: sigma {sigma}, expected {expected}"
        );
        assert!(
            (mean - 0.5).abs() < 4.0 * expected / n.sqrt(),
            "{part}: mean {mean}"
        );
    }
}
