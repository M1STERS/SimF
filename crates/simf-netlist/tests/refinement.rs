//! Refined solves: a badly scaled circuit is refined, a well-scaled one is not.

use simf_core::SolverKind;
use simf_netlist::{RunSettings, Simulation, parse, simulate_with};

fn run(netlist: &str, solver: SolverKind) -> Simulation {
    let parsed = parse(netlist).unwrap_or_else(|e| panic!("{e}"));
    let settings = RunSettings {
        solver,
        ..RunSettings::default()
    };
    simulate_with(&parsed, &settings).unwrap_or_else(|e| panic!("{solver:?}: {e}"))
}

fn value(simulation: &Simulation, signal: &str) -> f64 {
    simulation.runs[0].datasets[0]
        .signal(signal)
        .unwrap_or_else(|| panic!("no {signal}"))
        .values[0]
}

/// E1's control node `n` is held only by 1e9 Ω, and its output sits between two nodes
/// at 750 V reached through different dividers. Exactly, `V(n)` is 0. A plain sparse
/// solve leaves the rounding of the two 750 V nodes in it (-4.5e-16 V), so the
/// equation of `n`, whose only term is `V(n)/1e9`, is not satisfied at all.
const BADLY_SCALED: &str = "\
* badly scaled
V1 a 0 1000.3
R1 a p 1k
R2 p 0 3k
R3 a q 2k
R4 q 0 6k
E1 p q n 0 1000
Rn n 0 1e9
.op
.end
";

#[test]
fn a_badly_scaled_circuit_is_refined_to_its_exact_solution() {
    for solver in [SolverKind::Dense, SolverKind::Sparse] {
        let simulation = run(BADLY_SCALED, solver);
        assert_eq!(value(&simulation, "V(n)"), 0.0, "{solver:?}");
        let current = value(&simulation, "I(E1)");
        assert!(current.abs() < 1e-16, "{solver:?}: I(E1) = {current}");
    }
    // The default solver puts its solutions back into the equations, and this one needs no
    // refinement: it is right to a rounding of its largest terms, far within `abstol`.
    let auto = run(BADLY_SCALED, SolverKind::Auto);
    assert_eq!(value(&auto, "V(n)"), 0.0);
    assert!(value(&auto, "I(E1)").abs() < 1e-15);
    // The sparse solver's plain solve was the one that missed.
    let sparse = run(BADLY_SCALED, SolverKind::Sparse);
    assert!(sparse.statistics.refinements > 0);
}

#[test]
fn a_well_scaled_circuit_is_not_refined() {
    let divider = "* divider\nV1 a 0 10\nR1 a b 1k\nR2 b 0 3k\n.op\n.end\n";
    for solver in [SolverKind::Dense, SolverKind::Sparse, SolverKind::Auto] {
        let simulation = run(divider, solver);
        assert_eq!(value(&simulation, "V(b)"), 7.5);
        assert_eq!(simulation.statistics.refinements, 0, "{solver:?}");
    }
}
