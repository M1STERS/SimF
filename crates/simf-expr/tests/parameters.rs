//! Parameter expressions: the tests of the evaluator `simf-netlist` used before
//! Phase 5, unchanged apart from how the parameters are given.

use std::collections::HashMap;

use simf_expr::{Draws, evaluate};

fn eval_with(text: &str, draws: &Draws) -> Result<f64, String> {
    let names: HashMap<String, f64> = [("r", 1e3), ("c", 1e-6), ("e", 42.0)]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
    evaluate(text, &names, draws)
}
fn eval(text: &str) -> Result<f64, String> {
    eval_with(text, &Draws::new(1, 0))
}

/// `text` evaluated `n` times, each time with new random numbers.
fn sample(text: &str, n: usize) -> Vec<f64> {
    let draws = Draws::new(1, 0);
    (0..n)
        .map(|_| eval_with(text, &draws).unwrap_or_else(|e| panic!("{text}: {e}")))
        .collect()
}

/// Checks that `values` have the given mean and sigma, to 4 standard errors
/// (with a generous one for the sigma: sigma/sqrt(n)).
fn assert_distribution(text: &str, values: &[f64], mean: f64, sigma: f64) {
    let n = values.len() as f64;
    let m = values.iter().sum::<f64>() / n;
    let s = (values.iter().map(|x| (x - m).powi(2)).sum::<f64>() / (n - 1.0)).sqrt();
    assert!(
        (m - mean).abs() < 4.0 * sigma / n.sqrt(),
        "{text}: mean {m}, expected {mean}"
    );
    assert!(
        (s - sigma).abs() < 4.0 * sigma / n.sqrt(),
        "{text}: sigma {s}, expected {sigma}"
    );
}

#[test]
fn each_random_function_maps_its_draws_as_documented() {
    // The same numbers drawn by hand, from a second copy of the run.
    for (text, expected) in [
        (
            "flat(2)",
            (|d: &Draws| 2.0 * d.symmetric()) as fn(&Draws) -> f64,
        ),
        ("gauss(3)", |d| 3.0 * d.normal()),
        ("mc(1k, 0.1)", |d| 1e3 * (1.0 + 0.1 * d.symmetric())),
        ("aunif(5, 0.3)", |d| 5.0 + 0.3 * d.symmetric()),
        ("unif(5, 0.06)", |d| 5.0 + 5.0 * 0.06 * d.symmetric()),
        ("agauss(5, 0.3, 3)", |d| 5.0 + 0.3 / 3.0 * d.normal()),
        ("gauss(5, 0.06, 3)", |d| 5.0 + 5.0 * 0.06 / 3.0 * d.normal()),
        ("limit(5, 0.3)", |d| {
            if d.symmetric() >= 0.0 { 5.3 } else { 4.7 }
        }),
    ] {
        for run in 0..20 {
            let value = eval_with(text, &Draws::new(1, run)).unwrap();
            assert_eq!(value, expected(&Draws::new(1, run)), "{text}, run {run}");
        }
    }
}

#[test]
fn random_functions_have_their_distributions() {
    const N: usize = 100_000;
    let third = (1.0 / 3f64).sqrt();
    for (text, mean, sigma, low, high) in [
        ("flat(2)", 0.0, 2.0 * third, -2.0, 2.0),
        ("mc(1k, 0.01)", 1e3, 10.0 * third, 990.0, 1010.0),
        ("aunif(5, 0.3)", 5.0, 0.3 * third, 4.7, 5.3),
        ("unif(5, 0.06)", 5.0, 0.3 * third, 4.7, 5.3),
        ("gauss(3)", 0.0, 3.0, f64::MIN, f64::MAX),
        ("agauss(5, 0.3, 3)", 5.0, 0.1, f64::MIN, f64::MAX),
        ("gauss(5, 0.06, 3)", 5.0, 0.1, f64::MIN, f64::MAX),
    ] {
        let values = sample(text, N);
        assert!(
            values.iter().all(|x| (low..=high).contains(x)),
            "{text} leaves [{low}, {high}]"
        );
        assert_distribution(text, &values, mean, sigma);
    }
    // `limit(nom, avar)` is one of two values, each about half of the time.
    let values = sample("limit(5, 0.3)", N);
    assert!(values.iter().all(|&x| x == 4.7 || x == 5.3));
    let high = values.iter().filter(|&&x| x == 5.3).count() as f64 / N as f64;
    assert!((high - 0.5).abs() < 4.0 * 0.5 / (N as f64).sqrt(), "{high}");
}

#[test]
fn every_evaluation_draws_new_numbers() {
    let draws = Draws::new(1, 0);
    let first = eval_with("flat(1)", &draws).unwrap();
    let second = eval_with("flat(1)", &draws).unwrap();
    assert_ne!(first, second);
    // One number each for uniform functions, two for normal ones.
    assert_eq!(draws.count(), 2);
    eval_with("agauss(0, 1, 1)", &draws).unwrap();
    assert_eq!(draws.count(), 4);
    // Functions without random numbers draw none.
    eval_with("limit(12, 0, 5) + sqrt(4)", &draws).unwrap();
    assert_eq!(draws.count(), 4);
}

