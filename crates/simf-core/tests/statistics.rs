//! The work counters of `Simulator::stats`.

use simf_core::elements::{Capacitor, Resistor, VoltageSource};
use simf_core::waveform::SourceValue;
use simf_core::{AcScale, AcSweep, Circuit, NodeId, Simulator, Statistics, Transient};

const GND: NodeId = NodeId::GROUND;

/// A 1 V source driving R1 into C1, with R2 across C1.
fn rc() -> Simulator {
    let mut circuit = Circuit::new();
    let (input, out) = (circuit.node("in"), circuit.node("out"));
    let source = SourceValue::dc(1.0).with_ac(1.0, 0.0);
    circuit
        .add_device(VoltageSource::with_value("V1", input, GND, source).unwrap())
        .unwrap();
    circuit
        .add_device(Resistor::new("R1", input, out, 1e3).unwrap())
        .unwrap();
    circuit
        .add_device(Resistor::new("R2", out, GND, 1e3).unwrap())
        .unwrap();
    circuit
        .add_device(Capacitor::new("C1", out, GND, 1e-6).unwrap())
        .unwrap();
    Simulator::new(circuit).unwrap()
}

#[test]
fn a_linear_operating_point_is_one_iteration() {
    let mut sim = rc();
    let stats = *sim.stats();
    // V(in), V(out) and I(V1); R and C use the node rows, the source a branch row.
    assert_eq!((stats.unknowns, stats.newton_iterations), (3, 0));
    assert!(stats.matrix_entries >= 5, "{stats:?}");

    sim.op().unwrap();
    let stats = *sim.stats();
    assert_eq!(stats.newton_iterations, 1);
    assert_eq!((stats.factorizations, stats.solves), (1, 1));

    // The same matrix again: the factors are reused.
    sim.op().unwrap();
    let stats = *sim.stats();
    assert_eq!(stats.newton_iterations, 2);
    assert_eq!(
        (
            stats.factorizations,
            stats.reused_factorizations,
            stats.solves
        ),
        (1, 1, 2)
    );
}

#[test]
fn transients_count_their_time_points() {
    let mut sim = rc();
    let dataset = sim.transient(&Transient::new(1e-5, 2e-3)).unwrap();
    let stats = *sim.stats();
    // Every time point after t = 0 is an accepted step.
    let points = dataset.axis.as_ref().unwrap().values.len() as u64;
    assert_eq!(stats.accepted_steps, points - 1);
    // A linear circuit: one Newton iteration and one solve per attempted step, plus
    // the initial operating point.
    assert_eq!(
        stats.newton_iterations,
        stats.accepted_steps + stats.rejected_steps + 1
    );
    assert_eq!(stats.solves, stats.newton_iterations);
    assert!(stats.load_time > std::time::Duration::ZERO);
    // Only nonlinear devices are evaluated before the matrix is written.
    assert_eq!(stats.linearize_time, std::time::Duration::ZERO);
}

#[test]
fn ac_counts_one_factorization_per_frequency() {
    let mut sim = rc();
    let sweep = AcSweep {
        scale: AcScale::Decade,
        points: 10,
        start: 1.0,
        stop: 1e6,
    };
    sim.ac(&sweep).unwrap();
    let stats = *sim.stats();
    // The operating point, then 61 frequencies.
    assert_eq!(stats.newton_iterations, 1);
    assert_eq!((stats.factorizations, stats.solves), (62, 62));
}

#[test]
fn statistics_print_as_a_table() {
    let mut sim = rc();
    sim.op().unwrap();
    let text = sim.stats().to_string();
    assert!(text.contains("Newton iterations  1"), "{text}");
    assert!(text.contains("unknowns           3"), "{text}");
    assert!(text.contains("evaluating devices 0.000 ms"), "{text}");
    assert!(text.contains("writing the matrix "), "{text}");
    // No transient yet: no line for time points.
    assert!(!text.contains("time points"), "{text}");
    // Nothing refined: no line for refinements either, nor for AC fallbacks.
    assert!(!text.contains("refine"), "{text}");
    assert!(!text.contains("fallbacks"), "{text}");
}

/// The RC circuit is well conditioned: every solve already satisfies its equations to
/// within rounding, so none is refined, and the results are those of a plain solve.
#[test]
fn a_well_conditioned_circuit_is_never_refined() {
    let mut sim = rc();
    sim.op().unwrap();
    sim.transient(&Transient::new(1e-5, 1e-3)).unwrap();
    assert_eq!(sim.stats().refinements, 0);
}

#[test]
fn refinements_are_counted_and_printed() {
    let mut total = Statistics {
        solves: 10,
        refinements: 2,
        ..Statistics::default()
    };
    total += Statistics {
        refinements: 3,
        ..Statistics::default()
    };
    assert_eq!(total.refinements, 5);
    let text = total.to_string();
    assert!(text.contains("refinements        5"), "{text}");
}

#[test]
fn ac_fallbacks_are_counted_and_printed() {
    let mut total = Statistics {
        ac_fallbacks: 2,
        ..Statistics::default()
    };
    total += Statistics {
        ac_fallbacks: 5,
        ..Statistics::default()
    };
    assert_eq!(total.ac_fallbacks, 7);
    let text = total.to_string();
    assert!(text.contains("AC fallbacks       7"), "{text}");
}

#[test]
fn statistics_of_several_runs_add_up() {
    let one = |stop: f64| {
        let mut simulator = rc();
        simulator
            .transient(&Transient::new(stop / 100.0, stop))
            .unwrap();
        *simulator.stats()
    };
    let (a, b) = (one(1e-3), one(3e-3));
    let mut total = a;
    total += b;
    assert_eq!(total.unknowns, a.unknowns);
    assert_eq!(total.matrix_entries, a.matrix_entries);
    assert_eq!(
        total.newton_iterations,
        a.newton_iterations + b.newton_iterations
    );
    assert_eq!(total.factorizations, a.factorizations + b.factorizations);
    assert_eq!(
        total.reused_factorizations,
        a.reused_factorizations + b.reused_factorizations
    );
    assert_eq!(total.solves, a.solves + b.solves);
    assert_eq!(total.accepted_steps, a.accepted_steps + b.accepted_steps);
    assert_eq!(total.rejected_steps, a.rejected_steps + b.rejected_steps);
    assert_eq!(total.linearize_time, a.linearize_time + b.linearize_time);
    assert_eq!(total.load_time, a.load_time + b.load_time);
    assert_eq!(total.factor_time, a.factor_time + b.factor_time);
    assert_eq!(total.solve_time, a.solve_time + b.solve_time);
}
