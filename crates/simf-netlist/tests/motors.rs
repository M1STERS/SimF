//! The motors, the servos and the L298N: against closed forms, the energy they take and
//! their datasheets.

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

fn op(data: &Dataset, name: &str) -> f64 {
    values(data, name)[0]
}

fn times(data: &Dataset) -> &[f64] {
    &data.axis.as_ref().unwrap().values
}

/// The value of `name` at the time `t`, on the line between the points round it.
fn at(data: &Dataset, name: &str, t: f64) -> f64 {
    let (x, y) = (times(data), values(data, name));
    let k = x.partition_point(|&x| x < t).clamp(1, x.len() - 1);
    y[k - 1] + (y[k] - y[k - 1]) * (t - x[k - 1]) / (x[k] - x[k - 1])
}

/// The integral of `f` of the points' numbers over the run, by trapezoids.
fn integral(data: &Dataset, f: impl Fn(usize) -> f64) -> f64 {
    let t = times(data);
    (1..t.len())
        .map(|k| (t[k] - t[k - 1]) * (f(k) + f(k - 1)) / 2.0)
        .sum()
}

fn near(what: &str, found: f64, wanted: f64, relative: f64) {
    assert!(
        (found - wanted).abs() <= relative * wanted.abs(),
        "{what}: {found}, expected {wanted} within {relative}"
    );
}

// ---------------------------------------------------------------- the DC motor

/// The motor's own rad/s for one turn a minute of the shaft.
const W: f64 = 48.0 * PI / 30.0;
const K: f64 = 4.214e-3;
const R: f64 = 3.75;
const J: f64 = 0.17e-6;

/// Adafruit product 3777 (4-30-18), as measured at 3, 4.5 and 6 V.
#[test]
fn the_default_motor_runs_and_stalls_as_its_sheet_measured() {
    for (v, amperes, rpm, within) in [
        (3.0, 0.150, 120.0, 0.05),
        (4.5, 0.155, 185.0, 0.005),
        (6.0, 0.160, 250.0, 0.05),
    ] {
        let free = run(&format!("m\nV1 a 0 {v}\nX1 a 0 dc_motor\n.op\n"));
        near("speed", op(&free, "V(x1:speed)"), rpm, within);
        near("current", op(&free, "I(X1:coil)"), amperes, 0.01);
        // Turned round, it turns the other way as fast.
        let back = run(&format!("m\nV1 a 0 {v}\nX1 0 a dc_motor\n.op\n"));
        near(
            "back",
            op(&back, "V(x1:speed)"),
            -op(&free, "V(x1:speed)"),
            1e-9,
        );
    }
    let stalled = run("m\nV1 a 0 4.5\nX1 a 0 dc_motor load=1 tload=1\n.op\n");
    near("stall", op(&stalled, "I(X1:coil)"), 1.2, 0.005);
    assert!(op(&stalled, "V(x1:speed)") < 0.5, "it stands");
}

/// The load's torque on the shaft is the motor's, less its own friction, times the gear.
#[test]
fn a_loaded_motor_slows_by_the_torque() {
    let data = run("m\nV1 a 0 6\nX1 a 0 dc_motor load=0.5 tload=0.2 drag=0\n.op\n");
    let i = (0.5 * 0.2 / 48.0 + 0.593e-3) / K;
    near("current", op(&data, "I(X1:coil)"), i, 1e-6);
    near(
        "speed",
        op(&data, "V(x1:speed)"),
        (6.0 - i * R) / K / W,
        1e-6,
    );
}

/// With no friction and almost no inductance it starts as `V/K · (1 − e^(−t/τ))`, with
/// `τ = J·R/K²`; held still, its current rises as `V/R · (1 − e^(−t·R/L))`.
#[test]
fn it_starts_with_its_two_time_constants() {
    let tau = J * R / (K * K);
    let data = run(&format!(
        "m\nV1 a 0 PWL(0 0 1u 6)\nX1 a 0 dc_motor friction=0 drag=0 l=1u\n.tran 0 {} 0 {}\n",
        5.0 * tau,
        tau / 200.0
    ));
    for n in [0.2, 0.5, 1.0, 2.0, 4.0] {
        let wanted = 6.0 / K / W * (1.0 - f64::exp(-n));
        near("speed", at(&data, "V(x1:speed)", n * tau), wanted, 2e-3);
    }
    let tau = 1.5e-3 / R;
    let data = run(&format!(
        "m\nV1 a 0 PWL(0 0 1n 6)\nX1 a 0 dc_motor j=1\n.tran 0 {} 0 {}\n",
        5.0 * tau,
        tau / 200.0
    ));
    for n in [0.2, 0.5, 1.0, 2.0, 4.0] {
        let wanted = 6.0 / R * (1.0 - f64::exp(-n));
        near("current", at(&data, "I(X1:coil)", n * tau), wanted, 2e-3);
    }
}

