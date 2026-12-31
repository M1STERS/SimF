//! A microcontroller in a circuit, with the toy processor of `common`: its pins and
//! inputs, DC and AC, and the scheduler that runs it ahead of the solver.

mod common;

use std::sync::{Arc, Mutex};

use common::{
    Bench, Load, Op, PINS, Toy, VCC, add_toy, add_toy_sampling, bench, bench_with, circuit_with,
};
use simf_core::elements::VoltageSource;
use simf_core::waveform::{PiecewiseLinear, Pulse, Sine, SourceValue, Waveform};
use simf_core::{
    AcScale, AcSweep, Circuit, Dataset, DcSweep, NetworkInput, NetworkOutput, NodeId, Settling,
    SimError, SimOptions, Simulator, Subsystem, Transient,
};
use simf_mcu::{
    Activity, Change, Delay, Domain, Drive, Electrical, ElectricalAt, Input, McuSystem, Probe,
    Speculation, Ticks, Wiring,
};

/// The toys run at 1 MHz: a tick is 0.5 µs.
const MHZ: f64 = 1e6;
const TICK: f64 = 0.5e-6;

fn values<'a>(ds: &'a Dataset, name: &str) -> &'a [f64] {
    &ds.signal(name).unwrap().values
}

fn times(ds: &Dataset) -> &[f64] {
    &ds.axis.as_ref().unwrap().values
}

fn change(ticks: Ticks, pin: usize, drive: Drive) -> Change {
    Change { ticks, pin, drive }
}

fn snapshot_of(a: &Arc<Mutex<Activity>>) -> Activity {
    a.lock().unwrap().clone()
}

/// A level high across a 1 kΩ load: 20 Ω to 5 V.
const HIGH: f64 = VCC * 1000.0 / 1020.0;

fn pwl(points: &[(f64, f64)]) -> SourceValue {
    SourceValue::waveform(Waveform::PiecewiseLinear(PiecewiseLinear {
        points: points.to_vec(),
    }))
}

#[test]
fn a_pin_changes_at_the_end_of_the_operation_that_sets_it() {
    // High at the end of the first operation (tick 2), low ten cycles later (22), high
    // again 21 cycles after it was (44), and so on.
    let program = vec![
        Op::Set(0, Drive::High),
        Op::Wait(9),
        Op::Set(0, Drive::Low),
        Op::Wait(9),
        Op::Goto(0),
    ];
    let Bench { mut sim, activity } = bench(
        Toy::new(program, MHZ, 1, 0),
        &[Load::Resistor(1e3)],
        &[],
        None,
    );
    let tran = sim.transient(&Transient::new(0.0, 50e-6)).unwrap();
    let made = snapshot_of(&activity).changes;
    let expected: Vec<Change> = [2, 22, 44, 64, 86]
        .iter()
        .enumerate()
        .map(|(k, &t)| change(t, 0, if k % 2 == 0 { Drive::High } else { Drive::Low }))
        .collect();
    assert_eq!(made, expected);
    // Each change is a time point; the point is solved before it, the next after.
    let (time, v) = (times(&tran), values(&tran, "V(p0)"));
    assert_eq!(v[0], 0.0, "an input at the operating point");
    for c in &expected {
        let at = c.ticks as f64 * TICK;
        let k = time
            .iter()
            .position(|&t| (t - at).abs() < 1e-15)
            .unwrap_or_else(|| panic!("no point at {at}"));
        let after = if c.drive == Drive::High { HIGH } else { 0.0 };
        assert!((v[k + 1] - after).abs() < 1e-9, "after {at}: {}", v[k + 1]);
        assert!((v[k] - after).abs() > 1.0, "at {at}: {}", v[k]);
    }
}

#[test]
fn a_low_output_sinks_through_its_resistance() {
    // Pin 0 is pulled up by 1 kΩ outside: at 5 V while an input, then 25 Ω to ground.
    // The toy sleeps once it reads the pin low.
    let program = vec![
        Op::Set(0, Drive::Low),
        Op::Sleep {
            input: 0,
            high: false,
        },
        Op::Sleep {
            input: 0,
            high: true,
        },
    ];
    let Bench { mut sim, .. } = bench(
        Toy::new(program, MHZ, 1, 1),
        &[Load::ToSupply(1e3)],
        &[0],
        None,
    );
    let tran = sim.transient(&Transient::new(0.0, 5e-6)).unwrap();
    let v = values(&tran, "V(p0)");
    assert!((v[0] - VCC).abs() < 1e-6, "{}", v[0]);
    let low = VCC * PINS.rlow / (PINS.rlow + 1e3);
    assert!(
        (v.last().unwrap() - low).abs() < 1e-9,
        "{}",
        v.last().unwrap()
    );
}

#[test]
fn at_a_dc_solution_it_is_held_in_reset() {
    // Pin 0 starts with its pull-up on, into 1 kΩ; the program would drive it low at
    // once. Pin 1 is an input, which a source drives through 1 kΩ.
    let program = vec![
        Op::Set(0, Drive::Low),
        Op::Sleep {
            input: 0,
            high: true,
        },
    ];
    let toy = Toy::new(program, MHZ, 2, 1).with_drive(0, Drive::Input { pull_up: true });
    let source = SourceValue::dc(0.0).with_ac(1.0, 0.0);
    let loads = [
        Load::Resistor(1e3),
        Load::Source {
            value: source,
            ohms: 1e3,
            farads: 0.0,
        },
    ];
    let pulled = VCC * 1e3 / (1e3 + PINS.pull_up);
    let Bench { mut sim, activity } = bench(toy, &loads, &[1], None);

    let op = sim.op().unwrap();
    assert!((values(&op, "V(p0)")[0] - pulled).abs() < 1e-9);
    let sweep = DcSweep {
        source: "VS1".into(),
        start: 0.0,
        stop: 5.0,
        step: 2.5,
    };
    let dc = sim.dc_sweep(&sweep).unwrap();
    assert!(
        values(&dc, "V(p0)")
            .iter()
            .all(|v| (v - pulled).abs() < 1e-9)
    );
    // At AC, the input pin loads the source's 1 kΩ with 1 TΩ only.
    let ac = sim
        .ac(&AcSweep {
            scale: AcScale::Decade,
            points: 1,
            start: 1e3,
            stop: 1e4,
        })
        .unwrap();
    let p1 = ac.signal("V(p1)").unwrap();
    assert!((0..ac.len()).all(|k| (p1.complex(k).norm() - 1.0).abs() < 1e-6));
    assert!(snapshot_of(&activity).changes.is_empty());

    // A transient starts it from there, with and without the operating point.
    for uic in [false, true] {
        let spec = Transient {
            uic,
            ..Transient::new(0.0, 5e-6)
        };
        let tran = sim.transient(&spec).unwrap();
        assert_eq!(snapshot_of(&activity).changes, [change(2, 0, Drive::Low)]);
        let (time, v) = (times(&tran), values(&tran, "V(p0)"));
        let before = time.iter().rposition(|&t| t <= 1e-6 && t > 0.0).unwrap();
        assert!(
            (v[before] - pulled).abs() < 1e-9,
            "uic {uic}: {}",
            v[before]
        );
        assert!(v.last().unwrap().abs() < 1e-9);
    }
}

#[test]
fn an_input_reads_a_crossing_from_the_first_tick_at_or_after_it() {
    // The toy copies input 0 (pin 1's node) to pin 0 every two cycles: copies start at
    // ticks 0, 4, 8... and read the tick before. A source on pin 1 ramps through 3 V
    // (0.6 of the supply) at 11.5 µs, tick 23, exactly: the copy at 24 reads it, and
    // pin 0 goes high at 26. 10 ns later, it counts from tick 24: the copy at 28 reads
    // it, and pin 0 goes high at 30.
    let program = vec![Op::Copy { from: 0, to: 0 }, Op::Goto(0)];
    for (crossing, tick, high_at) in [(11.5e-6, 23, 26), (11.51e-6, 24, 30)] {
        let ramp = pwl(&[(0.0, 0.0), (crossing - 60e-9, 0.0), (crossing + 40e-9, 5.0)]);
        let loads = [
            Load::Resistor(1e3),
            Load::Source {
                value: ramp,
                ohms: 0.0,
                farads: 0.0,
            },
        ];
        let Bench { mut sim, activity } =
            bench(Toy::new(program.clone(), MHZ, 2, 1), &loads, &[1], None);
        sim.transient(&Transient::new(0.0, 20e-6)).unwrap();
        let a = snapshot_of(&activity);
        assert_eq!(
            a.changes,
            [change(2, 0, Drive::Low), change(high_at, 0, Drive::High)],
            "crossing at {crossing}"
        );
        assert_eq!(a.inputs, [(tick, 0, true)], "crossing at {crossing}");
    }
}

#[test]
fn a_pin_reading_back_its_own_output_does_not_roll_back() {
    // Input 0 reads pin 0, which drives 1 kΩ: its node follows the output at once. The
    // copies, three cycles after each change, read it back.
    let program = vec![
        Op::Set(0, Drive::High),
        Op::Wait(3),
        Op::Copy { from: 0, to: 1 },
        Op::Set(0, Drive::Low),
        Op::Wait(3),
        Op::Copy { from: 0, to: 1 },
        Op::Sleep {
            input: 0,
            high: true,
        },
    ];
    let loads = [Load::Resistor(1e3), Load::Resistor(1e3)];
    let Bench { mut sim, activity } = bench(Toy::new(program, MHZ, 2, 1), &loads, &[0], None);
    sim.transient(&Transient::new(0.0, 20e-6)).unwrap();
    let a = snapshot_of(&activity);
    assert_eq!(
        a.changes,
        [
            change(2, 0, Drive::High),
            change(10, 1, Drive::High),
            change(12, 0, Drive::Low),
            change(20, 1, Drive::Low),
        ]
    );
    // Each read back counts from the tick after the change.
    assert_eq!(a.inputs, [(3, 0, true), (13, 0, false)]);
    assert_eq!((a.rollbacks_to_base, a.rollbacks_to_snapshot), (0, 0));
    assert_eq!(a.inputs_ahead, 2);
}

/// A program that polls its input, waits, sleeps until it changes, and follows it.
fn busy_and_asleep() -> Vec<Op> {
    vec![
        Op::Copy { from: 0, to: 0 },
        Op::Wait(5),
        Op::Copy { from: 0, to: 0 },
        Op::Wait(200),
        Op::Copy { from: 0, to: 0 },
        Op::Sleep {
            input: 0,
            high: true,
        },
        Op::Set(1, Drive::High),
        Op::Sleep {
            input: 0,
            high: false,
        },
        Op::Set(1, Drive::Low),
        Op::Goto(0),
    ]
}

/// [`busy_and_asleep`] with input 0 on pin 2, which a pulse train drives through an RC
/// of 20 µs: its crossings are inside long steps.
fn run_busy(speculation: Speculation) -> Activity {
    let pulses = SourceValue::waveform(Waveform::Pulse(Pulse {
        v1: 0.0,
        v2: 5.0,
        delay: 50e-6,
        rise: 1e-6,
        fall: 1e-6,
        width: 150e-6,
        period: 400e-6,
        cycles: None,
    }));
    let loads = [
        Load::Resistor(1e3),
        Load::Resistor(1e3),
        Load::Source {
            value: pulses,
            ohms: 10e3,
            farads: 2e-9,
        },
    ];
    let toy = Toy::new(busy_and_asleep(), MHZ, 3, 1);
    let Bench { mut sim, activity } = bench(toy, &loads, &[2], Some(speculation));
    sim.transient(&Transient::new(0.0, 2e-3)).unwrap();
    snapshot_of(&activity)
}

#[test]
fn running_ahead_gives_what_running_in_step_gives() {
    let in_step = run_busy(Speculation::Off);
    // Snapshots every 8 cycles and at most 32 cycles ahead: shorter than the solver's
    // steps, so every way back is taken.
    let short = run_busy(Speculation::Ahead {
        snapshot: 16,
        horizon: 64,
    });
    let default = run_busy(Speculation::default_for(2));
    assert!(in_step.changes.len() > 10, "{:?}", in_step.changes);
    assert_eq!(short.changes, in_step.changes);
    assert_eq!(short.inputs, in_step.inputs);
    assert_eq!(default.changes, in_step.changes);
    assert_eq!(default.inputs, in_step.inputs);
    // Every path of the scheduler (a rollback to the oldest snapshot is taken in
    // `an_input_the_processor_has_run_past_sends_it_back_to_a_snapshot`: here a later
    // one, where a look-ahead started, can always take the input).
    assert_eq!(
        (in_step.rollbacks_to_base, in_step.rollbacks_to_snapshot),
        (0, 0)
    );
    assert!(short.rollbacks_to_snapshot > 0, "{short:?}");
    assert!(short.inputs_ahead > 0, "{short:?}");
    assert!(short.horizon_stops > 0, "{short:?}");
    assert!(short.snapshots > 0, "{short:?}");
    // The snapshots the solver has passed are dropped: of the 117 taken, a few at once.
    assert!(short.most_held <= 8, "{short:?}");
    assert!(
        default.rollbacks_to_base + default.rollbacks_to_snapshot > 0,
        "{default:?}"
    );
    assert_eq!(default.horizon_stops, 0, "{default:?}");
    // A rollback goes back to a snapshot taken where a look-ahead started: it replays
    // about a step of the solver (at most 40 µs, 80 ticks, here) or one long operation
    // (the 200-cycle wait), not everything since the last of the 2¹⁶-cycle snapshots.
    for a in [&short, &default] {
        let rollbacks = a.rollbacks_to_base + a.rollbacks_to_snapshot;
        assert!(a.replayed <= 500 * rollbacks as u64, "{a:?}");
    }
    for a in [&in_step, &short, &default] {
        assert_eq!(a.late_changes, 0, "{a:?}");
    }
}

