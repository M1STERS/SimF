//! The tape: a formula compiled for evaluation, with derivatives by reverse-mode
//! automatic differentiation.

use std::collections::HashMap;

use simf_expr::{Draws, Expr, Input, Tape, Workspace, formula};

fn compile(text: &str) -> (Expr, Tape) {
    let names: HashMap<String, f64> = HashMap::new();
    let f = formula(text, &names, &Draws::new(1, 0), &["q".to_string()])
        .unwrap_or_else(|e| panic!("{text}: {e}"));
    let tape = Tape::compile(&f).unwrap_or_else(|e| panic!("{text}: {e}"));
    (f, tape)
}

/// A small deterministic generator of points in `[low, high)`.
struct Points(u64);

impl Points {
    fn next(&mut self, low: f64, high: f64) -> f64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let unit = (self.0 >> 11) as f64 / (1u64 << 53) as f64;
        low + (high - low) * unit
    }
}

/// Every operator and function, as formulas of two voltages `a` and `b` that stay in
/// their domains for `a` in [0.3, 2.5] and `b` in [0.4, 2.2].
const FORMULAS: &[&str] = &[
    "V(a) + V(b)",
    "V(a) - V(b)",
    "V(a) * V(b)",
    "V(a) / V(b)",
    "V(a) ** V(b)",
    "-V(a) * 3",
    "V(a, b) ** 2",
    "abs(V(a) - 1)",
    "sqrt(V(a))",
    "exp(V(a))",
    "ln(V(a))",
    "log(V(a)) + log10(V(b))",
    "sin(V(a)) + cos(V(b))",
    "tan(V(a) / 2)",
    "asin(V(a) / 4) + acos(V(b) / 4)",
    "atan(V(a))",
    "sinh(V(a)) + cosh(V(b))",
    "tanh(V(a) - 1)",
    "floor(V(a)) * V(b) + ceil(V(b)) * V(a)",
    "int(V(a)) + round(V(b)) + sgn(V(a) - 1) * V(b)",
    "min(V(a), V(b))",
    "max(V(a), V(b))",
    "pow(V(a), V(b))",
    "pwr(V(a) - 1, V(b))",
    "atan2(V(a) - 1, V(b))",
    "hypot(V(a), V(b) - 1)",
    "limit(V(a), 1, 2)",
    "limit(1.5, V(a), V(b))",
    "V(a) > V(b) ? V(a) * V(b) : V(a) / V(b)",
    "V(a) <= 1 ? 2 : V(b) ** 3",
    "exp(-V(a) / V(b)) * sin(V(a) * V(b))",
    "V(a) * time + q * V(b)",
    "u(V(a) - 1) * V(b) + stp(V(b) - 1) + uramp(V(a) - 1)",
    "pwrs(V(a) - 1, V(b))",
    "table(V(a), 0.5,1, 1,3, 2,2.5) * V(b)",
];

fn inputs_at(tape: &Tape, points: &mut Points) -> Vec<f64> {
    tape.inputs()
        .iter()
        .map(|input| match input {
            Input::Voltage(n) if n == "a" => points.next(0.3, 2.5),
            Input::Voltage(n) if n == "b" => points.next(0.4, 2.2),
            Input::Time => points.next(0.0, 1e-3),
            Input::State(_) => 1.0,
            other => panic!("unexpected input {other:?}"),
        })
        .collect()
}

#[test]
fn the_tape_gives_the_value_of_the_tree() {
    let mut points = Points(1);
    let mut work = Workspace::default();
    for text in FORMULAS {
        let (f, tape) = compile(text);
        assert_eq!(tape.inputs(), f.inputs().as_slice(), "{text}");
        for _ in 0..20 {
            let x = inputs_at(&tape, &mut points);
            let expected =
                f.value(&mut |input| x[tape.inputs().iter().position(|i| i == input).unwrap()]);
            let got = tape.value(&x, &mut work);
            assert_eq!(got.to_bits(), expected.to_bits(), "{text} at {x:?}");
        }
    }
}

