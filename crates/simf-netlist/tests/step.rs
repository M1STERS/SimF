//! `.step`: what the lines say, and the runs they produce.

use simf_netlist::{Netlist, RunSettings, Simulation, Step, StepTarget, parse};

const DIVIDER: &str = "divider\nV1 in 0 1\nR1 in out 1k\nR2 out 0 {r}\n.param r=1k\n.op\n";

fn steps(lines: &str) -> Vec<Step> {
    parse(&format!("{DIVIDER}{lines}")).unwrap().steps
}

fn error(lines: &str) -> String {
    parse(&format!("{DIVIDER}{lines}")).unwrap_err().to_string()
}

fn assert_values(actual: &[f64], expected: &[f64]) {
    assert_eq!(actual.len(), expected.len(), "{actual:?}");
    for (a, e) in actual.iter().zip(expected) {
        assert!(
            (a - e).abs() <= 1e-12 * e.abs(),
            "{actual:?} != {expected:?}"
        );
    }
}

#[test]
fn a_netlist_without_step_has_no_steps() {
    assert!(steps("").is_empty());
}

#[test]
fn a_parameter_steps_through_a_list() {
    let steps = steps(".step param R list 1k 2k 5k\n");
    assert_eq!(steps.len(), 1);
    assert_eq!(steps[0].target, StepTarget::Param("R".into()));
    assert_values(&steps[0].values, &[1e3, 2e3, 5e3]);
    assert_eq!(steps[0].line, 7);
}

#[test]
fn linear_steps_follow_the_rule_of_dc_sweeps() {
    assert_values(
        &steps(".step param x 1 2 0.25\n")[0].values,
        &[1.0, 1.25, 1.5, 1.75, 2.0],
    );
    assert_values(
        &steps(".step lin param x 1n 3n 1n\n")[0].values,
        &[1e-9, 2e-9, 3e-9],
    );
    // The stop value is included only when the range is a whole number of increments.
    assert_values(
        &steps(".step param x 1 2 0.3\n")[0].values,
        &[1.0, 1.3, 1.6, 1.9],
    );
    // Downwards, in the order written.
    assert_values(&steps(".step param x 3 1 -1\n")[0].values, &[3.0, 2.0, 1.0]);
}

#[test]
fn logarithmic_steps_take_points_per_decade_or_octave() {
    let root10 = 10f64.sqrt();
    assert_values(
        &steps(".step dec param r 100 10k 2\n")[0].values,
        &[100.0, 100.0 * root10, 1e3, 1e3 * root10, 1e4],
    );
    assert_values(
        &steps(".step oct param r 1k 4k 1\n")[0].values,
        &[1e3, 2e3, 4e3],
    );
    // `stop` is included only when it is one of the steps.
    assert_values(
        &steps(".step oct param r 1k 5k 1\n")[0].values,
        &[1e3, 2e3, 4e3],
    );
}

#[test]
fn sources_and_model_parameters_can_be_stepped() {
    let steps = steps(".step V1 list 1 2\n.step NPN QN(BF) 50 150 50\n");
    assert_eq!(steps[0].target, StepTarget::Source("V1".into()));
    assert_values(&steps[0].values, &[1.0, 2.0]);
    assert_eq!(
        steps[1].target,
        StepTarget::Model {
            kind: "NPN".into(),
            model: "QN".into(),
            parameter: "BF".into(),
        }
    );
    assert_values(&steps[1].values, &[50.0, 100.0, 150.0]);
}

#[test]
fn step_values_can_be_expressions() {
    let steps = steps(".param rmax=4k\n.step param x {rmax/4} {rmax} {rmax/4}\n");
    assert_values(&steps[0].values, &[1e3, 2e3, 3e3, 4e3]);
}

#[test]
fn targets_have_the_names_shown_with_each_run() {
    let steps = steps(".step param Rload list 1\n.step V1 list 1\n.step NPN QN(BF) list 1\n");
    let names: Vec<String> = steps.iter().map(|s| s.target.name()).collect();
    assert_eq!(names, ["Rload", "V1", "QN(BF)"]);
}

