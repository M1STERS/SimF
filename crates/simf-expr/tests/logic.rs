//! `&`, `|` and `!` between comparisons, where every simulator agrees on their meaning.

use std::collections::HashMap;

use simf_expr::{Draws, Input, Tape, Workspace, evaluate, formula};

fn eval(text: &str) -> Result<f64, String> {
    evaluate(text, &HashMap::new(), &Draws::new(1, 0))
}

fn fold(text: &str) -> Result<simf_expr::Expr, String> {
    formula(text, &HashMap::new(), &Draws::new(1, 0), &[])
}

#[test]
fn logical_operators_combine_comparisons() {
    for (text, expected) in [
        ("(1 > 0) | (2 < 1)", 1.0),
        ("(1 > 0) & (2 < 1)", 0.0),
        ("!(1 > 0)", 0.0),
        ("!(1 > 2) & 3 > 2", 1.0),
        ("1 > 0 && 2 > 1", 1.0),
        ("1 < 0 || 2 > 1", 1.0),
        // `&` binds tighter than `|`, as in C, PSpice and LTspice.
        ("1 > 0 | 2 < 1 & 3 < 2", 1.0),
        ("(1 > 0 | 2 < 1) & 3 < 2", 0.0),
        ("if(1 > 2 | 2 > 1, 5, 6)", 5.0),
        ("1 != 2 & !(1 == 2)", 1.0),
    ] {
        assert_eq!(eval(text), Ok(expected), "{text}");
    }
}

#[test]
fn logical_formulas_read_the_circuit() {
    // As in TI's LM358B model: `IF((V(OLN,COM)>10E-3 | V(OLP,COM)>10E-3),1,0)`.
    let f = fold("IF((V(a) > 10E-3 | V(b) > 10E-3), 1, 0)").unwrap();
    let tape = Tape::compile(&f).unwrap();
    assert_eq!(
        tape.inputs(),
        [Input::Voltage("a".into()), Input::Voltage("b".into())]
    );
    let mut work = Workspace::default();
    let mut gradient = [f64::NAN; 2];
    for (a, b, expected) in [(0.02, 0.0, 1.0), (0.0, 0.02, 1.0), (0.0, 0.0, 0.0)] {
        assert_eq!(tape.gradient(&[a, b], &mut work, &mut gradient), expected);
        assert_eq!(gradient, [0.0, 0.0]);
    }
    assert!(!tape.is_affine());
    let and = Tape::compile(&fold("V(a) > 1 & !(V(b) > 1)").unwrap()).unwrap();
    assert_eq!(and.value(&[2.0, 0.0], &mut work), 1.0);
    assert_eq!(and.value(&[2.0, 2.0], &mut work), 0.0);
}

#[test]
fn logical_operators_need_comparisons() {
    for text in ["1 & 0", "(1 > 0) & 2", "V(a) | V(b) > 1", "!V(a)", "!2"] {
        let error = fold(text).unwrap_err();
        assert!(error.contains("boolean operator"), "{text}: {error}");
        assert!(error.contains("comparison"), "{text}: {error}");
    }
}