/// All the energy the supply gave is heat in the winding, heat of the friction, or still in
/// the rotor and the coil.
#[test]
fn the_energy_it_takes_is_heat_and_motion() {
    let data = run("m\nV1 a 0 PWL(0 0 1m 6)\nX1 a 0 dc_motor load=0.2\n.tran 0 60m 0 20u\n");
    let (v, i) = (values(&data, "V(a)"), values(&data, "I(X1:coil)"));
    let speed = values(&data, "V(x1:speed)");
    let given = integral(&data, |k| v[k] * i[k]);
    let heat = integral(&data, |k| i[k] * i[k] * R);
    let brake = 0.593e-3 + 0.2 * 0.3 / 48.0;
    let rubbed = integral(&data, |k| {
        let w = speed[k] * W;
        (brake * w.tanh() + 64.5e-9 * w) * w
    });
    let (i, w) = (i[i.len() - 1], speed[speed.len() - 1] * W);
    let kept = J * w * w / 2.0 + 1.5e-3 * i * i / 2.0;
    assert!(kept > 0.1 * given, "the balance needs its moving part");
    near("energy", heat + rubbed + kept, given, 1e-3);
}

/// Let go, it is a generator: its terminals show `K·w` while the friction slows it by
/// `friction/J`.
#[test]
fn let_go_it_coasts_and_gives_voltage() {
    let data = run(
        "m\nV1 s 0 PWL(0 0 1m 6 300m 6 300.01m 0)\nD1 s a d\nX1 a 0 dc_motor drag=0\n.model d D\n.tran 0 400m 0 0.2m\n",
    );
    let w = |t: f64| at(&data, "V(x1:speed)", t) * W;
    near("voltage", at(&data, "V(a)", 0.32), K * w(0.32), 1e-3);
    let slowing = (w(0.32) - w(0.40)) / 0.08;
    near("slowing", slowing, 0.593e-3 / J, 2e-3);
}

// ---------------------------------------------------------------- the L298N

/// The IC with 12 V and 5 V, its bridge A set by these levels, and `load` on its outputs.
fn bridge(en: f64, in1: f64, in2: f64, load: &str) -> Dataset {
    run(&format!(
        "b\nVS vs 0 12\nVL vss 0 5\nVE en 0 {en}\nV1 in1 0 {in1}\nV2 in2 0 {in2}\n\
         X1 0 a b vs in1 en in2 0 vss 0 0 0 c d 0 l298n\n{load}\n.op\n"
    ))
}

/// DS0218 Rev 5: Table 4's typical drops at 1 A and 2 A exactly, and the points of Fig. 3
/// round them within 0.21 V (the part's file says why its curve is not the figure's).
#[test]
fn each_output_drops_what_the_datasheet_says() {
    for (amperes, upper, lower, volts) in [
        (0.8, 1.27, 1.10, 0.21),
        (1.0, 1.35, 1.2, 1e-3),
        (1.6, 1.70, 1.5, 0.21),
        (2.0, 2.0, 1.7, 1e-3),
        (2.4, 2.4, 2.02, 0.21),
    ] {
        let high = bridge(5.0, 5.0, 0.0, &format!("I1 a 0 {amperes}"));
        let low = bridge(5.0, 0.0, 0.0, &format!("I1 0 a {amperes}"));
        for (found, wanted) in [(12.0 - op(&high, "V(a)"), upper), (op(&low, "V(a)"), lower)] {
            assert!(
                (found - wanted).abs() < volts,
                "{amperes} A: {found} {wanted}"
            );
        }
    }
}

