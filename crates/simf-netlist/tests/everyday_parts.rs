//! The everyday parts of a kit, against their datasheets: the coloured LEDs, the 2N2222,
//! the LM35, the slide switch and the matrix keypads.

use simf_core::Dataset;
use simf_netlist::{ParseOptions, RunSettings, parse, parse_with, prepare, simulate};

fn run(netlist: &str) -> Dataset {
    let parsed = parse(netlist).unwrap_or_else(|e| panic!("{e}\n{netlist}"));
    let simulation = simulate(&parsed).unwrap_or_else(|e| panic!("{e}\n{netlist}"));
    simulation.runs[0].datasets[0].clone()
}

fn op(netlist: &str, signal: &str) -> f64 {
    run(netlist)
        .signal(signal)
        .unwrap_or_else(|| panic!("no {signal}"))
        .values[0]
}

/// Each colour's forward voltage at the points read from its datasheet's "Forward Current
/// vs. Forward Voltage" (25 °C, p. 3), within the red LED's tolerance: 2 % of the reading,
/// at least 20 mV. Kingbright WP7113GD (DSAE9335 V.12B), WP7113YD (DSAF2448 V.11B),
/// WP7113QBC/D (DSAG3481 V.18B) and WP7113QWC/D (DSAI6407 V.6B).
#[test]
fn each_led_follows_its_datasheet_curve() {
    let currents = [0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 20.0, 25.0, 30.0];
    let blue = [
        2.499, 2.573, 2.659, 2.805, 3.001, 3.162, 3.297, 3.404, 3.503,
    ];
    let curves: [(&str, &[f64]); 4] = [
        ("green", &[1.831, 1.858, 1.884, 1.943, 2.032, 2.115, 2.200]),
        ("yellow", &[1.798, 1.821, 1.835, 1.874, 1.950, 2.022, 2.100]),
        ("blue", &blue),
        ("white", &blue),
    ];
    for (color, read) in curves {
        for (ma, read) in currents.iter().zip(read) {
            let v = op(
                &format!("led\nI1 0 a {ma}m\nX1 a 0 led color={color}\n.op\n"),
                "V(a)",
            );
            let tolerance = f64::max(0.02 * read, 0.020);
            assert!(
                (v - read).abs() <= tolerance,
                "{color} at {ma} mA: {v} V, read {read} V (±{tolerance})"
            );
        }
    }
}

/// An LED that says no colour is the red one, to the last bit: its model is the one the
/// component had before it had colours.
#[test]
fn the_red_led_is_as_it_was() {
    let transient = |part: &str| {
        run(&format!(
            "led\nV1 in 0 PULSE(-3 5 0 1u 1u 0.4m 1m)\nR1 in a 220\n{part}\n.tran 0 3m\n"
        ))
        .signal("V(a)")
        .unwrap()
        .values
        .clone()
    };
    let before = transient("D1 a 0 red\n.model red D(IS=6.66e-19 N=1.747 RS=9.06 CJO=50p)");
    assert_eq!(transient("X1 a 0 led"), before);
    assert_eq!(transient("X1 a 0 led color=red"), before);
    assert_ne!(transient("X1 a 0 led color=green"), before);
}

/// The gain and the on voltage of the 2N2222 when its collector, at `vce`, takes `ic`: the
/// base current that gives it, by bisection.
fn biased(ic: f64, vce: f64) -> (f64, f64) {
    let (mut low, mut high) = (ic / 1000.0, ic / 10.0);
    let mut vbe = 0.0;
    for _ in 0..40 {
        let ib = (low * high).sqrt();
        let data = run(&format!(
            "gain\nVC c 0 {vce}\nX1 c b 0 2n2222\nIB 0 b {ib}\n.op\n"
        ));
        let at = |s: &str| data.signal(s).unwrap().values[0];
        vbe = at("V(b)");
        if -at("I(VC)") < ic {
            low = ib
        } else {
            high = ib
        }
    }
    (ic / low, vbe)
}

/// onsemi P2N2222A/D, Rev. 7: Fig. 3 (gain, VCE 10 V and 1 V) and Fig. 11 (VBE(on) at 10 V),
/// typical curves at 25 °C.
#[test]
fn the_2n2222_has_its_datasheets_gain_and_on_voltage() {
    for (ma, gain, vbe) in [
        (0.1, 105.0, 0.543),
        (1.0, 154.0, 0.593),
        (10.0, 213.0, 0.660),
        (50.0, 260.0, 0.714),
        (100.0, 256.0, 0.742),
        (150.0, 243.0, 0.762),
        (300.0, 205.0, 0.799),
    ] {
        let (h, v) = biased(ma * 1e-3, 10.0);
        assert!(
            (h / gain - 1.0).abs() < 0.08,
            "{ma} mA: hFE {h}, read {gain}"
        );
        assert!((v - vbe).abs() < 0.020, "{ma} mA: VBE {v}, read {vbe}");
    }
    for (ma, gain) in [(0.1, 93.0), (1.0, 140.0), (10.0, 200.0), (100.0, 214.0)] {
        let (h, _) = biased(ma * 1e-3, 1.0);
        assert!(
            (h / gain - 1.0).abs() < 0.05,
            "{ma} mA, 1 V: hFE {h}, read {gain}"
        );
    }
}

