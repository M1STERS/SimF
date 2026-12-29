//! The simplified op amps against closed forms: each figure is measured in the circuit that
//! defines it.

use simf_core::Dataset;
use simf_netlist::{parse, simulate};

const GAIN: f64 = 2e5;
const GBW: f64 = 3e6;
const SLEW: f64 = 2e6;
/// Figures unlike the defaults, so that a default used by mistake shows.
const FIGURES: &str = "opamp gain=2e5 gbw=3e6 slew=2e6 up=1.2 down=0.7 rout=50 source=30m \
                       sink=12m iq=2m";

fn run(lines: &str) -> Dataset {
    let netlist = format!("op amp\n{lines}\n");
    let parsed = parse(&netlist).unwrap_or_else(|e| panic!("{e}\n{netlist}"));
    let simulation = simulate(&parsed).unwrap_or_else(|e| panic!("{e}\n{netlist}"));
    simulation.runs[0].datasets[0].clone()
}

/// The operating point with +15 V and -10 V.
fn point(lines: &str) -> Dataset {
    run(&format!("VCC vcc 0 15\nVEE vee 0 -10\n{lines}\n.op"))
}

fn value(data: &Dataset, name: &str) -> f64 {
    *data.signal(name).unwrap().values.last().unwrap()
}

fn near(got: f64, want: f64, tolerance: f64) {
    assert!((got - want).abs() <= tolerance, "{got}, not {want}");
}

/// The stage's gain is a tanh: 25 µV is far down its straight part.
#[test]
fn the_open_loop_gain_and_the_offset() {
    let data = point(&format!("VP p 0 25u\nX1 p 0 vcc vee out {FIGURES}"));
    near(value(&data, "V(out)"), GAIN * 25e-6, 1e-4);
    let data = point(&format!("X1 0 0 vcc vee out {FIGURES} offset=20u"));
    near(value(&data, "V(out)"), GAIN * 20e-6, 1e-4);
    // The input - goes the other way.
    let data = point(&format!("VN n 0 25u\nX1 0 n vcc vee out {FIGURES}"));
    near(value(&data, "V(out)"), -GAIN * 25e-6, 1e-4);
}

/// An amplifier of 10: |H| = |A/(1 + A/10)| with A = gain/(1 + jf·gain/gbw).
#[test]
fn the_bandwidth_is_the_product_over_the_gain() {
    for f in [1e3, GBW / 100.0, GBW / 10.0, GBW] {
        let data = run(&format!(
            "VCC vcc 0 15\nVEE vee 0 -10\nVP p 0 DC 0 AC 1\nX1 p n vcc vee out {FIGURES}\n\
             R1 out n 9Meg\nR2 n 0 1Meg\n.ac lin 1 {f} {f}"
        ));
        // 1/H = 1/A + 1/10.
        let want = 1.0 / (1.0 / GAIN + 0.1).hypot(f / GBW);
        let got = data.signal("V(out)").unwrap().complex(0).norm();
        near(got, want, want * 1e-4);
    }
}

/// A follower asked for 8 V at once: it goes at the slew rate, both ways.
#[test]
fn a_large_step_goes_at_the_slew_rate() {
    let data = run(&format!(
        "VCC vcc 0 15\nVEE vee 0 -10\nVP p 0 PULSE(-4 4 1u 1n 1n 9u 1)\n\
         X1 p out vcc vee out {FIGURES}\n.tran 0 19u 0 20n"
    ));
    // 4 µs for the 8 V: from -2 to 2 V it is far from both ends.
    let time = &data.signal("time").unwrap().values;
    let out = &data.signal("V(out)").unwrap().values;
    let at = |level: f64, rising: bool| {
        let k = (1..time.len())
            .find(|&k| (out[k] >= level) == rising && (out[k - 1] >= level) != rising)
            .unwrap_or_else(|| panic!("never at {level} V"));
        let part = (level - out[k - 1]) / (out[k] - out[k - 1]);
        time[k - 1] + part * (time[k] - time[k - 1])
    };
    let up = 4.0 / (at(2.0, true) - at(-2.0, true));
    let down = 4.0 / (at(-2.0, false) - at(2.0, false));
    near(up, SLEW, SLEW * 1e-3);
    near(down, SLEW, SLEW * 1e-3);
}