/// A motor under a PWM on ENA, sent the other way at full speed: the run used to stop where
/// the bridge opened on the motor's small current ("time step too small").
#[test]
fn a_motor_is_reversed_under_a_pwm() {
    for on in ["0.3m", "0.8m", "0.9m"] {
        let data = run(&format!(
            "r\nVS vs 0 7.4\nVE ena 0 PULSE(0 5 1m 1u 1u {on} 1.024m)\n\
             V1 in1 0 PULSE(5 0 0.1 1u 1u 10 20)\nV2 in2 0 PULSE(0 5 0.10001 1u 1u 10 20)\n\
             X1 vs 0 v5 ena in1 in2 0 0 0 a b c d l298n_module\nX2 a b dc_motor\n\
             .save V(x2:speed)\n.tran 0 0.25\n"
        ));
        let (before, after) = (at(&data, "V(x2:speed)", 0.1), last(&data, "V(x2:speed)"));
        assert!(before > 5.0 && after < -5.0, "{on}: {before} {after}");
    }
}

/// Table 5: forward, reverse, both alike (fast stop), and free with the enable low. The
/// inputs switch by 1.5 V and 2.3 V, and the supplies give Table 4's currents.
#[test]
fn the_bridge_obeys_its_inputs() {
    let across = |en, one, two| {
        let data = bridge(en, one, two, "R1 a b 10");
        op(&data, "V(a)") - op(&data, "V(b)")
    };
    // From 10 mA to 1 A the two drops are 2.55 V + 1.1616 Ω · (i − 1 A), the part's own
    // lines through Table 4's points, so 12 V = 10 Ω · i + drops gives i = 0.95072 A.
    near("forward", across(5.0, 5.0, 0.0), 9.5072, 1e-3);
    near(
        "reverse",
        across(5.0, 0.0, 5.0),
        -across(5.0, 5.0, 0.0),
        1e-9,
    );
    for (one, two) in [(5.0, 5.0), (0.0, 0.0)] {
        assert!(across(5.0, one, two).abs() < 1e-6);
    }
    assert!(across(0.0, 5.0, 0.0).abs() < 1e-6);
    assert!(across(1.4, 5.0, 0.0).abs() < 1e-6, "1.4 V is low");
    near("2.4 V", across(2.4, 2.4, 0.0), across(5.0, 5.0, 0.0), 1e-6);
    for (en, input, vs, vss) in [
        (0.0, 0.0, 4e-3, 6e-3),
        (5.0, 0.0, 13e-3, 24e-3),
        (5.0, 5.0, 50e-3, 7e-3),
    ] {
        let data = run(&format!(
            "q\nVS vs 0 12\nVL vss 0 5\nVE en 0 {en}\nV1 in 0 {input}\n\
             X1 0 a b vs in en in 0 vss in en in c d 0 l298n\n.op\n"
        ));
        near("VS", -op(&data, "I(VS)"), vs, 0.005);
        near("VSS", -op(&data, "I(VL)"), vss, 0.005);
    }
    // 30 µA into an input at VSS − 0.6 V.
    let data = bridge(5.0, 4.4, 0.0, "");
    near("input", -op(&data, "I(V1)"), 30e-6, 0.03);
}

/// An input between the two levels keeps the state it had.
#[test]
fn an_input_has_hysteresis() {
    let data = run("h\nVS vs 0 12\nVL vss 0 5\nV1 in 0 PWL(0 0 10m 5 20m 0)\n\
         X1 0 a b vs in vss 0 0 vss 0 0 0 c d 0 l298n\nR1 a 0 100\n.tran 0 20m\n");
    let (t, v) = (times(&data), values(&data, "V(a)"));
    let up = t[v.iter().position(|&v| v > 6.0).unwrap()];
    let down = t[v.iter().rposition(|&v| v > 6.0).unwrap()];
    near("up", up, 2.3 / 5.0 * 10e-3, 0.01);
    near("down", 20e-3 - down, 1.5 / 5.0 * 10e-3, 0.01);
}

/// The load's current comes out of the sense pin, and without its logic supply the IC
/// drives nothing; nor does it stop the simulation with its supplies left open.
#[test]
fn the_sense_pin_and_the_logic_supply_do_their_part() {
    let data = run(
        "s\nVS vs 0 12\nVL vss 0 5\nX1 sa a b vs vss vss 0 0 vss 0 0 0 c d 0 l298n\nR1 a b 10\nRS sa 0 0.5\n.op\n",
    );
    let load = (op(&data, "V(a)") - op(&data, "V(b)")) / 10.0;
    assert!(load > 0.8);
    near("sense", op(&data, "V(sa)") / 0.5, load, 1e-3);
    let data = run(
        "s\nVS vs 0 12\nV5 in 0 5\nX1 0 a b vs in in 0 0 vss 0 0 0 c d 0 l298n\nR1 a b 10\n.op\n",
    );
    assert!((op(&data, "V(a)") - op(&data, "V(b)")).abs() < 1e-3);
    run("s\nV5 in 0 5\nX1 0 a b vs in in 0 0 vss 0 0 0 c d 0 l298n\nR1 a b 10\n.op\n");
    run("s\nV5 in 0 5\nX1 vs 0 v5 ea in 0 0 0 eb a b c d l298n_module\n.op\n");
    run("s\nV5 in 0 5\nX1 in vcc 0 sg90\nX2 in vcd 0 servo\nX3 m n dc_motor\nR3 m 0 1Meg\n.op\n");
}