/// A toy that waits `cycles`, then fails unless input 0 reads high: input 0 is on pin
/// 1, which an RC of 10 ms charges towards 5 V from time 0, so it reads high from
/// 9.163 ms (3 V).
fn fail_if_low_after(cycles: u64, waveforms: bool) -> Result<Activity, SimError> {
    let program = vec![
        Op::Wait(cycles),
        Op::FailIf {
            input: 0,
            high: false,
        },
        Op::Set(0, Drive::High),
        Op::Sleep {
            input: 0,
            high: false,
        },
    ];
    let loads = [
        Load::Resistor(1e3),
        Load::Source {
            value: pwl(&[(0.0, 0.0), (1e-9, 5.0)]),
            ohms: 1e6,
            farads: 10e-9,
        },
    ];
    let options = SimOptions {
        waveforms,
        ..SimOptions::default()
    };
    let toy = Toy::new(program, MHZ, 2, 1);
    let Bench { mut sim, activity } = bench_with(toy, &loads, &[1], None, options);
    sim.transient(&Transient::new(0.0, 20e-3))?;
    let a = activity.lock().unwrap().clone();
    Ok(a)
}

#[test]
fn an_error_found_ahead_counts_only_once_the_solver_reaches_it() {
    // At 9.164 ms the input reads high. The solver's steps there are much longer than
    // the 1 µs since the crossing: running ahead through the step that holds the
    // crossing, the toy found the error (which is not a breakpoint); the crossing,
    // located in that step, then undid it.
    // (Played from waveforms, the run knows the crossing first: nothing is undone.)
    for waveforms in [false, true] {
        let a = fail_if_low_after(9164, waveforms).unwrap();
        assert_eq!(a.undone_errors > 0, !waveforms, "{a:?}");
        assert_eq!(a.changes, [change(2 * 9166, 0, Drive::High)]);
        // At 9 ms it reads low: the error stands, at its time.
        let error = fail_if_low_after(9000, waveforms).unwrap_err();
        let message = error.to_string();
        let at = "U1: the toy failed at tick 18000, at t = 9e-3 s";
        assert!(message.contains(at), "{message}");
    }
}

#[test]
fn two_processors_run_side_by_side_on_their_own_clocks() {
    // A, at 1 MHz, drives `link` high at 1 µs, low at 12 µs, high at 24 µs. B, at
    // 3 MHz (ticks of 1/6 µs), copies `link` to `out` every two of its cycles (copies at
    // its ticks 0, 4, 8...). A's change at 1 µs is read from B's tick 7 (1.167 µs):
    // the crossing is located within a quarter of B's clock, 83 ns. B's copy at 8 reads
    // it, and `out` goes high at its tick 10. Low: A at tick 24 (12 µs), B's tick 72;
    // read from 73, copied at 76, out at 78. High: A at 48 (24 µs) = B's 144: out at 150.
    let mut c = Circuit::new();
    let vcc = c.node("vcc");
    c.add_device(VoltageSource::new("VCC", vcc, NodeId::GROUND, VCC).unwrap())
        .unwrap();
    let out = c.node("out");
    c.add_device(simf_core::elements::Resistor::new("RL", out, NodeId::GROUND, 1e3).unwrap())
        .unwrap();
    let a = vec![
        Op::Set(0, Drive::High),
        Op::Wait(10),
        Op::Set(0, Drive::Low),
        Op::Wait(10),
        Op::Goto(0),
    ];
    let b = vec![Op::Copy { from: 0, to: 1 }, Op::Goto(0)];
    let a_activity = add_toy(&mut c, "A", Toy::new(a, 1e6, 1, 0), &["link"], vec![], None);
    let b_activity = add_toy(
        &mut c,
        "B",
        Toy::new(b, 3e6, 2, 1),
        &["link", "out"],
        vec![Some(Input::Pin(0))],
        None,
    );
    let mut sim = Simulator::new(c).unwrap();
    sim.transient(&Transient::new(0.0, 26e-6)).unwrap();
    let ticks: Vec<Ticks> = snapshot_of(&a_activity)
        .changes
        .iter()
        .map(|c| c.ticks)
        .collect();
    assert_eq!(ticks, [2, 24, 48]);
    assert_eq!(
        snapshot_of(&b_activity).changes,
        [
            change(2, 1, Drive::Low),
            change(10, 1, Drive::High),
            change(78, 1, Drive::Low),
            change(150, 1, Drive::High),
        ]
    );
}

/// A circuit with the supply `vcc` and a toy whose pins follow it: outputs of 100 Ω
/// over the supply's volts (20 Ω at 5 V), a pull-up of 200 kΩ over them (40 kΩ at 5 V),
/// thresholds at 0.3 + 0.06 V⁻¹·vcc of it (0.6 at 5 V) and 0.2 below. Pin 0 drives 1 kΩ; input 0 reads pin 1, which
/// `input` drives; input 1 reads `vcc` itself against 2 V rising, 1.5 V falling.
fn supplied(vcc: SourceValue, input: f64, toy: Toy) -> (Simulator, Arc<Mutex<Activity>>) {
    let mut c = Circuit::new();
    let supply = c.node("vcc");
    c.add_device(VoltageSource::with_value("VCC", supply, NodeId::GROUND, vcc).unwrap())
        .unwrap();
    let (p0, p1) = (c.node("p0"), c.node("p1"));
    c.add_device(simf_core::elements::Resistor::new("RL", p0, NodeId::GROUND, 1e3).unwrap())
        .unwrap();
    c.add_device(VoltageSource::new("VIN", p1, NodeId::GROUND, input).unwrap())
        .unwrap();
    let wiring = Wiring {
        name: "U1".into(),
        ground: NodeId::GROUND,
        domains: vec![Domain {
            device: "U1 pins".into(),
            supply,
            electrical: Arc::new(|v: f64| Electrical {
                rhigh: 100.0 / v.max(0.1),
                rlow: 100.0 / v.max(0.1),
                pull_up: 200e3 / v.max(0.1),
                pull_down: 250e3 / v.max(0.1),
                strengths: [
                    (800.0, 800.0),
                    (400.0, 400.0),
                    (200.0, 200.0),
                    (100.0, 100.0),
                ]
                .map(|(h, l)| (h / v.max(0.1), l / v.max(0.1))),
                strong_pull_ups: [2e3 / v.max(0.1), 1e3 / v.max(0.1)],
                rising: 0.3 + 0.06 * v.min(5.0),
                falling: 0.1 + 0.06 * v.min(5.0),
            }),
            range: None,
        }],
        pins: vec![(p0, 0), (p1, 0)],
        inputs: vec![
            Some(Input::Pin(1)),
            Some(Input::Level {
                node: supply,
                rising: 2.0,
                falling: 1.5,
            }),
        ],
        analog: vec![],
    };
    let system = McuSystem::new(toy, wiring).unwrap().recording();
    for device in system.devices().unwrap() {
        c.add_device(device).unwrap();
    }
    let activity = system.activity();
    c.add_subsystem(Box::new(system));
    (Simulator::new(c).unwrap(), activity)
}

#[test]
fn the_pins_resistances_and_thresholds_follow_the_supply() {
    // 2 V on pin 1: above 0.48 of 3 V, below 0.6 of 5 V (but above 0.3 of it, the
    // thresholds at 0 V). The toy copies it to pin 0, whose high level is 3 V through
    // 100/3 Ω into 1 kΩ.
    let program = vec![
        Op::Copy { from: 0, to: 0 },
        Op::Sleep {
            input: 0,
            high: false,
        },
        Op::Sleep {
            input: 0,
            high: true,
        },
    ];
    for (vcc, expected) in [(3.0, Drive::High), (5.0, Drive::Low)] {
        let toy = Toy::new(program.clone(), MHZ, 2, 2);
        let (mut sim, activity) = supplied(SourceValue::dc(vcc), 2.0, toy);
        let tran = sim.transient(&Transient::new(0.0, 5e-6)).unwrap();
        let a = snapshot_of(&activity);
        assert_eq!(a.changes, [change(2, 0, expected)]);
        // A constant input, read with its thresholds: no crossing.
        assert!(a.inputs.is_empty(), "{vcc} V: {:?}", a.inputs);
        let level = if expected == Drive::High {
            3.0 * 1e3 / (1e3 + 100.0 / 3.0)
        } else {
            0.0
        };
        let v = values(&tran, "V(p0)");
        assert!((v.last().unwrap() - level).abs() < 1e-9, "{vcc} V: {v:?}");
    }
}

#[test]
fn a_supply_that_moves_during_a_run_is_followed() {
    // 5 V falls to 3 V over 100-200 µs. 2.2 V on pin 1 reads low at first (below 0.6 of
    // 5 V) and high in the end (above 0.48 of 3 V). At 300 µs the toy copies it to pin 0,
    // whose high level is then 3 V through 100/3 Ω into 1 kΩ, not through 5 V's 20 Ω.
    let vcc = pwl(&[(0.0, 5.0), (100e-6, 5.0), (200e-6, 3.0)]);
    let program = vec![
        Op::Copy { from: 0, to: 0 },
        Op::Wait(299),
        Op::Copy { from: 0, to: 0 },
        Op::Sleep {
            input: 1,
            high: false,
        },
    ];
    let (mut sim, activity) = supplied(vcc, 2.2, Toy::new(program, MHZ, 2, 2));
    let tran = sim.transient(&Transient::new(0.0, 400e-6)).unwrap();
    assert_eq!(
        snapshot_of(&activity).changes,
        [change(2, 0, Drive::Low), change(602, 0, Drive::High)]
    );
    let level = 3.0 * 1e3 / (1e3 + 100.0 / 3.0);
    let v = *values(&tran, "V(p0)").last().unwrap();
    assert!((v - level).abs() < 1e-9, "{v}, not {level}");
}

#[test]
fn an_input_may_read_a_supply_against_fixed_thresholds() {
    // The supply rises to 5 V over 100 µs and falls back over 200–300 µs: input 1
    // reads high from 2 V, at 40 µs (tick 80), and low from 1.5 V, at 270 µs (tick
    // 540). Asleep, the toy wakes at the first even tick that reads it (82, 542), takes
    // a cycle, and sets pin 0 by the end of the next (86, 546).
    let vcc = pwl(&[(0.0, 0.0), (100e-6, 5.0), (200e-6, 5.0), (300e-6, 0.0)]);
    let program = vec![
        Op::Sleep {
            input: 1,
            high: true,
        },
        Op::Set(0, Drive::High),
        Op::Sleep {
            input: 1,
            high: false,
        },
        Op::Set(0, Drive::Low),
        Op::Sleep {
            input: 1,
            high: true,
        },
    ];
    let (mut sim, activity) = supplied(vcc, 0.0, Toy::new(program, MHZ, 2, 2));
    sim.transient(&Transient::new(0.0, 400e-6)).unwrap();
    let a = snapshot_of(&activity);
    assert_eq!(
        a.changes,
        [change(86, 0, Drive::High), change(546, 0, Drive::Low)]
    );
    let monitor: Vec<(Ticks, bool)> = a
        .inputs
        .iter()
        .filter(|i| i.1 == 1)
        .map(|i| (i.0, i.2))
        .collect();
    assert_eq!(monitor, [(80, true), (540, false)]);
}

#[test]
fn its_crossings_are_located_to_a_quarter_of_its_clock() {
    let wiring = Wiring {
        name: "U1".into(),
        ground: NodeId::GROUND,
        domains: vec![Domain {
            device: "U1 pins".into(),
            supply: NodeId::GROUND,
            electrical: Arc::new(|_| PINS),
            range: None,
        }],
        pins: vec![(NodeId::GROUND, 0)],
        inputs: vec![],
        analog: vec![],
    };
    let system = McuSystem::new(Toy::new(vec![Op::Wait(1)], 4e6, 1, 0), wiring).unwrap();
    // 4 MHz: a period of 250 ns.
    assert_eq!(system.time_resolution(), Some(62.5e-9));
}

