//! The `uart()` waveform (a SimF extension) in a simulation: a voltage source typing
//! a byte as a serial line.

use simf_core::Dataset;
use simf_netlist::{parse, simulate};

/// The first dataset of `netlist`.
fn run(netlist: &str) -> Dataset {
    let netlist = parse(netlist).unwrap_or_else(|e| panic!("{e}"));
    simulate(&netlist)
        .unwrap_or_else(|e| panic!("{e}"))
        .runs
        .remove(0)
        .datasets
        .remove(0)
}

/// When `name` crosses `level` (either way), interpolated linearly.
fn crossings(ds: &Dataset, name: &str, level: f64) -> Vec<f64> {
    let t = &ds.axis.as_ref().unwrap().values;
    let v = &ds.signal(name).unwrap().values;
    (1..t.len())
        .filter(|&k| (v[k - 1] - level) * (v[k] - level) < 0.0 || v[k] == level)
        .map(|k| t[k - 1] + (level - v[k - 1]) * (t[k] - t[k - 1]) / (v[k] - v[k - 1]))
        .collect()
}

#[test]
fn a_uart_source_types_its_text_bit_by_bit() {
    // 'U' = 0x55 at 1 MBd from 1 µs: start (low), LSB first 1 0 1 0 1 0 1 0, stop: the
    // line crosses 2.5 V at each bit's start plus half an edge (5 ns), ten times.
    let ds = run("uart\nV1 rx 0 uart(\"U\" baud=1Meg delay=1u)\nR1 rx 0 1k\n.tran 0 13u\n");
    let got = crossings(&ds, "V(rx)", 2.5);
    let want: Vec<f64> = (1..=10).map(|k| k as f64 * 1e-6 + 5e-9).collect();
    assert_eq!(got.len(), want.len(), "{got:?}");
    for (g, w) in got.iter().zip(&want) {
        assert!((g - w).abs() < 1e-12, "{got:?}");
    }
}