/// The board: 5 V from its regulator, a bridge that is on with nothing on ENA, and off with
/// ENA held low; the motor turns either way.
#[test]
fn the_board_turns_a_motor_both_ways() {
    let board = |ena: &str, one: f64, two: f64| {
        run(&format!(
            "d\nVS vs 0 7.4\nV1 in1 0 {one}\nV2 in2 0 {two}\n{ena}\n\
             X1 vs 0 v5 ena in1 in2 0 0 enb a b c d l298n_module\nX2 a b dc_motor\n.op\n"
        ))
    };
    let forward = board("", 5.0, 0.0);
    near("5 V", op(&forward, "V(v5)"), 5.0, 0.01);
    let rpm = op(&forward, "V(x2:speed)");
    // 7.4 V less two drops of about 0.8 V: near what 5.7 V give.
    assert!((200.0..250.0).contains(&rpm), "{rpm}");
    near("back", op(&board("", 0.0, 5.0), "V(x2:speed)"), -rpm, 1e-6);
    assert!(op(&board("VE ena 0 0", 5.0, 0.0), "V(x2:speed)").abs() < 1.0);
    near(
        "5 V on ENA",
        op(&board("VE ena 0 5", 5.0, 0.0), "V(x2:speed)"),
        rpm,
        1e-3,
    );
}

/// When the bridge opens, the winding's current goes on through the diodes: no output
/// leaves the supplies by more than a diode. Both inputs alike stop the motor sooner than
/// letting it go (Table 5).
#[test]
fn the_board_stops_a_motor_fast_or_free() {
    let stop = |ena: &str, one: &str| {
        run(&format!(
            "d\nVS vs 0 7.4\nVE ena 0 {ena}\nV1 in1 0 {one}\n\
             X1 vs 0 v5 ena in1 0 0 0 enb a b c d l298n_module\nX2 a b dc_motor\n.tran 0 260m 0 0.1m\n"
        ))
    };
    let free = stop("PWL(0 5 200m 5 200.001m 0)", "5");
    let fast = stop("5", "PWL(0 5 200m 5 200.001m 0)");
    let rpm = |d: &Dataset, t: f64| at(d, "V(x2:speed)", t);
    near("alike before", rpm(&free, 0.199), rpm(&fast, 0.199), 1e-6);
    assert!(
        rpm(&fast, 0.26) < 0.7 * rpm(&free, 0.26),
        "{} {}",
        rpm(&fast, 0.26),
        rpm(&free, 0.26)
    );
    let mut turned_over = false;
    for name in ["V(a)", "V(b)"] {
        for &v in values(&free, name) {
            assert!((-1.2..=7.4 + 1.2).contains(&v), "{name} {v}");
            turned_over |= v > 7.4 + 0.3;
        }
    }
    assert!(turned_over, "the current went back into the supply");
}

// ---------------------------------------------------------------- the servos

/// A servo `part` on 5 V, with pulses of `width` every 20 ms; its angle after `t`.
fn servo(part: &str, width: &str, t: f64) -> Dataset {
    run(&format!(
        "v\nVCC vcc 0 5\nVP sig 0 PULSE(0 5 1m 1n 1n {width} 20m)\nX1 sig vcc 0 {part}\n.tran 0 {t}\n"
    ))
}

fn last(data: &Dataset, name: &str) -> f64 {
    *values(data, name).last().unwrap()
}

/// 500 to 2400 µs are 0 to 180 degrees (the SG90's sheet); a longer or a shorter pulse
/// stops at the end.
#[test]
fn an_sg90_goes_to_the_angle_of_its_pulse() {
    for (us, angle) in [
        (500.0, 0.0),
        (544.0, 180.0 * 44.0 / 1900.0),
        (1450.0, 90.0),
        (1500.0, 180.0 * 1000.0 / 1900.0),
        (2400.0, 180.0),
        (2800.0, 180.0),
        (300.0, 0.0),
    ] {
        let end = last(&servo("sg90", &format!("{us}u"), 0.4), "V(x1:angle)");
        assert!((end - angle).abs() < 0.1, "{us} µs: {end}, not {angle}");
    }
}