#[test]
fn a_wiring_that_does_not_match_the_processor_is_an_error() {
    let wiring = |pins: usize, inputs: usize| Wiring {
        name: "U1".into(),
        ground: NodeId::GROUND,
        domains: vec![Domain {
            device: "U1 pins".into(),
            supply: NodeId::GROUND,
            electrical: Arc::new(|_| PINS),
            range: None,
        }],
        pins: vec![(NodeId::GROUND, 0); pins],
        inputs: vec![None; inputs],
        analog: vec![],
    };
    let toy = || Toy::new(vec![Op::Wait(1)], MHZ, 2, 1);
    let message = |w| McuSystem::new(toy(), w).unwrap_err().to_string();
    assert!(message(wiring(3, 1)).contains("it has 2 pins, but 3 are wired"));
    assert!(message(wiring(2, 0)).contains("it has 1 inputs, but 0 are wired"));
    let mut w = wiring(2, 1);
    w.inputs[0] = Some(Input::Pin(5));
    assert!(message(w).contains("input 0 reads pin 5, which it does not have"));
}

#[test]
fn at_a_dc_solution_the_pins_follow_the_supply_too() {
    // Pin 0's pull-up is 200 kΩ / 3 V into 1 kΩ: the circuit is solved again once the
    // supply is sampled, at 3 V instead of 0.
    let toy = Toy::new(vec![Op::Wait(1)], MHZ, 2, 2).with_drive(0, Drive::Input { pull_up: true });
    let (mut sim, _) = supplied(SourceValue::dc(3.0), 0.0, toy);
    let op = sim.op().unwrap();
    let expected = 3.0 * 1e3 / (1e3 + 200e3 / 3.0);
    assert!(
        (values(&op, "V(p0)")[0] - expected).abs() < 1e-9,
        "{:?}",
        values(&op, "V(p0)")
    );
}

/// A toy copying input 0 to pin 0 every two cycles, alone, driven by hand through the
/// subsystem's methods.
fn by_hand(speculation: Speculation) -> McuSystem<Toy> {
    let toy = Toy::new(vec![Op::Copy { from: 0, to: 0 }, Op::Goto(0)], MHZ, 1, 1);
    let wiring = Wiring {
        name: "U1".into(),
        ground: NodeId::GROUND,
        domains: vec![Domain {
            device: "U1 pins".into(),
            supply: NodeId::GROUND,
            electrical: Arc::new(|_| PINS),
            range: None,
        }],
        pins: vec![(NodeId::GROUND, 0)],
        inputs: vec![Some(Input::Pin(0))],
        analog: vec![],
    };
    let mut system = McuSystem::new(toy, wiring)
        .unwrap()
        .with_speculation(speculation)
        .recording();
    system.reset();
    system.settle(&[false], Settling::FromScratch).unwrap();
    system
}

/// Where the solver must put its next time point: the next change, or where the system
/// wants to look.
fn next_point(system: &mut McuSystem<Toy>) -> Option<f64> {
    match (system.next_event(), system.next_look()) {
        (Some(event), Some(look)) => Some(event.min(look)),
        (event, look) => event.or(look),
    }
}

/// Drives `system` as a transient's solver does, by hand: it looks ahead to `until`
/// ticks, stops at its next change or look if it has one by then, and accepts a point at `until`.
fn step_to(system: &mut McuSystem<Toy>, until: u64) {
    let time = until as f64 * TICK;
    system.look_ahead(time).unwrap();
    while let Some(at) = next_point(system).filter(|&at| at <= time) {
        system.advance(at).unwrap();
        system.look_ahead(time).unwrap();
    }
    system.advance(time).unwrap();
}

#[test]
fn an_input_before_the_solvers_time_is_read_late_from_there() {
    // The solver is at tick 20. A crossing at tick 10, which a solver would have
    // located before then, is read from tick 20 on: the copy at 24 reads it, and the pin
    // goes high at 26, with and without speculation.
    for speculation in [Speculation::Off, Speculation::default_for(2)] {
        let mut system = by_hand(speculation);
        step_to(&mut system, 20);
        system.input_changed(0, true, 10.0 * TICK);
        step_to(&mut system, 30);
        let a = snapshot_of(&system.activity());
        assert_eq!(a.late_inputs, 1, "{speculation:?}");
        assert_eq!(a.inputs, [(20, 0, true)], "{speculation:?}");
        assert_eq!(
            a.changes,
            [change(2, 0, Drive::Low), change(26, 0, Drive::High)],
            "{speculation:?}"
        );
        assert_eq!(a.late_changes, 0, "{speculation:?}");
    }
}

#[test]
fn an_input_the_processor_has_run_past_sends_it_back_to_a_snapshot() {
    // Running ahead to tick 40 while the solver is at 30, it has read up to 38. A
    // crossing at 31: it goes back to its snapshot at 0 and runs again, finding the
    // change it made at 2 again, which it does not make twice; the copy at 32 reads the
    // input, and the pin goes high at 34, a breakpoint of the solver.
    let mut system = by_hand(Speculation::default_for(2));
    step_to(&mut system, 2);
    system.look_ahead(40.0 * TICK).unwrap();
    system.advance(30.0 * TICK).unwrap();
    system.input_changed(0, true, 30.5 * TICK);
    system.look_ahead(50.0 * TICK).unwrap();
    assert_eq!(system.next_event(), Some(34.0 * TICK));
    step_to(&mut system, 40);
    let a = snapshot_of(&system.activity());
    assert_eq!(
        (a.rollbacks_to_base, a.late_inputs, a.late_changes),
        (1, 0, 0)
    );
    assert_eq!(a.inputs, [(31, 0, true)]);
    assert_eq!(
        a.changes,
        [change(2, 0, Drive::Low), change(34, 0, Drive::High)]
    );
}

/// What the simulation got from `system`: its events, warnings and network outputs.
type Outputs = (Vec<(f64, String)>, Vec<String>, Vec<(f64, NetworkOutput)>);

/// Drives `system` for 2000 ticks as a solver does after an edge, a tick at a time: each step is
/// tried 5 ticks longer first, and the input changes every `period` ticks, where that step
/// crosses. Its analog input is at `square`'s volts.
fn short_steps(system: &mut McuSystem<Toy>, period: u64) -> Outputs {
    let mut out = Outputs::default();
    let (mut level, mut now) = (false, 0.0);
    // (Its next point after `now`: a change, or a look, which may be past already.)
    let next = |system: &mut McuSystem<Toy>, now: f64| {
        let points = [system.next_event(), system.next_look()];
        let later = points.into_iter().flatten().filter(|&at| at > now);
        later.min_by(f64::total_cmp)
    };
    for tick in 1..=2000 {
        let to = tick as f64 * TICK;
        system.look_ahead(to + 5.0 * TICK).unwrap();
        while let Some(at) = next(system, now).filter(|&at| at < to) {
            now = at;
            system.sample(&[0.0, square(at)]);
            system.advance(at).unwrap();
            system.look_ahead(to).unwrap();
        }
        system.sample(&[0.0, square(to)]);
        if tick % period == 0 {
            level = !level;
            system.input_changed(0, level, to);
        }
        system.advance(to).unwrap();
        system.take_events(&mut out.0);
        system.take_warnings(&mut out.1);
        system.take_network(&mut out.2);
        now = to;
    }
    out
}

/// After [`short_steps`]: there were rollbacks, and the snapshots shared copies, one every 8
/// ticks at most, but for those taken again after a rollback to before them.
fn few_copies(a: &Activity) {
    let rollbacks = a.rollbacks_to_base + a.rollbacks_to_snapshot;
    assert!(rollbacks > 30, "{a:?}");
    assert!(a.copies <= 2000 / 8 + rollbacks, "{a:?}");
    // What the solver has passed is dropped.
    assert!(
        a.most_copies <= 4 && a.most_calls <= 60,
        "{} {}",
        a.most_copies,
        a.most_calls
    );
    assert!(
        3 * a.copies < 2 * a.snapshots,
        "{} {} {rollbacks}",
        a.copies,
        a.snapshots
    );
}

#[test]
fn short_steps_share_a_snapshot_and_a_rollback_repeats_nothing() {
    // Copies are 4 µs, 8 ticks, apart and not one a step, so an input a tick back sends the
    // toy back past what it did since the last one: a change, an event, a warning, a word to
    // the network, a sample. All are given once, as in lockstep.
    let program = || {
        let mut program = vec![
            Op::Copy { from: 0, to: 0 },
            Op::Report { input: 0, back: 0 },
            Op::Say { input: 0 },
            Op::Sample { analog: 0, hold: 2 },
            Op::Take,
        ];
        for id in 0..8 {
            program.push(Op::WarnIf {
                input: 0,
                high: id % 2 == 0,
                id,
            });
        }
        program.push(Op::Say { input: 0 });
        program.push(Op::Goto(0));
        program
    };
    let mut ahead = sampling_by_hand(program(), Speculation::default_for(2));
    let mut in_step = sampling_by_hand(program(), Speculation::Off);
    let (given, expected) = (short_steps(&mut ahead, 6), short_steps(&mut in_step, 6));
    assert_eq!(given, expected);
    assert!(expected.0.len() > 20 && expected.1.len() == 8 && expected.2.len() > 10);
    let (a, expected) = (
        snapshot_of(&ahead.activity()),
        snapshot_of(&in_step.activity()),
    );
    assert!(expected.changes.len() > 10, "{expected:?}");
    assert_eq!(expected.most_calls, 0, "in lockstep nothing is repeated");
    assert_eq!(a.changes, expected.changes);
    assert_eq!((a.late_changes, a.late_inputs), (0, 0));
    few_copies(&a);
}

#[test]
fn a_rollback_runs_again_exactly_as_before() {
    // What this toy does depends on where its runs are cut, as with two cores that share a
    // memory. It must still find again what it did up to the solver's time, or the circuit and
    // the toy no longer agree on its pin: a change is lost, or made twice.
    let program = vec![
        Op::Set(0, Drive::High),
        Op::Uneven,
        Op::Uneven,
        Op::Set(0, Drive::Low),
        Op::Report { input: 0, back: 0 },
        Op::Uneven,
        Op::Goto(0),
    ];
    let mut system = sampling_by_hand(program, Speculation::default_for(2));
    let (events, ..) = short_steps(&mut system, 7);
    let a = snapshot_of(&system.activity());
    few_copies(&a);
    for (k, change) in a.changes.iter().enumerate() {
        let wanted = if k % 2 == 0 { Drive::High } else { Drive::Low };
        assert_eq!(change.drive, wanted, "change {k} of {:?}", a.changes);
    }
    // Each fall is reported right away.
    let falls = a.changes.iter().filter(|c| c.drive == Drive::Low);
    let falls: Vec<f64> = falls.map(|c| c.ticks as f64 * TICK).collect();
    let reported: Vec<f64> = events.iter().map(|e| e.0).collect();
    assert!(falls.len() > 10);
    assert_eq!(reported, falls[..reported.len()]);
    assert!(falls.len() - reported.len() <= 1);
}

#[test]
#[should_panic(expected = "at least a tick apart")]
fn snapshots_are_at_least_a_tick_apart() {
    by_hand(Speculation::Ahead {
        snapshot: 0,
        horizon: 64,
    });
}

#[test]
fn sampling_the_supply_sets_the_watches_thresholds() {
    // The thresholds of `supplied`'s pins at 5 V: 0.6 and 0.4 of the supply. The monitor
    // of the supply keeps its own, in volts.
    let wiring = Wiring {
        name: "U1".into(),
        ground: NodeId::GROUND,
        domains: vec![Domain {
            device: "U1 pins".into(),
            supply: NodeId::GROUND,
            electrical: Arc::new(|v: f64| Electrical {
                rising: 0.3 + 0.06 * v,
                falling: 0.1 + 0.06 * v,
                ..PINS
            }),
            range: None,
        }],
        pins: vec![(NodeId::GROUND, 0); 2],
        inputs: vec![
            Some(Input::Pin(1)),
            Some(Input::Level {
                node: NodeId::GROUND,
                rising: 2.0,
                falling: 1.5,
            }),
        ],
        analog: vec![],
    };
    let mut system = McuSystem::new(Toy::new(vec![Op::Wait(1)], MHZ, 2, 2), wiring).unwrap();
    assert_eq!(system.supplies().len(), 1);
    system.sample(&[5.0]);
    let w = system.watches();
    assert!(
        (w[0].rising - 0.6).abs() < 1e-12 && (w[0].falling - 0.4).abs() < 1e-12,
        "{w:?}"
    );
    assert_eq!((w[1].rising, w[1].falling, w[1].supply), (2.0, 1.5, None));
}

#[test]
fn the_horizon_is_a_time_point() {
    // At most 32 cycles ahead of the solver, whose steps would be longer (up to 100 µs):
    // each stop is a time point, so the change at 1001 µs is found before the solver
    // passes it, and made on its time.
    let program = vec![
        Op::Wait(1000),
        Op::Set(0, Drive::High),
        // It waits to read its own output back high, then sleeps from then on.
        Op::Sleep {
            input: 0,
            high: true,
        },
        Op::Sleep {
            input: 0,
            high: false,
        },
    ];
    let Bench { mut sim, activity } = bench(
        Toy::new(program, MHZ, 1, 1),
        &[Load::Resistor(1e3)],
        &[0],
        Some(Speculation::Ahead {
            snapshot: 16,
            horizon: 64,
        }),
    );
    let tran = sim.transient(&Transient::new(0.0, 5e-3)).unwrap();
    let a = snapshot_of(&activity);
    assert_eq!(a.changes, [change(2002, 0, Drive::High)]);
    assert_eq!(a.late_changes, 0, "{a:?}");
    assert!(a.horizon_stops > 10, "{a:?}");
    assert!(
        times(&tran)
            .iter()
            .any(|&t| (t - 2002.0 * TICK).abs() < 1e-15)
    );
}

