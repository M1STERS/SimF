//! How the runs of a `.step` share the cores: 64 runs of a 20-stage CMOS inverter
//! chain (`.tran`, 104 unknowns, 40 MOSFETs), each on its own circuit, with 1 to 16
//! threads. `cargo xtask bench` turns the times into a speedup table.

use std::hint::black_box;

use criterion::{BenchmarkId, Criterion, criterion_group, criterion_main};
use simf_bench::{inverter_chain, stepped};
use simf_netlist::RunSettings;

/// Runs in the sweep: enough to keep 16 threads busy.
const RUNS: usize = 64;

fn scaling(c: &mut Criterion) {
    let netlist =
        simf_netlist::parse(&stepped(&inverter_chain(20), RUNS)).expect("generated netlists parse");
    let mut g = c.benchmark_group("step_scaling");
    g.sample_size(10);
    for threads in [1, 2, 4, 8, 16] {
        let settings = RunSettings {
            jobs: Some(threads),
            ..RunSettings::default()
        };
        g.bench_with_input(BenchmarkId::new("threads", threads), &settings, |b, s| {
            b.iter(|| simf_netlist::simulate_with(black_box(&netlist), s).expect("simulates"));
        });
    }
    g.finish();
}

criterion_group!(benches, scaling);
criterion_main!(benches);