#[test]
fn the_output_stops_short_of_each_supply() {
    let data = point(&format!("VP p 0 1\nX1 p 0 vcc vee out {FIGURES}"));
    near(value(&data, "V(out)"), 15.0 - 1.2, 1e-3);
    let data = point(&format!("VP p 0 -1\nX1 p 0 vcc vee out {FIGURES}"));
    near(value(&data, "V(out)"), -10.0 + 0.7, 1e-3);
}

/// A load equal to `rout` takes half of a small output; a short circuit, the most current.
#[test]
fn the_output_has_its_resistance_and_its_most_current() {
    // 0.1 V before `rout`: 1 mA, against the 30 mA and 12 mA where the tanh bends.
    for (input, limit) in [(0.5e-6, 30e-3), (-0.5e-6, 12e-3)] {
        let data = point(&format!(
            "VP p 0 {input}\nX1 p 0 vcc vee out {FIGURES}\nRL out 0 50"
        ));
        // I = limit·tanh((v - 50 I)/(50·limit)), solved by going round.
        let v: f64 = GAIN * input;
        let mut i = 0.0;
        for _ in 0..200 {
            i = 0.5 * (i + limit * ((v - 50.0 * i) / (50.0 * limit)).tanh());
        }
        near(value(&data, "V(out)"), 50.0 * i, 1e-6);
        near(value(&data, "V(out)"), v / 2.0, 2e-4);
    }
    let shorted = |input: f64| {
        let data = point(&format!(
            "VP p 0 {input}\nX1 p 0 vcc vee out {FIGURES}\nVO out 0 0"
        ));
        value(&data, "I(VO)")
    };
    near(shorted(1.0), 30e-3, 1e-6);
    near(shorted(-1.0), -12e-3, 1e-6);
}

/// What the load takes comes from the supply on its side, over the current of no load.
#[test]
fn the_supplies_give_the_output_its_current() {
    let currents = |p: f64| {
        let data = point(&format!(
            "VP p 0 {p}\nX1 p out vcc vee out {FIGURES}\nRL out 0 1k"
        ));
        (value(&data, "I(VCC)"), value(&data, "I(VEE)"))
    };
    let (vcc, vee) = currents(5.0);
    near(vcc, -7e-3, 1e-6);
    near(vee, 2e-3, 1e-6);
    let (vcc, vee) = currents(-5.0);
    near(vcc, -2e-3, 1e-6);
    near(vee, 7e-3, 1e-6);
}

/// Without power, or with less than its two margins, the output stays between the supplies.
#[test]
fn little_supply_keeps_the_output_between_the_supplies() {
    for supply in [0.0, 1.0] {
        for input in [-3.0, 3.0] {
            let data = run(&format!(
                "VCC vcc 0 {supply}\nVP p 0 {input}\nX1 p 0 vcc 0 out {FIGURES}\n\
                 RL out 0 100k\n.op"
            ));
            let out = value(&data, "V(out)");
            assert!(
                (-1e-3..=supply + 1e-3).contains(&out),
                "{supply} V: {out} V"
            );
        }
    }
}

/// With its supply pins swapped, the output does not make a voltage that no supply gives.
#[test]
fn a_reversed_supply_gives_no_output() {
    for chip in ["opamp", "lm741_simple", "lm358_simple"] {
        for input in [-1.0, 1.0] {
            let out = value(
                &run(&format!(
                    "VCC vcc 0 -5\nVP p 0 {input}\nX1 p 0 vcc 0 out {chip}\nRL out 0 10k\n.op"
                )),
                "V(out)",
            );
            assert!(out.abs() < 0.01, "{chip}: {out} V");
        }
    }
}