#[test]
fn a_rollback_drops_the_changes_found_ahead() {
    // Ahead, the copy at tick 40 reads the input low: pin 0 low at 42, the next
    // breakpoint. The input rises at tick 31, before it: the toy goes back, and the copy
    // reads it high instead.
    let program = vec![
        Op::Wait(20),
        Op::Copy { from: 0, to: 0 },
        Op::Sleep {
            input: 0,
            high: false,
        },
    ];
    let toy = Toy::new(program, MHZ, 1, 1);
    let wiring = Wiring {
        name: "U1".into(),
        ground: NodeId::GROUND,
        domains: vec![Domain {
            device: "U1 pins".into(),
            supply: NodeId::GROUND,
            electrical: Arc::new(|_| PINS),
            range: None,
        }],
        pins: vec![(NodeId::GROUND, 0)],
        inputs: vec![Some(Input::Pin(0))],
        analog: vec![],
    };
    let mut system = McuSystem::new(toy, wiring).unwrap().recording();
    system.reset();
    system.settle(&[false], Settling::FromScratch).unwrap();
    system.look_ahead(50.0 * TICK).unwrap();
    assert_eq!(system.next_event(), Some(42.0 * TICK));
    system.advance(35.0 * TICK).unwrap();
    system.input_changed(0, true, 30.5 * TICK);
    step_to(&mut system, 50);
    let a = snapshot_of(&system.activity());
    assert_eq!(a.changes, [change(42, 0, Drive::High)]);
    assert_eq!(a.rollbacks_to_base, 1);
}

#[test]
fn without_speculation_it_steps_at_every_instruction_from_the_start() {
    // At 16 MHz the transient's first step spans several ticks: the instruction at tick
    // 0 runs before it, so that its change at tick 2 is a breakpoint, as when running
    // ahead.
    let program = vec![
        Op::Set(0, Drive::High),
        Op::Wait(5),
        Op::Set(0, Drive::Low),
        // It waits to read its own output back low, then sleeps from then on.
        Op::Sleep {
            input: 0,
            high: false,
        },
        Op::Sleep {
            input: 0,
            high: true,
        },
    ];
    let tick = 0.5 / 16e6;
    for speculation in [Speculation::Off, Speculation::default_for(2)] {
        let Bench { mut sim, activity } = bench(
            Toy::new(program.clone(), 16e6, 1, 1),
            &[Load::Resistor(1e3)],
            &[0],
            Some(speculation),
        );
        let tran = sim.transient(&Transient::new(0.0, 2e-3)).unwrap();
        let a = snapshot_of(&activity);
        assert_eq!(
            a.changes,
            [change(2, 0, Drive::High), change(14, 0, Drive::Low)],
            "{speculation:?}"
        );
        assert_eq!(a.late_changes, 0, "{speculation:?}: {a:?}");
        for at in [2.0 * tick, 14.0 * tick] {
            assert!(
                times(&tran).iter().any(|&t| (t - at).abs() < 1e-18),
                "{speculation:?}: no point at {at}"
            );
        }
    }
}

#[test]
fn a_change_the_solver_passed_by_less_than_a_tick_is_late() {
    // The change at tick 2 is a breakpoint; a solver that accepts a point half a tick
    // after it has passed it.
    let program = vec![Op::Set(0, Drive::High), Op::Wait(100)];
    let wiring = Wiring {
        name: "U1".into(),
        ground: NodeId::GROUND,
        domains: vec![Domain {
            device: "U1 pins".into(),
            supply: NodeId::GROUND,
            electrical: Arc::new(|_| PINS),
            range: None,
        }],
        pins: vec![(NodeId::GROUND, 0)],
        inputs: vec![None],
        analog: vec![],
    };
    let mut system = McuSystem::new(Toy::new(program, MHZ, 1, 1), wiring)
        .unwrap()
        .recording();
    system.reset();
    system.settle(&[], Settling::FromScratch).unwrap();
    system.look_ahead(10.0 * TICK).unwrap();
    assert_eq!(system.next_event(), Some(2.0 * TICK));
    system.advance(2.5 * TICK).unwrap();
    assert_eq!(snapshot_of(&system.activity()).late_changes, 1);
}

#[test]
fn a_stop_at_the_horizon_counts_once() {
    // At most 4 cycles ahead: running ahead stops at tick 8 (inside the long wait). A
    // point the solver accepts within the same tick does not move the horizon: the next
    // look-ahead stops at the same place, which is the same stop.
    let program = vec![Op::Wait(1000)];
    let wiring = Wiring {
        name: "U1".into(),
        ground: NodeId::GROUND,
        domains: vec![Domain {
            device: "U1 pins".into(),
            supply: NodeId::GROUND,
            electrical: Arc::new(|_| PINS),
            range: None,
        }],
        pins: vec![(NodeId::GROUND, 0)],
        inputs: vec![None],
        analog: vec![],
    };
    let mut system = McuSystem::new(Toy::new(program, MHZ, 1, 1), wiring)
        .unwrap()
        .with_speculation(Speculation::Ahead {
            snapshot: 16,
            horizon: 8,
        });
    system.reset();
    system.settle(&[], Settling::FromScratch).unwrap();
    system.look_ahead(100.0 * TICK).unwrap();
    assert_eq!(system.next_look(), Some(2000.0 * TICK));
    assert_eq!(system.next_event(), None);
    system.advance(0.4 * TICK).unwrap();
    system.look_ahead(100.0 * TICK).unwrap();
    assert_eq!(system.next_look(), Some(2000.0 * TICK));
    assert_eq!(system.next_event(), None);
    assert_eq!(snapshot_of(&system.activity()).horizon_stops, 1);
}

#[test]
fn inputs_and_pins_are_wired_by_index_across_domains() {
    // Input 0 reads nothing; input 1 reads pin 1, in domain 1, supplied by 3.3 V: the
    // source's 2.5 V there is above 0.6 of 3.3 V, but below 0.6 of the 5 V of domain 0,
    // where pins 0 and 2 are, outputs 0 and 1 of its driver. The source falls to 0 V at
    // 5 µs and rises back at 10 µs.
    let mut c = Circuit::new();
    let (vcc, vdd) = (c.node("vcc"), c.node("vdd"));
    c.add_device(VoltageSource::new("VCC", vcc, NodeId::GROUND, 5.0).unwrap())
        .unwrap();
    c.add_device(VoltageSource::new("VDD", vdd, NodeId::GROUND, 3.3).unwrap())
        .unwrap();
    let (p0, p1, p2) = (c.node("p0"), c.node("p1"), c.node("p2"));
    for (name, node) in [("R0", p0), ("R2", p2)] {
        c.add_device(simf_core::elements::Resistor::new(name, node, NodeId::GROUND, 1e3).unwrap())
            .unwrap();
    }
    let source = pwl(&[
        (0.0, 2.5),
        (5e-6, 2.5),
        (5.01e-6, 0.0),
        (10e-6, 0.0),
        (10.01e-6, 2.5),
    ]);
    c.add_device(VoltageSource::with_value("VS", p1, NodeId::GROUND, source).unwrap())
        .unwrap();
    let domain = |device: &str, supply| Domain {
        device: device.into(),
        supply,
        electrical: Arc::new(|_| PINS),
        range: None,
    };
    let wiring = Wiring {
        name: "U1".into(),
        ground: NodeId::GROUND,
        domains: vec![domain("U1 vcc", vcc), domain("U1 vdd", vdd)],
        pins: vec![(p0, 0), (p1, 1), (p2, 0)],
        inputs: vec![None, Some(Input::Pin(1))],
        analog: vec![],
    };
    let program = vec![
        Op::Copy { from: 1, to: 0 },
        Op::Sleep {
            input: 1,
            high: false,
        },
        Op::Set(2, Drive::High),
        Op::Sleep {
            input: 1,
            high: true,
        },
        Op::Set(2, Drive::Low),
        Op::Sleep {
            input: 0,
            high: true,
        },
    ];
    let system = McuSystem::new(Toy::new(program, MHZ, 3, 2), wiring)
        .unwrap()
        .recording();
    for device in system.devices().unwrap() {
        c.add_device(device).unwrap();
    }
    let activity = system.activity();
    c.add_subsystem(Box::new(system));
    let mut sim = Simulator::new(c).unwrap();
    let tran = sim.transient(&Transient::new(0.0, 15e-6)).unwrap();
    let a = snapshot_of(&activity);
    let ticks: Vec<(Ticks, usize, Drive)> = a
        .changes
        .iter()
        .map(|c| (c.ticks, c.pin, c.drive))
        .collect();
    // Read high from the operating point: pin 0 high at 2. Low from tick 11 (5.005 µs):
    // awake at 12, pin 2 high at 16. High from 21: awake at 22, pin 2 low at 26.
    assert_eq!(
        ticks,
        [
            (2, 0, Drive::High),
            (16, 2, Drive::High),
            (26, 2, Drive::Low)
        ]
    );
    assert!(a.inputs.iter().all(|i| i.1 == 1), "{:?}", a.inputs);
    // Pins 0 and 2 switch to 5 V, domain 0's supply.
    let k = times(&tran).iter().position(|&t| t > 9e-6).unwrap();
    assert!((values(&tran, "V(p0)")[k] - HIGH).abs() < 1e-9);
    assert!((values(&tran, "V(p2)")[k] - HIGH).abs() < 1e-9);
}

#[test]
fn the_default_speculation_is_2_16_and_2_20_cycles() {
    assert_eq!(
        Speculation::default_for(2),
        Speculation::Ahead {
            snapshot: 2 << 16,
            horizon: 2 << 20,
        }
    );
}

#[test]
fn a_bad_domain_or_clock_is_an_error() {
    let wiring = |domain: usize| Wiring {
        name: "U1".into(),
        ground: NodeId::GROUND,
        domains: vec![Domain {
            device: "U1 pins".into(),
            supply: NodeId::GROUND,
            electrical: Arc::new(|_| PINS),
            range: None,
        }],
        pins: vec![(NodeId::GROUND, domain)],
        inputs: vec![None],
        analog: vec![],
    };
    let message = |toy: Toy, w| McuSystem::new(toy, w).unwrap_err().to_string();
    let toy = |hertz: f64| Toy::new(vec![Op::Wait(1)], hertz, 1, 1);
    assert!(message(toy(MHZ), wiring(1)).contains("a pin is in domain 1, which does not exist"));
    for hertz in [0.0, f64::NAN, -1.0] {
        assert!(
            message(toy(hertz), wiring(0)).contains("its tick must be a positive time"),
            "{hertz}"
        );
    }
    assert!(message(toy(MHZ).with_cycle(0), wiring(0)).contains("clock period at least one tick"));
}

#[test]
fn a_rollback_gives_the_snapshot_the_inputs_given_since() {
    // Ahead, the toy has read up to tick 20. Input 1 changes at 21, which it has not read:
    // no rollback. Input 0 then changes at 15 (inputs may come out of tick order across
    // inputs): it goes back to its snapshot at 0, which must get input 1's change too.
    // The copy at 20 reads input 0 high (pin 0 high at 22), the one at 22 input 1 (pin 1
    // high at 24). And so again, sent back once more by a change at 13.
    let program = vec![
        Op::Wait(10),
        Op::Copy { from: 0, to: 0 },
        Op::Copy { from: 1, to: 1 },
        Op::Sleep {
            input: 0,
            high: false,
        },
    ];
    let wiring = Wiring {
        name: "U1".into(),
        ground: NodeId::GROUND,
        domains: vec![Domain {
            device: "U1 pins".into(),
            supply: NodeId::GROUND,
            electrical: Arc::new(|_| PINS),
            range: None,
        }],
        pins: vec![(NodeId::GROUND, 0); 2],
        inputs: vec![Some(Input::Pin(0)), Some(Input::Pin(1))],
        analog: vec![],
    };
    let mut system = McuSystem::new(Toy::new(program, MHZ, 2, 2), wiring)
        .unwrap()
        .recording();
    system.reset();
    system
        .settle(&[false, false], Settling::FromScratch)
        .unwrap();
    system.look_ahead(30.0 * TICK).unwrap();
    assert_eq!(system.next_event(), Some(22.0 * TICK));
    system.input_changed(1, true, 20.5 * TICK);
    system.input_changed(0, true, 14.5 * TICK);
    system.look_ahead(30.0 * TICK).unwrap();
    system.input_changed(0, true, 12.5 * TICK);
    step_to(&mut system, 30);
    let a = snapshot_of(&system.activity());
    assert_eq!((a.inputs_ahead, a.rollbacks_to_base), (1, 2));
    assert_eq!(
        a.changes,
        [change(22, 0, Drive::High), change(24, 1, Drive::High)]
    );
}

