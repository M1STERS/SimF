//! The stepper motors and the ULN2003A: against closed forms, the energy they take and what
//! their sheets promise.

use std::f64::consts::PI;

use simf_core::Dataset;
use simf_netlist::{parse, simulate};

fn run(netlist: &str) -> Dataset {
    let parsed = parse(netlist).unwrap_or_else(|e| panic!("{e}\n{netlist}"));
    let simulation = simulate(&parsed).unwrap_or_else(|e| panic!("{e}\n{netlist}"));
    simulation.runs[0].datasets[0].clone()
}

fn values<'a>(data: &'a Dataset, name: &str) -> &'a [f64] {
    &data
        .signal(name)
        .unwrap_or_else(|| panic!("no {name}"))
        .values
}

fn last(data: &Dataset, name: &str) -> f64 {
    *values(data, name).last().unwrap()
}

fn times(data: &Dataset) -> &[f64] {
    &data.axis.as_ref().unwrap().values
}

fn near(what: &str, found: f64, wanted: f64, relative: f64) {
    assert!(
        (found - wanted).abs() <= relative * wanted.abs(),
        "{what}: {found}, expected {wanted} within {relative}"
    );
}

/// What a source has to be, from one instant to the next, to be `level(k)` during step `k`
/// of those that begin at `at` (the first at 0).
fn wave(at: &[f64], level: impl Fn(usize) -> f64) -> String {
    let mut text = format!("PWL(0 {}", level(0));
    for (k, start) in at.iter().enumerate().skip(1) {
        let (before, now) = (level(k - 1), level(k));
        if before != now {
            text += &format!(" {start} {before} {} {now}", start + 1e-6);
        }
    }
    text + ")"
}

/// The instants of `n` steps at `rate` a second.
fn steady(n: usize, rate: f64) -> Vec<f64> {
    (0..n).map(|k| k as f64 / rate).collect()
}

// ------------------------------------------------------------------ bipolar

/// `n` full steps at `rate` a second, both coils always on at their rated 2 A (2.8 V on
/// 1.4 Ω), as the table of the 17HS19-2004S1's sheet; then rest for 0.1 s.
fn full_steps(n: usize, rate: f64, more: &str) -> f64 {
    let at = steady(n + 1, rate);
    let a = wave(&at, |k| if (k + 1) % 4 < 2 { 2.8 } else { -2.8 });
    let b = wave(&at, |k| if k % 4 < 2 { 2.8 } else { -2.8 });
    let end = at[n] + 0.1;
    let data = run(&format!(
        "s\nVA a 0 {a}\nVB b 0 {b}\nX1 a 0 b 0 stepper_bipolar {more}\n.save V(x1:angle)\n.tran 0 {end}\n"
    ));
    last(&data, "V(x1:angle)")
}

/// 200 steps are a turn, clockwise, at any rate it can follow and after ten turns too. The
/// first position with both coils on is half a step from where it starts.
#[test]
fn a_bipolar_stepper_counts_its_steps() {
    for (n, rate) in [(50, 50.0), (50, 200.0), (50, 600.0), (2000, 600.0)] {
        let (end, wanted) = (full_steps(n, rate, ""), (n as f64 + 0.5) * 1.8);
        assert!(
            (end - wanted).abs() < 0.05,
            "{n} at {rate}: {end}, not {wanted}"
        );
    }
    // A motor of 7.5 degrees behind a gear of 10.
    let end = full_steps(16, 50.0, "step=7.5 gear=10");
    assert!((end - 16.5 * 0.75).abs() < 0.03, "{end}");
}

/// Too fast from rest, or braked by more than it can give, it does not follow.
#[test]
fn a_bipolar_stepper_misses_steps() {
    let end = full_steps(200, 20_000.0, "");
    assert!(end.abs() < 90.0, "{end} of 360");
    // It gives 0.2086 · 2 A · √2 = 0.59 N·m at most, and takes 0.01 itself.
    let end = full_steps(20, 50.0, "load=1 tload=0.7");
    assert!(end.abs() < 1.0, "{end} of 36");
    let end = full_steps(20, 50.0, "load=1 tload=0.25");
    assert!((end - 36.9).abs() < 1.0, "{end} of 36.9");
}

