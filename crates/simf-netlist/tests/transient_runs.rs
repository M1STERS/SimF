//! Transients of whole netlists run in pieces give the batch run's results bit for bit:
//! circuits of `tests/circuits` (sources, diodes, switches, digital parts), the relay's
//! states and rules, and the ATmega328P running ahead of the solver.

use std::path::{Path, PathBuf};

use simf_core::{Dataset, Event, Progress, Simulator, Transient};
use simf_netlist::{Netlist, RunSettings, parse, parse_file, prepare};

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The netlist's simulator, set up as `simulate` sets it up, and its transient.
fn simulator(netlist: &Netlist) -> (Simulator, Transient) {
    let simulator = prepare(netlist, &RunSettings::default()).unwrap();
    let spec = netlist.transient().expect("the netlist has a .tran");
    (simulator, spec)
}

fn append(into: &mut Dataset, more: Dataset) {
    let axis = into.axis.as_mut().unwrap();
    axis.values.extend(more.axis.unwrap().values);
    for (signal, other) in into.signals.iter_mut().zip(more.signals) {
        signal.values.extend(other.values);
    }
}

fn bits(dataset: &Dataset) -> Vec<(String, Vec<u64>)> {
    dataset
        .axis
        .iter()
        .chain(&dataset.signals)
        .map(|s| {
            (
                s.name.clone(),
                s.values.iter().map(|v| v.to_bits()).collect(),
            )
        })
        .collect()
}

fn in_time_order(mut events: Vec<Event>) -> Vec<Event> {
    events.sort_by(|a, b| a.time.total_cmp(&b.time));
    events
}

fn lcg(seed: &mut u64) -> f64 {
    *seed = seed
        .wrapping_mul(6_364_136_223_846_793_005)
        .wrapping_add(1_442_695_040_888_963_407);
    (*seed >> 11) as f64 / (1u64 << 53) as f64
}

/// Runs the netlist's transient in one call, then one step at a time, then in random
/// pieces, and checks that all three give the same points and events.
fn check_pieces(netlist: &Netlist, what: &str) {
    let (mut sim, spec) = simulator(netlist);
    let batch = sim.transient(&spec).unwrap();
    assert!(batch.len() > 10, "{what}: {} points", batch.len());

    let piece_kinds: [(&str, u64); 2] = [("one step at a time", 0), ("random pieces", 7)];
    for (kind, mut seed) in piece_kinds {
        let (mut sim, spec) = simulator(netlist);
        let mut run = sim.begin_transient(&spec).unwrap();
        let mut points = run.take_points();
        let mut events = run.take_events();
        loop {
            let t = run.time();
            let until = if seed == 0 {
                t.next_up()
            } else {
                t + spec.tstop * 10f64.powf(-5.0 + 5.0 * lcg(&mut seed)) * 0.1
            };
            let progress = sim.advance(&mut run, until).unwrap();
            append(&mut points, run.take_points());
            events.extend(run.take_events());
            if progress == Progress::Finished {
                break;
            }
        }
        assert_eq!(bits(&points), bits(&batch), "{what}: {kind}");
        assert_eq!(in_time_order(events), batch.events, "{what}: {kind}");
    }
}

#[test]
fn test_circuits_in_pieces_match_their_batch_runs() {
    for case in [
        "tran_rc_tstart",
        "tran_rc_initial_condition",
        "tran_source_waveforms",
        "rectifier_half_wave",
        "switch_hysteresis",
        "behavioral_tran_time",
        "ring_oscillator_3",
        "digital_flops",
        "pwm_filter_triangle",
    ] {
        let path = repository()
            .join("tests/circuits")
            .join(case)
            .join("circuit.cir");
        let netlist = parse_file(&path).unwrap();
        check_pieces(&netlist, case);
    }
}

#[test]
fn the_relays_rules_fire_at_the_same_points_in_pieces() {
    // The coil is driven up past the pull-in current and back below the drop-out one,
    // twice: the relay's rules fire four times.
    let netlist = parse(
        "relay in pieces\n\
         V1 c 0 PULSE(0 12 1m 2m 2m 4m 10m)\n\
         X1 c 0 com no nc relay\n\
         V2 com 0 5\n\
         RNO no 0 1k\n\
         RNC nc 0 1k\n\
         .tran 0 22m\n",
    )
    .unwrap();
    let (mut sim, spec) = simulator(&netlist);
    let batch = sim.transient(&spec).unwrap();
    assert_eq!(batch.events.len(), 4, "{:?}", batch.events);
    check_pieces(&netlist, "relay");
}

/// The ATmega328P's pins on nodes of their names, with `firmware` from this crate's
/// test programs and an external clock (lfuse 0xC0).
fn chip_netlist(title: &str, firmware: &str, rest: &str) -> Netlist {
    let dir = std::env::temp_dir().join(format!(
        "simf-netlist-runs-{firmware}-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let hex = format!("{firmware}.hex");
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/avr")
            .join(&hex),
        dir.join(&hex),
    )
    .unwrap();
    let text = format!(
        "{title}\n\
         VCC vcc 0 5\n\
         X1 pc6 pd0 pd1 pd2 pd3 pd4 vcc 0 pb6 pb7 pd5 pd6 pd7 pb0 pb1 pb2 pb3 pb4 pb5 \
         vcc aref 0 pc0 pc1 pc2 pc3 pc4 pc5 atmega328p firmware={hex} lfuse=0xC0\n\
         {rest}"
    );
    let path = dir.join("main.cir");
    std::fs::write(&path, text).unwrap();
    parse_file(&path).unwrap()
}

#[test]
fn a_chip_running_ahead_gives_the_same_points_in_pieces() {
    // blink: PB5 toggles every 16 000 cycles (1 ms), into an RC.
    let blink = chip_netlist(
        "blink in pieces",
        "blink",
        "R1 pb5 out 1k\nC1 out 0 100n\n.tran 0 4m\n",
    );
    check_pieces(&blink, "blink");
    // follow: port D copied to port B; PD0 driven by a pulse, so the chip's inputs
    // change between its run-ahead and the solver, and it rolls back.
    let follow = chip_netlist(
        "follow in pieces",
        "follow",
        "V1 pd0 0 PULSE(0 5 0.1m 1u 1u 0.3m 0.7m)\nR1 pb0 out 1k\nC1 out 0 10n\n.tran 0 3m\n",
    );
    check_pieces(&follow, "follow");
}

#[test]
fn prepare_reports_errors_as_simulate_does() {
    let netlist = parse("no analysis\nR1 a 0 1k\nV1 a 0 1\n").unwrap();
    let error = prepare(&netlist, &RunSettings::default()).unwrap_err();
    assert_eq!(
        error.to_string(),
        simf_netlist::simulate(&netlist).unwrap_err().to_string()
    );
    assert!(netlist.transient().is_none());
}

#[test]
fn the_transient_carries_the_netlists_initial_conditions() {
    let netlist = parse("ic\nR1 a 0 1k\nC1 a 0 1u\n.ic V(a)=2\n.tran 0 1m\n.op\n").unwrap();
    let spec = netlist.transient().unwrap();
    assert_eq!(spec.tstop, 1e-3);
    assert_eq!(spec.initial_voltages, vec![("a".to_string(), 2.0)]);
}