#[test]
fn a_waiting_processor_runs_ahead_past_the_horizon() {
    // The toy sets pin 0 high, sleeps until input 0 (pin 1, a source rising at 5 ms)
    // reads high, and sets pin 0 low. At most 64 ticks (32 µs) ahead of the solver,
    // whose steps reach 200 µs: while it sleeps it runs to each step's end, so the
    // horizon makes no breakpoints there.
    let program = vec![
        Op::Set(0, Drive::High),
        Op::Sleep {
            input: 0,
            high: true,
        },
        Op::Set(0, Drive::Low),
        Op::Sleep {
            input: 0,
            high: false,
        },
    ];
    let source = Load::Source {
        value: pwl(&[(0.0, 0.0), (5e-3, 0.0), (5.001e-3, 5.0)]),
        ohms: 0.0,
        farads: 0.0,
    };
    let run = |speculation| {
        let toy = Toy::new(program.clone(), MHZ, 2, 1);
        let loads = [Load::Resistor(1e3), source.clone()];
        let Bench { mut sim, activity } = bench(toy, &loads, &[1], Some(speculation));
        let tran = sim.transient(&Transient::new(0.0, 10e-3)).unwrap();
        (snapshot_of(&activity), times(&tran).len())
    };
    let (short, points) = run(Speculation::Ahead {
        snapshot: 16,
        horizon: 64,
    });
    let (off, _) = run(Speculation::Off);
    assert_eq!(short.changes, off.changes);
    assert_eq!(short.changes.len(), 2, "{short:?}");
    assert_eq!(short.horizon_stops, 0, "{short:?}");
    assert!(points < 200, "{points} points");
}

/// A toy that waits 20 cycles, warns (`id`) if input 0 reads low, sets pin 0 high at
/// tick 44, and waits from then on.
fn warn_if_low(id: u8) -> Vec<Op> {
    vec![
        Op::Wait(20),
        Op::WarnIf {
            input: 0,
            high: false,
            id,
        },
        Op::Set(0, Drive::High),
        Op::Wait(1000),
        Op::Goto(3),
    ]
}

/// [`warn_if_low`] with id 7, driven by hand as [`by_hand`]'s.
fn warning_by_hand(speculation: Speculation) -> McuSystem<Toy> {
    running_by_hand(warn_if_low(7), speculation)
}

/// A toy running `program`, its pin 0 its input 0, driven by hand.
fn running_by_hand(program: Vec<Op>, speculation: Speculation) -> McuSystem<Toy> {
    let wiring = Wiring {
        name: "U1".into(),
        ground: NodeId::GROUND,
        domains: vec![Domain {
            device: "U1 pins".into(),
            supply: NodeId::GROUND,
            electrical: Arc::new(|_| PINS),
            range: None,
        }],
        pins: vec![(NodeId::GROUND, 0)],
        inputs: vec![Some(Input::Pin(0))],
        analog: vec![],
    };
    let mut system = McuSystem::new(Toy::new(program, MHZ, 1, 1), wiring)
        .unwrap()
        .with_speculation(speculation)
        .recording();
    system.reset();
    system.settle(&[false], Settling::FromScratch).unwrap();
    system
}

fn warnings_of(system: &mut McuSystem<Toy>) -> Vec<String> {
    let mut out = Vec::new();
    system.take_warnings(&mut out);
    out
}

#[test]
fn a_warning_found_ahead_is_given_once_the_solver_reaches_it() {
    // The warning is at tick 40, 20 µs; running ahead, it is found at the first
    // look-ahead, but given only once the solver passes its time, and once.
    let expected = "U1: at t = 2e-5 s, the toy warned 7";
    for speculation in [Speculation::default_for(2), Speculation::Off] {
        let mut system = warning_by_hand(speculation);
        system.look_ahead(50.0 * TICK).unwrap();
        system.advance(39.0 * TICK).unwrap();
        assert_eq!(
            warnings_of(&mut system),
            Vec::<String>::new(),
            "{speculation:?}"
        );
        step_to(&mut system, 50);
        assert_eq!(warnings_of(&mut system), [expected], "{speculation:?}");
        step_to(&mut system, 100);
        assert_eq!(
            warnings_of(&mut system),
            Vec::<String>::new(),
            "{speculation:?}"
        );
    }
}

#[test]
fn a_rollback_drops_a_warning_found_ahead() {
    // Ahead, the warning at tick 40 reads the input low. The input rises before it, read
    // from tick 35 (the solver's time): the toy goes back, reads it high, and does not
    // warn.
    let mut system = warning_by_hand(Speculation::default_for(2));
    system.look_ahead(50.0 * TICK).unwrap();
    assert_eq!(system.next_event(), Some(44.0 * TICK));
    system.advance(35.0 * TICK).unwrap();
    system.input_changed(0, true, 30.5 * TICK);
    step_to(&mut system, 100);
    assert_eq!(warnings_of(&mut system), Vec::<String>::new());
    let a = snapshot_of(&system.activity());
    assert_eq!(a.rollbacks_to_base, 1);
    assert_eq!(a.changes, [change(44, 0, Drive::High)]);
}

#[test]
fn a_warning_reaches_the_simulator_and_is_not_a_breakpoint() {
    // In a circuit, the toy's input reads its own pin, low until tick 44: the warning
    // at tick 40 is the simulator's, and no time point is put at 20 µs for it.
    let program = warn_if_low(3);
    for speculation in [Speculation::default_for(2), Speculation::Off] {
        let toy = Toy::new(program.clone(), MHZ, 1, 1);
        let Bench { mut sim, .. } = bench(toy, &[Load::Resistor(1e3)], &[0], Some(speculation));
        let tran = sim.transient(&Transient::new(0.0, 100e-6)).unwrap();
        assert_eq!(
            sim.warnings(),
            ["U1: at t = 2e-5 s, the toy warned 3"],
            "{speculation:?}"
        );
        if let Speculation::Ahead { .. } = speculation {
            assert!(
                !times(&tran)
                    .iter()
                    .any(|&t| (t - 40.0 * TICK).abs() < 1e-15),
                "a time point at the warning"
            );
        }
    }
}

/// Waits 20 cycles, warns (id 7) if input 0 reads low, then loops on two one-cycle
/// operations: it never changes a pin, so it runs ahead to each look-ahead's end.
fn warn_then_loop() -> Vec<Op> {
    vec![
        Op::Wait(20),
        Op::WarnIf {
            input: 0,
            high: false,
            id: 7,
        },
        Op::Wait(1),
        Op::Goto(2),
    ]
}

#[test]
fn a_rollback_to_a_snapshot_after_a_warning_keeps_it() {
    // Snapshots every 10 ticks: running ahead to tick 500, it warns at tick 40 and takes
    // snapshots after it. The solver at 35 has not given it yet; an input at 300 sends
    // the toy back to a snapshot after the warning, which knows it has warned and will
    // not warn again: the warning found ahead stands.
    let mut system = running_by_hand(
        warn_then_loop(),
        Speculation::Ahead {
            snapshot: 10,
            horizon: 100_000,
        },
    );
    system.look_ahead(500.0 * TICK).unwrap();
    system.advance(35.0 * TICK).unwrap();
    assert_eq!(warnings_of(&mut system), Vec::<String>::new());
    system.input_changed(0, true, 300.0 * TICK);
    step_to(&mut system, 400);
    let a = snapshot_of(&system.activity());
    assert_eq!(a.rollbacks_to_snapshot, 1, "{a:?}");
    assert_eq!(
        warnings_of(&mut system),
        ["U1: at t = 2e-5 s, the toy warned 7"]
    );
}

#[test]
fn a_warning_given_is_not_given_again_after_a_rollback() {
    // Running ahead to tick 500, the toy warns at 40, given when the solver reaches 50.
    // An input from before then is read late, from 50, which the toy has passed: it
    // goes back to its only snapshot, at 0, and finds the warning again, already given.
    let mut system = running_by_hand(warn_then_loop(), Speculation::default_for(2));
    system.look_ahead(500.0 * TICK).unwrap();
    system.advance(50.0 * TICK).unwrap();
    assert_eq!(
        warnings_of(&mut system),
        ["U1: at t = 2e-5 s, the toy warned 7"]
    );
    system.input_changed(0, true, 45.0 * TICK);
    step_to(&mut system, 100);
    let a = snapshot_of(&system.activity());
    assert_eq!((a.late_inputs, a.rollbacks_to_base), (1, 1), "{a:?}");
    assert_eq!(warnings_of(&mut system), Vec::<String>::new());
}

// --- Events ---

/// Waits 20 cycles, reports what input 0 reads at tick 40 dated `back` ticks before,
/// then loops on two one-cycle operations without changing a pin.
fn report_then_loop(back: Ticks) -> Vec<Op> {
    vec![
        Op::Wait(20),
        Op::Report { input: 0, back },
        Op::Wait(1),
        Op::Goto(2),
    ]
}

fn events_of(system: &mut McuSystem<Toy>) -> Vec<(f64, String)> {
    let mut out = Vec::new();
    system.take_events(&mut out);
    out
}

/// The event "U1 the toy read `level`" at tick `at`.
fn read_event(at: u64, level: &str) -> (f64, String) {
    (at as f64 * TICK, format!("U1 the toy read {level}"))
}

#[test]
fn an_event_found_ahead_is_given_once_the_solver_reaches_it() {
    for speculation in [Speculation::default_for(2), Speculation::Off] {
        let mut system = running_by_hand(report_then_loop(0), speculation);
        system.look_ahead(50.0 * TICK).unwrap();
        system.advance(39.0 * TICK).unwrap();
        assert_eq!(events_of(&mut system), [], "{speculation:?}");
        step_to(&mut system, 50);
        assert_eq!(
            events_of(&mut system),
            [read_event(40, "low")],
            "{speculation:?}"
        );
        step_to(&mut system, 100);
        assert_eq!(events_of(&mut system), [], "{speculation:?}");
    }
}

#[test]
fn a_rollback_drops_an_event_found_ahead() {
    // Ahead, the toy's operation at tick 40 reads input 0 low (at tick 39). The input
    // rises at 36.5, after the solver's 35 and before that read: the toy goes back and
    // reads it high.
    let mut system = running_by_hand(report_then_loop(0), Speculation::default_for(2));
    system.look_ahead(50.0 * TICK).unwrap();
    system.advance(35.0 * TICK).unwrap();
    system.input_changed(0, true, 36.5 * TICK);
    step_to(&mut system, 100);
    assert_eq!(events_of(&mut system), [read_event(40, "high")]);
    assert_eq!(snapshot_of(&system.activity()).rollbacks_to_base, 1);
}

#[test]
fn an_event_given_is_not_given_again_after_a_rollback() {
    // Given when the solver reaches 50; an input from before then is read late, from
    // 50: the toy goes back to its snapshot at 0 and finds the event again.
    let mut system = running_by_hand(report_then_loop(0), Speculation::default_for(2));
    system.look_ahead(500.0 * TICK).unwrap();
    system.advance(50.0 * TICK).unwrap();
    assert_eq!(events_of(&mut system), [read_event(40, "low")]);
    system.input_changed(0, true, 45.0 * TICK);
    step_to(&mut system, 100);
    let a = snapshot_of(&system.activity());
    assert_eq!((a.late_inputs, a.rollbacks_to_base), (1, 1), "{a:?}");
    assert_eq!(events_of(&mut system), []);
}

#[test]
fn a_rollback_to_a_snapshot_after_an_event_keeps_it() {
    // Snapshots every 10 ticks: the event at 40 is found before the snapshots after it.
    // The solver at 35 has not given it; an input at 300 sends the toy back to one of
    // them, which will not find it again: the event found ahead stands, once.
    let mut system = running_by_hand(
        report_then_loop(0),
        Speculation::Ahead {
            snapshot: 10,
            horizon: 100_000,
        },
    );
    system.look_ahead(500.0 * TICK).unwrap();
    system.advance(35.0 * TICK).unwrap();
    assert_eq!(events_of(&mut system), []);
    system.input_changed(0, true, 300.0 * TICK);
    step_to(&mut system, 400);
    let a = snapshot_of(&system.activity());
    assert_eq!(a.rollbacks_to_snapshot, 1, "{a:?}");
    assert_eq!(events_of(&mut system), [read_event(40, "low")]);
}

#[test]
fn an_event_dated_before_the_snapshot_that_did_not_find_it_is_given_once() {
    // The operation at tick 40 reports what it did at 30 (a peripheral brought up to
    // date late). The snapshot at 40, taken before that operation, has not found it,
    // though it lies before the snapshot: an input at 41 sends the toy back there, and
    // the event, found again, is given once.
    let mut system = running_by_hand(
        report_then_loop(10),
        Speculation::Ahead {
            snapshot: 10,
            horizon: 100_000,
        },
    );
    system.look_ahead(500.0 * TICK).unwrap();
    system.advance(25.0 * TICK).unwrap();
    assert_eq!(events_of(&mut system), []);
    system.input_changed(0, true, 41.0 * TICK);
    step_to(&mut system, 100);
    let a = snapshot_of(&system.activity());
    assert_eq!(a.rollbacks_to_snapshot, 1, "{a:?}");
    assert_eq!(events_of(&mut system), [read_event(30, "low")]);
}

