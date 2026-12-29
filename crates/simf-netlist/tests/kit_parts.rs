//! The parts of the usual kits: buzzers, knobs, switches, lights, drivers and the modules with a
//! comparator, each against its document's figures or a closed form.

use simf_core::Dataset;
use simf_netlist::{ParseOptions, RunSettings, parse, parse_with, prepare, simulate};

fn run(netlist: &str) -> Dataset {
    let parsed = parse(netlist).unwrap_or_else(|e| panic!("{e}\n{netlist}"));
    let mut out = simulate(&parsed).unwrap_or_else(|e| panic!("{e}\n{netlist}"));
    assert!(out.warnings.is_empty(), "{:?}\n{netlist}", out.warnings);
    out.runs.remove(0).datasets.remove(0)
}

/// `name` at the operating point of `parts`.
fn op(parts: &str, name: &str) -> f64 {
    let data = run(&format!("t\n{parts}\n.op\n"));
    data.signal(name)
        .unwrap_or_else(|| panic!("no {name}"))
        .values[0]
}

/// A run in which live parameters of X1 are changed, as a person does: (when, which, to what). A
/// rule sees a change at the next point of the run, 5 ms later at most.
fn worked(parts: &str, until: f64, changes: &[(f64, &str, f64)]) -> Dataset {
    let names: std::collections::BTreeSet<_> = changes.iter().map(|c| c.1).collect();
    let live = names.iter().map(|name| format!("x1.{name}")).collect();
    let options = ParseOptions {
        live,
        ..ParseOptions::default()
    };
    let text = format!("t\n{parts}\n.tran 0 {until} 0 5m\n");
    let netlist = parse_with(&text, std::path::Path::new("."), &options).unwrap();
    let mut sim = prepare(&netlist, &RunSettings::default()).unwrap();
    let mut run = sim.begin_transient(&netlist.transient().unwrap()).unwrap();
    let mut points = run.take_points();
    let ends = changes.iter().map(|c| c.0).chain([until]);
    for (k, end) in ends.enumerate() {
        sim.advance(&mut run, end).unwrap();
        let more = run.take_points();
        let times = more.axis.unwrap().values;
        points.axis.as_mut().unwrap().values.extend(times);
        for (into, from) in points.signals.iter_mut().zip(more.signals) {
            into.values.extend(from.values);
        }
        if let Some(&(_, name, value)) = changes.get(k) {
            let parameter = netlist.live_parameter(&format!("x1.{name}")).unwrap();
            parameter.set(&mut sim, &mut run, value).unwrap();
        }
    }
    points
}

fn at(data: &Dataset, name: &str, time: f64) -> f64 {
    let t = &data.axis.as_ref().unwrap().values;
    let v = data.signal(name).unwrap_or_else(|| panic!("no {name}"));
    let k = t.partition_point(|&t| t < time).clamp(1, t.len() - 1);
    let (a, b) = (v.values[k - 1], v.values[k]);
    match t[k] > t[k - 1] {
        true => a + (b - a) * (time - t[k - 1]) / (t[k] - t[k - 1]),
        false => b,
    }
}

/// When `name` crosses `level`, and whether upwards.
fn edges(data: &Dataset, name: &str, level: f64) -> Vec<(f64, bool)> {
    let t = &data.axis.as_ref().unwrap().values;
    let v = &data.signal(name).unwrap().values;
    (1..v.len())
        .filter(|&k| (v[k - 1] < level) != (v[k] < level))
        .map(|k| (t[k], v[k] >= level))
        .collect()
}

fn near(what: &str, found: f64, wanted: f64, within: f64) {
    assert!(
        (found - wanted).abs() <= within,
        "{what}: {found}, not {wanted}"
    );
}

/// TMB12A05, p. 2: 3 to 7 V, 30 mA at most (at its 5 V), 2400 Hz.
#[test]
fn an_active_buzzer_sounds_from_3_v() {
    let hertz = |volts: f64| {
        op(
            &format!("V1 a 0 {volts}\nX1 a 0 buzzer_active"),
            "V(x1:hertz)",
        )
    };
    assert_eq!(
        [hertz(-5.0), hertz(2.9), hertz(3.1), hertz(5.0)],
        [0.0, 0.0, 2400.0, 2400.0]
    );
    near(
        "its current",
        -op("V1 a 0 5\nX1 a 0 buzzer_active", "I(v1)"),
        30e-3,
        0.1e-3,
    );
}