#[test]
fn gradients_match_finite_differences() {
    let mut points = Points(7);
    let mut work = Workspace::default();
    for text in FORMULAS {
        let (_, tape) = compile(text);
        let n = tape.inputs().len();
        let mut compared = 0;
        for _ in 0..30 {
            let x = inputs_at(&tape, &mut points);
            let mut gradient = vec![f64::NAN; n];
            let value = tape.gradient(&x, &mut work, &mut gradient);
            assert_eq!(value.to_bits(), tape.value(&x, &mut work).to_bits());
            let mut central = |k: usize, h: f64| {
                let (mut up, mut down) = (x.clone(), x.clone());
                up[k] += h;
                down[k] -= h;
                (tape.value(&up, &mut work) - tape.value(&down, &mut work)) / (2.0 * h)
            };
            let mut smooth = true;
            let mut differences = Vec::new();
            for (k, xk) in x.iter().enumerate() {
                let h = 1e-5 * xk.abs().max(1e-3);
                let (coarse, fine) = (central(k, h), central(k, h / 10.0));
                // A kink or a jump between the two steps: no derivative to compare.
                if (coarse - fine).abs() > 1e-6 * fine.abs().max(1.0) {
                    smooth = false;
                }
                differences.push(fine);
            }
            if !smooth {
                continue;
            }
            compared += 1;
            for k in 0..n {
                let (g, d) = (gradient[k], differences[k]);
                assert!(
                    (g - d).abs() <= 1e-6 * d.abs().max(1.0),
                    "{text}: d/d{:?} at {x:?} is {g}, finite differences give {d}",
                    tape.inputs()[k]
                );
            }
        }
        assert!(compared >= 15, "{text}: only {compared} smooth points");
    }
}

#[test]
fn the_gradient_of_a_condition_is_that_of_the_branch_taken() {
    let (_, tape) = compile("V(a) > 1 ? 3 * V(a) : 5 * V(b)");
    let mut work = Workspace::default();
    let mut gradient = [0.0; 2];
    assert_eq!(tape.gradient(&[2.0, 7.0], &mut work, &mut gradient), 6.0);
    assert_eq!(gradient, [3.0, 0.0]);
    assert_eq!(tape.gradient(&[0.0, 7.0], &mut work, &mut gradient), 35.0);
    assert_eq!(gradient, [0.0, 5.0]);
}

#[test]
fn kinks_take_a_documented_side() {
    let mut work = Workspace::default();
    let mut gradient = [0.0; 2];
    // `abs` has the slope of its right side at 0.
    let (_, tape) = compile("abs(V(a))");
    tape.gradient(&[0.0], &mut work, &mut gradient[..1]);
    assert_eq!(gradient[0], 1.0);
    // `min` and `max` follow their first argument on a tie.
    for text in ["min(V(a), V(b))", "max(V(a), V(b))"] {
        let (_, tape) = compile(text);
        tape.gradient(&[1.0, 1.0], &mut work, &mut gradient);
        assert_eq!(gradient, [1.0, 0.0], "{text}");
    }
}

#[test]
fn affine_formulas_are_recognized() {
    for text in [
        "2*V(a) + 3*V(b) - 1",
        "V(a, b) / 4",
        "V(a) * sin(time)",
        "q > 0.5 ? V(a) : 2 * V(b)",
        "I(V1) * 1k - V(a)",
        "time * 5",
        "-(V(a) - 2 * I(V1))",
    ] {
        assert!(compile(text).1.is_affine(), "{text} is affine");
    }
    for text in [
        "V(a) * V(b)",
        "V(a) ** 2",
        "1 / V(a)",
        "exp(V(a))",
        "V(a) > 1 ? 1 : 0",
        "abs(V(a))",
        "min(V(a), 1)",
        "time > 1 ? V(a) * V(a) : 0",
    ] {
        assert!(!compile(text).1.is_affine(), "{text} is not affine");
    }
}