#[test]
fn an_event_dated_before_the_solvers_time_is_given_late() {
    // In lockstep, the operation at 40 runs once the solver reaches 40, and dates its
    // event at 30, which the solver has passed (35): it is given all the same, at 30.
    let mut system = running_by_hand(report_then_loop(10), Speculation::Off);
    step_to(&mut system, 35);
    assert_eq!(events_of(&mut system), []);
    step_to(&mut system, 50);
    assert_eq!(events_of(&mut system), [read_event(30, "low")]);
}

#[test]
fn events_reach_the_simulators_results_in_time_order() {
    // In a circuit, the toy's input reads its own pin, low: the event at 20 µs is in
    // the transient's events, after none other.
    for speculation in [Speculation::default_for(2), Speculation::Off] {
        let toy = Toy::new(report_then_loop(0), MHZ, 1, 1);
        let Bench { mut sim, .. } = bench(toy, &[Load::Resistor(1e3)], &[0], Some(speculation));
        let tran = sim.transient(&Transient::new(0.0, 100e-6)).unwrap();
        let events: Vec<_> = tran
            .events
            .iter()
            .map(|e| (e.time, e.what.as_str(), e.sweep))
            .collect();
        assert_eq!(
            events,
            [(40.0 * TICK, "U1 the toy read low", None)],
            "{speculation:?}"
        );
    }
}

// Samples: voltages read as numbers at an instant the processor names.

/// Waits to tick 8, starts a conversion sampled `hold` cycles later (tick 8 + 2·hold),
/// waits to tick 20, then takes the sample (it reports it, dated at the sample's tick).
fn sample_then_take(hold: i64) -> Vec<Op> {
    vec![
        Op::Wait(4),
        Op::Sample { analog: 0, hold },
        Op::Wait(5),
        Op::Take,
        Op::Wait(1000),
    ]
}

/// The samples the toy reported: (time, volts).
fn sampled(events: &[(f64, String)]) -> Vec<(f64, f64)> {
    events
        .iter()
        .filter_map(|(t, what)| {
            let v = what.strip_prefix("U1 the toy sampled ")?;
            Some((*t, v.parse().unwrap()))
        })
        .collect()
}

#[test]
fn a_sample_is_taken_at_its_instant_on_a_time_point() {
    // A sine (2.5 V ± 2 V, 7 kHz) on p0, sampled at tick 14 (7 µs): the solver puts a
    // time point there, so the value is the source's there, not one interpolated across
    // a step; ahead and in lockstep alike.
    let sine = |t: f64| 2.5 + 2.0 * (2.0 * std::f64::consts::PI * 7e3 * t).sin();
    for speculation in [Speculation::default_for(2), Speculation::Off] {
        let value = SourceValue::waveform(Waveform::Sine(Sine {
            offset: 2.5,
            amplitude: 2.0,
            frequency: 7e3,
            delay: 0.0,
            damping: 0.0,
            phase: 0.0,
            cycles: None,
        }));
        let (mut c, _) = circuit_with(&[Load::Source {
            value,
            ohms: 0.0,
            farads: 0.0,
        }]);
        let toy = Toy::new(sample_then_take(3), MHZ, 1, 0);
        let activity = add_toy_sampling(
            &mut c,
            "U1",
            toy,
            &["p0"],
            vec![],
            &["p0"],
            Some(speculation),
        );
        let mut sim = Simulator::new(c).unwrap();
        let tran = sim.transient(&Transient::new(0.0, 30e-6)).unwrap();
        let events: Vec<_> = tran
            .events
            .iter()
            .map(|e| (e.time, e.what.clone()))
            .collect();
        let got = sampled(&events);
        assert_eq!(got.len(), 1, "{speculation:?}: {events:?}");
        assert_eq!(got[0].0, 14.0 * TICK, "{speculation:?}");
        assert!(
            (got[0].1 - sine(7e-6)).abs() < 1e-9,
            "{speculation:?}: {} V, the sine is {} V there",
            got[0].1,
            sine(7e-6)
        );
        assert!(
            times(&tran).iter().any(|&t| (t - 7e-6).abs() < 1e-15),
            "{speculation:?}: no time point at 7 µs"
        );
        let a = snapshot_of(&activity);
        assert_eq!((a.samples, a.late_samples), (1, 0), "{speculation:?}");
    }
}

/// A toy running `program` driven by hand, its pin 0 its input 0, sampling one node:
/// its supplies are the domain's and the sampled node's. Both read 0 V before the
/// start.
fn sampling_by_hand(program: Vec<Op>, speculation: Speculation) -> McuSystem<Toy> {
    let wiring = Wiring {
        name: "U1".into(),
        ground: NodeId::GROUND,
        domains: vec![Domain {
            device: "U1 pins".into(),
            supply: NodeId::GROUND,
            electrical: Arc::new(|_| PINS),
            range: None,
        }],
        pins: vec![(NodeId::GROUND, 0)],
        inputs: vec![Some(Input::Pin(0))],
        analog: vec![NodeId::GROUND],
    };
    let mut system = McuSystem::new(Toy::new(program, MHZ, 1, 1), wiring)
        .unwrap()
        .with_speculation(speculation)
        .recording();
    assert_eq!(system.supplies().len(), 2);
    system.reset();
    system.sample(&[0.0, 0.0]);
    system.settle(&[false], Settling::FromScratch).unwrap();
    system
}

/// The sampled node's voltage at `t` in the by-hand runs: (t / 1 µs)² volts, which no
/// straight line between two time points gives.
fn square(t: f64) -> f64 {
    (t / 1e-6).powi(2)
}

/// As [`step_to`], sampling [`square`] at every time point.
fn sample_step_to(system: &mut McuSystem<Toy>, until: u64) {
    let time = until as f64 * TICK;
    system.look_ahead(time).unwrap();
    while let Some(at) = next_point(system).filter(|&at| at <= time) {
        system.sample(&[0.0, square(at)]);
        system.advance(at).unwrap();
        system.look_ahead(time).unwrap();
    }
    system.sample(&[0.0, square(time)]);
    system.advance(time).unwrap();
}

#[test]
fn a_processor_waiting_for_a_sample_asks_for_a_time_point_at_its_instant() {
    // Ahead, the toy runs to its Take at tick 20 and waits there: the next time point
    // it wants is the sample's instant, tick 14, not a change. Both ways, the sample is the
    // node's voltage there: (7 µs / 1 µs)² = 49 V.
    let mut system = sampling_by_hand(sample_then_take(3), Speculation::default_for(2));
    system.look_ahead(100.0 * TICK).unwrap();
    assert_eq!(system.next_look(), Some(14.0 * TICK));
    assert_eq!(system.next_event(), None);
    for speculation in [Speculation::default_for(2), Speculation::Off] {
        let mut system = sampling_by_hand(sample_then_take(3), speculation);
        sample_step_to(&mut system, 100);
        let got = sampled(&events_of(&mut system));
        assert_eq!(got, [(14.0 * TICK, 49.0)], "{speculation:?}");
        let a = snapshot_of(&system.activity());
        assert_eq!((a.samples, a.late_samples), (1, 0), "{speculation:?}");
    }
}

#[test]
fn a_sample_whose_instant_the_solver_has_passed_is_interpolated_and_counted() {
    // In lockstep the conversion starts at tick 8, sampling at tick 6 (hold -1), which
    // the solver has passed: its time points are at 0 (0 V) and 4 µs (16 V), so the
    // sample is the straight line's 12 V at 3 µs (the square is 9 V there).
    let mut system = sampling_by_hand(sample_then_take(-1), Speculation::Off);
    sample_step_to(&mut system, 100);
    let got = sampled(&events_of(&mut system));
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].0, 6.0 * TICK);
    assert!((got[0].1 - 12.0).abs() < 1e-9, "{got:?}");
    let a = snapshot_of(&system.activity());
    assert_eq!((a.samples, a.late_samples), (1, 1));
}

#[test]
fn a_rollback_to_before_a_sample_gives_it_again_from_the_points_kept() {
    // The conversion starts at tick 0 and samples at tick 14; the toy reads its input
    // up to tick 18 and waits at its Take (tick 22). The solver reaches 14: the toy gets
    // its sample. An input then changes at tick 16, which the toy has read: it goes back
    // to its start, and its sample is given again, the same, from the time point at 14.
    let program = vec![
        Op::Sample { analog: 0, hold: 7 },
        Op::Wait(8),
        Op::Wait(2),
        Op::Take,
        Op::Wait(1000),
    ];
    let mut system = sampling_by_hand(program, Speculation::default_for(2));
    system.look_ahead(100.0 * TICK).unwrap();
    assert_eq!(system.next_look(), Some(14.0 * TICK));
    assert_eq!(system.next_event(), None);
    system.sample(&[0.0, square(14.0 * TICK)]);
    system.advance(14.0 * TICK).unwrap();
    system.input_changed(0, true, 16.0 * TICK);
    let a = snapshot_of(&system.activity());
    assert_eq!(a.rollbacks_to_base, 1);
    sample_step_to(&mut system, 100);
    assert_eq!(sampled(&events_of(&mut system)), [(14.0 * TICK, 49.0)]);
    let a = snapshot_of(&system.activity());
    assert_eq!((a.samples, a.late_samples), (2, 0));
}

#[test]
fn a_late_sample_given_again_after_a_rollback_comes_from_the_points_around_it() {
    // Ahead: the solver's points at ticks 0 and 8 (16 V); the toy, run ahead, keeps a
    // snapshot at 16, where it starts a conversion sampling at 10. The solver steps to
    // 20 (100 V) past it: the sample is late, the straight line's 30 V at 5 µs. The
    // points at or before the snapshot are dropped but the last, 8. An input at tick 20,
    // which the toy has read (to 22), rolls it back to its snapshot at 16; it asks for
    // the sample at 10 again and gets the same 30 V from the points kept around it (8
    // and 20).
    let program = vec![
        Op::Wait(8),
        Op::Sample {
            analog: 0,
            hold: -3,
        },
        Op::Wait(2),
        Op::Wait(3),
        Op::Take,
        Op::Wait(1000),
    ];
    let mut system = sampling_by_hand(program, Speculation::default_for(2));
    for (ahead, until) in [(8.0, 8.0), (24.0, 20.0)] {
        system.look_ahead(ahead * TICK).unwrap();
        system.sample(&[0.0, square(until * TICK)]);
        system.advance(until * TICK).unwrap();
    }
    system.input_changed(0, true, 20.0 * TICK);
    let a = snapshot_of(&system.activity());
    // (The snapshot at 16 is the first kept: going back to it is "to base".)
    assert_eq!(a.rollbacks_to_base, 1, "{a:?}");
    sample_step_to(&mut system, 100);
    let got = sampled(&events_of(&mut system));
    assert_eq!(got.len(), 1, "{got:?}");
    assert_eq!(got[0].0, 10.0 * TICK);
    assert!((got[0].1 - 30.0).abs() < 1e-9, "{got:?}");
    let a = snapshot_of(&system.activity());
    assert_eq!((a.samples, a.late_samples), (2, 2));
}

// Comparisons: one voltage against another.

#[test]
fn a_delay_follows_its_supply_between_its_points() {
    let delay = Delay {
        domain: 0,
        points: [(2.7, 750e-9), (4.0, 500e-9)],
    };
    assert_eq!(delay.at(1.8), 750e-9);
    assert_eq!(delay.at(2.7), 750e-9);
    assert!((delay.at(3.3) - (750e-9 - 0.6 / 1.3 * 250e-9)).abs() < 1e-20);
    assert_eq!(delay.at(4.0), 500e-9);
    assert_eq!(delay.at(5.0), 500e-9);
}

/// A toy that sleeps until input 0 reads `high`, then sets pin 0 high, in a circuit
/// where node p1 ramps from 0 V to 5 V over 20 µs (2.5 V at 10 µs, tick 20), its input
/// 0 being `input` (built from p1's node). Returns the changes it made.
fn compare_bench(
    high: bool,
    input: impl Fn(NodeId) -> Input,
    speculation: Speculation,
) -> Vec<Change> {
    let program = vec![
        Op::Sleep { input: 0, high },
        Op::Set(0, Drive::High),
        Op::Wait(1000),
    ];
    let (mut c, _) = circuit_with(&[
        Load::Resistor(1e3),
        Load::Source {
            value: pwl(&[(0.0, 0.0), (20e-6, 5.0)]),
            ohms: 0.0,
            farads: 0.0,
        },
    ]);
    let p1 = c.node("p1");
    let toy = Toy::new(program, MHZ, 1, 1);
    let activity = add_toy(
        &mut c,
        "U1",
        toy,
        &["p0"],
        vec![Some(input(p1))],
        Some(speculation),
    );
    let mut sim = Simulator::new(c).unwrap();
    sim.transient(&Transient::new(0.0, 30e-6)).unwrap();
    snapshot_of(&activity).changes
}