/// CEM-1203(42): 42 Ω. The tone is that of the source, whatever its shape and duty.
#[test]
fn a_passive_buzzer_tells_the_tone_it_gets() {
    let data = run(
        "t\nV1 pin 0 PULSE(0 5 1m 1u 1u 0.2m 2.2727m)\nR1 pin a 100\n\
                    X1 a 0 buzzer_passive\n.tran 0 20m 0 20u\n",
    );
    near("440 Hz", at(&data, "V(x1:hertz)", 15e-3), 440.0, 0.5);
    near(
        "its divider",
        at(&data, "V(a)", 1.1e-3),
        5.0 * 42.0 / 142.0,
        1e-3,
    );
    let data = run("t\nV1 a 0 SIN(0 3 2048 0 0 0 40)\nX1 a 0 buzzer_passive\n.tran 0 90m 0 20u\n");
    near("2048 Hz", at(&data, "V(x1:hertz)", 15e-3), 2048.0, 5.0);
    // The last rise is at some 19 ms: 50 ms later there is no sound.
    assert!(at(&data, "V(x1:hertz)", 60e-3) > 2000.0);
    assert_eq!(at(&data, "V(x1:hertz)", 75e-3), 0.0);
}

/// HC-SR501: 3.3 V for the time set, then 3 s with no detection; the jumper's two ways.
#[test]
fn a_motion_sensor_keeps_its_times() {
    let part = |more: &str| format!("V1 vcc 0 5\nX1 vcc out 0 pir_sensor {more}\nR1 out 0 1Meg");
    // Seen from 1 s to 2 s, then again from 5 s to 5.5 s.
    let seen = [
        (1.0, "motion", 1.0),
        (2.0, "motion", 0.0),
        (5.0, "motion", 1.0),
        (5.5, "motion", 0.0),
    ];
    let times = |more: &str| -> Vec<f64> {
        let data = worked(&part(more), 14.0, &seen);
        edges(&data, "V(out)", 1.6).iter().map(|e| e.0).collect()
    };
    let close = |found: Vec<f64>, wanted: &[f64]| {
        assert_eq!(found.len(), wanted.len(), "{found:?}");
        for (f, w) in found.iter().zip(wanted) {
            near("an edge", *f, *w, 6e-3);
        }
    };
    // Single: 5 s from the first motion. Repeat: 5 s from the end of the last.
    close(times("trigger=single"), &[1.0, 6.0]);
    close(times("trigger=repeat"), &[1.0, 10.5]);
    // 4 s from the first end at 6 s of `repeat`: at 5 s it is still on.
    close(times("trigger=repeat delay=3"), &[1.0, 5.0]);
    // Moving on and on: `single` rests 3 s and goes on again.
    let data = worked(
        &part("trigger=single delay=3"),
        8.0,
        &[(1.0, "motion", 1.0)],
    );
    close(
        edges(&data, "V(out)", 1.6).iter().map(|e| e.0).collect(),
        &[1.0, 4.0, 7.0],
    );
    near("high", at(&data, "V(out)", 2.0), 3.3, 0.01);
    // Nothing is seen while it starts.
    let data = worked(&part("warmup=2 delay=3"), 4.0, &[(0.5, "motion", 1.0)]);
    close(
        edges(&data, "V(out)", 1.6).iter().map(|e| e.0).collect(),
        &[2.0],
    );
}

#[test]
fn a_joystick_divides_its_supply() {
    let v = |more: &str, name: &str| {
        op(
            &format!("V1 vcc 0 5\nR1 vcc sw 10k\nX1 0 vcc x y sw joystick {more}"),
            name,
        )
    };
    near("let go", v("", "V(x)"), 2.5, 1e-6);
    near("half right", v("x=0.5", "V(x)"), 3.75, 1e-6);
    near("half right", v("x=0.5", "V(y)"), 2.5, 1e-6);
    near("down", v("y=-1", "V(y)"), 0.0, 1e-5);
    near("not pressed", v("", "V(sw)"), 5.0, 1e-3);
    near("pressed", v("pressed=1", "V(sw)"), 0.0, 1e-3);
    // Two tracks of 10 kΩ.
    near("its current", v("", "I(v1)"), -1e-3, 1e-8);
}

