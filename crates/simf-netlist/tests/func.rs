//! User-defined functions: `.func name(arguments) {expression}`.

use simf_netlist::{ElementKind, Netlist, parse, simulate};

fn op(netlist: &str, signal: &str) -> f64 {
    let netlist = parse(netlist).unwrap_or_else(|e| panic!("{e}"));
    let results = simulate(&netlist).unwrap_or_else(|e| panic!("{e}"));
    results.runs[0].datasets[0]
        .signal(signal)
        .unwrap_or_else(|| panic!("no {signal}"))
        .values[0]
}

fn resistance(netlist: &Netlist, name: &str) -> f64 {
    let element = netlist
        .elements
        .iter()
        .find(|e| e.name.eq_ignore_ascii_case(name))
        .unwrap_or_else(|| panic!("no {name}"));
    match element.kind {
        ElementKind::Resistor { resistance, .. } => resistance,
        _ => panic!("{name} is not a resistor"),
    }
}

#[test]
fn user_functions_give_values() {
    let netlist = "functions
.func double(x) {2*x}
.func hyp(a, b) = sqrt(a**2 + b**2)
.func two() 2
.param r = double(500)
V1 in 0 {hyp(3, 4)}
R1 in out {r}
R2 out 0 {double(r) * two() / 2}
.op
.end
";
    assert!((op(netlist, "V(in)") - 5.0).abs() < 1e-12);
    assert!((op(netlist, "V(out)") - 10.0 / 3.0).abs() < 1e-12);
}

#[test]
fn function_bodies_see_the_names_where_they_are_defined() {
    // `f` is defined at the top level, so its `k` is the top-level one, even when it is
    // called inside `half`, which has its own `k`. `g` is defined inside `half`.
    let netlist = "lexical scope
.param k=2
.func f(x) {k*x}
.subckt half a b
.param k=100
.func g(x) {k*x}
R1 a b {f(500)}
R2 b 0 {g(10)}
.ends
V1 in 0 2
X1 in mid half
.op
.end
";
    assert!((op(netlist, "V(mid)") - 1.0).abs() < 1e-12);
    // An argument hides a parameter of the same name.
    let netlist = "arguments first
.param k=2
.func f(k) {k*3}
V1 in 0 {f(5)}
R1 in 0 1k
.op
.end
";
    assert!((op(netlist, "V(in)") - 15.0).abs() < 1e-12);
}

#[test]
fn random_functions_in_a_body_draw_at_each_call() {
    let netlist =
        parse("random\n.func r() {mc(1k, 0.5)}\nR1 a 0 {r()}\nR2 a 0 {r()}\n.op\n").unwrap();
    assert_ne!(resistance(&netlist, "R1"), resistance(&netlist, "R2"));
}

#[test]
fn function_errors() {
    for (body, needle) in [
        (
            ".func f(x) {x}\nR1 a 0 {f(1, 2)}",
            "`f` takes 1 argument, got 2",
        ),
        (".func f(x) {f(x)}\nR1 a 0 {f(1)}", "`f` calls itself"),
        (
            ".func f(x) {g(x)}\n.func g(x) {f(x)}\nR1 a 0 {f(1)}",
            "calls itself",
        ),
        (".func sin(x) {x}", "`sin` is a built-in function"),
        (".func f(x, X) {x}", "the argument `X` appears twice"),
        (
            ".func f {x}",
            "expected `.func name(arguments) {expression}`",
        ),
        (
            ".func f(x) {x}\n.func F(y) {y}",
            "`F` is defined more than once",
        ),
        (".func f(x) {x*y}\nR1 a 0 {f(1)}", "`y` is not defined"),
        (".func f(x) {x +}", "unexpected `)`"),
    ] {
        let netlist = format!("t\n{body}\n.op\n.end\n");
        let error = parse(&netlist).unwrap_err().to_string();
        assert!(
            error.contains(needle),
            "{body}: `{error}` should say `{needle}`"
        );
    }
}

/// Each use of an argument copies the names in it: a long name used very many times is
/// refused before it fills the memory.
#[test]
fn a_function_does_not_copy_a_long_name_without_end() {
    let netlist = |length: usize| {
        let (name, uses) = ("a".repeat(length), "+x".repeat(600));
        format!("t\n.func f(x) {{x{uses}}}\nV1 {name} 0 1\nB1 c 0 V=f(V({name}))\n.op\n")
    };
    assert!((op(&netlist(10), "V(c)") - 601.0).abs() < 1e-9);
    let e = parse(&netlist(1_000_000)).unwrap_err().to_string();
    assert!(
        e.contains("too large to work out"),
        "{}",
        &e[e.len() - 200..]
    );
}