#[test]
fn a_comparison_reads_one_voltage_against_another_after_its_delay() {
    // p1 reaches 2.5 V at tick 20: the toy reads it at the next tick it can (22), wakes,
    // and sets its pin at the end of the next cycle (26). With a delay of 2 µs at 5 V
    // (the supply is above the second point), 4 ticks later (30). A fixed voltage on
    // either side: the plus side's comparison reads high until p1 rises above it.
    let delay = Delay {
        domain: 0,
        points: [(2.7, 4e-6), (4.0, 2e-6)],
    };
    for speculation in [Speculation::default_for(2), Speculation::Off] {
        let cases: [(bool, Option<Delay>, bool, Ticks); 3] = [
            (true, None, true, 26),
            (true, Some(delay), true, 30),
            (false, None, false, 26),
        ];
        for (plus_is_p1, delay, high, at) in cases {
            let input = |p1| {
                let (plus, minus) = if plus_is_p1 {
                    (Probe::Node(p1), Probe::Volts(2.5))
                } else {
                    (Probe::Volts(2.5), Probe::Node(p1))
                };
                Input::Compare { plus, minus, delay }
            };
            assert_eq!(
                compare_bench(high, input, speculation),
                [change(at, 0, Drive::High)],
                "{speculation:?} {plus_is_p1} {delay:?}"
            );
        }
    }
}

#[test]
fn a_comparison_needs_a_node_and_its_delay_a_domain() {
    let wiring = |input: Input| Wiring {
        name: "U1".into(),
        ground: NodeId::GROUND,
        domains: vec![Domain {
            device: "U1 pins".into(),
            supply: NodeId::GROUND,
            electrical: Arc::new(|_| PINS),
            range: None,
        }],
        pins: vec![(NodeId::GROUND, 0)],
        inputs: vec![Some(input)],
        analog: vec![],
    };
    let toy = || Toy::new(vec![Op::Wait(1)], MHZ, 1, 1);
    let volts = Input::Compare {
        plus: Probe::Volts(1.0),
        minus: Probe::Volts(2.0),
        delay: None,
    };
    let err = McuSystem::new(toy(), wiring(volts))
        .unwrap_err()
        .to_string();
    assert!(err.contains("compares two fixed voltages"), "{err}");
    let far = Input::Compare {
        plus: Probe::Node(NodeId::GROUND),
        minus: Probe::Volts(2.0),
        delay: Some(Delay {
            domain: 3,
            points: [(1.0, 1e-9), (2.0, 1e-9)],
        }),
    };
    let err = McuSystem::new(toy(), wiring(far)).unwrap_err().to_string();
    assert!(err.contains("domain 3, which does not exist"), "{err}");
    let backwards = Input::Compare {
        plus: Probe::Node(NodeId::GROUND),
        minus: Probe::Volts(2.0),
        delay: Some(Delay {
            domain: 0,
            points: [(2.0, 1e-9), (1.0, 1e-9)],
        }),
    };
    let err = McuSystem::new(toy(), wiring(backwards))
        .unwrap_err()
        .to_string();
    assert!(err.contains("lower voltage first"), "{err}");
}

// A pad (`Drive::Pad`, the ESP32-C3's pins): its output at one of four strengths and
// its two pulls make one source, whatever is on.

/// The voltage of a node tied through `up` ohms to VCC and `down` ohms to ground.
fn divider(up: &[f64], down: &[f64]) -> f64 {
    let g = |r: &[f64]| r.iter().map(|r| 1.0 / r).sum::<f64>();
    VCC * g(up) / (g(up) + g(down))
}

/// Pin 0's voltage at the operating point while it drives `pad` into `load`.
fn pad_level(pad: Drive, load: Load) -> f64 {
    let toy = Toy::new(vec![Op::Wait(1)], MHZ, 1, 0).with_drive(0, pad);
    let Bench { mut sim, .. } = bench(toy, &[load], &[], None);
    values(&sim.op().unwrap(), "V(p0)")[0]
}

fn pad(out: Option<bool>, strength: u8, pull_up: bool, pull_down: bool) -> Drive {
    Drive::Pad {
        out,
        strength,
        pull_up,
        pull_down,
        strong_pull_up: None,
    }
}

#[test]
fn a_pads_output_and_pulls_make_one_source() {
    let (pu, pd) = (PINS.pull_up, PINS.pull_down);
    let close = |got: f64, want: f64, what: &str| {
        assert!((got - want).abs() < 1e-9, "{what}: {got} V, not {want} V");
    };
    // Nothing on: a floating pin's 1 TΩ only.
    let floating = pad_level(pad(None, 0, false, false), Load::ToSupply(1e3));
    assert!((floating - VCC).abs() < 1e-6, "floating: {floating}");
    close(
        pad_level(pad(None, 0, true, false), Load::Resistor(1e3)),
        divider(&[pu], &[1e3]),
        "pull-up",
    );
    close(
        pad_level(pad(None, 0, false, true), Load::ToSupply(1e3)),
        divider(&[1e3], &[pd]),
        "pull-down",
    );
    close(
        pad_level(pad(None, 3, true, true), Load::Resistor(1e3)),
        divider(&[pu], &[pd, 1e3]),
        "both pulls",
    );
    for k in 0..4u8 {
        let (rhigh, rlow) = PINS.strengths[usize::from(k)];
        close(
            pad_level(pad(Some(true), k, false, true), Load::Resistor(1e3)),
            divider(&[rhigh], &[pd, 1e3]),
            &format!("high at strength {k}, pull-down on"),
        );
        close(
            pad_level(pad(Some(false), k, true, false), Load::ToSupply(1e3)),
            divider(&[1e3, pu], &[rlow]),
            &format!("low at strength {k}, pull-up on"),
        );
    }
}

#[test]
fn a_pads_strength_changes_mid_run() {
    let program = vec![
        Op::Set(0, pad(Some(true), 0, false, false)),
        Op::Wait(9),
        Op::Set(0, pad(Some(true), 3, false, false)),
        Op::Wait(100),
    ];
    let Bench { mut sim, activity } = bench(
        Toy::new(program, MHZ, 1, 0),
        &[Load::Resistor(1e3)],
        &[],
        None,
    );
    let tran = sim.transient(&Transient::new(0.0, 20e-6)).unwrap();
    let (time, v) = (times(&tran), values(&tran, "V(p0)"));
    let at = |s: f64| v[time.iter().rposition(|&t| t <= s).unwrap()];
    let weak = divider(&[PINS.strengths[0].0], &[1e3]);
    let strong = divider(&[PINS.strengths[3].0], &[1e3]);
    assert!((at(5e-6) - weak).abs() < 1e-9, "{}", at(5e-6));
    assert!((at(19e-6) - strong).abs() < 1e-9, "{}", at(19e-6));
    assert_eq!(snapshot_of(&activity).changes.len(), 2);
}

/// Pin 0's voltage at the operating point at a 3 V supply, through 1 kΩ to the supply,
/// while it drives `pad` with the values `electrical` gives at the supply's voltage.
fn pad_at_3v(pad: Drive, electrical: ElectricalAt) -> f64 {
    let mut c = Circuit::new();
    let supply = c.node("vcc");
    c.add_device(VoltageSource::new("VCC", supply, NodeId::GROUND, 3.0).unwrap())
        .unwrap();
    let p0 = c.node("p0");
    c.add_device(simf_core::elements::Resistor::new("R0", p0, supply, 1e3).unwrap())
        .unwrap();
    let wiring = Wiring {
        name: "U1".into(),
        ground: NodeId::GROUND,
        domains: vec![Domain {
            device: "U1 pins".into(),
            supply,
            electrical,
            range: None,
        }],
        pins: vec![(p0, 0)],
        inputs: vec![],
        analog: vec![],
    };
    let toy = Toy::new(vec![Op::Wait(1)], MHZ, 1, 0).with_drive(0, pad);
    let system = McuSystem::new(toy, wiring).unwrap();
    for device in system.devices().unwrap() {
        c.add_device(device).unwrap();
    }
    c.add_subsystem(Box::new(system));
    let op = Simulator::new(c).unwrap().op().unwrap();
    values(&op, "V(p0)")[0]
}

/// 3 V across `up` ohms to the supply and `down` to ground.
fn at_3v(up: f64, down: f64) -> f64 {
    3.0 * (1.0 / up) / (1.0 / up + 1.0 / down)
}

// In each, only the value the pad uses depends on the supply: the circuit must be
// solved again with it once the supply (3 V) is sampled.

#[test]
fn a_pads_pull_down_follows_the_supply() {
    let v = pad_at_3v(
        pad(None, 0, false, true),
        Arc::new(|v: f64| Electrical {
            pull_down: 30e3 * v.max(0.1),
            ..PINS
        }),
    );
    assert!((v - at_3v(1e3, 90e3)).abs() < 1e-9, "{v}");
}

#[test]
fn a_pads_strengths_follow_the_supply() {
    let v = pad_at_3v(
        pad(Some(false), 2, false, false),
        // Only the low side depends on it, the side the pad drives.
        Arc::new(|v: f64| Electrical {
            strengths: PINS.strengths.map(|(h, l)| (h, l * v.max(0.1))),
            ..PINS
        }),
    );
    assert!((v - at_3v(1e3, 150.0)).abs() < 1e-9, "{v}");
}

#[test]
fn a_pads_drives_running_ahead_are_the_drives_in_step() {
    // Pin 0 a pad: high at strength 3, then at strength 0 with the pull-down, then, once
    // pin 1 (driven from outside, rising at 5 ms) reads high, released with the pull-up
    // and then low at strength 1. The input sends the run ahead back.
    let program = vec![
        Op::Set(0, pad(Some(true), 3, false, false)),
        Op::Wait(500),
        Op::Set(0, pad(Some(true), 0, false, true)),
        Op::Sleep {
            input: 0,
            high: true,
        },
        Op::Set(0, pad(None, 0, true, false)),
        Op::Wait(500),
        Op::Set(0, pad(Some(false), 1, false, false)),
        Op::Wait(1_000_000),
    ];
    let source = Load::Source {
        value: pwl(&[(0.0, 0.0), (5e-3, 0.0), (5.001e-3, 5.0)]),
        ohms: 0.0,
        farads: 0.0,
    };
    let run = |speculation, waveforms| {
        let toy = Toy::new(program.clone(), MHZ, 2, 1);
        let loads = [Load::Resistor(1e3), source.clone()];
        let options = SimOptions {
            waveforms,
            ..SimOptions::default()
        };
        let Bench { mut sim, activity } = bench_with(toy, &loads, &[1], Some(speculation), options);
        let tran = sim.transient(&Transient::new(0.0, 8e-3)).unwrap();
        let v0 = values(&tran, "V(p0)").to_vec();
        (snapshot_of(&activity), times(&tran).to_vec(), v0)
    };
    let (off, t_off, v_off) = run(Speculation::Off, false);
    assert_eq!(off.changes.len(), 4, "{off:?}");
    let level = |t: f64, times: &[f64], v: &[f64]| v[times.partition_point(|&x| x <= t) - 1];
    let short = Speculation::Ahead {
        snapshot: 16,
        horizon: 64,
    };
    // (Played from waveforms, the run knows the input's rise first: nothing goes back.)
    for (speculation, waveforms) in [
        (Speculation::default_for(2), false),
        (Speculation::default_for(2), true),
        (short, false),
        (short, true),
        (Speculation::Off, true),
    ] {
        let (ahead, t, v) = run(speculation, waveforms);
        assert_eq!(ahead.changes, off.changes, "{speculation:?}");
        for probe in [0.3e-3, 2e-3, 5.2e-3, 7e-3] {
            let (a, b) = (level(probe, &t, &v), level(probe, &t_off, &v_off));
            assert!((a - b).abs() < 1e-9, "{speculation:?} at {probe}: {a} {b}");
        }
        if (speculation, waveforms) == (short, false) {
            assert!(
                ahead.rollbacks_to_base + ahead.rollbacks_to_snapshot > 0,
                "{ahead:?}"
            );
        }
    }
}

/// A pad with only the pull-down and the strong pull-up `strong` on.
fn strong(k: u8) -> Drive {
    Drive::Pad {
        out: None,
        strength: 0,
        pull_up: false,
        pull_down: true,
        strong_pull_up: Some(k),
    }
}