/// Bourns: the two contacts, a quarter of a cycle apart; 20 steps in a turn, as assumed;
/// Joy-IT: CLK changes first when it turns clockwise.
#[test]
fn an_encoder_turns_step_by_step() {
    let part = "V1 vcc 0 5\nX1 clk dt sw vcc 0 rotary_encoder\nR1 vcc sw 10k";
    let turned =
        |key: &str, from: f64, to: f64| worked(part, 1.0, &[(from, key, 1.0), (to, key, 0.0)]);
    for (key, first, second, angle) in [
        ("right", "V(clk)", "V(dt)", 18.0),
        ("left", "V(dt)", "V(clk)", -18.0),
    ] {
        // A click of 60 ms: one step, and both contacts open again.
        let data = turned(key, 0.1, 0.16);
        let (a, b) = (edges(&data, first, 2.5), edges(&data, second, 2.5));
        assert_eq!((a.len(), b.len()), (2, 2), "{key}");
        assert!(!a[0].1 && a[1].1 && !b[0].1 && b[1].1, "{key}");
        for (edge, wanted) in [a[0], b[0], a[1], b[1]]
            .iter()
            .zip([0.0, 2.5e-3, 5e-3, 7.5e-3])
        {
            // (The first comes with the first point after the click, within 1 ms here.)
            near(key, edge.0, a[0].0 + wanted, 1e-5);
        }
        near(key, a[0].0, 0.1, 1e-3);
        near(key, at(&data, "V(x1:angle)", 0.9), angle, 1e-9);
    }
    // Held: the second step after 0.3 s, then one each 77.5 ms or so.
    let held = at(&turned("right", 0.1, 0.95), "V(x1:angle)", 0.99) / 18.0;
    assert_eq!(held, held.round());
    assert!((7.0..=9.0).contains(&held), "{held}");
    // Clicks that follow each other fast are each a step.
    let clicks: Vec<_> = (0..5)
        .flat_map(|k| {
            let t = 0.1 + 0.1 * f64::from(k);
            [(t, "right", 1.0), (t + 0.04, "right", 0.0)]
        })
        .collect();
    near(
        "five clicks",
        at(&worked(part, 1.0, &clicks), "V(x1:angle)", 0.9),
        90.0,
        1e-9,
    );
    // A click so short that it ends before the step does is a step too.
    near(
        "a tap",
        at(&turned("left", 0.1, 0.101), "V(x1:angle)", 0.9),
        -18.0,
        1e-9,
    );
}

/// The sheet's RGB page: 2.0 V red, 3.2 V green and 3.1 V blue at 20 mA. DC-10SEKWA, p. 2: 2.0 V at 10 mA.
#[test]
fn lights_drop_their_volts() {
    for (pin, volts) in [("r", 2.0), ("g", 3.2), ("b", 3.1)] {
        let v = op(
            &format!("I1 0 {pin} 20m\nX1 r g b 0 rgb_led\nR1 r 0 1T\nR2 g 0 1T\nR3 b 0 1T"),
            &format!("V({pin})"),
        );
        near(pin, v, volts, 2e-3);
        let v = op(
            &format!(
                "V1 vcc 0 5\nI1 {pin} 0 20m\nX1 r g b vcc rgb_led common=anode\nR1 r vcc 1T\nR2 g vcc 1T\nR3 b vcc 1T"
            ),
            &format!("V({pin})"),
        );
        near(pin, v, 5.0 - volts, 2e-3);
    }
    let ends = |name: &str| (1..=10).map(|k| format!("{name}{k} ")).collect::<String>();
    let bar = format!("X1 {}{}led_bar_10\n", ends("a"), ends("k"));
    let grounds: String = (1..=10)
        .map(|k| format!("Rk{k} k{k} 0 {k}\nRa{k} a{k} 0 1T\n"))
        .collect();
    for k in [1, 4, 10] {
        // Each pair of pins is one light: the current comes out where it should.
        let data = run(&format!("t\nI1 0 a{k} 10m\n{bar}{grounds}.op\n"));
        let v = |n: &str| data.signal(n).unwrap().values[0];
        near(
            "its light",
            v(&format!("V(a{k})")) - v(&format!("V(k{k})")),
            2.0,
            2e-3,
        );
        near(
            "its cathode",
            v(&format!("V(k{k})")),
            10e-3 * f64::from(k),
            1e-6,
        );
    }
}

#[test]
fn each_dip_switch_joins_its_two_pins() {
    let ends = |name: &str| (1..=8).map(|k| format!("{name}{k} ")).collect::<String>();
    let loads: String = (1..=8)
        .map(|k| format!("R{k} b{k} 0 1k\nV{k} a{k} 0 {k}\n"))
        .collect();
    for on in [1, 5, 8] {
        let parts = format!("X1 {}{}dip_switch_8 s{on}=1\n{loads}", ends("a"), ends("b"));
        for k in 1..=8 {
            let wanted = if k == on { f64::from(k) } else { 0.0 };
            near("an output", op(&parts, &format!("V(b{k})")), wanted, 1e-3);
        }
    }
}