#[test]
fn random_function_errors() {
    for (text, message) in [
        (
            "gauss(1, 2)",
            "`gauss` takes 1 argument (LTspice's form) or 3 (ngspice's), got 2",
        ),
        (
            "limit(1)",
            "`limit` takes 2 arguments (ngspice's random limit) or 3 (a clamp), got 1",
        ),
        ("agauss(1, 2, 0)", "`agauss`: sigma must not be zero"),
        ("gauss(1, 2, 0)", "`gauss`: sigma must not be zero"),
        ("mc(1)", "`mc` takes 2 arguments, got 1"),
        ("flat(1, 2)", "`flat` takes 1 argument, got 2"),
        ("aunif(1)", "`aunif` takes 2 arguments, got 1"),
        ("unif(1, 2, 3)", "`unif` takes 2 arguments, got 3"),
        ("agauss(1, 2)", "`agauss` takes 3 arguments, got 2"),
    ] {
        assert_eq!(eval(text).unwrap_err(), message, "{text}");
    }
}

fn close(text: &str, expected: f64) {
    let value = eval(text).unwrap_or_else(|e| panic!("{text}: {e}"));
    assert!(
        (value - expected).abs() <= 1e-12 * expected.abs().max(1.0),
        "{text} = {value}, expected {expected}"
    );
}

#[test]
fn arithmetic_and_precedence() {
    close("1 + 2 * 3", 7.0);
    close("(1 + 2) * 3", 9.0);
    close("{1 + 2} * 3", 9.0);
    close("10 - 4 - 3", 3.0);
    close("2 / 4 / 2", 0.25);
    // A sign binds tighter than `**`, as in ngspice and LTspice.
    close("-2**2", 4.0);
    close("-(2**2)", -4.0);
    close("1 - 2**2", -3.0);
    close("2**3**2", 512.0);
    close("2**-1", 0.5);
    close("2**-2**2", 16.0);
    close("(-2)**3", -8.0);
    close("2 * 3**2", 18.0);
    close("- -3", 3.0);
    close("1.5e3 + 2E-3", 1500.002);
}

#[test]
fn spice_numbers_and_parameters() {
    close("4.7k", 4700.0);
    close("2*1Meg + 10u", 2e6 + 10e-6);
    close("R*C", 1e-3);
    close("1/(2*pi*r*c)", 1.0 / (2.0 * std::f64::consts::PI * 1e-3));
    close(".5k", 500.0);
    // A parameter named `e` wins over the constant.
    close("e", 42.0);
    assert!(
        eval("missing + 1")
            .unwrap_err()
            .contains("`missing` is not defined")
    );
}

#[test]
fn functions_comparisons_and_conditions() {
    close("sqrt(16) + abs(-2)", 6.0);
    close("log(exp(2))", 2.0);
    close("log10(1000)", 3.0);
    close("max(3, min(10, 7))", 7.0);
    close("pow(2, 10)", 1024.0);
    close("pwr(-2, 2)", 4.0);
    close("atan2(1, 1)", std::f64::consts::FRAC_PI_4);
    close(
        "int(2.7) + floor(-2.5) + ceil(2.1) + sgn(-5)",
        2.0 - 3.0 + 3.0 - 1.0,
    );
    close("3 > 2", 1.0);
    close("3 <= 2", 0.0);
    close("r == 1k ? 5 : 6", 5.0);
    close("if(r != 1k, 5, 6)", 6.0);
    // 0 is false; what is clearly true (above 0.5) is true.
    close("0 ? 5 : 6", 6.0);
    close("if(2, 5, 6)", 5.0);
    close("limit(12, 0, 5) + limit(-3, 5, 0)", 5.0);
}

#[test]
fn errors_say_what_is_wrong() {
    for (text, needle) in [
        ("2 ^ 3", "write `**`"),
        ("1 & 0", "boolean operator `&`"),
        ("1 / 0", "division by zero"),
        ("sqrt(-1)", "not a finite number"),
        ("(-2)**0.5", "-2 to the power 0.5 is not a real number"),
        ("0.3 ? 1 : 2", "the condition is 0.3"),
        ("if(-1, 1, 2)", "the condition is -1"),
        ("2 +", "ends too soon"),
        ("(2 + 3", "expected `)`"),
        ("2 3", "unexpected `3`"),
        ("frob(1)", "`frob` is not a known function"),
        ("V(out) * 2", "behavioral sources"),
        ("min(1)", "`min` takes 2 arguments, got 1"),
        ("1 # 2", "unexpected character `#`"),
        ("1.2.3", "`1.2.3` is not a number"),
    ] {
        let error = eval(text).unwrap_err();
        assert!(
            error.contains(needle),
            "{text}: `{error}` should mention `{needle}`"
        );
    }
}
