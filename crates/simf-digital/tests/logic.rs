//! Logic values and the functions of the gates.

use simf_digital::Gate;
use simf_digital::Logic::{self, One, X, Z, Zero};

/// Every combination of `n` known inputs, as booleans.
fn combinations(n: usize) -> Vec<Vec<bool>> {
    (0..1usize << n)
        .map(|bits| (0..n).map(|k| bits >> k & 1 == 1).collect())
        .collect()
}

fn logic(values: &[bool]) -> Vec<Logic> {
    values.iter().map(|&b| Logic::from(b)).collect()
}

#[test]
fn gates_follow_their_truth_tables_for_one_to_five_inputs() {
    for n in 1..=5 {
        for inputs in combinations(n) {
            let values = logic(&inputs);
            let ones = inputs.iter().filter(|&&b| b).count();
            assert_eq!(
                Gate::And.eval(&values),
                Logic::from(ones == n),
                "AND {inputs:?}"
            );
            assert_eq!(
                Gate::Or.eval(&values),
                Logic::from(ones > 0),
                "OR {inputs:?}"
            );
            // LTspice's XOR: true when exactly one input is true.
            assert_eq!(
                Gate::Xor.eval(&values),
                Logic::from(ones == 1),
                "XOR {inputs:?}"
            );
        }
    }
    assert_eq!(Gate::Buf.eval(&[One]), One);
    assert_eq!(Gate::Buf.eval(&[Zero]), Zero);
}

#[test]
fn unknown_and_floating_inputs() {
    // A known input that decides the result wins over an unknown one.
    assert_eq!(Gate::And.eval(&[Zero, X]), Zero);
    assert_eq!(Gate::And.eval(&[One, X]), X);
    assert_eq!(Gate::Or.eval(&[One, X]), One);
    assert_eq!(Gate::Or.eval(&[Zero, X]), X);
    assert_eq!(Gate::Xor.eval(&[One, X]), X);
    assert_eq!(Gate::Buf.eval(&[X]), X);
    // A floating input (Z) reads as unknown.
    assert_eq!(Gate::Buf.eval(&[Z]), X);
    assert_eq!(Gate::And.eval(&[One, Z]), X);
    assert_eq!(Gate::And.eval(&[Zero, Z]), Zero);
}

#[test]
fn complements_and_resolution() {
    assert_eq!((!Zero, !One, !X, !Z), (One, Zero, X, X));
    // Several outputs on one net: equal values agree, different ones give X, and a
    // high-impedance output yields to any other.
    assert_eq!(Logic::resolve([One, One]), One);
    assert_eq!(Logic::resolve([One, Zero]), X);
    assert_eq!(Logic::resolve([Z, Zero]), Zero);
    assert_eq!(Logic::resolve([Z, Z]), Z);
    assert_eq!(Logic::resolve([X, Z]), X);
    assert_eq!(Logic::resolve(std::iter::empty()), Z);
}