/// Handson's circuit: a low IN works it, at 5 V; and SRD-05VDC-SL-C: 71.4 mA in its coil.
#[test]
fn a_relay_module_follows_its_input() {
    let out = |volts: f64, input: &str, more: &str, name: &str| {
        op(
            &format!(
                "V1 vcc 0 {volts}\n{input}\nV2 com 0 9\nR1 no 0 1k\nR2 nc 0 1k\n\
                      X1 vcc 0 in com no nc relay_module {more}"
            ),
            name,
        )
    };
    // Low works it; 5 V, 3.3 V and nothing do not.
    for (input, on) in [
        ("V3 in 0 0", true),
        ("V3 in 0 5", false),
        ("V3 in 0 3.3", false),
        ("R3 in 0 1T", false),
    ] {
        near(
            input,
            out(5.0, input, "", "V(no)"),
            if on { 9.0 } else { 0.0 },
            0.01,
        );
        near(
            input,
            out(5.0, input, "", "V(nc)"),
            if on { 0.0 } else { 9.0 },
            0.01,
        );
    }
    for (input, on) in [
        ("V3 in 0 0", false),
        ("V3 in 0 5", true),
        ("V3 in 0 3.3", true),
        ("R3 in 0 1T", false),
    ] {
        near(
            input,
            out(5.0, input, "trigger=high", "V(no)"),
            if on { 9.0 } else { 0.0 },
            0.01,
        );
    }
    let coil = -out(5.0, "V3 in 0 0", "", "I(v1)");
    assert!((68e-3..85e-3).contains(&coil), "{coil}");
    // 75 % of 5 V pulls it in at most: 3.3 V do not.
    near("at 3.3 V", out(3.3, "V3 in 0 0", "", "V(no)"), 0.0, 0.01);
}

/// `n` pulses for STEP from 1 ms, one each `every` seconds.
fn stepper(settings: [u8; 3], dir: u8, steps: usize) -> Dataset {
    let [m1, m2, m3] = settings.map(|m| if m == 1 { "vdd" } else { "0" });
    let dir = if dir == 1 { "vdd" } else { "0" };
    run(&format!(
        "t\nVdd vdd 0 5\nVm vmot 0 12\nVs step 0 PULSE(0 5 1m 1u 1u 0.1m 1m {steps})\n\
         X1 0 {m1} {m2} {m3} rst rst step {dir} vmot 0 b2 b1 a1 a2 vdd a4988\n\
         Va a1 a 0\nRa a a2 1\nVb b1 b 0\nRb b b2 1\n.tran 0 {}m 0 20u\n",
        steps + 1
    ))
}

/// Table 2, "home at 45 degrees, DIR high": some of its places, the angle against the percents.
#[test]
fn an_a4988_goes_through_its_table() {
    let table = [
        (45.0, 70.71, 70.71),
        (50.6, 63.44, 77.30),
        (56.3, 55.56, 83.15),
        (67.5, 38.27, 92.39),
        (90.0, 0.0, 100.0),
        (135.0, -70.71, 70.71),
        (180.0, -100.0, 0.0),
        (225.0, -70.71, -70.71),
        (270.0, 0.0, -100.0),
        (315.0, 70.71, -70.71),
        (0.0, 100.0, 0.0),
    ];
    // At VREF 0.8 V and 0.1 Ω: 1 A (p. 9). Table 1: MS1 MS2 MS3, and the angle of a step.
    let check = |data: &Dataset, ms: f64, angle: f64| {
        let angle = angle.rem_euclid(360.0);
        let row = table.iter().find(|r| (r.0 - angle).abs() < 0.1);
        let &(_, one, two) = row.unwrap_or_else(|| panic!("no place at {angle}"));
        near("phase 1", 100.0 * at(data, "I(va)", ms * 1e-3), one, 1.0);
        near("phase 2", 100.0 * at(data, "I(vb)", ms * 1e-3), two, 1.0);
    };
    for (settings, step, looks) in [
        ([0, 0, 0], 90.0, &[0, 1, 2, 3, 4, 5][..]),
        ([1, 0, 0], 45.0, &[0, 1, 2, 3, 4, 6, 7, 8]),
        ([0, 1, 0], 22.5, &[0, 1, 2, 4]),
        ([1, 1, 0], 11.25, &[0, 1, 2, 4]),
        ([1, 1, 1], 5.625, &[0, 1, 2, 4, 8]),
    ] {
        let up = stepper(settings, 1, 8);
        for &k in looks {
            check(&up, 0.9 + f64::from(k), 45.0 + step * f64::from(k));
        }
        // (The table has no places for the other small steps down.)
        let down = stepper(settings, 0, 8);
        for &k in if step >= 45.0 { looks } else { &[0, 2, 4, 8] } {
            let angle: f64 = 45.0 - step * f64::from(k);
            let phases = [angle.to_radians().cos(), angle.to_radians().sin()];
            for (coil, wanted) in ["I(va)", "I(vb)"].iter().zip(phases) {
                near(
                    "down",
                    at(&down, coil, (0.9 + f64::from(k)) * 1e-3),
                    wanted,
                    0.01,
                );
            }
        }
    }
}