#[test]
fn step_errors() {
    assert_eq!(
        error(".step temp list 0 27\n"),
        "line 7: `.step temp` is not supported: SimF does not model temperature yet"
    );
    assert_eq!(
        error(
            ".step param a list 1\n.step param b list 1\n.step param c list 1\n.step param d list 1\n"
        ),
        "line 10: at most three `.step` lines can be nested"
    );
    assert_eq!(
        error(".step param r list 1\n.step param R list 2\n"),
        "line 8: `R` is already stepped on line 7"
    );
    assert_eq!(
        error(".step param x 1 2 0\n"),
        "line 7: invalid `.step`: step must not be zero"
    );
    assert_eq!(
        error(".step param x 1 2 -1\n"),
        "line 7: invalid `.step`: a step of -1 never gets from 1 to 2"
    );
    assert_eq!(
        error(".step dec param x 0 10 5\n"),
        "line 7: invalid `.step`: a `dec` step needs positive start and stop values"
    );
    assert_eq!(
        error(".step oct param x 1 8 0.5\n"),
        "line 7: invalid `.step`: the points per octave must be a whole number of at least 1"
    );
    assert_eq!(
        error(".step dec param x list 1 2\n"),
        "line 7: invalid `.step`: a list takes no `lin`, `dec` or `oct`"
    );
    for malformed in [
        ".step\n",
        ".step param\n",
        ".step param x 1 2\n",
        ".step param x list\n",
    ] {
        assert_eq!(
            error(malformed),
            "line 7: expected `.step [lin|dec|oct] param NAME start stop step` or `.step param NAME list value ...`; a source or `TYPE MODEL(PARAMETER)` can take the place of `param NAME`",
            "{malformed}"
        );
    }
    assert_eq!(
        error(".subckt half a b\n.step param r list 1 2\nR1 a b 1k\n.ends\n"),
        "line 8: `.step` is not allowed inside a subcircuit"
    );
}

#[test]
fn netlists_with_steps_are_cloned_and_compared_whole() {
    let netlist: Netlist = parse(&format!("{DIVIDER}.step param r list 1k 2k\n")).unwrap();
    assert_eq!(netlist.clone(), netlist);
}

// ---------------------------------------------------------------------------------
// Running the steps
// ---------------------------------------------------------------------------------

fn simulate(source: &str) -> Simulation {
    simf_netlist::simulate(&parse(source).unwrap()).unwrap_or_else(|e| panic!("{e}"))
}

fn run_error(source: &str) -> String {
    simf_netlist::simulate(&parse(source).unwrap())
        .unwrap_err()
        .to_string()
}

/// The value of `name` at the operating point of each run.
fn op(simulation: &Simulation, name: &str) -> Vec<f64> {
    simulation
        .runs
        .iter()
        .map(|run| run.datasets[0].signal(name).unwrap().values[0])
        .collect()
}

#[test]
fn a_netlist_without_step_gives_one_run() {
    let simulation = simulate(DIVIDER);
    assert!(simulation.steps.is_empty());
    assert_eq!(simulation.runs.len(), 1);
    assert!(simulation.runs[0].step.is_empty());
    assert_values(&op(&simulation, "V(out)"), &[0.5]);
}

#[test]
fn a_stepped_parameter_replaces_the_top_level_param() {
    let simulation = simulate(&format!("{DIVIDER}.step param r list 1k 3k\n"));
    assert_eq!(simulation.runs.len(), 2);
    assert_eq!(simulation.runs[0].step, [("r".to_string(), 1e3)]);
    assert_eq!(simulation.runs[1].step, [("r".to_string(), 3e3)]);
    assert_values(&op(&simulation, "V(out)"), &[0.5, 0.75]);
}

#[test]
fn a_parameter_defined_only_by_its_step() {
    let source = "t\nV1 in 0 1\nR1 in out 1k\nR2 out 0 {rb}\n.step param rb list 1k 3k\n.op\n";
    assert_values(&op(&simulate(source), "V(out)"), &[0.5, 0.75]);
}

#[test]
fn the_first_step_line_changes_fastest() {
    let source = "t\nV1 in 0 1\nR1 in out {ra}\nR2 out 0 {rb}\n.step param ra list 1 2\n.step param rb list 10 20 30\n.op\n";
    let simulation = simulate(source);
    let steps: Vec<Vec<f64>> = simulation
        .runs
        .iter()
        .map(|run| run.step.iter().map(|(_, value)| *value).collect())
        .collect();
    assert_eq!(
        steps,
        [
            [1.0, 10.0],
            [2.0, 10.0],
            [1.0, 20.0],
            [2.0, 20.0],
            [1.0, 30.0],
            [2.0, 30.0]
        ]
    );
    let expected: Vec<f64> = steps.iter().map(|s| s[1] / (s[0] + s[1])).collect();
    assert_values(&op(&simulation, "V(out)"), &expected);
}

#[test]
fn a_stepped_source_changes_its_dc_value() {
    let simulation = simulate(&format!("{DIVIDER}.step V1 list 1 2 -4\n"));
    assert_eq!(simulation.runs[2].step, [("V1".to_string(), -4.0)]);
    assert_values(&op(&simulation, "V(out)"), &[0.5, 1.0, -2.0]);
}