/// Fig. 11: VCE(sat) and VBE(sat) with a base current of a tenth of the collector's.
#[test]
fn the_2n2222_saturates_as_its_datasheet_says() {
    for (ma, vce, vbe) in [
        (10.0, 0.026, 0.721),
        (50.0, 0.050, 0.791),
        (150.0, 0.094, 0.855),
        (300.0, 0.150, 0.908),
        (500.0, 0.215, 0.958),
    ] {
        let data = run(&format!(
            "sat\nIC 0 c {ma}m\nIB 0 b {}m\nX1 c b 0 2n2222\n.op\n",
            ma / 10.0
        ));
        let at = |s: &str| data.signal(s).unwrap().values[0];
        assert!((at("V(c)") - vce).abs() < 0.010, "{ma} mA: {}", at("V(c)"));
        assert!((at("V(b)") - vbe).abs() < 0.045, "{ma} mA: {}", at("V(b)"));
    }
}

/// Fig. 6: at 150 mA, with IB1 = IB2 = 15 mA from 30 V, the storage time is 134 ns + a
/// eighth of the 11 ns fall. Fig. 10: fT is 320 MHz at 20 mA (VCE 20 V).
#[test]
fn the_2n2222_is_as_fast_as_its_datasheet_says() {
    let data = run(
        "storage\nVCC p 0 30\nRC p c 200\nIB 0 b PWL(0 0 10n 15m 2u 15m 2.001u -15m)\n\
         X1 c b 0 2n2222\nDb 0 b clamp\n.model clamp D\n.tran 0 3u 0 0.2n\n",
    );
    let t = &data.axis.as_ref().unwrap().values;
    let v = &data.signal("V(c)").unwrap().values;
    // From the base current's reversal until the collector current has fallen by a tenth.
    let k = (0..t.len())
        .find(|&k| t[k] > 2.0005e-6 && v[k] > 3.0)
        .expect("it turns off");
    let storage = t[k] - 2.0005e-6;
    assert!((storage - 135e-9).abs() < 5e-9, "{storage}");

    // fT is where |hfe|, falling as 1/f, would reach 1: 100 MHz times |hfe| there.
    let bias = 20e-3 / biased(20e-3, 20.0).0;
    let data = run(&format!(
        "ft\nVC c 0 20\nX1 c b 0 2n2222\nIB 0 b {bias} AC 1\n.ac lin 1 100meg 100meg\n"
    ));
    let i = data.signal("I(VC)").unwrap();
    let ft = 100.0 * i.values[0].hypot(i.imaginary.as_ref().unwrap()[0]);
    assert!((ft / 320.0 - 1.0).abs() < 0.08, "{ft} MHz");
}

/// TI LM35, SNIS159H: 10 mV/°C (§7.3.1), 0.4 mV/mA (§6.5), a supply current of 56 µA at
/// 25 °C and 0.39 µA/°C more (§6.5), and no more than 1 µA taken back (§7.1).
#[test]
fn the_lm35_gives_ten_millivolts_a_degree() {
    let out = |temp: f64, rest: &str| {
        let data = run(&format!(
            "t\nVS vs 0 5\nX1 vs out 0 lm35 temp={temp}\n{rest}\n.op\n"
        ));
        let at = |s: &str| data.signal(s).unwrap().values[0];
        (at("V(out)"), -at("I(VS)"))
    };
    for temp in [2.0, 25.0, 100.0, 150.0] {
        let (v, i) = out(temp, "RL out 0 100k");
        // Its load, and the 1 GΩ inside.
        let load = v / 100e3 + v / 1e9;
        // Less the drop of its own load across the output resistance.
        assert!((v + 0.4 * load - 0.01 * temp).abs() < 1e-8, "{temp}: {v}");
        let quiet = 56e-6 + 0.39e-6 * (temp - 25.0);
        assert!((i - load - quiet).abs() < 1e-9, "{temp}: {i}");
    }
    // 1 mA pulls it down by 0.4 mV.
    let (v, _) = out(25.0, "IL out 0 1m");
    assert!((v - 0.2496).abs() < 1e-7, "{v}");
    // Below zero: 0 V on a single supply, whatever the load, and the true value with
    // R1 = 5 V / 50 µA to -5 V.
    for load in ["10k", "100k", "10meg"] {
        let (v, _) = out(-20.0, &format!("RL out 0 {load}"));
        assert!(v.abs() < 1e-6, "{load}: {v}");
    }
    let (v, _) = out(-55.0, "VN n 0 -5\nR1 out n 100k");
    assert!((v + 0.55).abs() < 1e-4, "{v}");
    // Pushed up through 100 kΩ, it holds back 1 µA only.
    let (v, _) = out(25.0, "VP p 0 5\nRP p out 100k");
    assert!((v - 4.9).abs() < 1e-3, "{v}");
    // With no supply it gives nothing and takes nothing.
    let data = run("t\nVS vs 0 0\nX1 vs out 0 lm35\nRL out 0 10k\n.op\n");
    assert!(data.signal("V(out)").unwrap().values[0].abs() < 1e-9);
}