/// Table of p. 4: what is off, and what it takes; and VREF/(8 RS).
#[test]
fn an_a4988_obeys_its_pins() {
    let part = |pins: &str, vdd: f64, vm: f64, more: &str| {
        format!(
            "Vdd vdd 0 {vdd}\nVm vmot 0 {vm}\nX1 {pins} vmot 0 b2 b1 a1 a2 vdd a4988 {more}\n\
                 Va a1 a 0\nRa a a2 2\nRb b1 b2 2"
        )
    };
    let coil = |pins: &str, vdd, vm, more: &str| op(&part(pins, vdd, vm, more), "I(va)");
    let on = "0 0 0 0 r r 0 0";
    let home = std::f64::consts::FRAC_1_SQRT_2;
    near("on", coil(on, 5.0, 12.0, ""), home, 0.01);
    near(
        "less VREF",
        coil(on, 5.0, 12.0, "vref=0.4"),
        home / 2.0,
        0.005,
    );
    near("less RS", coil(on, 5.0, 12.0, "rs=0.2"), home / 2.0, 0.005);
    near("at 3.3 V", coil(on, 3.3, 12.0, ""), home, 0.01);
    for (what, pins, vdd, vm) in [
        ("ENABLE high", "vdd 0 0 0 r r 0 0", 5.0, 12.0),
        ("RESET open", "0 0 0 0 r s 0 0", 5.0, 12.0),
        ("SLEEP low", "0 0 0 0 0 0 0 0", 5.0, 12.0),
        ("no VDD", on, 2.7, 12.0),
        ("no VMOT", on, 5.0, 5.0),
    ] {
        near(what, coil(pins, vdd, vm, ""), 0.0, 1e-6);
    }
    // 0.7071 A less 5 mA for each volt on 2 Ω, through those and 0.64 Ω of the outputs, for both
    // coils: what VMOT gives, and 4 mA.
    let amps = home / 1.01;
    let watts = 2.0 * amps * amps * 2.64;
    near(
        "VMOT",
        -op(&part(on, 5.0, 12.0, ""), "I(vm)"),
        watts / 12.0 + 4e-3,
        1e-4,
    );
    // Too few volts for the current: it is what they give, 9 V over 20.64 Ω.
    let weak = part(on, 5.0, 9.0, "vref=1.6").replace("a a2 2", "a a2 20");
    near("too few volts", op(&weak, "I(va)"), 9.0 / 20.64, 0.005);
}

/// With the real motor's coils and rotor: 50 full steps of 1.8 degrees, and 160 of a sixteenth.
#[test]
fn an_a4988_turns_a_stepper() {
    for (ms, steps, rate, angle) in [("0", 50, 200.0, 90.0), ("vdd", 160, 1600.0, 18.0)] {
        let time = f64::from(steps) / rate + 0.1;
        let data = run(&format!(
            "t\nVdd vdd 0 5\nVm vmot 0 12\nVs step 0 PULSE(0 5 50m 1u 1u 0.1m {} {steps})\n\
             X1 0 {ms} {ms} {ms} r r step vdd vmot 0 b2 b1 a1 a2 vdd a4988\n\
             X2 a1 a2 b1 b2 stepper_bipolar\n.tran 0 {time}\n",
            1.0 / rate
        ));
        let turned = at(&data, "V(x2:angle)", time) - at(&data, "V(x2:angle)", 49e-3);
        near("the shaft", turned.abs(), angle, 0.9);
    }
}