/// From 90 to 180 degrees: 60 degrees take 0.1 s, twice that with half the stalling load,
/// for ever with all of it, or with no supply.
#[test]
fn an_sg90_turns_at_its_speed() {
    let time = |part: &str| {
        let data = servo(part, "2400u", 0.5);
        let (t, a) = (times(&data), values(&data, "V(x1:angle)"));
        let when = |angle: f64| a.iter().position(|&a| a > angle).map(|k| t[k]);
        Some(when(160.0)? - when(100.0)?)
    };
    near("60 degrees", time("sg90").unwrap(), 0.1, 0.03);
    near("loaded", time("sg90 load=0.5").unwrap(), 0.2, 0.03);
    assert_eq!(time("sg90 load=1"), None);
    let data = run(
        "v\nVCC vcc 0 0\nVP sig 0 PULSE(0 5 1m 1n 1n 2400u 20m)\nX1 sig vcc 0 sg90\n.tran 0 0.3\n",
    );
    assert!((last(&data, "V(x1:angle)") - 90.0).abs() < 0.01);
}

/// The pulses go on 8 µs longer, which is in the 10 µs dead band, or 30 µs longer.
#[test]
fn a_change_within_the_dead_band_is_not_obeyed() {
    let angle = |part: &str, more: f64| {
        let mut wave = String::from("0 0");
        for k in 0..12 {
            let start = 1e-3 + 20e-3 * f64::from(k);
            let width = 1450e-6 + if k < 6 { 0.0 } else { more };
            wave += &format!(
                " {start} 0 {} 5 {} 5 {} 0",
                start + 1e-9,
                start + width,
                start + width + 1e-9
            );
        }
        let data = run(&format!(
            "v\nVCC vcc 0 5\nVP sig 0 PWL({wave})\nX1 sig vcc 0 {part}\n.tran 0 0.24\n"
        ));
        last(&data, "V(x1:angle)")
    };
    let wanted = 90.0 + 180.0 * 30.0 / 1900.0;
    // The generic one's is 5 µs, and its range 1 to 2 ms.
    for (part, more, wanted, near) in [
        ("sg90", 8e-6, 90.0, 0.02),
        ("sg90", 30e-6, wanted, 0.1),
        ("servo", 4e-6, 81.0, 0.02),
        ("servo", 8e-6, 81.0 + 180.0 * 8.0 / 1000.0, 0.1),
    ] {
        let found = angle(part, more);
        assert!((found - wanted).abs() < near, "{part} {more}: {found}");
    }
}

/// The generic servo set as the SG90 is the SG90, to the last bit; and it has what range
/// it is given. Its supply current is that at rest, then turning.
#[test]
fn the_generic_servo_is_set_by_its_parameters() {
    let same = "servo range=180 shortest=500u longest=2400u slew=0.1 deadband=10u idle=10m moving=100m stall=650m";
    for load in ["", " load=0.3"] {
        let of = |part: &str| servo(&format!("{part}{load}"), "2m", 0.3);
        let (one, two) = (of("sg90"), of(same));
        for name in ["V(x1:angle)", "I(VCC)"] {
            assert_eq!(values(&one, name), values(&two, name), "{name}");
        }
    }
    let wide = servo("servo range=270 shortest=500u longest=2500u", "2m", 0.8);
    assert!((last(&wide, "V(x1:angle)") - 202.5).abs() < 0.1);
    let data = servo("sg90", "2400u", 0.5);
    near("turning", -at(&data, "I(VCC)", 0.06), 0.110, 1e-3);
    near("at rest", -last(&data, "I(VCC)"), 0.010, 0.02);
}

/// A servo whose two pulses are the same goes to one end or the other, and does not divide by
/// zero.
#[test]
fn a_servo_may_have_one_pulse_for_both_ends() {
    let part = "servo shortest=1.5m longest=1.5m";
    assert!((last(&servo(part, "1.6m", 1.5), "V(x1:angle)") - 180.0).abs() < 0.5);
    assert!(last(&servo(part, "1.4m", 1.5), "V(x1:angle)").abs() < 0.5);
}