/// With nothing at its output but a capacitor, at 0 °C and from a supply that starts at 0,
/// it still has one answer.
#[test]
fn an_lm35_needs_no_load() {
    for (temp, supply, want) in [
        (0.0, 5.0, 0.0),
        (-20.0, 5.0, 0.0),
        (25.0, 5.0, 0.25),
        (25.0, 0.0, 0.0),
    ] {
        for load in ["", "C1 out 0 1n"] {
            let v = op(
                &format!("t\nVS vs 0 {supply}\nX1 vs out 0 lm35 temp={temp}\n{load}\n.op\n"),
                "V(out)",
            );
            assert!((v - want).abs() < 1e-6, "{temp} degC, {supply} V: {v}");
        }
    }
    let data = run(
        "t\nVS vs 0 PULSE(0 5 1u 1u 1u 1 2)\nX1 vs out 0 lm35\nR1 out f 10k\nC1 f 0 100n\n.tran 0 20m\n",
    );
    let v = *data.signal("V(f)").unwrap().values.last().unwrap();
    assert!((v - 0.25).abs() < 1e-4, "{v}");
}

/// Fig. 5, no load: the lowest supply is 3.21 V at 25 °C and 3.77 V at 125 °C. Below it the
/// output falls with the supply (SimF's assumption).
#[test]
fn an_lm35_needs_its_lowest_supply() {
    for (temp, lowest) in [(-55.0, 2.77), (25.0, 3.21), (125.0, 3.77), (150.0, 3.91)] {
        for below in [-0.1, 0.1, 0.2] {
            let v = op(
                &format!(
                    "t\nVS vs 0 {}\nX1 vs out 0 lm35 temp={temp}\nVN n 0 -5\nR1 out n 100k\n.op\n",
                    lowest - below
                ),
                "V(out)",
            );
            let falls: f64 = if temp < 0.0 {
                0.0
            } else {
                f64::max(below, 0.0)
            };
            let want = 0.01 * temp - falls;
            assert!(
                (v - want).abs() < 1e-3,
                "{temp} degC, {below} V below: {v}, {want}"
            );
        }
    }
}

/// The slider joins `com` to one side or the other, also when it is moved in a run.
#[test]
fn a_slide_switch_changes_over() {
    for (part, a, b) in [
        ("slide_switch", 5.0, 0.0),
        ("slide_switch on=1", 0.0, 5.0),
        ("slide_switch on=0.5", 5.0, 0.0),
    ] {
        let data = run(&format!(
            "s\nV1 com 0 5\nX1 a com b {part}\nR1 a 0 1k\nR2 b 0 1k\n.op\n"
        ));
        let at = |s: &str| data.signal(s).unwrap().values[0];
        assert!((at("V(a)") - a).abs() < 1e-3, "{part}: {}", at("V(a)"));
        assert!((at("V(b)") - b).abs() < 1e-3, "{part}: {}", at("V(b)"));
    }
    let options = ParseOptions {
        live: vec!["x1.on".into()],
        ..ParseOptions::default()
    };
    let text = "s\nV1 com 0 5\nX1 a com b slide_switch\nR1 a 0 1k\nR2 b 0 1k\n.tran 0 2m\n";
    let netlist = parse_with(text, std::path::Path::new("."), &options).unwrap();
    let live = netlist.live_parameter("x1.on").unwrap();
    let mut sim = prepare(&netlist, &RunSettings::default()).unwrap();
    let mut run = sim.begin_transient(&netlist.transient().unwrap()).unwrap();
    sim.advance(&mut run, 1e-3).unwrap();
    live.set(&mut sim, &mut run, 1.0).unwrap();
    sim.advance(&mut run, 2e-3).unwrap();
    let points = run.take_points();
    let last = |s: &str| *points.signal(s).unwrap().values.last().unwrap();
    assert!(last("V(a)").abs() < 1e-3 && (last("V(b)") - 5.0).abs() < 1e-3);
}

