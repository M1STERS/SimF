//! Behavioral sources: `B` with `V=` or `I=`, and `E`/`G` with `VALUE=` or `TABLE`.

use simf_netlist::{Simulation, parse, simulate};

fn run(netlist: &str) -> Simulation {
    let parsed = parse(netlist).unwrap_or_else(|e| panic!("{e}"));
    simulate(&parsed).unwrap_or_else(|e| panic!("{e}"))
}

/// The value of `signal` at the first point of the first analysis.
fn first(netlist: &str, signal: &str) -> f64 {
    run(netlist).runs[0].datasets[0]
        .signal(signal)
        .unwrap_or_else(|| panic!("no {signal}"))
        .values[0]
}

fn close(got: f64, expected: f64, what: &str) {
    assert!(
        (got - expected).abs() <= 1e-9 * expected.abs().max(1e-3),
        "{what} = {got}, expected {expected}"
    );
}

#[test]
fn a_voltage_source_of_a_formula() {
    let netlist = "multiplier
V1 a 0 3
V2 b 0 4
B1 out 0 V=V(a)*V(b)
R1 out 0 1k
.op
.end
";
    close(first(netlist, "V(out)"), 12.0, "V(out)");
    // It delivers 12 mA, so its current, from n+ through it to n-, is negative.
    close(first(netlist, "I(B1)"), -12e-3, "I(B1)");
}

#[test]
fn a_current_source_of_a_formula() {
    // A positive current leaves the source at its second node.
    let netlist = "transconductance
V1 a 0 3
B1 0 out I=2m*V(a)
R1 out 0 1k
.op
.end
";
    close(first(netlist, "V(out)"), 6.0, "V(out)");
    close(first(netlist, "I(B1)"), 6e-3, "I(B1)");
}

#[test]
fn a_nonlinear_formula_is_solved_by_newton() {
    // (1 - v)/1k = 1m·v², so v² + v - 1 = 0.
    let netlist = "square law
V1 in 0 1
R1 in out 1k
B1 out 0 I=1m*V(out)**2
.op
.end
";
    close(
        first(netlist, "V(out)"),
        (5f64.sqrt() - 1.0) / 2.0,
        "V(out)",
    );
}

#[test]
fn formulas_read_parameters_currents_and_differences() {
    let netlist = "names
.param g=3
V1 a 0 2
V2 b 0 0.5
Vs a s 0
Rs s 0 1k
B1 o1 0 V=g*V(a, b) + {g}
B2 o2 0 V=1k*I(Vs)
R1 o1 0 1k
R2 o2 0 1k
.op
.end
";
    close(first(netlist, "V(o1)"), 3.0 * 1.5 + 3.0, "V(o1)");
    close(first(netlist, "V(o2)"), 2.0, "V(o2)");
}

