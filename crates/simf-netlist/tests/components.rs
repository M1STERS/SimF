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