/// Every key joins its own row and column, and no other pair.
#[test]
fn each_key_of_a_keypad_joins_its_row_and_column() {
    for (part, columns) in [("keypad_4x4", 4), ("keypad_4x3", 3)] {
        for row in 1..=4 {
            for column in 1..=columns {
                // 5 V on the key's row; every other pin to ground through 10 kΩ.
                let rows = (1..=4).map(|r| format!("r{r}"));
                let pins: Vec<String> =
                    rows.chain((1..=columns).map(|c| format!("c{c}"))).collect();
                let mut text = format!("k\nV1 r{row} 0 5\n");
                for pin in &pins {
                    text.push_str(&format!("R{pin} {pin} 0 10k\n"));
                }
                text.push_str(&format!(
                    "X1 {} {part} k{row}{column}=1 labels=\"a b * 0 # +\"\n.op\n",
                    pins.join(" ")
                ));
                let data = run(&text);
                for pin in &pins {
                    let up = *pin == format!("r{row}") || *pin == format!("c{column}");
                    let v = data.signal(&format!("V({pin})")).unwrap().values[0];
                    assert!(
                        (v > 4.9) == up && (v < 0.1) != up,
                        "{part} {row}{column} {pin}: {v}"
                    );
                }
            }
        }
    }
}

/// The forward voltage of a red segment at the points read from the datasheets' "Forward
/// Current vs. Forward Voltage" (Kingbright SC56-11EWA, DSAP6671 V.1A, p. 3; the other
/// three have the same curve), within 2 % and 20 mV, for every segment of both displays,
/// with a common cathode and a common anode. Only the pins of a segment's own LED pass
/// current.
#[test]
fn every_segment_is_an_led_of_its_datasheets_curve() {
    let segments = ["a", "b", "c", "d", "e", "f", "g", "dp"];
    let curve = [
        (1.0, 1.65),
        (2.0, 1.70),
        (5.0, 1.80),
        (10.0, 1.905),
        (15.0, 1.95),
        (20.0, 2.0),
    ];
    for (part, digits) in [("seven_segment", 1), ("seven_segment_4", 4)] {
        let commons: Vec<String> = (1..=digits)
            .map(|d| {
                if digits == 1 {
                    "com".into()
                } else {
                    format!("com{d}")
                }
            })
            .collect();
        for common in ["cathode", "anode"] {
            for segment in segments {
                for com in &commons {
                    let points = if segment == "a" {
                        &curve[..]
                    } else {
                        &curve[3..4]
                    };
                    for &(ma, read) in points {
                        let (from, to) = match common {
                            "cathode" => (segment, com.as_str()),
                            _ => (com.as_str(), segment),
                        };
                        let mut text = format!(
                            "d\nI1 0 {from} {ma}m\nV0 {to} 0 0\nX1 {} {} {part} common={common}\n",
                            segments.join(" "),
                            commons.join(" ")
                        );
                        for pin in segments
                            .iter()
                            .copied()
                            .chain(commons.iter().map(|c| c.as_str()))
                        {
                            text.push_str(&format!("R{pin} {pin} 0 100meg\n"));
                        }
                        let v = op(&(text + ".op\n"), &format!("V({from})"));
                        assert!(
                            (v - read).abs() <= f64::max(0.02 * read, 0.020),
                            "{part} {common} {segment} {com} at {ma} mA: {v}, read {read}"
                        );
                    }
                }
            }
        }
    }
    // Each other colour is the LED's of that colour.
    for (part, pins) in [
        ("seven_segment", "a 0 0 0 0 0 0 0 0"),
        ("seven_segment_4", "a 0 0 0 0 0 0 0 0 n2 n3 n4"),
    ] {
        for color in ["green", "yellow", "blue", "white"] {
            for ma in [1, 20] {
                let v = |part: &str| {
                    let rest = "R2 n2 0 1g\nR3 n3 0 1g\nR4 n4 0 1g";
                    op(
                        &format!("d\nI1 0 a {ma}m\nX1 {part} color={color}\n{rest}\n.op\n"),
                        "V(a)",
                    )
                };
                let (segment, led) = (v(&format!("{pins} {part}")), v("a 0 led"));
                assert!(
                    (segment - led).abs() < 1e-6,
                    "{part} {color}: {segment}, {led}"
                );
            }
        }
    }
    // The other way round it is dark: a common cathode display with its segment low.
    let dark = op(
        "d\nV1 com 0 5\nX1 a b c d e f g dp com seven_segment\nR1 a 0 1k\nRb b 0 1k\nRc c 0 1k\n\
         Rd d 0 1k\nRe e 0 1k\nRf f 0 1k\nRg g 0 1k\nRp dp 0 1k\n.op\n",
        "V(a)",
    );
    assert!(dark.abs() < 1e-4, "{dark}");
}