/// SLRS008D, p. 4 and 5: at 0.6 A the drops of both transistors and of the clamp diodes, the
/// thresholds, the open input and the supplies' currents.
#[test]
fn an_l293d_is_that_of_its_table() {
    let part = |pins: &str, load: &str| {
        format!(
            "V1 v5 0 5\nV2 vm 0 12\nX1 {pins} vm v5 o3 o4 v5 v5 l293d\nR3 o3 0 1T\nR4 o4 0 1T\n{load}\n"
        )
    };
    // en12 in1 out1 gnd out2 in2 | vcc2 en34 in3 out3 out4 in4 vcc1
    let parts = |en: &str, in1: &str, load: &str| {
        part(&format!("{en} {in1} o1 0 o2 0"), load)
            .replace("vm v5 o3 o4 v5 v5", "vm 0 0 o3 o4 0 v5")
    };
    near(
        "upper",
        op(&parts("v5", "v5", "I1 o1 0 0.6"), "V(o1)"),
        12.0 - 1.4,
        1e-3,
    );
    near(
        "lower",
        op(&parts("v5", "0", "I1 0 o1 0.6"), "V(o1)"),
        1.2,
        1e-3,
    );
    near(
        "clamp up",
        op(&parts("0", "0", "I1 0 o1 0.6"), "V(o1)"),
        12.0 + 1.3,
        1e-3,
    );
    near(
        "clamp down",
        op(&parts("0", "0", "I1 o1 0 0.6"), "V(o1)"),
        -1.3,
        1e-3,
    );
    // An open input is a high, and takes 3 µA at 0 V.
    near(
        "open",
        op(&parts("v5", "x", "R1 o1 0 1k"), "V(o1)"),
        11.2,
        0.2,
    );
    near(
        "IIL",
        op(&parts("v5", "x", "V3 x 0 0"), "I(v3)"),
        3.3e-6,
        0.4e-6,
    );
    for (volts, high) in [(1.4, false), (2.4, true)] {
        let v = op(
            &parts("v5", "x", &format!("V3 x 0 {volts}\nR1 o1 0 1k")),
            "V(o1)",
        );
        assert_eq!(v > 6.0, high, "{volts}: {v}");
    }
    // All four alike: ICC1 13, 35 and 8 mA; ICC2 14, 2 and 2 mA.
    for (en, input, one, two) in [
        ("v5", "v5", 13e-3, 14e-3),
        ("v5", "0", 35e-3, 2e-3),
        ("0", "0", 8e-3, 2e-3),
    ] {
        let all = format!(
            "V1 v5 0 5\nV2 vm 0 12\nX1 {en} {input} o1 0 o2 {input} vm {en} {input} o3 o4 {input} v5 l293d\n"
        );
        let ohms: String = (1..=4).map(|k| format!("R{k} o{k} 0 100Meg\n")).collect();
        near("ICC1", -op(&(all.clone() + &ohms), "I(v1)"), one, 0.05e-3);
        near("ICC2", -op(&(all + &ohms), "I(v2)"), two, 0.1e-3);
    }
}

/// The boards with a comparator: which way AO goes, where DO changes, and both ways of DO.
#[test]
fn comparator_modules_compare_with_their_trimmer() {
    let v = |kind: &str, more: &str, name: &str| {
        op(&format!("V1 vcc 0 5\nX1 vcc 0 do ao {kind} {more}\n"), name)
    };
    for (kind, knob, few, many) in [
        ("flame_sensor", "flame", 0.01, 0.8),
        ("line_sensor", "floor", 0.01, 0.8),
        ("soil_sensor", "moisture", 2.0, 80.0),
    ] {
        let few = format!("{knob}={few}");
        let many = format!("{knob}={many}");
        assert!(
            v(kind, &few, "V(ao)") > 4.0 && v(kind, &many, "V(ao)") < 0.7,
            "{kind}"
        );
        near(kind, v(kind, &few, "V(do)"), 5.0, 1.5);
        assert!(v(kind, &many, "V(do)") < 0.2, "{kind}");
        assert!(
            v(kind, &format!("{few} detects=high"), "V(do)") < 0.2,
            "{kind}"
        );
        assert!(
            v(kind, &format!("{many} detects=high"), "V(do)") > 3.0,
            "{kind}"
        );
        // The trimmer above what AO is detects even little.
        assert!(
            v(kind, &format!("{few} threshold=0.99"), "V(do)") < 0.2,
            "{kind}"
        );
    }
    // LM393: 0.15 V at 4 mA. Here with its 10 kΩ and its light, 0.5 and 3 mA more.
    let low = v("flame_sensor", "flame=1", "V(do)");
    near(
        "VOL",
        low,
        37.5 * ((5.0 - low) / 10e3 + (5.0 - low - 1.8) / 1e3),
        1e-4,
    );

    let sees = |distance: f64, reach: f64| {
        op(
            &format!("V1 vcc 0 5\nX1 vcc 0 out obstacle_sensor distance={distance} reach={reach}"),
            "V(out)",
        ) < 0.2
    };
    assert_eq!(
        [sees(10.0, 15.0), sees(20.0, 15.0), sees(20.0, 25.0)],
        [true, false, true]
    );
}

