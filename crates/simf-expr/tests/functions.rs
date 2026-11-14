//! The functions added for behavioral sources: `u`, `stp`, `uramp`, `pwrs` and `table`.

use std::collections::HashMap;

use simf_expr::{Draws, evaluate, formula};

fn eval(text: &str) -> Result<f64, String> {
    evaluate(text, &HashMap::new(), &Draws::new(1, 0))
}

fn check(text: &str, expected: f64) {
    let value = eval(text).unwrap_or_else(|e| panic!("{text}: {e}"));
    assert!(
        (value - expected).abs() <= 1e-12 * expected.abs().max(1.0),
        "{text} = {value}, expected {expected}"
    );
}

#[test]
fn unit_steps_are_one_above_zero_only() {
    // LTspice's `u` and PSpice's `stp` are 0 at 0; SPICE3's `u` is 0.5 there.
    for f in ["u", "stp"] {
        check(&format!("{f}(-1)"), 0.0);
        check(&format!("{f}(0)"), 0.0);
        check(&format!("{f}(1e-30)"), 1.0);
        check(&format!("{f}(2)"), 1.0);
    }
    check("uramp(-2)", 0.0);
    check("uramp(0)", 0.0);
    check("uramp(3)", 3.0);
}

#[test]
fn pwrs_keeps_the_sign_of_its_base() {
    check("pwrs(-2, 2)", -4.0);
    check("pwrs(2, 3)", 8.0);
    check("pwrs(-8, 1/3)", -2.0);
    check("pwrs(0, 2)", 0.0);
}

#[test]
fn table_interpolates_and_holds_its_ends() {
    let table = "1,10, 2,20, 4,0";
    for (x, y) in [
        (0.0, 10.0),
        (1.0, 10.0),
        (1.5, 15.0),
        (2.0, 20.0),
        (3.0, 10.0),
        (4.0, 0.0),
        (9.0, 0.0),
    ] {
        check(&format!("table({x}, {table})"), y);
    }
    // Two points at the same x make a step.
    check("table(0.5, 0,0, 1,0, 1,5, 2,5)", 0.0);
    check("table(1.5, 0,0, 1,0, 1,5, 2,5)", 5.0);
    // One point: a constant.
    check("table(7, 3,4)", 4.0);
}

#[test]
fn table_errors() {
    for (text, needle) in [
        ("table(1, 2)", "an x and pairs of points"),
        ("table(1, 2,3, 4)", "an x and pairs of points"),
        ("table(1, 2,3, 1,4)", "x values must not decrease"),
    ] {
        let error = eval(text).unwrap_err();
        assert!(error.contains(needle), "{text}: {error}");
    }
    let error = formula(
        "table(V(a), V(b),1, 2,3)",
        &HashMap::new(),
        &Draws::new(1, 0),
        &[],
    )
    .unwrap_err();
    assert!(
        error.contains("points must not depend on the circuit"),
        "{error}"
    );
}

#[test]
fn known_function_names() {
    for name in [
        "sin", "EXP", "if", "limit", "table", "u", "mc", "agauss", "log10",
    ] {
        assert!(simf_expr::is_function(name), "{name}");
    }
    for name in ["v", "i", "time", "sine", "r25", ""] {
        assert!(!simf_expr::is_function(name), "{name}");
    }
}