#[test]
fn a_formula_of_time() {
    let simulation = run("sine of time
B1 out 0 V=sin(2*pi*1k*time)
R1 out 0 1k
.tran 0 1m 0 10u
.end
");
    let data = &simulation.runs[0].datasets[0];
    let time = &data.signal("time").unwrap().values;
    let out = &data.signal("V(out)").unwrap().values;
    assert!(time.len() > 50);
    for (t, v) in time.iter().zip(out) {
        let expected = (2.0 * std::f64::consts::PI * 1e3 * t).sin();
        assert!((v - expected).abs() < 1e-12, "at {t}: {v} vs {expected}");
    }
}

#[test]
fn value_and_table_on_controlled_sources() {
    let netlist = "value and table
V1 a 0 1.5
E1 o1 0 VALUE={2*V(a)+1}
E2 o2 0 value = { V(a) ** 2 }
G1 0 o3 TABLE {V(a)} = (0,0) (1,1m) (2,4m)
G2 0 o4 TABLE {V(a)} = (5, 1m), (6, 2m)
R1 o1 0 1k
R2 o2 0 1k
R3 o3 0 1k
R4 o4 0 1k
.op
.end
";
    close(first(netlist, "V(o1)"), 4.0, "V(o1)");
    close(first(netlist, "V(o2)"), 2.25, "V(o2)");
    close(first(netlist, "V(o3)"), 2.5, "V(o3)");
    // Below the table: its first value.
    close(first(netlist, "V(o4)"), 1.0, "V(o4)");
}

#[test]
fn formulas_inside_subcircuits_are_renamed() {
    let netlist = "renamed
.subckt sense in out
Vs in mid 0
Rs mid 0 1k
B1 out 0 V=2*V(in) + 1k*I(Vs)
.ends
V1 a 0 1
X1 a b sense
R1 b 0 1k
.op
.end
";
    close(first(netlist, "V(b)"), 3.0, "V(b)");
}

#[test]
fn the_small_signal_gain_is_the_derivative() {
    let simulation = run("square
V1 in 0 DC 2 AC 1
B1 out 0 V=V(in)**2
R1 out 0 1k
.ac lin 1 1k 1k
.end
");
    let out = simulation.runs[0].datasets[0].signal("V(out)").unwrap();
    let gain = out.complex(0);
    assert!(
        (gain.re - 4.0).abs() < 1e-12 && gain.im.abs() < 1e-12,
        "{gain}"
    );
}

#[test]
fn behavioral_source_errors() {
    for (line, needle) in [
        ("B1 a 0 X=1", "expected `V=` or `I=`"),
        ("B1 a 0", "expected `V=` or `I=`"),
        ("B1 a 0 V=1 Rpar=1k", "`Rpar` is not supported"),
        ("B1 a 0 V=V(a", "no closing `)`"),
        ("B1 a 0 V=2*nope", "`nope` is not defined"),
        (
            "E1 a 0 LAPLACE {V(b)} = {1/s}",
            "`LAPLACE` controlled sources",
        ),
        ("G1 a 0 TABLE {V(b)} = (1,2) (3)", "pairs"),
        ("G1 a 0 TABLE V(b) = (1,2)", "TABLE {expression} = (x1,y1)"),
    ] {
        let netlist = format!("t\nR9 a 0 1k\nR8 b 0 1k\n{line}\n.op\n.end\n");
        let error = parse(&netlist).unwrap_err().to_string();
        assert!(
            error.contains(needle),
            "{line}: `{error}` should say `{needle}`"
        );
        assert!(error.contains("line 4"), "{line}: {error}");
    }
}

#[test]
fn a_formula_that_is_never_finite_names_its_source() {
    let netlist = parse("nan\nV1 a 0 -1\nB1 out 0 V=sqrt(V(a))\nR1 out 0 1k\n.op\n.end\n").unwrap();
    let error = simulate(&netlist).unwrap_err().to_string();
    assert!(error.contains("B1"), "{error}");
    assert!(error.contains("not a finite number"), "{error}");
}

#[test]
fn reading_the_current_of_a_device_without_a_branch_is_an_error() {
    let netlist =
        parse("bad current\nV1 a 0 1\nR1 a 0 1k\nB1 b 0 V=I(R1)\nR2 b 0 1k\n.op\n.end\n").unwrap();
    let error = simulate(&netlist).unwrap_err().to_string();
    assert!(error.contains("R1"), "{error}");
}

#[test]
fn a_current_formula_of_its_own_voltage_is_a_dc_path() {
    // Without the formula, node `a` has no DC path to ground.
    let netlist = "behavioral resistor
I1 0 a 1m
B1 a 0 I=V(a)/1k
.op
.end
";
    close(first(netlist, "V(a)"), 1.0, "V(a)");
}

#[test]
fn a_table_source_may_have_table_in_its_name() {
    let netlist = "names
V1 a 0 0.5
Gtable 0 table1 TABLE {V(a)} = (0,0) (1,1m)
R1 table1 0 1k
.op
.end
";
    close(first(netlist, "V(table1)"), 0.5, "V(table1)");
}