/// LM741, SNOSC25D (p. 5 and 6), typical at ±15 V: 14 V with 10 kΩ, 13 V with 2 kΩ, 25 mA
/// into a short circuit, 1.7 mA of supply, 200 V/mV.
#[test]
fn the_lm741_has_the_figures_of_its_sheet() {
    let data = |input: f64, more: &str| {
        run(&format!(
            "VCC vcc 0 15\nVEE vee 0 -15\nVP p 0 {input}\nX1 p 0 vcc vee out lm741_simple\n{more}\n.op"
        ))
    };
    for side in [1.0, -1.0] {
        near(
            value(&data(side, "RL out 0 10k"), "V(out)"),
            side * 14.0,
            0.01,
        );
        near(
            value(&data(side, "RL out 0 2k"), "V(out)"),
            side * 13.0,
            0.01,
        );
        near(
            value(&data(side, "VO out 0 0"), "I(VO)"),
            side * 25e-3,
            25e-5,
        );
    }
    let rest = data(0.0, "");
    near(value(&rest, "I(VCC)"), -1.7e-3, 1e-6);
    near(value(&data(10e-6, ""), "V(out)"), 2.0, 1e-3);
}

/// LM358, SLOS068AB: the table of p. 10 and points of Figures 5-46 and 5-47, read by eye.
#[test]
fn the_lm358_has_the_figures_of_its_sheet() {
    let data = |supply: f64, input: f64, more: &str| {
        run(&format!(
            "VCC vcc 0 {supply}\nVP p 0 {input}\nX1 p 0 vcc 0 out lm358_simple\n{more}\n.op"
        ))
    };
    let out = |supply, input, more: &str| value(&data(supply, input, more), "V(out)");
    // Giving: volts below the supply.
    for (current, below, tolerance) in [(1e-6, 1.2, 0.01), (1e-2, 1.55, 0.05), (2e-2, 1.8, 0.1)] {
        near(
            15.0 - out(15.0, 1.0, &format!("I1 out 0 {current}")),
            below,
            tolerance,
        );
    }
    // Taking: volts above ground.
    for (current, above) in [(1e-3, 0.75), (5e-3, 0.95), (1e-2, 1.2)] {
        near(out(15.0, -1.0, &format!("I1 0 out {current}")), above, 0.05);
    }
    // Down to 5 mV with a load to ground, and less than 200 mV taking up to its 30 µA.
    near(out(5.0, -1.0, "RL out 0 10k"), 5e-3, 1e-3);
    assert!(out(5.0, -1.0, "I1 0 out 25u") < 0.2);
    assert!(out(5.0, -1.0, "I1 0 out 40u") > 0.6);
    let short = value(&data(10.0, 1.0, "VO out 0 0"), "I(VO)");
    near(short, 40e-3, 1e-4);
    near(
        value(&data(15.0, -1.0, "VO out 0 15"), "I(VO)"),
        -20e-3,
        1e-4,
    );
    near(value(&data(5.0, 10e-6, ""), "I(VCC)"), -350e-6, 1e-6);
    near(out(5.0, 20e-6, ""), 2.0, 1e-3);
}

/// Followers of the two, asked for a large step and for a small sine at their bandwidth.
#[test]
fn the_two_chips_have_their_slew_rate_and_bandwidth() {
    for (chip, slew, bandwidth) in [
        ("lm741_simple", 0.5e6, 0.35 / 0.3e-6),
        ("lm358_simple", 0.3e6, 0.7e6),
    ] {
        let circuit =
            format!("VCC vcc 0 15\nVEE vee 0 -15\nX1 p out vcc vee out {chip}\nRL out 0 100k");
        let data = run(&format!(
            "{circuit}\nVP p 0 PULSE(-5 5 1u 1n 1n 1 2)\n.tran 0 21u 0 50n"
        ));
        let time = &data.signal("time").unwrap().values;
        let v = &data.signal("V(out)").unwrap().values;
        let (a, b) = (
            time.iter().position(|t| *t > 5e-6).unwrap(),
            time.iter().position(|t| *t > 15e-6).unwrap(),
        );
        near((v[b] - v[a]) / (time[b] - time[a]), slew, slew * 1e-2);
        let data = run(&format!(
            "{circuit}\nVP p 0 DC 0 AC 1\n.ac lin 1 {bandwidth} {bandwidth}"
        ));
        let got = data.signal("V(out)").unwrap().complex(0).norm();
        near(got, 0.5_f64.sqrt(), 1e-3);
    }
}