#[test]
fn a_pads_strong_pull_up_is_its_own_resistance() {
    // Against the 50 kΩ pull-down, with the 1 kΩ to the supply: each strong pull-up in
    // parallel with the 1 kΩ.
    let par = |a: f64, b: f64| 1.0 / (1.0 / a + 1.0 / b);
    let electrical = || {
        Arc::new(|_: f64| Electrical {
            strong_pull_ups: [2.2e3, 1.1e3],
            ..PINS
        }) as ElectricalAt
    };
    for (k, ohms) in [(0, 2.2e3), (1, 1.1e3)] {
        let v = pad_at_3v(strong(k), electrical());
        let want = at_3v(par(1e3, ohms), PINS.pull_down);
        assert!(
            (v - want).abs() < 1e-9,
            "strong pull-up {k}: {v}, want {want}"
        );
    }
    // With the weak pull-up on too, both pull up.
    let both = Drive::Pad {
        out: None,
        strength: 0,
        pull_up: true,
        pull_down: true,
        strong_pull_up: Some(0),
    };
    let v = pad_at_3v(both, electrical());
    let want = at_3v(par(par(1e3, 2.2e3), PINS.pull_up), PINS.pull_down);
    assert!((v - want).abs() < 1e-9, "{v}, want {want}");
}

#[test]
fn a_pads_strong_pull_up_follows_the_supply() {
    let v = pad_at_3v(
        strong(1),
        Arc::new(|v: f64| Electrical {
            strong_pull_ups: [2.2e3, 400.0 * v.max(0.1)],
            ..PINS
        }),
    );
    let up = 1.0 / (1.0 / 1.2e3 + 1.0 / 1e3);
    assert!((v - at_3v(up, PINS.pull_down)).abs() < 1e-9, "{v}");
}

#[test]
fn a_pads_high_side_follows_the_supply() {
    // Driving high against the pull-down: only the high side depends on the supply,
    // 40 Ω × 3 V = 120 Ω, in parallel with the 1 kΩ to the supply.
    let v = pad_at_3v(
        pad(Some(true), 2, false, true),
        Arc::new(|v: f64| Electrical {
            strengths: PINS.strengths.map(|(h, l)| (h * v.max(0.1), l)),
            ..PINS
        }),
    );
    let up = 1.0 / (1.0 / 120.0 + 1.0 / 1e3);
    assert!((v - at_3v(up, PINS.pull_down)).abs() < 1e-9, "{v}");
}

#[test]
fn lockstep_takes_one_point_an_instruction() {
    // 1000 instructions of 1 µs that change nothing, beside a load with a capacitor: the
    // solver puts a time point at the start of each, and no other once its steps have
    // grown to 1 µs (it starts at a thousandth of the run's step).
    let mut program = vec![Op::Wait(1); 1000];
    program.push(Op::Wait(100_000));
    let Bench { mut sim, activity } = bench(
        Toy::new(program, MHZ, 1, 1),
        &[Load::Resistor(1e3)],
        &[0],
        Some(Speculation::Off),
    );
    let tran = sim.transient(&Transient::new(0.0, 900e-6)).unwrap();
    let time = times(&tran);
    let late = time.iter().filter(|&&t| t > 100.2e-6).count();
    assert_eq!(late, 800, "of {} points", time.len());
    let a = snapshot_of(&activity);
    assert_eq!((a.late_inputs, a.late_changes, a.late_samples), (0, 0, 0));
}

#[test]
fn bytes_sent_to_a_port_send_the_processor_back_as_an_input_does() {
    // As `an_input_the_processor_has_run_past_sends_it_back_to_a_snapshot`: run ahead to
    // tick 40 with the solver at 30, a byte sent at 30.5 is read from 31 on, by the copy
    // at 32. Without speculation the same.
    for speculation in [Speculation::Off, Speculation::default_for(2)] {
        let mut system = by_hand(speculation);
        step_to(&mut system, 2);
        system.look_ahead(40.0 * TICK).unwrap();
        system.advance(30.0 * TICK).unwrap();
        system.send_bytes("toy port", &[1], 30.5 * TICK).unwrap();
        step_to(&mut system, 40);
        let a = snapshot_of(&system.activity());
        let ahead = usize::from(speculation != Speculation::Off);
        assert_eq!(a.rollbacks_to_base, ahead, "{speculation:?}");
        assert_eq!((a.late_inputs, a.late_changes), (0, 0));
        assert_eq!(
            a.changes,
            [change(2, 0, Drive::Low), change(34, 0, Drive::High)],
            "{speculation:?}"
        );
    }
}

#[test]
fn a_rollback_gives_the_snapshot_the_bytes_sent_since() {
    // A byte at 31, then, run ahead again, an input at 35: back to the snapshot at 0, which
    // must be given the byte again. The copies at 32 and 36 read them.
    let mut system = by_hand(Speculation::default_for(2));
    step_to(&mut system, 2);
    system.look_ahead(40.0 * TICK).unwrap();
    system.advance(30.0 * TICK).unwrap();
    system.send_bytes("toy port", &[1], 30.5 * TICK).unwrap();
    step_to(&mut system, 34);
    system.look_ahead(60.0 * TICK).unwrap();
    system.input_changed(0, false, 34.5 * TICK);
    step_to(&mut system, 60);
    let a = snapshot_of(&system.activity());
    assert!(a.rollbacks_to_base + a.rollbacks_to_snapshot == 2, "{a:?}");
    assert_eq!(
        a.changes,
        [
            change(2, 0, Drive::Low),
            change(34, 0, Drive::High),
            change(38, 0, Drive::Low)
        ]
    );
}

#[test]
fn a_port_the_processor_lacks_refuses_the_bytes() {
    let mut system = by_hand(Speculation::default_for(2));
    step_to(&mut system, 2);
    system.look_ahead(40.0 * TICK).unwrap();
    let why = system.send_bytes("modem", &[1], 5.0 * TICK).unwrap_err();
    assert_eq!(why, "it has no modem");
    let a = snapshot_of(&system.activity());
    assert_eq!(a.rollbacks_to_base, 0, "refused, it does not go back");
}

// --- The network outside ---

fn join() -> NetworkInput {
    NetworkInput::Join {
        mac: [2, 0, 0, 0, 0, 1],
        password: None,
    }
}

fn leave() -> NetworkInput {
    NetworkInput::Leave {
        mac: [2, 0, 0, 0, 0, 1],
    }
}

fn network_of(system: &mut McuSystem<Toy>) -> Vec<(f64, NetworkOutput)> {
    let mut out = Vec::new();
    system.take_network(&mut out);
    out
}

fn connected(at: u64) -> (f64, NetworkOutput) {
    let name = "toy".into();
    (at as f64 * TICK, NetworkOutput::Connected { name })
}

#[test]
fn what_the_network_does_sends_the_processor_back_and_is_given_again() {
    // As `a_rollback_gives_the_snapshot_the_bytes_sent_since`, by the network: high at 31,
    // then, run ahead again, low at 35.
    for speculation in [Speculation::Off, Speculation::default_for(2)] {
        let mut system = by_hand(speculation);
        step_to(&mut system, 2);
        system.look_ahead(40.0 * TICK).unwrap();
        system.advance(30.0 * TICK).unwrap();
        system.send_network(join(), 30.5 * TICK).unwrap();
        step_to(&mut system, 34);
        system.look_ahead(60.0 * TICK).unwrap();
        system.send_network(leave(), 34.5 * TICK).unwrap();
        step_to(&mut system, 60);
        let a = snapshot_of(&system.activity());
        let ahead = usize::from(speculation != Speculation::Off);
        assert_eq!(a.rollbacks_to_base + a.rollbacks_to_snapshot, 2 * ahead);
        assert_eq!((a.late_inputs, a.late_changes), (0, 0));
        assert_eq!(
            a.changes,
            [
                change(2, 0, Drive::Low),
                change(34, 0, Drive::High),
                change(38, 0, Drive::Low)
            ],
            "{speculation:?}"
        );
    }
}

#[test]
fn what_it_does_on_the_network_is_given_once_when_the_solver_reaches_it() {
    // It says at tick 40 what input 0 reads: low as foreseen, high once the network has
    // moved it at 31. An event at 42 is told apart from it: each has its own count.
    let program = vec![
        Op::Wait(20),
        Op::Say { input: 0 },
        Op::Report { input: 0, back: 0 },
        Op::Wait(1),
        Op::Goto(3),
    ];
    for speculation in [Speculation::default_for(2), Speculation::Off] {
        let mut system = running_by_hand(program.clone(), speculation);
        system.look_ahead(60.0 * TICK).unwrap();
        system.advance(30.0 * TICK).unwrap();
        assert_eq!(network_of(&mut system), [], "{speculation:?}");
        system.send_network(join(), 30.5 * TICK).unwrap();
        step_to(&mut system, 41);
        assert_eq!(network_of(&mut system), [connected(40)], "{speculation:?}");
        // Back to before it was found: what was given is not given again.
        system.look_ahead(60.0 * TICK).unwrap();
        system.send_network(leave(), 45.5 * TICK).unwrap();
        step_to(&mut system, 60);
        assert_eq!(network_of(&mut system), [], "{speculation:?}");
        assert_eq!(
            events_of(&mut system),
            [read_event(42, "high")],
            "{speculation:?}"
        );
    }
}

#[test]
fn what_it_sends_to_other_radios_has_a_time_point_of_its_own() {
    // A packet at tick 40, with no pin that changes: the solver, which could step to 1000,
    // is asked to stop there, so that the others hear it in time.
    for speculation in [Speculation::default_for(2), Speculation::Off] {
        let program = vec![Op::Wait(20), Op::Call, Op::Wait(2000)];
        let mut system = running_by_hand(program, speculation);
        // (In step with the solver, it asks for a time point at each operation.)
        let mut now = 0.0;
        let sent = loop {
            system.look_ahead(1000.0 * TICK).unwrap();
            let next = system.next_look().filter(|&at| at > now);
            now = next.expect("a time point").min(1000.0 * TICK);
            system.advance(now).unwrap();
            let sent = network_of(&mut system);
            if !sent.is_empty() {
                break sent;
            }
        };
        assert!(
            (now - 40.0 * TICK).abs() < 0.5 * TICK,
            "{speculation:?}: {now}"
        );
        assert_eq!(sent.len(), 1);
        assert!((sent[0].0 - now).abs() < 0.5 * TICK);
    }
}

#[test]
fn events_and_the_network_keep_their_own_counts_over_a_rollback() {
    // One of a kind at tick 8, given; none of the other. A snapshot after it, and back to
    // it by an input at 31: the one at 40 is a second, neither lost nor given twice.
    let say = Op::Say { input: 0 };
    let report = Op::Report { input: 0, back: 0 };
    let ahead = Speculation::Ahead {
        snapshot: 4,
        horizon: 1000,
    };
    for speculation in [ahead, Speculation::Off] {
        for (op, network, events) in [
            (say, vec![(8, false), (40, true)], vec![]),
            (report, vec![], vec![(8, false), (40, true)]),
        ] {
            let program = vec![Op::Wait(4), op, Op::Wait(15), op, Op::Wait(1), Op::Goto(4)];
            let mut system = running_by_hand(program, speculation);
            step_to(&mut system, 20);
            system.look_ahead(60.0 * TICK).unwrap();
            system.send_network(join(), 30.5 * TICK).unwrap();
            step_to(&mut system, 60);
            let a = snapshot_of(&system.activity());
            let back = a.rollbacks_to_base + a.rollbacks_to_snapshot;
            assert_eq!(back, usize::from(speculation == ahead), "{op:?}");
            let said: Vec<_> = network
                .into_iter()
                .map(|(at, high)| match high {
                    true => connected(at),
                    false => (at as f64 * TICK, NetworkOutput::Disconnected),
                })
                .collect();
            assert_eq!(network_of(&mut system), said, "{speculation:?}");
            let read: Vec<_> = events
                .into_iter()
                .map(|(at, high)| read_event(at, if high { "high" } else { "low" }))
                .collect();
            assert_eq!(events_of(&mut system), read, "{speculation:?}");
        }
    }
}

#[test]
fn what_the_network_does_at_the_solvers_tick_comes_after_what_was_given_there() {
    // The processor said something at tick 40, given. A frame at that very tick would come
    // before it, had the processor known: it is given it from the next, and the answer
    // comes after, once.
    let program = vec![Op::Wait(20), Op::Say { input: 0 }, Op::Wait(1), Op::Goto(2)];
    let side = simf_core::Side::Station;
    let bytes = vec![7];
    let frame = NetworkInput::Frame {
        side,
        bytes: bytes.clone(),
    };
    for speculation in [Speculation::default_for(2), Speculation::Off] {
        let mut system = running_by_hand(program.clone(), speculation);
        step_to(&mut system, 20);
        system.look_ahead(60.0 * TICK).unwrap();
        system.advance(40.0 * TICK).unwrap();
        let said = (40.0 * TICK, NetworkOutput::Disconnected);
        assert_eq!(network_of(&mut system), [said], "{speculation:?}");
        system.send_network(frame.clone(), 40.0 * TICK).unwrap();
        step_to(&mut system, 60);
        let answers = network_of(&mut system);
        let [(at, answer)] = &answers[..] else {
            panic!("{speculation:?}: {answers:?}");
        };
        let bytes = bytes.clone();
        assert_eq!(*answer, NetworkOutput::Frame { side, bytes });
        assert_eq!(*at, 41.0 * TICK, "{speculation:?}");
        assert_eq!(snapshot_of(&system.activity()).late_inputs, 0);
    }
}
