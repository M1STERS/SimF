//! Component files used from netlists: `X` lines that name a `<name>.toml`.

use std::path::{Path, PathBuf};

use simf_netlist::{
    ElementKind, Netlist, Simulation, parse_file, parse_file_with_libraries, simulate,
};

/// A fresh folder for a test's files.
fn folder(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "simf-netlist-components-{test}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write(dir: &Path, file: &str, text: &str) {
    std::fs::write(dir.join(file), text).unwrap();
}

fn run(netlist: &Netlist) -> Simulation {
    simulate(netlist).unwrap_or_else(|e| panic!("{e}"))
}

/// The first value of `signal` in analysis `analysis` of run `run`.
fn value(simulation: &Simulation, run: usize, analysis: usize, signal: &str) -> f64 {
    simulation.runs[run].datasets[analysis]
        .signal(signal)
        .unwrap_or_else(|| {
            let names: Vec<_> = simulation.runs[run].datasets[analysis]
                .signals
                .iter()
                .map(|s| s.name.as_str())
                .collect();
            panic!("no signal {signal} in {names:?}")
        })
        .values[0]
}

/// Two resistors in series, the lower one `ratio` of `r`.
const DIVIDER: &str = r#"format = 1
[component]
name = "divider"
description = "Two resistors"
pins = ["top", "bottom"]
nodes = ["mid"]
[parameters]
r = { default = "1k", min = 1 }
ratio = { default = 0.5, min = 0, max = 1 }
[[resistor]]
name = "upper"
between = ["top", "mid"]
value = "r * (1 - ratio)"
[[resistor]]
name = "lower"
between = ["mid", "bottom"]
value = "r * ratio"
"#;

