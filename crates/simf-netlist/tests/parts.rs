//! Transients of circuits made of several independent parts (`simf-core`'s
//! `analysis/parts.rs`), against closed-form solutions.
//!
//! In each, voltage sources to ground fix the nodes the parts share. What could go wrong is a
//! part cut off from something it depends on, a part taken for being at rest when it is not,
//! and the sources' currents, which are not solved for but added up.

use simf_core::{Dataset, Statistics};

/// The transient of the circuit `lines`, and the work it took. The tolerance is tight so that
/// the steps are short enough to compare with exact solutions.
fn run(lines: &str) -> (Dataset, Statistics) {
    let text = format!("test\n{lines}\n.options reltol=1e-6\n.end\n");
    let netlist = simf_netlist::parse(&text).unwrap();
    let mut simulation = simf_netlist::simulate(&netlist).unwrap();
    let dataset = simulation.runs[0].datasets.remove(0);
    (dataset, simulation.statistics)
}

/// Checks the signal `name` at every point from `from` on.
fn check(data: &Dataset, name: &str, from: f64, tolerance: f64, exact: impl Fn(f64) -> f64) {
    let times = &data.axis.as_ref().unwrap().values;
    let values = &data.signal(name).unwrap().values;
    let mut checked = 0;
    for (&t, &v) in times.iter().zip(values).filter(|(t, _)| **t >= from) {
        let exact = exact(t);
        assert!(
            (v - exact).abs() <= tolerance,
            "{name} at {t:e} s: {v}, not {exact}"
        );
        checked += 1;
    }
    assert!(checked >= 5, "only {checked} points of {name} checked");
}

/// 1 after a step at `start`, seen through a time constant `tau`.
fn rise(t: f64, start: f64, tau: f64) -> f64 {
    1.0 - (-(t - start).max(0.0) / tau).exp()
}