#[test]
fn a_stepped_model_parameter_is_the_same_as_editing_the_model() {
    let diode =
        |is: &str| format!("t\nV1 a 0 5\nR1 a d 1k\nD1 d 0 DX\n.model DX D(IS={is} N=1.5)\n.op\n");
    let stepped = simulate(&format!(
        "{}.step D DX(IS) list 1e-14 1e-12\n",
        diode("1e-16")
    ));
    for (run, is) in stepped.runs.iter().zip(["1e-14", "1e-12"]) {
        let alone = simulate(&diode(is));
        assert_eq!(run.datasets, alone.runs[0].datasets, "IS={is}");
    }
    assert_eq!(stepped.runs[1].step, [("DX(IS)".to_string(), 1e-12)]);
}

#[test]
fn results_do_not_depend_on_the_number_of_threads() {
    let source = "t\nV1 a 0 PULSE(0 5 0 1u 1u 5u 10u)\nR1 a d {r}\nD1 d 0 DX\nC1 d 0 1n\n.model DX D(IS=1e-14)\n.step param r 100 1k 100\n.step NPN QN(BF) list 1\n.tran 0 20u\n.model QN NPN\n";
    let netlist = parse(source).unwrap();
    let with = |jobs| {
        let settings = RunSettings {
            jobs,
            ..RunSettings::default()
        };
        simf_netlist::simulate_with(&netlist, &settings).unwrap()
    };
    let one = with(Some(1));
    assert_eq!(one.runs.len(), 10);
    for jobs in [Some(3), Some(16), None] {
        let other = with(jobs);
        assert_eq!(other.runs, one.runs, "{jobs:?} threads");
        assert_eq!(
            other.statistics.factorizations,
            one.statistics.factorizations
        );
    }
}

#[test]
fn statistics_add_up_over_the_runs() {
    let stepped = simulate(&format!("{DIVIDER}.step param r list 1k 3k\n"));
    let first = simulate(&DIVIDER.replace("{r}", "1k"));
    assert_eq!(
        stepped.statistics.factorizations,
        2 * first.statistics.factorizations
    );
    assert_eq!(stepped.statistics.unknowns, first.statistics.unknowns);
}

#[test]
fn a_failing_run_names_its_step() {
    // The first failing run in order is reported, whichever thread finished first.
    assert_eq!(
        run_error(&format!("{DIVIDER}.step param r list 1k 0 -0\n")),
        "step r=0: line 4: invalid value for `R2`: resistance must not be zero; use a 0 V voltage source for a short circuit"
    );
}

#[test]
fn step_targets_must_exist_and_fit() {
    assert_eq!(
        run_error(&format!("{DIVIDER}.step V9 list 1 2\n")),
        "line 7: `.step V9`: there is no independent source `V9`"
    );
    assert_eq!(
        run_error(&format!("{DIVIDER}.step R1 list 1 2\n")),
        "line 7: `.step R1`: `R1` is not an independent source; to step its value, write it as a parameter (`{r}`) and step that (`.step param r ...`)"
    );
    assert_eq!(
        run_error("t\nV1 in 0 SIN(0 1 1k)\nR1 in 0 1k\n.step V1 list 1 2\n.tran 1m\n"),
        "line 4: `.step V1`: `V1` has a waveform, and `.step` changes only a source's DC value"
    );
    assert_eq!(
        run_error("t\nV1 in 0 1\nR1 in 0 1k\n.step V1 list 1 2\n.dc V1 0 1 0.5\n"),
        "line 4: `.step V1`: `V1` is swept by `.dc`, so it cannot also be stepped"
    );
    assert_eq!(
        run_error(&format!("{DIVIDER}.step NPN QX(BF) list 1 2\n")),
        "line 7: `.step NPN QX(BF)`: there is no model `QX`"
    );
    assert_eq!(
        run_error(
            "t\nV1 a 0 5\nR1 a d 1k\nD1 d 0 DX\n.model DX D\n.step NPN DX(IS) list 1 2\n.op\n"
        ),
        "line 6: `.step NPN DX(IS)`: `DX` is a D model, not NPN"
    );
}

#[test]
fn a_stepped_netlist_without_an_analysis_says_so_once() {
    let netlist = parse("t\nV1 a 0 1\nR1 a 0 {r}\n.step param r list 1 2\n").unwrap();
    assert_eq!(
        simf_netlist::simulate(&netlist).unwrap_err(),
        simf_netlist::RunError::NoAnalysis
    );
}