#[test]
fn a_component_behaves_like_the_same_subcircuit() {
    let dir = folder("like-subckt");
    write(&dir, "divider.toml", DIVIDER);
    write(
        &dir,
        "main.cir",
        "t
.subckt sdivider top bottom params: r=1k ratio=0.5
Rupper top mid {r*(1-ratio)}
Rlower mid bottom {r*ratio}
.ends
V1 a 0 10
X1 a 0 divider ratio=0.25 r={2*k}
X2 a 0 sdivider ratio=0.25 r={2*k}
.param k=1k
.op
",
    );
    let netlist = parse_file(dir.join("main.cir")).unwrap();
    let names: Vec<_> = netlist.elements.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(
        names,
        ["V1", "X1:upper", "X1:lower", "X2:Rupper", "X2:Rlower"]
    );
    // What an instance produces is filed under the line of the instance.
    assert!(netlist.elements[1..3].iter().all(|e| e.line == 7));
    let resistance = |name: &str| match &netlist
        .elements
        .iter()
        .find(|e| e.name == name)
        .unwrap()
        .kind
    {
        ElementKind::Resistor {
            resistance, p, n, ..
        } => (*resistance, p.clone(), n.clone()),
        other => panic!("{other:?}"),
    };
    assert_eq!(
        resistance("X1:upper"),
        (1500.0, "a".into(), "X1:mid".into())
    );
    assert_eq!(resistance("X1:lower"), (500.0, "X1:mid".into(), "0".into()));
    let results = run(&netlist);
    assert_eq!(
        value(&results, 0, 0, "V(x1:mid)"),
        value(&results, 0, 0, "V(x2:mid)")
    );
    assert!((value(&results, 0, 0, "V(x1:mid)") - 2.5).abs() < 1e-12);
    assert!((value(&results, 0, 0, "I(X1:upper)") - 5e-3).abs() < 1e-15);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_subcircuit_of_the_same_name_wins() {
    let dir = folder("subckt-wins");
    write(&dir, "divider.toml", DIVIDER);
    write(
        &dir,
        "main.cir",
        "t\n.subckt divider top bottom\nR1 top bottom 1k\n.ends\nV1 a 0 1\nX1 a 0 divider\n.op\n",
    );
    let netlist = parse_file(dir.join("main.cir")).unwrap();
    let names: Vec<_> = netlist.elements.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, ["V1", "X1:R1"]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_file_next_to_the_netlist_wins_over_the_library_folders() {
    let dir = folder("lookup");
    let library = dir.join("library");
    std::fs::create_dir_all(&library).unwrap();
    write(&dir, "divider.toml", DIVIDER);
    write(
        &library,
        "divider.toml",
        &DIVIDER.replace("default = 0.5", "default = 0.2"),
    );
    write(&dir, "main.cir", "t\nV1 a 0 10\nX1 a 0 divider\n.op\n");
    let mid = || {
        let netlist =
            parse_file_with_libraries(dir.join("main.cir"), std::slice::from_ref(&library))
                .unwrap();
        value(&run(&netlist), 0, 0, "V(x1:mid)")
    };
    assert!((mid() - 5.0).abs() < 1e-12);
    std::fs::remove_file(dir.join("divider.toml")).unwrap();
    assert!((mid() - 2.0).abs() < 1e-12);
    // Without the library folder, there is nothing to find.
    let error = parse_file(dir.join("main.cir")).unwrap_err().to_string();
    assert!(
        error.contains(
            "line 3: there is no `.subckt divider` and no component file `divider.toml` (looked for"
        ),
        "{error}"
    );
    assert!(
        error.contains("the components shipped with SimF"),
        "{error}"
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn parameter_values_follow_step_and_are_checked() {
    let dir = folder("step");
    write(&dir, "divider.toml", DIVIDER);
    write(
        &dir,
        "main.cir",
        "t\nV1 a 0 10\nX1 a 0 divider ratio={t}\n.param t=0\n.step param t list 0.1 0.6 0.9\n.op\n",
    );
    let results = run(&parse_file(dir.join("main.cir")).unwrap());
    for (run, t) in [0.1, 0.6, 0.9].into_iter().enumerate() {
        assert!((value(&results, run, 0, "V(x1:mid)") - 10.0 * t).abs() < 1e-12);
    }

    let check = |instance: &str, needle: &str| {
        write(
            &dir,
            "main.cir",
            &format!("t\nV1 a 0 10\n{instance}\n.op\n"),
        );
        let error = parse_file(dir.join("main.cir")).unwrap_err().to_string();
        assert!(
            error.contains(needle),
            "`{error}` should mention `{needle}`"
        );
    };
    check(
        "X1 a 0 divider rattio=0.3",
        "line 3: the component `divider` has no parameter `rattio`; its parameters are r, ratio",
    );
    check(
        "X1 a 0 divider ratio=2",
        "line 3: the parameter `ratio` of `divider` must be at most 1, got 2",
    );
    check(
        "X1 a 0 divider r=-1k",
        "line 3: the parameter `r` of `divider` must be at least 1, got -1000",
    );
    check(
        "X1 a divider",
        "line 3: `X1` connects 1 nodes but the component `divider` has 2 pins (top bottom)",
    );
    check(
        "X1 a 0 divider ratio={nothing}",
        "line 3: `ratio={nothing}`: the parameter `nothing` is not defined",
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn errors_in_a_component_are_reported_where_they_are_written() {
    let dir = folder("errors");
    let file = dir.join("divider.toml");
    // Line 8 is `r = ...`.
    write(
        &dir,
        "divider.toml",
        &DIVIDER.replace("default = \"1k\"", "default = \"1k/zero\""),
    );
    write(&dir, "main.cir", "t\nV1 a 0 10\nX1 a 0 divider\n.op\n");
    let error = parse_file(dir.join("main.cir")).unwrap_err().to_string();
    assert_eq!(
        error,
        format!(
            "{} line 8: the default of the parameter `r`: `zero` is not a parameter of `divider`",
            file.display()
        )
    );
    // Found when the instance's values are known.
    write(
        &dir,
        "divider.toml",
        &DIVIDER.replace("default = \"1k\"", "default = \"1k / (ratio - 0.5)\""),
    );
    let error = parse_file(dir.join("main.cir")).unwrap_err().to_string();
    assert_eq!(
        error,
        format!(
            "{} line 8: the default of the parameter `r`: division by zero",
            file.display()
        )
    );
    write(
        &dir,
        "divider.toml",
        &DIVIDER.replace(
            "value = \"r * ratio\"",
            "value = \"r * ratio / (ratio - 0.5)\"",
        ),
    );
    let error = parse_file(dir.join("main.cir")).unwrap_err().to_string();
    assert_eq!(
        error,
        format!(
            "{} line 17: the `value` of [[resistor]] `lower`: division by zero",
            file.display()
        )
    );
    write(
        &dir,
        "divider.toml",
        &DIVIDER.replace("value = \"r * ratio\"", "vlaue = \"r * ratio\""),
    );
    let error = parse_file(dir.join("main.cir")).unwrap_err().to_string();
    assert!(
        error.starts_with(&format!(
            "{} line 17: unknown key `vlaue` in [[resistor]]",
            file.display()
        )),
        "{error}"
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn nested_components_are_named_by_their_path() {
    let dir = folder("nested");
    write(&dir, "divider.toml", DIVIDER);
    write(
        &dir,
        "pair.toml",
        r#"format = 1
[component]
name = "pair"
pins = ["a", "b"]
nodes = ["m"]
[parameters]
rr = "1k"
[[subcomponent]]
name = "first"
component = "divider"
connect = { top = "a", bottom = "m" }
[[subcomponent]]
name = "second"
component = "divider"
connect = { top = "m", bottom = "b" }
parameters = { r = "2 * rr", ratio = 0.25 }
"#,
    );
    write(&dir, "main.cir", "t\nV1 a 0 3\nX1 a 0 pair\n.op\n");
    let netlist = parse_file(dir.join("main.cir")).unwrap();
    let names: Vec<_> = netlist.elements.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "V1",
            "X1:first:upper",
            "X1:first:lower",
            "X1:second:upper",
            "X1:second:lower"
        ]
    );
    let results = run(&netlist);
    // 1k on top of 2k: V(X1:m) = 2 V; the second divider takes 1/4 of it.
    assert!((value(&results, 0, 0, "V(x1:m)") - 2.0).abs() < 1e-12);
    assert!((value(&results, 0, 0, "V(x1:second:mid)") - 0.5).abs() < 1e-12);
    assert!((value(&results, 0, 0, "V(x1:first:mid)") - 2.5).abs() < 1e-12);
    std::fs::remove_dir_all(dir).unwrap();
}

/// A comparator with hysteresis: its output goes to `vout` above `high` and back to 0
/// below `low`.
const SCHMITT: &str = r#"format = 1
[component]
name = "schmitt"
pins = ["in", "out"]
[parameters]
high = 3
low = 2
vout = 5
[state]
q = false
[[when]]
name = "rise"
if = "V(in) > high"
set = { q = true }
[[when]]
name = "fall"
if = "V(in) < low"
set = { q = false }
[[voltage_source]]
name = "drive"
between = ["out", "0"]
value = "vout * q"
"#;

#[test]
fn states_and_rules_come_from_the_component() {
    let dir = folder("schmitt");
    write(&dir, "schmitt.toml", SCHMITT);
    write(
        &dir,
        "main.cir",
        "t\nV1 in 0 0\nX1 in out schmitt\nR1 out 0 1k\n.dc V1 0 5 0.5\n.dc V1 5 0 -0.5\n",
    );
    let netlist = parse_file(dir.join("main.cir")).unwrap();
    let states: Vec<_> = netlist
        .states
        .iter()
        .map(|s| (s.name.as_str(), s.initial))
        .collect();
    assert_eq!(states, [("X1:q", 0.0)]);
    let rules: Vec<_> = netlist.rules.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(rules, ["X1:rise", "X1:fall"]);
    let results = run(&netlist);
    let out = |analysis: usize| {
        results.runs[0].datasets[analysis]
            .signal("V(out)")
            .unwrap()
            .values
            .clone()
    };
    let high = |v: f64| if v > 0.0 { 5.0 } else { 0.0 };
    // Up: it switches above 3 V. Down: it stays high until below 2 V.
    let up: Vec<f64> = (0..=10).map(|k| high(f64::from(k) * 0.5 - 3.0)).collect();
    let down: Vec<f64> = (0..=10)
        .map(|k| high(5.0 - f64::from(k) * 0.5 - 1.9))
        .collect();
    assert_eq!(out(0), up);
    assert_eq!(out(1), down);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_switch_opens_at_an_event_of_a_transient() {
    let dir = folder("latch");
    write(
        &dir,
        "latch.toml",
        r#"format = 1
[component]
name = "latch"
description = "Closed until its second pin passes half a volt, then open for good"
pins = ["a", "b"]
[state]
open = false
[[switch]]
name = "s"
between = ["a", "b"]
closed = "1 - open"
[[when]]
if = "V(b) > 0.5"
set = { open = true }
"#,
    );
    write(
        &dir,
        "main.cir",
        // Without `.ic`, the operating point would charge C1 to 1 V and open the
        // switch before the transient starts.
        "t\nV1 in 0 1\nR1 in a 1k\nX1 a c latch\nC1 c 0 1u\n.ic V(c)=0\n.tran 10u 3m\n",
    );
    let results = run(&parse_file(dir.join("main.cir")).unwrap());
    let c = &results.runs[0].datasets[0].signal("V(c)").unwrap().values;
    let last = *c.last().unwrap();
    // The capacitor stops charging at 0.5 V (through the switch's 1 Ω, the
    // time constant is 1.001 ms) and then holds, leaking through 1 TΩ.
    assert!((last - 0.5).abs() < 1e-6, "{last}");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_resistor_whose_value_reads_the_circuit_is_behavioral() {
    let dir = folder("varistor");
    write(
        &dir,
        "varistor.toml",
        r#"format = 1
[component]
name = "varistor"
pins = ["a", "b"]
[parameters]
r0 = "1k"
k = 250
[[resistor]]
name = "r"
between = ["a", "b"]
value = "r0 + k * V(a, b)**2"
"#,
    );
    write(&dir, "main.cir", "t\nV1 a 0 2\nX1 a 0 varistor\n.op\n");
    let netlist = parse_file(dir.join("main.cir")).unwrap();
    assert!(matches!(
        netlist.elements[1].kind,
        ElementKind::Behavioral { .. }
    ));
    // 2 V across 1k + 250·2² = 2k.
    let current = value(&run(&netlist), 0, 0, "I(X1:r)");
    assert!((current - 1e-3).abs() < 1e-15, "{current}");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_model_parameter_error_points_at_its_key() {
    let dir = folder("model-errors");
    let file = dir.join("clamp.toml");
    // Lines 1-6 are the header and the parameter; the diode's model is on line 11.
    let clamp = |model: &str| {
        format!(
            "format = 1\n[component]\nname = \"clamp\"\npins = [\"a\", \"k\"]\n[parameters]\nn0 = 2\n\
             [[diode]]\nname = \"d1\"\nanode = \"a\"\ncathode = \"k\"\nmodel = {{ {model} }}\n"
        )
    };
    write(
        &dir,
        "main.cir",
        "t\nV1 a 0 1\nR1 a b 1k\nX1 b 0 clamp\n.op\n",
    );
    let error = |model: &str| {
        write(&dir, "clamp.toml", &clamp(model));
        parse_file(dir.join("main.cir")).unwrap_err().to_string()
    };
    assert_eq!(
        error("is = 1e-14, nn = 2"),
        format!(
            "{} line 11: the `nn` of the model of [[diode]] `d1`: `nn` is not a SPICE3 diode parameter (IS, N, RS, CJO, VJ, M, FC, TT, BV, IBV, EG, XTI, KF, AF, TNOM)",
            file.display()
        )
    );
    // A value out of range: the model as a whole is wrong, at the part.
    assert_eq!(
        error("is = \"-n0\""),
        format!(
            "{} line 7: the model of [[diode]] `d1`: IS must be positive, got -2",
            file.display()
        )
    );
    // A good model builds.
    write(&dir, "clamp.toml", &clamp("is = 1e-14, n = \"n0\""));
    run(&parse_file(dir.join("main.cir")).unwrap());
    std::fs::remove_dir_all(dir).unwrap();
}

/// A component with pins and nothing in it, as an ideal voltmeter is (9d, M4).
const EMPTY: &str = r#"format = 1
[component]
name = "empty"
description = "Two pins and nothing between them"
pins = ["p", "n"]
[parameters]
rin = { default = 0, min = 0 }
"#;

#[test]
fn a_component_with_nothing_in_it_changes_nothing() {
    let dir = folder("empty-on-a-net");
    write(&dir, "empty.toml", EMPTY);
    write(
        &dir,
        "with.cir",
        "t\nV1 a 0 5\nR1 a b 1k\nR2 b 0 1k\nX1 b 0 empty\n.op\n",
    );
    write(
        &dir,
        "without.cir",
        "t\nV1 a 0 5\nR1 a b 1k\nR2 b 0 1k\n.op\n",
    );
    let with = run(&parse_file(dir.join("with.cir")).unwrap());
    let without = run(&parse_file(dir.join("without.cir")).unwrap());
    assert_eq!(value(&with, 0, 0, "V(b)"), 2.5);
    assert_eq!(
        value(&with, 0, 0, "V(b)").to_bits(),
        value(&without, 0, 0, "V(b)").to_bits()
    );
}

#[test]
fn a_component_with_nothing_in_it_on_a_net_alone_is_not_a_floating_node() {
    let dir = folder("empty-alone");
    write(&dir, "empty.toml", EMPTY);
    write(
        &dir,
        "alone.cir",
        "t\nV1 a 0 5\nR1 a 0 1k\nX1 lonely 0 empty\n.op\n",
    );
    let netlist = parse_file(dir.join("alone.cir")).unwrap_or_else(|e| panic!("{e}"));
    let simulation = simulate(&netlist).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(value(&simulation, 0, 0, "V(a)"), 5.0);
    // The net the empty part alone touches is not a node: it has no voltage to read.
    let names: Vec<_> = simulation.runs[0].datasets[0]
        .signals
        .iter()
        .map(|s| s.name.as_str())
        .collect();
    assert_eq!(names, ["V(a)", "I(V1)", "I(R1)"]);
}

/// A resistor across the pins only when `rin > 0`, as a voltmeter's `rin` is (9d).
const LOADED: &str = r#"format = 1
[component]
name = "loaded"
description = "A resistor that is there only when rin > 0"
pins = ["p", "n"]
[parameters]
rin = { default = 0, min = 0 }
[[resistor]]
name = "rin"
between = ["p", "n"]
value = "rin"
when = "rin > 0"
"#;

#[test]
fn a_part_whose_when_is_false_is_not_built() {
    let dir = folder("when-false");
    write(&dir, "loaded.toml", LOADED);
    let divider = "t\nV1 a 0 5\nR1 a b 1k\nR2 b 0 1k\n";
    write(
        &dir,
        "with.cir",
        &format!("{divider}X1 b 0 loaded\nX2 b 0 loaded rin=0\n.tran 1m\n"),
    );
    write(&dir, "without.cir", &format!("{divider}.tran 1m\n"));
    let with = parse_file(dir.join("with.cir")).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(with.elements.len(), 3, "only V1, R1 and R2 are built");
    let with = run(&with);
    let without = run(&parse_file(dir.join("without.cir")).unwrap());
    let bits = |s: &Simulation| -> Vec<(String, Vec<u64>)> {
        s.runs[0].datasets[0]
            .signals
            .iter()
            .map(|s| {
                (
                    s.name.clone(),
                    s.values.iter().map(|v| v.to_bits()).collect(),
                )
            })
            .collect()
    };
    assert_eq!(bits(&with), bits(&without));
}

#[test]
fn a_part_whose_when_is_true_is_the_part_written_plainly() {
    let dir = folder("when-true");
    write(&dir, "loaded.toml", LOADED);
    write(
        &dir,
        "main.cir",
        "t\nV1 a 0 5\nR1 a b 1k\nR2 b 0 1k\nX1 b 0 loaded rin=1k\n\
         V2 c 0 5\nR3 c d 1k\nR4 d 0 1k\nR5 d 0 1k\n.op\n",
    );
    let netlist = parse_file(dir.join("main.cir")).unwrap_or_else(|e| panic!("{e}"));
    let element = netlist
        .elements
        .iter()
        .find(|e| e.name.eq_ignore_ascii_case("X1:rin"))
        .expect("X1:rin is built");
    assert!(matches!(element.kind, ElementKind::Resistor { resistance, .. } if resistance == 1e3));
    let simulation = run(&netlist);
    let b = value(&simulation, 0, 0, "V(b)");
    assert_eq!(b.to_bits(), value(&simulation, 0, 0, "V(d)").to_bits());
    assert!((b - 5.0 / 3.0).abs() < 1e-12, "{b}");
}

#[test]
fn a_when_is_evaluated_with_the_values_the_x_line_gives() {
    let dir = folder("when-given");
    write(&dir, "loaded.toml", LOADED);
    write(
        &dir,
        "main.cir",
        "t\nV1 a 0 5\nR1 a b 1k\n.param big=2k\nX1 b 0 loaded rin={big/2}\n.op\n",
    );
    let netlist = parse_file(dir.join("main.cir")).unwrap_or_else(|e| panic!("{e}"));
    assert!(
        netlist
            .elements
            .iter()
            .any(|e| e.name.eq_ignore_ascii_case("X1:rin"))
    );
    assert!((value(&run(&netlist), 0, 0, "V(b)") - 2.5).abs() < 1e-12);
}

/// A divider, 5 V over 1k and 1k, for the shipped meters.
const METERED: &str = "t\nV1 a 0 5\nR1 a b 1k\nR2 b 0 1k\n";

#[test]
fn an_ideal_shipped_voltmeter_changes_nothing_and_rin_loads() {
    let dir = folder("voltmeter");
    write(
        &dir,
        "ideal.cir",
        &format!("{METERED}X1 b 0 dc_voltmeter\nX2 a b ac_voltmeter\n.tran 1m\n"),
    );
    write(&dir, "bare.cir", &format!("{METERED}.tran 1m\n"));
    write(
        &dir,
        "loaded.cir",
        &format!("{METERED}X1 b 0 dc_voltmeter rin=1k\n.op\n"),
    );
    let ideal = parse_file(dir.join("ideal.cir")).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(ideal.elements.len(), 3);
    let bits = |s: &Simulation| -> Vec<(String, Vec<u64>)> {
        s.runs[0].datasets[0]
            .signals
            .iter()
            .map(|s| {
                (
                    s.name.clone(),
                    s.values.iter().map(|v| v.to_bits()).collect(),
                )
            })
            .collect()
    };
    let bare = run(&parse_file(dir.join("bare.cir")).unwrap());
    assert_eq!(bits(&run(&ideal)), bits(&bare));
    let loaded = run(&parse_file(dir.join("loaded.cir")).unwrap());
    let b = value(&loaded, 0, 0, "V(b)");
    assert!((b - 5.0 / 3.0).abs() < 1e-12, "{b}");
}

#[test]
fn a_shipped_ammeter_reads_the_current_in_at_plus() {
    let dir = folder("ammeter");
    // In at + (from R1), out at − (into R2): +2.5 mA; turned round, −2.5 mA; with
    // rin = 1k in series, 5 V / 3k.
    write(
        &dir,
        "main.cir",
        "t\nV1 a 0 5\nR1 a b 1k\nX1 b c dc_ammeter\nR2 c 0 1k\n\
         V2 d 0 5\nR3 d e 1k\nX2 f e ac_ammeter\nR4 f 0 1k\n\
         V3 g 0 5\nR5 g h 1k\nX3 h i dc_ammeter rin=1k\nR6 i 0 1k\n.op\n",
    );
    let simulation = run(&parse_file(dir.join("main.cir")).unwrap_or_else(|e| panic!("{e}")));
    let forward = value(&simulation, 0, 0, "I(X1:sense)");
    let reversed = value(&simulation, 0, 0, "I(X2:sense)");
    let loaded = value(&simulation, 0, 0, "I(X3:sense)");
    assert!((forward - 2.5e-3).abs() < 1e-15, "{forward}");
    assert!((reversed + 2.5e-3).abs() < 1e-15, "{reversed}");
    assert!((loaded - 5.0 / 3e3).abs() < 1e-15, "{loaded}");
    assert!((value(&simulation, 0, 0, "V(b)") - value(&simulation, 0, 0, "V(c)")).abs() < 1e-15);
}

#[test]
fn the_shipped_oscilloscope_changes_nothing_even_with_channels_on_nets_alone() {
    let dir = folder("oscilloscope");
    // A and B on circuit nets, C on ground, D on a net only the scope touches.
    write(
        &dir,
        "scoped.cir",
        &format!("{METERED}X1 a b 0 nc_x1_d oscilloscope\n.tran 1m\n"),
    );
    write(&dir, "bare.cir", &format!("{METERED}.tran 1m\n"));
    let scoped = parse_file(dir.join("scoped.cir")).unwrap_or_else(|e| panic!("{e}"));
    let bare = parse_file(dir.join("bare.cir")).unwrap();
    assert_eq!(scoped.elements.len(), bare.elements.len());
    let bits = |s: &Simulation| -> Vec<(String, Vec<u64>)> {
        s.runs[0].datasets[0]
            .signals
            .iter()
            .map(|s| {
                (
                    s.name.clone(),
                    s.values.iter().map(|v| v.to_bits()).collect(),
                )
            })
            .collect()
    };
    assert_eq!(bits(&run(&scoped)), bits(&run(&bare)));
}

/// A function generator with a bench generator's settings, as parameters.
const GENERATOR: &str = r#"format = 1
[component]
name = "gen"
pins = ["p", "n"]
[parameters]
shape = { type = "text", default = "sine" }
frequency = { default = "1k", min = 1e-3, max = 10e6 }
amplitude = { default = 1, min = 0, max = 20 }
offset = { default = 0, min = -10, max = 10 }
duty = { default = 50, min = 1, max = 99 }
symmetry = { default = 50, min = 0, max = 100 }
rise = { default = "10n", min = 0, max = 1e-3 }
[[generator]]
name = "out"
between = ["p", "n"]
shape = "shape"
frequency = "frequency"
amplitude = "amplitude"
offset = "offset"
duty = "duty / 100"
symmetry = "symmetry / 100"
rise = "rise"
"#;

fn generator_netlist(test: &str, body: &str) -> Result<Netlist, String> {
    let dir = folder(test);
    write(&dir, "gen.toml", GENERATOR);
    write(&dir, "main.cir", &format!("t\n{body}"));
    parse_file(dir.join("main.cir")).map_err(|e| e.to_string())
}

#[test]
fn a_generator_is_a_voltage_source_with_its_wave_offset_and_ac_value() {
    use simf_core::waveform::{Function, FunctionSettings, Shape, Waveform};
    use simf_netlist::{SourceSpec, WaveformSpec};
    for (name, shape) in [
        ("sine", Shape::Sine),
        ("square", Shape::Square),
        ("triangle", Shape::Triangle),
    ] {
        let netlist = generator_netlist(
            name,
            &format!(
                "X1 in 0 gen shape={name} frequency=1k amplitude=2 offset=0.5 duty=25 symmetry=75\n\
                 R1 in 0 1k\n.tran 0 3m\n"
            ),
        )
        .unwrap_or_else(|e| panic!("{e}"));
        let element = netlist
            .elements
            .iter()
            .find(|e| e.name.eq_ignore_ascii_case("X1:out"))
            .expect("X1:out is built");
        let ElementKind::VoltageSource { p, n, value } = &element.kind else {
            panic!("{:?}", element.kind);
        };
        assert_eq!((p.as_str(), n.as_str()), ("in", "0"));
        let Some(WaveformSpec::Function(settings)) = &value.waveform else {
            panic!("{value:?}");
        };
        assert!((settings.rise - 10e-9).abs() < 1e-22, "{}", settings.rise);
        let expected = FunctionSettings {
            shape,
            frequency: 1e3,
            amplitude: 2.0,
            offset: 0.5,
            duty: 0.25,
            symmetry: 0.75,
            rise: settings.rise,
        };
        assert_eq!(
            value,
            &SourceSpec {
                dc: Some(0.5),
                waveform: Some(WaveformSpec::Function(expected.clone())),
                ac: Some((1.0, 0.0)),
                uart: None,
            }
        );
        // Through a 1 kΩ load, the wave at every time point.
        let simulation = run(&netlist);
        let ds = &simulation.runs[0].datasets[0];
        let wave = Waveform::Function(Function::new(expected));
        let times = &ds.axis.as_ref().unwrap().values;
        for (&t, &v) in times.iter().zip(&ds.signal("V(in)").unwrap().values) {
            assert!(
                (v - wave.value(t)).abs() < 1e-12,
                "{name}: V(in) = {v} at {t}"
            );
        }
        assert!(times.len() > 40, "{name}: {} points", times.len());
    }
}

#[test]
fn a_generator_without_its_optional_keys_takes_their_defaults() {
    use simf_core::waveform::{FunctionSettings, Shape};
    use simf_netlist::WaveformSpec;
    let dir = folder("gen-defaults");
    write(
        &dir,
        "bare.toml",
        "format = 1\n[component]\nname = \"bare\"\npins = [\"p\", \"n\"]\n\
         [[generator]]\nname = \"out\"\nbetween = [\"p\", \"n\"]\nshape = \"square\"\n\
         frequency = \"1k\"\namplitude = \"2\"\n",
    );
    write(
        &dir,
        "main.cir",
        "t\nX1 in 0 bare\nR1 in 0 1k\n.tran 0 1m\n",
    );
    let netlist = parse_file(dir.join("main.cir")).unwrap_or_else(|e| panic!("{e}"));
    let element = netlist
        .elements
        .iter()
        .find(|e| e.name.eq_ignore_ascii_case("X1:out"))
        .expect("X1:out is built");
    let ElementKind::VoltageSource { value, .. } = &element.kind else {
        panic!("{:?}", element.kind);
    };
    // Offset 0, duty and symmetry a half, edges of no time.
    assert_eq!(
        value.waveform,
        Some(WaveformSpec::Function(FunctionSettings {
            shape: Shape::Square,
            frequency: 1e3,
            amplitude: 2.0,
            offset: 0.0,
            duty: 0.5,
            symmetry: 0.5,
            rise: 0.0,
        }))
    );
    assert_eq!(value.dc, Some(0.0));
}

#[test]
fn a_generator_gives_its_offset_at_an_operating_point_and_half_its_amplitude_in_ac() {
    let op = generator_netlist(
        "gen-op",
        "X1 in 0 gen shape=square offset=1.5 amplitude=4\nR1 in 0 1k\n.op\n",
    )
    .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(value(&run(&op), 0, 0, "V(in)"), 1.5);
    let ac = generator_netlist(
        "gen-ac",
        "X1 in 0 gen amplitude=3 offset=1\nR1 in out 1k\nC1 out 0 1u\n.ac lin 1 1k 1k\n",
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let simulation = run(&ac);
    let v = simulation.runs[0].datasets[0]
        .signal("V(in)")
        .unwrap()
        .complex(0);
    assert_eq!((v.re, v.im), (1.5, 0.0));
}

#[test]
fn a_generator_refuses_a_shape_or_a_value_it_cannot_make() {
    let error =
        generator_netlist("gen-shape", "X1 in 0 gen shape=saw\nR1 in 0 1k\n.op\n").unwrap_err();
    assert!(
        error.contains("line 2: X1: the `shape` of [[generator]] `out` is `saw`; it must be `sine`, `square` or `triangle`"),
        "{error}"
    );
    // A value the parameters' limits let through, but the part cannot make: line 20
    // is `duty = "duty / 100"`.
    let dir = folder("gen-range");
    write(
        &dir,
        "gen.toml",
        &GENERATOR.replace("duty = { default = 50, min = 1, max = 99 }", "duty = 50"),
    );
    write(
        &dir,
        "main.cir",
        "t\nX1 in 0 gen shape=square duty=100\nR1 in 0 1k\n.op\n",
    );
    let error = parse_file(dir.join("main.cir")).unwrap_err().to_string();
    assert_eq!(
        error,
        format!(
            "{} line 20: the `duty` of [[generator]] `out` must be above 0 and below 1 (a fraction of the period), not 1",
            dir.join("gen.toml").display()
        )
    );
}

#[test]
fn the_shipped_signal_generator_drives_its_load_through_its_output_relay() {
    use simf_core::waveform::{Function, FunctionSettings, Shape, Waveform};
    let dir = folder("signal-generator");
    let run_with = |args: &str, load: &str| -> Simulation {
        write(
            &dir,
            "main.cir",
            &format!("t\nX2 in 0 signal_generator {args}\nRL in 0 {load}\n.tran 0 2m\n"),
        );
        run(&parse_file(dir.join("main.cir")).unwrap_or_else(|e| panic!("{e}")))
    };
    let wave = Waveform::Function(Function::new(FunctionSettings {
        shape: Shape::Square,
        frequency: 1e3,
        amplitude: 2.0,
        offset: 0.0,
        duty: 0.5,
        symmetry: 0.5,
        rise: 10e-9,
    }));
    let points = |s: &Simulation| -> Vec<(f64, f64)> {
        let ds = &s.runs[0].datasets[0];
        let times = &ds.axis.as_ref().unwrap().values;
        times
            .iter()
            .copied()
            .zip(ds.signal("V(in)").unwrap().values.iter().copied())
            .collect()
    };
    let args = "shape=square frequency=1k amplitude=2 offset=0 duty=50";
    // Ideal: the 1 µΩ relay takes a part in 10⁹ of the wave from a 1 kΩ load.
    for (t, v) in points(&run_with(args, "1k")) {
        let expected = wave.value(t);
        assert!(
            (v - expected).abs() <= 1e-8 * expected.abs() + 1e-12,
            "{v} at {t}"
        );
    }
    // A real generator's 50 Ω into 50 Ω: half the amplitude shown.
    for (t, v) in points(&run_with(&format!("{args} rout=50"), "50")) {
        assert!((v - wave.value(t) / 2.0).abs() < 1e-12, "{v} at {t}");
    }
    // OUTPUT off opens the lead: the load reads nothing.
    for (t, v) in points(&run_with(&format!("{args} output=0"), "1k")) {
        assert!(v.abs() < 1e-8, "{v} at {t}");
    }
}