/// About where a coil holds it, the rotor rings at `√(teeth · torque / inertia) / 2π`, with
/// 50 teeth: and with no friction, for ever.
#[test]
fn a_bipolar_stepper_rings_at_its_frequency() {
    // The currents hold it 5 degrees of its cycle away from where it starts.
    let (sin, cos) = 5f64.to_radians().sin_cos();
    let data = run(&format!(
        "r\nIA 0 a {}\nIB 0 b {}\nX1 a 0 b 0 stepper_bipolar friction=0 detent=0\n.tran 0 40m 0 20u\n",
        2.0 * cos,
        2.0 * sin
    ));
    let wanted = (50.0 * 0.2086 * 2.0 / 8.2e-6_f64).sqrt() / (2.0 * PI);
    let (t, w) = (times(&data), values(&data, "V(x1:speed)"));
    let crossings: Vec<f64> = (1..t.len())
        .filter(|&k| w[k - 1] > 0.0 && w[k] <= 0.0)
        .map(|k| t[k - 1] + (t[k] - t[k - 1]) * w[k - 1] / (w[k - 1] - w[k]))
        .collect();
    let (first, end) = (crossings[0], *crossings.last().unwrap());
    let found = (crossings.len() - 1) as f64 / (end - first);
    near("frequency", found, wanted, 2e-3);
    let top = values(&data, "V(x1:angle)")
        .iter()
        .fold(0.0, |m: f64, &v| m.max(v));
    // Twice the 5 degrees, of a cycle of 7.2.
    near("swing", top, 10.0 / 360.0 * 7.2, 1e-2);
}

/// Held still, a coil is its resistance and its inductance.
#[test]
fn a_stepper_s_coil_is_r_and_l() {
    let tau = 3e-3 / 1.4;
    let data = run(&format!(
        "c\nV1 a 0 PWL(0 0 1n 2.8)\nX1 a 0 b 0 stepper_bipolar j=10\n.tran 0 {} 0 {}\n",
        3.0 * tau,
        tau / 200.0
    ));
    let (t, i) = (times(&data), values(&data, "I(X1:l_xa)"));
    for n in [0.5, 1.0, 2.0] {
        let k = t.partition_point(|&t| t < n * tau);
        near("current", i[k], 2.0 * (1.0 - f64::exp(-t[k] / tau)), 5e-3);
    }
}

/// The supplies' energy, over a run that speeds up, is heat in the coils, friction, and what
/// the rotor, the coils and the detent keep.
#[test]
fn a_stepper_s_energy_is_heat_and_motion() {
    // Two sines of 25 Hz a quarter apart: 100 steps a second.
    let data = run(
        "e\nVA a 0 SIN(0 4 25 0 0 90)\nVB b 0 SIN(0 4 25)\nX1 a 0 b 0 stepper_bipolar load=0.1\n.tran 0 50m 0 10u\n",
    );
    let t = times(&data);
    let of = |n: &str| values(&data, n).to_vec();
    let (va, vb) = (of("V(a)"), of("V(b)"));
    let (ia, ib) = (of("I(X1:l_xa)"), of("I(X1:l_xb)"));
    let w: Vec<f64> = of("V(x1:speed)").iter().map(|n| n * PI / 30.0).collect();
    let integral = |f: &dyn Fn(usize) -> f64| -> f64 {
        (1..t.len())
            .map(|k| (t[k] - t[k - 1]) * (f(k) + f(k - 1)) / 2.0)
            .sum()
    };
    let given = integral(&|k| va[k] * ia[k] + vb[k] * ib[k]);
    let heat = integral(&|k| 1.4 * (ia[k] * ia[k] + ib[k] * ib[k]));
    let rubbed = integral(&|k| (0.01 + 0.06) * w[k].tanh() * w[k]);
    let kept = |k: usize| {
        // Four times its angle within a cycle, in which 1.8 degrees are 90.
        let cos4 = (4.0 * 50.0 * of("V(x1:angle)")[k].to_radians()).cos();
        8.2e-6 * w[k] * w[k] / 2.0 + 3e-3 * (ia[k] * ia[k] + ib[k] * ib[k]) / 2.0
            - 0.02 * cos4 / 4.0 / 50.0
    };
    let motion = kept(t.len() - 1) - kept(0);
    assert!(rubbed > 0.02 * given, "it turned: {rubbed} of {given}");
    near("energy", heat + rubbed + motion, given, 2e-3);
}

// ------------------------------------------------------------------ the 28BYJ-48

/// The motor `part` on 5 V behind the ULN2003 board, a half step at each of the instants
/// `at`, then rest for 50 ms; its shaft's angle at the end.
fn half_steps(part: &str, at: &[f64]) -> f64 {
    // The first position is the one it starts in: coil a alone.
    let coil = |first: usize| wave(at, move |k| if (k + 9 - first) % 8 < 3 { 5.0 } else { 0.0 });
    let end = at.last().unwrap() + 50e-3;
    let data = run(&format!(
        "h\nVCC vcc 0 5\nV1 in1 0 {}\nV2 in2 0 {}\nV3 in3 0 {}\nV4 in4 0 {}\n\
         X2 in1 in2 in3 in4 vcc 0 a b c d com uln2003_module\nX1 {part}\n.tran 0 {end}\n",
        coil(0),
        coil(2),
        coil(4),
        coil(6)
    ));
    last(&data, "V(x1:angle)")
}

