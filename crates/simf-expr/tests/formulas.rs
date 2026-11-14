//! Formulas: expressions that read the circuit, for behavioral sources and components.

use std::collections::HashMap;

use simf_expr::{BinaryOp, Draws, Expr, Input, evaluate, formula};

fn names() -> HashMap<String, f64> {
    [("r", 1e3), ("gain", 2.0)]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect()
}

fn fold(text: &str) -> Result<Expr, String> {
    formula(text, &names(), &Draws::new(1, 0), &["q".to_string()])
}

/// The value of `f` with the given inputs, which must be all it reads.
fn value(f: &Expr, inputs: &[(Input, f64)]) -> f64 {
    f.value(&mut |i| {
        inputs
            .iter()
            .find(|(k, _)| k == i)
            .unwrap_or_else(|| panic!("{i:?} is not given"))
            .1
    })
}

fn voltage(node: &str) -> Input {
    Input::Voltage(node.into())
}

#[test]
fn formulas_keep_the_quantities_of_the_circuit() {
    let f = fold("gain*V(out) + I(V1)*r").unwrap();
    assert_eq!(f.inputs(), [voltage("out"), Input::Current("V1".into())]);
    let y = value(
        &f,
        &[(voltage("out"), 3.0), (Input::Current("V1".into()), 1e-3)],
    );
    assert_eq!(y, 7.0);
}

#[test]
fn a_voltage_between_two_nodes_is_their_difference() {
    let f = fold("V(a, b)").unwrap();
    assert_eq!(f.inputs(), [voltage("a"), voltage("b")]);
    assert_eq!(value(&f, &[(voltage("a"), 5.0), (voltage("b"), 2.0)]), 3.0);
}

#[test]
fn node_names_may_contain_other_characters() {
    let f = fold("V(x1:out) - V( N001 , in- )").unwrap();
    assert_eq!(
        f.inputs(),
        [voltage("N001"), voltage("in-"), voltage("x1:out")]
    );
}

#[test]
fn time_and_states_are_inputs() {
    let f = fold("time * 2 + Q").unwrap();
    assert_eq!(f.inputs(), [Input::Time, Input::State("q".into())]);
    assert_eq!(
        value(&f, &[(Input::Time, 1.5), (Input::State("q".into()), 1.0)]),
        4.0
    );
    // A name that is neither a parameter nor a state of the component.
    assert!(
        fold("time * other")
            .unwrap_err()
            .contains("`other` is not defined")
    );
}

#[test]
fn constant_parts_are_computed_once() {
    let f = fold("V(a) * (1k + r)").unwrap();
    assert_eq!(
        f,
        Expr::Binary(
            BinaryOp::Mul,
            Box::new(Expr::Input(voltage("a"))),
            Box::new(Expr::Number(2e3)),
        )
    );
}

#[test]
fn parameter_values_cannot_read_the_circuit() {
    let draws = Draws::new(1, 0);
    for (text, needle) in [
        (
            "V(out) * 2",
            "only be used in behavioral sources and components",
        ),
        ("I(V1)", "only be used in behavioral sources and components"),
        ("time", "the simulation time"),
    ] {
        let error = evaluate(text, &names(), &draws).unwrap_err();
        assert!(error.contains(needle), "{text}: {error}");
    }
}

#[test]
fn a_condition_that_depends_on_the_circuit_must_be_a_comparison() {
    for text in ["V(a) ? 1 : 2", "if(V(a), 1, 2)", "q ? 1 : 2"] {
        let error = fold(text).unwrap_err();
        assert!(error.contains("must be a comparison"), "{text}: {error}");
    }
    let f = fold("V(a) > 1 ? 10 : 20").unwrap();
    assert_eq!(value(&f, &[(voltage("a"), 2.0)]), 10.0);
    assert_eq!(value(&f, &[(voltage("a"), 0.0)]), 20.0);
    // A condition of parameters only is decided when the formula is folded.
    assert_eq!(fold("r > 1 ? V(a) : 0").unwrap(), Expr::Input(voltage("a")));
}

#[test]
fn random_functions_are_drawn_once_when_folded() {
    let draws = Draws::new(1, 0);
    let f = formula("mc(1k, 0.1) * V(a)", &names(), &draws, &[]).unwrap();
    assert_eq!(draws.count(), 1);
    let first = value(&f, &[(voltage("a"), 1.0)]);
    assert_eq!(value(&f, &[(voltage("a"), 1.0)]), first);
    assert!((900.0..1100.0).contains(&first));
    let error = formula("mc(V(a), 0.1)", &names(), &draws, &[]).unwrap_err();
    assert!(error.contains("drawn once"), "{error}");
}

#[test]
fn formula_errors() {
    for (text, needle) in [
        ("V(a) / 0", "division by zero"),
        ("V(a) + sqrt(-1)", "not a finite number"),
        ("V(a, b, c)", "takes one node or two, got 3"),
        ("I(a, b)", "takes one device name, got 2"),
        ("V() + 1", "empty name"),
        ("V(a + 1", "no closing `)`"),
    ] {
        let error = fold(text).unwrap_err();
        assert!(
            error.contains(needle),
            "{text}: `{error}` should say `{needle}`"
        );
    }
}