/// A tone louder than the trimmer gives a pulse for each of its waves; silence none.
#[test]
fn a_sound_sensor_gives_a_pulse_a_wave() {
    let falls = |sound: f64| {
        let data = run(&format!(
            "t\nV1 vcc 0 5\nX1 vcc 0 do ao sound_sensor sound={sound} frequency=1k\n.tran 0 10.4m\n"
        ));
        let edges = edges(&data, "V(do)", 2.0);
        edges.iter().filter(|e| !e.1).count()
    };
    // A third of VCC and a quarter of it: 0.58 at most, over a trimmer at 0.5.
    assert_eq!([falls(0.0), falls(0.5), falls(1.0)], [0, 0, 11]);
}

/// A motor whose bridge opens at each pulse: its current goes on through the diodes, so the motor
/// gets the average of the pulses, less what the diodes and transistors take.
#[test]
fn an_l293d_drives_a_motor_with_pulses() {
    let speed = |duty: f64| {
        let data = run(&format!(
            "t\nV1 v5 0 5\nVen en 0 PULSE(0 5 1m 1u 1u {}m 2m)\n\
             X1 en v5 o1 0 o2 0 v5 0 0 o3 o4 0 v5 l293d\nX2 o1 o2 dc_motor\n\
             R3 o3 0 1Meg\nR4 o4 0 1Meg\n.tran 0 0.12\n",
            2.0 * duty
        ));
        let out = &data.signal("V(o1)").unwrap().values;
        let highest = out.iter().copied().fold(0.0, f64::max);
        let lowest = out.iter().copied().fold(0.0, f64::min);
        assert!(highest < 6.5 && lowest > -1.5, "{lowest} to {highest} V");
        at(&data, "V(x2:speed)", 0.119)
    };
    let (half, most) = (speed(0.5), speed(0.95));
    assert!(half > 5.0 && most > 1.2 * half, "{half} and {most} rpm");
}

/// STEP counts once for each rise from below 0.3 VDD to above 0.7 VDD (p. 4): what it is at the
/// start is no step, and neither is a dip that is no low.
#[test]
fn an_a4988_counts_whole_steps() {
    let place = |step: &str, enable: &str| {
        let data = run(&format!(
            "t\nVdd vdd 0 5\nVm vmot 0 12\nVs step 0 {step}\nVr r 0 {enable}\n\
             X1 0 vdd vdd vdd r r step vdd vmot 0 b2 b1 a1 a2 vdd a4988\n\
             Ra a1 a2 2\nRb b1 b2 2\n.tran 0 10m 0 20u\n"
        ));
        at(&data, "V(x1:place)", 9e-3)
    };
    // Home is place 8.
    assert_eq!(place("5", "5"), 8.0);
    assert_eq!(place("PULSE(5 0 1m 1u 1u 1m 20m)", "5"), 9.0);
    assert_eq!(
        place("PWL(0 0 1m 0 1.01m 5 2m 5 2.01m 2 3m 2 3.01m 5)", "5"),
        9.0
    );
    // A rise while it is in reset does not count afterwards.
    assert_eq!(
        place("PULSE(0 5 1m 1u 1u 20m)", "PULSE(0 5 3m 1u 1u 20m)"),
        8.0
    );
}