const BYJ: &str = "a b c d com stepper_28byj48";

/// Kiatronics, 28BYJ-48 - 5V: a half step is 5.625/64 degrees; it starts at once at 600 a
/// second, goes on at 1000 once it runs, and moves 34.3 mN·m at 120.
#[test]
fn the_28byj48_does_what_its_sheet_says() {
    let step = 5.625 / 64.0;
    // (At rest its friction may keep it a part of a half step from the coils' place; a
    // motor that misses steps misses eight.)
    let slow = half_steps(BYJ, &steady(65, 200.0));
    assert!((slow - 64.0 * step).abs() < 0.7 * step, "{}", slow / step);
    let start = half_steps(BYJ, &steady(121, 600.0));
    assert!(
        (start - 120.0 * step).abs() < 0.7 * step,
        "{}",
        start / step
    );
    // From 300 to 1000 a second over 150 steps, then 100 more.
    let mut at = vec![0.0];
    for k in 0..250 {
        let rate = (300.0 + 700.0 * f64::from(k) / 150.0).min(1000.0);
        at.push(at.last().unwrap() + 1.0 / rate);
    }
    let fast = half_steps(BYJ, &at);
    assert!((fast - 250.0 * step).abs() < 0.7 * step, "{}", fast / step);
    let loaded = half_steps(&format!("{BYJ} load=0.343"), &steady(33, 120.0));
    assert!((loaded - 32.0 * step).abs() < step, "{}", loaded / step);
    // And it has a limit: from rest, 5000 a second are too many.
    let lost = half_steps(BYJ, &steady(401, 5000.0));
    assert!(lost.abs() < 200.0 * step, "{}", lost / step);
}

/// The same sheet's self-positioning torque: with no current, more than 34.3 mN·m on the shaft
/// do not turn it. (Friction only slows it, so it creeps, much less than a half step.)
#[test]
fn the_28byj48_holds_with_no_current() {
    let pushed = |torque: f64, time: f64| {
        let motor = torque / 64.0;
        let data = run(&format!(
            "h\nI1 0 x1:speed PULSE(0 {motor} 0 1m)\nRa a com 1g\nRb b com 1g\nRc c com 1g\nRd d com 1g\nR0 com 0 1\n\
             X1 {BYJ}\n.tran 0 {time}\n"
        ));
        last(&data, "V(x1:angle)")
    };
    let step = 5.625 / 64.0;
    let held = pushed(34.3e-3, 0.5);
    assert!(held.abs() < step, "{held}");
    // Twice as much turns it at once.
    let turned = pushed(68.6e-3, 20e-3);
    assert!(turned.abs() > 10.0 * step, "{turned}");
}

/// The generic one's defaults are the 28BYJ-48's, to the last bit.
#[test]
fn the_generic_unipolar_stepper_starts_as_a_28byj48() {
    let at = steady(20, 400.0);
    assert_eq!(
        half_steps(BYJ, &at),
        half_steps("a b c d com com stepper_unipolar", &at)
    );
}

// ------------------------------------------------------------------ the ULN2003A

/// SLRS027T, typical: VCE(sat) at three currents, the input current at 3.85 V and the clamp
/// diode at 350 mA. An output with its input open or low is off.
#[test]
fn the_uln2003a_has_its_datasheets_voltages() {
    let ic = |input: &str, rest: &str| {
        run(&format!(
            "u\nV1 in 0 {input}\nX1 in 0 0 0 0 0 open 0 com o7 o6 o5 o4 o3 o2 out uln2003a\n{rest}\n.op\n"
        ))
    };
    for (ma, volts) in [(100.0, 0.9), (200.0, 1.0), (350.0, 1.2)] {
        let data = ic("5", &format!("VC com 0 12\nI1 0 out {ma}m"));
        near("VCE(sat)", last(&data, "V(out)"), volts, 1e-3);
    }
    let data = ic("3.85", "VC com 0 12\nR1 com out 1k");
    near("input", -last(&data, "I(V1)"), 0.93e-3, 0.01);
    let data = ic("0", "VC com 0 12\nI1 0 out 350m");
    near("clamp", last(&data, "V(out)") - 12.0, 1.7, 0.01);
    let data = ic("0.8", "VC com 0 12\nR1 com out 1k\nR7 com o7 1k");
    assert!(last(&data, "V(out)") > 11.9 && last(&data, "V(o7)") > 11.9);
}