/// 1 kΩ and 2 kΩ with 1 µF each on the same source, which also feeds 10 kΩ directly.
#[test]
fn loads_of_one_source_and_its_current() {
    let (data, stats) = run("V1 in 0 PWL(0 0 1m 0 1.000001m 5)
R1 in a 1k
C1 a 0 1u
R2 in b 2k
C2 b 0 1u
R3 in 0 10k
.tran 0 40m 0 20u");
    // `a`, `b`, and the resistor between fixed nodes.
    assert_eq!(stats.parts, 3);
    let start = 1.0000005e-3;
    check(&data, "V(a)", 1.1e-3, 1e-4, |t| 5.0 * rise(t, start, 1e-3));
    check(&data, "V(b)", 1.1e-3, 1e-4, |t| 5.0 * rise(t, start, 2e-3));
    check(&data, "I(V1)", 1.1e-3, 2e-7, |t| {
        let charging = |ohms: f64, tau: f64| 5.0 / ohms * (1.0 - rise(t, start, tau));
        -(charging(1e3, 1e-3) + charging(2e3, 2e-3) + 5.0 / 10e3)
    });
    // Both are at rest before the step. After it, they are within 1 µV of 5 V from about
    // 15.4 and 30.8 ms on, and not before.
    assert!(stats.parts_at_rest > 500, "{stats:?}");
}

/// Sources that stand on another: the lower one carries the currents of both nodes.
#[test]
fn sources_on_top_of_sources() {
    let (data, stats) = run("V1 low 0 3
V2 high low PWL(0 2 1m 2 2m 4)
V3 0 neg 1
R1 low 0 1k
R2 high 0 500
R3 high neg 2k
R4 high x 1k
R5 x neg 1k
.tran 0 4m 0 50u");
    assert_eq!(stats.parts, 2);
    let high = |t: f64| 5.0 + 2.0 * ((t - 1e-3) / 1e-3).clamp(0.0, 1.0);
    check(&data, "V(high)", 0.0, 1e-9, high);
    check(&data, "V(x)", 0.0, 1e-9, |t| (high(t) - 1.0) / 2.0);
    let upper = |t: f64| high(t) / 500.0 + (high(t) + 1.0) / 2e3 + (high(t) + 1.0) / 2e3;
    check(&data, "I(V2)", 0.0, 1e-12, |t| -upper(t));
    check(&data, "I(V1)", 0.0, 1e-12, |t| -upper(t) - 3.0 / 1e3);
    // V3's first node is ground: its current goes from there into `neg`.
    check(&data, "I(V3)", 0.0, 1e-12, |t| -(high(t) + 1.0) / 1e3);
}

/// `.options rshunt` puts a resistor on every node, the fixed ones too.
#[test]
fn the_shunts_of_fixed_nodes_count() {
    let (data, stats) = run("V1 a 0 PWL(0 1 1m 1 2m 2)
R1 a b 1k
R2 b 0 1k
R3 a c 1k
R4 c 0 1k
.options rshunt=10k
.tran 0 3m 0 50u");
    assert_eq!(stats.parts, 2);
    let volts = |t: f64| 1.0 + ((t - 1e-3) / 1e-3).clamp(0.0, 1.0);
    let branch = 1e3 + 1.0 / (1.0 / 1e3 + 1.0 / 10e3);
    check(&data, "I(V1)", 0.0, 1e-12, |t| {
        -volts(t) * (2.0 / branch + 1.0 / 10e3)
    });
}

/// A device that reads a source's current ties everything that source feeds together.
#[test]
fn a_current_that_is_read_is_solved_for() {
    let (data, stats) = run("V1 a 0 PWL(0 0 1m 0 2m 10)
R1 a b 1k
R2 b 0 1k
F1 0 c V1 100
R3 c 0 10
V2 d 0 1
R4 d e 1k
R5 e 0 1k
.tran 0 3m 0 50u");
    // All that depends on V1's current, and the part of V2.
    assert_eq!(stats.parts, 2);
    let current = |t: f64| -10.0 * ((t - 1e-3) / 1e-3).clamp(0.0, 1.0) / 2e3;
    check(&data, "I(V1)", 0.0, 1e-11, current);
    check(&data, "V(c)", 0.0, 1e-8, |t| 100.0 * current(t) * 10.0);
}

/// A formula and a switch that read a voltage of another part of the circuit, the switch
/// without an entry in the matrix for it.
#[test]
fn what_a_device_reads_belongs_to_its_part() {
    let (data, stats) = run("V1 in 0 PWL(0 0 1m 0 1.000001m 5)
R1 in a 1k
C1 a 0 1u
V2 p 0 1
R2 p b 1k
S1 b 0 a 0 SW
.model SW SW(Ron=1 Roff=1G Vt=2.5 Vh=0)
B1 0 c I={V(a)*1m}
R3 c 0 1k
R4 p d 1k
R5 d 0 1k
.tran 0 10m 0 10u");
    assert_eq!(stats.parts, 2);
    let start = 1.0000005e-3;
    check(&data, "V(c)", 1.1e-3, 1e-4, |t| 5.0 * rise(t, start, 1e-3));
    // V(a) crosses 2.5 V ln 2 time constants after the step.
    let crossing = start + 1e-3 * 2.0f64.ln();
    check(&data, "V(b)", crossing + 2e-5, 1e-6, |_| 1.0 / 1001.0);
    let before = data.axis.as_ref().unwrap().values.iter();
    let count = before.filter(|&&t| t < crossing - 2e-5).count();
    for &v in &data.signal("V(b)").unwrap().values[..count] {
        assert!((v - 1.0).abs() < 2e-6, "{v}");
    }
}

/// Current sources have no entry in the matrix at all. One is constant, one steps while its
/// part is at rest.
#[test]
fn current_sources() {
    let (data, stats) = run("V1 p 0 5
R1 p a 1k
R2 a 0 1k
I1 0 a 1m
I2 p b PWL(0 0 2m 0 2.001m 2m)
R3 b 0 1k
C3 b 0 100n
I3 p 0 3m
.tran 0 4m 0 20u");
    assert_eq!(stats.parts, 3);
    check(&data, "V(a)", 0.0, 1e-9, |_| 2.5 + 0.5);
    check(&data, "V(b)", 2.01e-3, 2e-3, |t| {
        2.0 * rise(t, 2.0005e-3, 1e-4)
    });
    // It gives (5 V - V(a))/1 kΩ, I2 and I3.
    check(&data, "I(V1)", 3.5e-3, 1e-9, |_| -(2e-3 + 2e-3 + 3e-3));
    assert!(stats.parts_at_rest > 200, "{stats:?}");
}

/// A part that moves by less than any tolerance in one step is not at rest: 1 V through
/// 1 GΩ into 1 mF rises 1 µV a second.
#[test]
fn a_part_that_hardly_moves_is_not_at_rest() {
    let (data, stats) = run("V1 in 0 PWL(0 0 1m 0 2m 1)
R1 in a 1G
C1 a 0 1m
R2 in b 1k
R3 b 0 1k
.tran 0 10 0 20m");
    assert_eq!(stats.parts, 2);
    assert!(stats.parts_at_rest > 100, "the divider rests: {stats:?}");
    check(&data, "V(a)", 1.0, 1e-9, |t| 1.0 * rise(t, 1.5e-3, 1e6));
}

/// A circuit may be balanced where it does not stay. A negative resistance of 500 Ω beside
/// 1 kΩ and 1 µF grows as exp(t/1 ms) from the 1 nV it is given.
#[test]
fn a_part_that_is_only_balanced_is_not_at_rest() {
    let growing = |options: &str| {
        run(&format!(
            "V1 p 0 1
R1 p b 1k
R2 b 0 1k
C1 a 0 1u ic=1n
R3 a 0 1k
G1 0 a a 0 2m
C2 b 0 1n ic=0.5
{options}
.tran 0 20m 0 5u uic"
        ))
    };
    let (data, stats) = growing("");
    assert_eq!(stats.parts, 2);
    assert!(stats.parts_at_rest > 1000, "the divider rests: {stats:?}");
    let last = *data.signal("V(a)").unwrap().values.last().unwrap();
    let exact = 1e-9 * 20.0f64.exp();
    assert!((last / exact - 1.0).abs() < 2e-3, "{last}, not {exact}");
}

/// The same with an inductor, whose equation has the other sign: it rests in a passive part
/// and rings on in an undamped one.
#[test]
fn inductors_rest_too() {
    let (data, stats) = run("V1 in 0 PWL(0 0 1m 0 1.001m 1)
R1 in a 100
L1 a 0 10m
L2 in b 1m
C2 b 0 1u
R2 b 0 10
.tran 0 20m 0 10u");
    assert_eq!(stats.parts, 2);
    let start = 1.0005e-3;
    let tau = 10e-3 / 100.0;
    check(&data, "V(a)", 1.01e-3, 2e-3, |t| 1.0 - rise(t, start, tau));
    check(&data, "V(b)", 10e-3, 1e-6, |_| 1.0);
    check(&data, "I(V1)", 15e-3, 1e-7, |_| -(1.0 / 100.0 + 1.0 / 10.0));
    assert!(stats.parts_at_rest > 1000, "{stats:?}");
}

/// Diodes and a transistor: not linear, and the transistor not even passive, yet stable.
#[test]
fn transistors_and_diodes_rest() {
    let circuit = |options: &str| {
        run(&format!(
            "V1 p 0 5
V2 in 0 PULSE(0 5 1m 1u 1u 2m 4m)
R1 in b 10k
Q1 c b 0 NPN
R2 p c 1k
D1 p d D
R3 d 0 1k
D2 0 in DZ
.model NPN NPN(Bf=100 Cje=10p Cjc=5p Tf=1n)
.model D D(Is=1e-14)
.model DZ D(Is=1e-14 Bv=100 Cjo=10p)
.options {options}
.tran 0 9m 0 20u"
        ))
    };
    let (parts, stats) = circuit("");
    let (whole, _) = circuit("parts=off");
    // The transistor's, the diode's with its resistor, and the diode across the source.
    assert_eq!(stats.parts, 3);
    assert!(stats.parts_at_rest > 800, "{stats:?}");
    for name in ["V(c)", "V(b)", "V(d)", "I(V1)"] {
        let (a, b) = (parts.signal(name).unwrap(), whole.signal(name).unwrap());
        let (a, b) = (a.values.last().unwrap(), b.values.last().unwrap());
        assert!((a - b).abs() < 1e-6, "{name}: {a} and {b}");
    }
    // It is on from 1 to 3 ms and from 5 to 7 ms, and off at both ends.
    let times = &parts.axis.as_ref().unwrap().values;
    let collector = &parts.signal("V(c)").unwrap().values;
    let at = |t: f64| collector[times.partition_point(|&at| at < t)];
    for (t, on) in [
        (0.9e-3, false),
        (2.9e-3, true),
        (4.9e-3, false),
        (6.9e-3, true),
    ] {
        let v = at(t);
        assert!(if on { v < 0.2 } else { v > 4.99 }, "at {t} s: {v}");
    }
}

/// What depends on time alone never rests, whatever its value does now.
#[test]
fn a_formula_of_time_never_rests() {
    let (data, stats) = run("V1 p 0 5
B1 0 a I={max(0, time-2m)}
R1 a 0 1k
R2 p b 1k
R3 b 0 1k
.tran 0 4m 0 20u");
    assert_eq!(stats.parts, 2);
    check(&data, "V(a)", 0.0, 1e-8, |t| 1e3 * (t - 2e-3).max(0.0));
}

/// What a part draws at rest is that of its state of rest, not of the point before, up to
/// 1 µV away: through 1 mΩ that is 1 mA.
#[test]
fn the_current_into_a_part_at_rest_is_exact() {
    let (data, stats) = run("V1 in 0 PWL(0 0 1m 0 1.001m 1)
R1 in a 1m
C1 a 0 1
R2 a 0 1
R3 in b 1k
R4 b 0 1k
.tran 0 60m 0 100u");
    assert_eq!(stats.parts, 2);
    assert!(stats.parts_at_rest > 700, "{stats:?}");
    check(&data, "I(V1)", 50e-3, 1e-9, |_| -(1.0 / 1.001 + 1.0 / 2e3));
}

/// Capacitors straight on a node whose voltage a source moves: nothing in their part is
/// solved for, or hardly anything moves, but a current flows. V(x) is 0.5 µV.
#[test]
fn capacitors_on_a_moving_supply_carry_a_current() {
    let (data, stats) = run("V1 in 0 PWL(0 0 1m 0 9m 4)
C1 in 0 1u
C2 in x 100n
R2 x 0 10m
R3 in a 1k
R4 a 0 1k
.tran 0 10m 0 100u");
    assert_eq!(stats.parts, 3);
    let on = |t: f64| f64::from(t > 1.01e-3 && t <= 9e-3);
    let in_ramp = |t: f64| 500.0 * (t - 1e-3).clamp(0.0, 8e-3);
    check(&data, "I(C1)", 1.02e-3, 1e-9, |t| 0.5e-3 * on(t));
    // R2 and C2 settle in 1 ns, after the ramp too. (A step much longer than that, 1 µs with
    // Backward Euler, leaves one part in a thousand of their 50 µA.)
    let settles = |t: f64| {
        if t <= 9e-3 {
            50e-6 * on(t)
        } else {
            50e-6 * (-(t - 9e-3) / 1e-9).exp()
        }
    };
    check(&data, "I(R2)", 1.02e-3, 6e-8, settles);
    check(&data, "I(V1)", 1.02e-3, 6e-8, |t| {
        -(500e-6 * on(t) + settles(t) + in_ramp(t) / 2e3)
    });
}

/// The same with a sine, which stands still at its peaks, on top of another source.
#[test]
fn a_capacitor_on_a_sine_carries_a_cosine() {
    let (data, stats) = run("V0 low 0 3
V1 in low SIN(0 1 1k)
C1 in 0 1u
R1 low a 1k
R2 a 0 1k
.tran 0 3m 0 2u");
    assert_eq!(stats.parts, 2);
    let w = 2e3 * std::f64::consts::PI;
    check(&data, "I(C1)", 1e-5, 2e-5, |t| 1e-6 * w * (w * t).cos());
}

/// What still flows into a capacitor when its voltage no longer moves by 1 µV: through 1 mΩ,
/// that is up to 1 mA.
#[test]
fn a_current_that_dies_out_is_not_cut_off() {
    let (data, _) = run("V1 in 0 PWL(0 0 1m 0 1.001m 1)
R1 in a 1m
C1 a 0 1
R3 in b 1k
R4 b 0 1k
.tran 0 60m 0 20u");
    let charging = |t: f64| 1e3 * (-(t - 1.0005e-3) / 1e-3).exp();
    let times = &data.axis.as_ref().unwrap().values;
    let currents = &data.signal("I(C1)").unwrap().values;
    let mut checked = 0;
    for (&t, &i) in times.iter().zip(currents) {
        // Until 1 µA is left of the 1000 A at the start.
        if t > 1.1e-3 && t < 21e-3 {
            assert!((i / charging(t) - 1.0).abs() < 0.02, "at {t:e} s: {i}");
            checked += 1;
        }
    }
    assert!(checked > 500);
}

/// What an RC of time constant `tau` makes of a voltage of straight lines through `points`,
/// 0 before the first: each corner adds a ramp seen through it.
fn through(points: &[(f64, f64)], tau: f64, t: f64) -> f64 {
    let slope = |k: usize| match (points.get(k.wrapping_sub(1)), points.get(k)) {
        (Some(a), Some(b)) => (b.1 - a.1) / (b.0 - a.0),
        _ => 0.0,
    };
    let after = (0..points.len()).filter(|&k| points[k].0 < t);
    after
        .map(|k| {
            let since = t - points[k].0;
            (slope(k + 1) - slope(k)) * (since - tau * -(-since / tau).exp_m1())
        })
        .sum()
}

/// Runs the circuit `lines` with waveforms and without, and compares V(a), the voltage of an RC
/// of time constant `tau` on straight lines through `points`, with the exact one: with
/// waveforms it may be no further off, but for rounding in where the points fall.
fn no_further_off(lines: &str, points: &[(f64, f64)], tau: f64) {
    let worst = |waveforms: &str| {
        let text = format!("test\n{lines}\n.options reltol=1e-4 {waveforms}\n.end\n");
        let netlist = simf_netlist::parse(&text).unwrap();
        let mut simulation = simf_netlist::simulate(&netlist).unwrap();
        let stats = simulation.statistics;
        assert_eq!(stats.waveforms > 0, waveforms.is_empty(), "{stats:?}");
        let data = simulation.runs[0].datasets.remove(0);
        let times = &data.axis.as_ref().unwrap().values;
        let values = &data.signal("V(a)").unwrap().values;
        let errors = times.iter().zip(values);
        errors
            .map(|(&t, &v)| (v - through(points, tau, t)).abs())
            .fold(0.0, f64::max)
    };
    let (waves, common) = (worst(""), worst("waveforms=off"));
    assert!(waves < 1.02 * common, "{waves} V off, {common} V without");
}

/// An RC on a source of pulses: at rest between the corners, it is played from a waveform and
/// left to the common steps again and again.
#[test]
fn a_part_played_to_its_rest_starts_its_next_corner_from_there() {
    let mut points = Vec::new();
    for k in 0..12 {
        let t = 10e-6 + 100e-6 * f64::from(k);
        points.extend([
            (t, 0.0),
            (t + 1e-6, 5.0),
            (t + 50e-6, 5.0),
            (t + 51e-6, 0.0),
        ]);
    }
    for farads in [1e-9, 100e-12] {
        let lines = format!(
            "V1 in 0 PULSE(0 5 10u 1u 1u 49u 100u)
R1 in a 1k
C1 a 0 {farads:e}
R2 in b 1k
R3 b 0 1k
.tran 0 1.2m 0 5u"
        );
        no_further_off(&lines, &points, 1e3 * farads);
    }
}

/// A gate's output starts its ramp while an RC beside it is still on its way.
#[test]
fn a_ramp_beside_a_part_that_moves_does_not_disturb_it() {
    let mut points = Vec::new();
    for start in [1e-3, 5e-3, 9e-3] {
        let fall = start + 1e-9 + 2e-3;
        points.extend([
            (start, 0.0),
            (start + 1e-9, 5.0),
            (fall, 5.0),
            (fall + 1e-9, 0.0),
        ]);
    }
    let lines = "V1 in 0 PULSE(0 5 1m 1n 1n 2m 4m)
R1 in a 1k
C1 a 0 100p
A1 in 0 0 0 0 0 y 0 BUF Vhigh=5 Ref=2.5 Td=50n Trise=5u Tfall=5u Rout=100
Ry y 0 10k
.tran 0 10m";
    no_further_off(lines, &points, 100e-9);
}