/// Each output is that of its own input and its own enable, high and low.
#[test]
fn an_l293d_has_four_channels() {
    let output = |on: [bool; 2], high: Option<usize>, k: usize, load: &str| {
        let level = |is: bool| if is { "v5" } else { "0" };
        let input = |i: usize| level(high == Some(i));
        op(
            &format!(
                "V1 v5 0 5\nV2 vm 0 12\nV3 half 0 6\nR1 o1 half 10k\nR2 o2 half 10k\n\
                 R3 o3 half 10k\nR4 o4 half 10k\n{load}\nX1 {} {} o1 0 o2 {} vm {} {} o3 o4 {} v5 l293d",
                level(on[0]),
                input(1),
                input(2),
                level(on[1]),
                input(3),
                input(4)
            ),
            &format!("V(o{k})"),
        )
    };
    for on in [[true, false], [false, true]] {
        for high in 1..=4 {
            for k in 1..=4 {
                let v = output(on, Some(high), k, "");
                let right = match (on[(k - 1) / 2], k == high) {
                    (false, _) => (v - 6.0).abs() < 0.1,
                    (true, true) => v > 10.0,
                    (true, false) => v < 1.5,
                };
                assert!(
                    right,
                    "enables {on:?}, input {high} high: output {k} at {v} V"
                );
            }
        }
    }
    // The drops at 0.6 A of each (the 10 kΩ add 0.5 mA or so).
    for k in 1..=4 {
        let v = output([true; 2], Some(k), k, &format!("I1 o{k} 0 0.6"));
        near("upper", v, 12.0 - 1.4, 5e-3);
        let v = output([true; 2], None, k, &format!("I1 0 o{k} 0.6"));
        near("lower", v, 1.2, 5e-3);
        let v = output([false; 2], None, k, &format!("I1 0 o{k} 0.6"));
        near("clamp up", v, 12.0 + 1.3, 5e-3);
        let v = output([false; 2], None, k, &format!("I1 o{k} 0 0.6"));
        near("clamp down", v, -1.3, 5e-3);
    }
}

/// What went on goes off again, at its own level.
#[test]
fn parts_that_went_on_go_off_again() {
    let after = |parts: &str, name: &str| {
        let data = run(&format!("t\n{parts}\n.tran 0 40m 0 0.1m\n"));
        [5e-3, 15e-3, 35e-3].map(|t| at(&data, name, t))
    };
    // 3 V and 2.8 V, up and down.
    let volts = "V1 a 0 PWL(0 0 10m 5 20m 5 30m 2.9 34m 2.9 34.5m 2.9)";
    let hertz = after(&format!("{volts}\nX1 a 0 buzzer_active"), "V(x1:hertz)");
    assert_eq!(hertz, [0.0, 2400.0, 2400.0]);
    let volts = volts.replace("2.9", "2.7");
    let hertz = after(&format!("{volts}\nX1 a 0 buzzer_active"), "V(x1:hertz)");
    assert_eq!(hertz, [0.0, 2400.0, 0.0]);
    // Its contact, off, on and off.
    let contact = after(
        "V1 vcc 0 5\nV3 in 0 PULSE(5 0 10m 1u 1u 15m)\nV2 com 0 9\nR1 no 0 1k\n\
         X1 vcc 0 in com no nc relay_module",
        "V(no)",
    );
    near("before", contact[0], 0.0, 0.01);
    near("while it is low", contact[1], 9.0, 0.01);
    near("after", contact[2], 0.0, 0.01);
    // With none of its contacts wired it runs too.
    near(
        "alone",
        op("V1 vcc 0 5\nX1 vcc 0 0 com no nc relay_module", "V(vcc)"),
        5.0,
        1e-9,
    );
    for (kind, knob, few, many) in [
        ("flame_sensor", "flame", 0.0, 0.8),
        ("line_sensor", "floor", 0.0, 0.8),
        ("soil_sensor", "moisture", 0.0, 80.0),
    ] {
        let part = format!("V1 vcc 0 5\nX1 vcc 0 do ao {kind} {knob}={few}");
        let data = worked(&part, 0.3, &[(0.1, knob, many), (0.2, knob, few)]);
        let seen: Vec<_> = edges(&data, "V(do)", 2.0).iter().map(|e| e.1).collect();
        assert_eq!(seen, [false, true], "{kind}");
    }
}

/// `warmup` begins when it gets its supply, each time.
#[test]
fn a_motion_sensor_warms_up_with_its_supply() {
    let part = "V1 vcc 0 PWL(0 0 1 0 1.001 5 8 5 8.001 0 9 0 9.001 5)\n\
                X1 vcc out 0 pir_sensor warmup=2 delay=3 motion=1\nR1 out 0 1Meg";
    let data = run(&format!("t\n{part}\n.tran 0 12 0 5m\n"));
    let found = edges(&data, "V(out)", 1.6);
    // On 2 s after each supply, and off with the supply (it moves all the time).
    assert_eq!(found.len(), 3, "{found:?}");
    for (edge, wanted) in found.iter().zip([3.0, 8.0, 11.0]) {
        near("an edge", edge.0, wanted, 6e-3);
    }
}
