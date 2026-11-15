//! End-to-end benchmarks: building and simulating generated circuits.
//!
//! Each group times `simf_netlist::simulate` (building the circuit and running its
//! analysis) for several sizes; the netlist is parsed once, outside the timing. The
//! `parse` group times the parser alone.

use std::hint::black_box;

use criterion::{BenchmarkId, Criterion, criterion_group, criterion_main};
use simf_bench::{
    behavioral_chain, digital_chain, diode_ladder, inverter_chain, opamp_chain, rc_ladder,
    resistor_grid, ring_oscillator,
};

fn simulate(c: &mut Criterion, group: &str, sizes: &[usize], netlist: impl Fn(usize) -> String) {
    let mut g = c.benchmark_group(group);
    g.sample_size(10);
    for &n in sizes {
        let parsed = simf_netlist::parse(&netlist(n)).expect("generated netlists parse");
        g.bench_with_input(BenchmarkId::from_parameter(n), &parsed, |b, parsed| {
            b.iter(|| simf_netlist::simulate(black_box(parsed)).expect("simulates"));
        });
    }
    g.finish();
}

fn engine(c: &mut Criterion) {
    // A small size, the largest size of the dense baseline (Phase 4a), and a large
    // size the sparse solver handles in well under a second.
    simulate(c, "grid_op", &[10, 40, 100], resistor_grid);
    simulate(c, "rc_ladder_tran", &[10, 400, 2000], rc_ladder);
    simulate(c, "diode_ladder_dc", &[10, 200, 1000], diode_ladder);
    simulate(c, "behavioral_chain_dc", &[10, 200, 1000], behavioral_chain);
    simulate(c, "inverter_chain_tran", &[10, 50, 200], inverter_chain);
    simulate(c, "ring_oscillator_tran", &[11, 31], |n| {
        ring_oscillator(n, 5)
    });
    simulate(c, "opamp_chain_ac", &[1, 20, 100], opamp_chain);
    simulate(c, "digital_chain_tran", &[10, 100, 1000], |n| {
        digital_chain(n, 10)
    });

    let mut g = c.benchmark_group("parse");
    g.sample_size(10);
    for n in [10, 100] {
        let text = resistor_grid(n);
        g.bench_with_input(BenchmarkId::new("grid", n), &text, |b, text| {
            b.iter(|| simf_netlist::parse(black_box(text)).expect("parses"));
        });
    }
    g.finish();
}

criterion_group!(benches, engine);
criterion_main!(benches);
