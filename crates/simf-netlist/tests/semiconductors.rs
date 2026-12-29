//! Diodes, transistors, regulators, the optocoupler and the comparators against their datasheets:
//! each figure is measured in the circuit that defines it and compared with the value read from the
//! document that the component's file names, never with the fit's own.

use simf_core::Dataset;
use simf_netlist::{parse, simulate};

fn run(lines: &str) -> Dataset {
    let netlist = format!("semiconductors\n{lines}\n");
    let parsed = parse(&netlist).unwrap_or_else(|e| panic!("{e}\n{netlist}"));
    let simulation = simulate(&parsed).unwrap_or_else(|e| panic!("{e}\n{netlist}"));
    simulation.runs[0].datasets[0].clone()
}

fn point(lines: &str) -> Dataset {
    run(&format!("{lines}\n.op"))
}

fn value(data: &Dataset, name: &str) -> f64 {
    *data.signal(name).unwrap().values.last().unwrap()
}

#[track_caller]
fn near(what: &str, got: f64, want: f64, tolerance: f64) {
    assert!(
        (got - want).abs() <= tolerance,
        "{what}: {got}, not {want} ± {tolerance}"
    );
}

/// Within a fraction of the wanted value.
#[track_caller]
fn about(what: &str, got: f64, want: f64, fraction: f64) {
    near(what, got, want, fraction * want.abs());
}

/// The time at which a signal first crosses `level` after `from`, straight between points.
fn crossing(data: &Dataset, name: &str, level: f64, from: f64) -> f64 {
    let time = &data.signal("time").unwrap().values;
    let v = &data.signal(name).unwrap().values;
    let k = (1..v.len())
        .find(|&k| time[k] > from && (v[k - 1] < level) != (v[k] < level))
        .unwrap_or_else(|| panic!("{name} never crosses {level}"));
    time[k - 1] + (time[k] - time[k - 1]) * (level - v[k - 1]) / (v[k] - v[k - 1])
}

/// The capacitance of `part` (whose nodes are `x` and 0) with `bias` volts on `x`.
fn capacitance(part: &str, bias: f64) -> f64 {
    let data = run(&format!(
        "V1 x 0 DC {bias} AC 1\n{part}\n.ac lin 1 1Meg 1Meg"
    ));
    data.signal("I(V1)").unwrap().complex(0).im.abs() / (std::f64::consts::TAU * 1e6)
}

/// Vishay 88503 (Figs. 4 and 6), 81857 (Fig. 2) and 88525 (Figs. 3 and 6), at 25 °C.
#[test]
fn diodes_follow_their_curves() {
    type Points<'a> = &'a [(f64, f64)];
    let cases: [(&str, Points, Points, f64); 3] = [
        (
            "1n4007",
            &[(0.01, 0.62), (0.1, 0.747), (1.0, 0.903), (10.0, 1.355)],
            &[(1.0, 19.3e-12), (10.0, 10.9e-12), (100.0, 5.05e-12)],
            1000.0,
        ),
        (
            "1n4148",
            &[(1e-5, 0.38), (1e-3, 0.609), (0.01, 0.729), (0.1, 0.873)],
            // The most of its table.
            &[(1e-3, 4e-12)],
            100.0,
        ),
        (
            "1n5819",
            &[(0.01, 0.17), (0.1, 0.25), (1.0, 0.389), (3.0, 0.524)],
            &[(1.0, 154e-12), (10.0, 69e-12), (40.0 - 5.0, 38e-12)],
            40.0,
        ),
    ];
    for (name, forward, capacitances, breakdown) in cases {
        for (i, v) in forward {
            let data = point(&format!("I1 0 a {i}\nX1 a 0 {name}"));
            near(&format!("{name} at {i} A"), value(&data, "V(a)"), *v, 0.02);
        }
        for (v, c) in capacitances {
            let got = capacitance(&format!("X1 0 x {name}"), *v);
            about(&format!("{name}'s capacitance at {v} V"), got, *c, 0.05);
        }
        // Blocking up to its rating, and breaking down there.
        let data = point(&format!("V1 k 0 {}\nX1 0 k {name}", 0.9 * breakdown));
        let leak = -value(&data, "I(V1)");
        assert!((0.0..1e-3).contains(&leak), "{name} leaks {leak} A");
        let data = point(&format!("I1 0 k 10m\nX1 0 k {name}"));
        about(name, value(&data, "V(k)"), breakdown, 0.01);
    }
}

/// Vishay 81857, p. 2: from 10 mA to -10 mA it stops conducting (1 mA) in 8 ns at the most. An
/// ordinary rectifier's charge would take microseconds.
#[test]
fn the_1n4148_turns_off_in_nanoseconds() {
    let data = run("I1 0 k 0 PULSE(-10m 10m 100n 10p 10p 1u 2u)\n\
                    VS a 0 0\nX1 a k 1n4148\nRL k 0 1Meg\nVC c 0 5\nXC k c 1n5819\n\
                    .tran 0.05n 150n 0 0.05n");
    // The current of the diode, by the source at its anode: reversed, then under 1 mA.
    let time = &data.signal("time").unwrap().values;
    let i = &data.signal("I(VS)").unwrap().values;
    let off = (0..time.len())
        .find(|&k| time[k] > 101e-9 && i[k].abs() < 1e-3)
        .unwrap();
    let trr = time[off] - 100e-9;
    assert!((2e-9..8e-9).contains(&trr), "{trr}");
}

/// Vishay 85816, p. 2: VZ at IZT and the resistance ZZT there, and Fig. 2, forward.
#[test]
fn a_zener_has_its_voltage_and_its_resistance() {
    for (vz, izt, zzt) in [
        (3.3, 0.076, 10.0),
        (5.1, 0.049, 7.0),
        (6.2, 0.041, 2.0),
        (12.0, 0.021, 9.0),
        (24.0, 0.0105, 25.0),
    ] {
        let at = |i: f64| {
            let data = point(&format!("I1 0 k {i}\nX1 0 k zener voltage={vz}"));
            value(&data, "V(k)")
        };
        about(&format!("{vz} V"), at(izt), vz, 0.002);
        let slope = (at(1.02 * izt) - at(0.98 * izt)) / (0.04 * izt);
        about(&format!("the resistance of {vz} V"), slope, zzt, 0.02);
    }
    for (i, v) in [(1e-5, 0.554), (1e-3, 0.695), (0.099, 0.875)] {
        let data = point(&format!("I1 0 a {i}\nX1 a 0 zener"));
        near("forward", value(&data, "V(a)"), v, 0.01);
    }
}

/// A transistor's collector current and voltage are set, and a loop finds its base current: gives
/// that and the voltage of its base. `sign` is -1 for a PNP.
fn base(name: &str, sign: f64, ic: f64, vce: f64) -> (f64, f64) {
    let data = point(&format!(
        "VC c 0 {}\nX1 c b 0 {name}\nB1 0 b I={sign}*max(0, min({ic}, 1k*({ic} + {sign}*I(VC))))\n\
         RB b 0 1G",
        sign * vce
    ));
    let measured = -sign * value(&data, "I(VC)");
    about(name, measured, ic, 1e-3);
    (1e3 * (ic - measured), sign * value(&data, "V(b)"))
}

/// The voltages of the collector and the base with a forced gain.
fn saturated(name: &str, sign: f64, ic: f64, ratio: f64) -> (f64, f64) {
    let (ic, ib) = (sign * ic, sign * ic / ratio);
    let data = point(&format!("IC 0 c {ic}\nIB 0 b {ib}\nX1 c b 0 {name}"));
    (sign * value(&data, "V(c)"), sign * value(&data, "V(b)"))
}

/// The curves of onsemi's BC550/D, BC556B/D, 2N3903/D, 2N3906/D and TIP120/D, as the files list
/// them: the current, the gain, the base's voltage, and the collector's when fully on.
#[test]
fn transistors_follow_their_curves() {
    type Row = (f64, f64, f64, f64);
    let none = f64::NAN;
    let cases: [(&str, f64, f64, f64, &[Row]); 5] = [
        (
            "bc547",
            1.0,
            5.0,
            10.0,
            &[
                (1e-3, 200.0, 0.653, 0.037),
                (0.01, 200.0, 0.727, 0.046),
                (0.1, 178.0, 0.8, 0.149),
            ],
        ),
        (
            "bc557",
            -1.0,
            10.0,
            10.0,
            &[
                (1e-3, 278.0, 0.654, 0.051),
                (0.01, 315.0, 0.736, 0.071),
                (0.1, 223.0, 0.933, 0.315),
            ],
        ),
        (
            "2n3904",
            1.0,
            1.0,
            10.0,
            &[
                (1e-4, 88.0, none, none),
                (0.01, 200.0, 0.708, 0.102),
                (0.05, 97.8, 0.79, 0.198),
            ],
        ),
        (
            "2n3906",
            -1.0,
            1.0,
            10.0,
            &[
                (1e-4, 156.0, none, none),
                (0.01, 200.0, 0.739, 0.094),
                (0.05, 108.0, 0.818, 0.147),
            ],
        ),
        (
            "tip120",
            1.0,
            4.0,
            250.0,
            &[
                (0.1, 520.0, 1.25, 0.72),
                (1.0, 3340.0, 1.43, 0.85),
                (3.0, 4070.0, 1.7, 1.14),
                (5.0, 2580.0, 2.01, 1.42),
            ],
        ),
    ];
    for (name, sign, vce, ratio, rows) in cases {
        for &(ic, gain, vbe, vsat) in rows {
            let (ib, vb) = base(name, sign, ic, vce);
            about(&format!("{name}'s gain at {ic} A"), ic / ib, gain, 0.15);
            if vbe.is_nan() {
                continue;
            }
            near(&format!("{name}'s VBE at {ic} A"), vb, vbe, 0.055);
            let (vc, _) = saturated(name, sign, ic, ratio);
            let within = 0.01 + 0.05 * vsat;
            near(&format!("{name}'s VCE at {ic} A"), vc, vsat, within);
        }
    }
    // The diode across a TIP120 is a 1N4007's: Vishay 88503, Fig. 4.
    let data = point("I1 0 e 1\nX1 0 0 e tip120");
    near(
        "the TIP120's diode at 1 A",
        value(&data, "V(e)"),
        0.903,
        0.03,
    );
}

/// fT: the frequency times the gain there, far above its corner.
#[test]
fn transistors_have_their_bandwidth() {
    for (name, sign, ic, vce, ft) in [
        ("bc547", 1.0, 0.03, 5.0, 358e6),    // Fig. 6
        ("bc557", -1.0, 0.02, 10.0, 244e6),  // Fig. 6
        ("2n3904", 1.0, 0.01, 20.0, 300e6),  // the least of p. 2
        ("2n3906", -1.0, 0.01, 20.0, 250e6), // the least of p. 2
    ] {
        let (ib, _) = base(name, sign, ic, vce);
        let data = run(&format!(
            "VC c 0 {}\nX1 c b 0 {name}\nIB 0 b DC {} AC 1\n.ac lin 1 30Meg 30Meg",
            sign * vce,
            sign * ib
        ));
        let gain = data.signal("I(VC)").unwrap().complex(0).norm();
        about(name, 30e6 * gain, ft, 0.12);
    }
}

/// The storage time of 2N3903/D, Fig. 7: 127 ns at 10 mA with 1 mA on and 1 mA off (its t's is ts
/// less an eighth of tf, 52 ns there). For the 2N3906 it is the file's own estimate, under the
/// 225 ns of its table.
#[test]
fn a_saturated_transistor_takes_its_time_to_turn_off() {
    for (name, sign, want) in [("2n3904", 1.0, 133e-9), ("2n3906", -1.0, 150e-9)] {
        let data = run(&format!(
            "VC s 0 {}\nRC s c 275\nX1 c b 0 {name}\n\
             IB 0 b PULSE({} {} 2u 1n 1n 1u 2u)\nD1 {} DC\n.model DC D\n.tran 1n 2.6u 0 1n",
            sign * 3.0,
            sign * 1e-3,
            -sign * 1e-3,
            if sign > 0.0 { "0 b" } else { "b 0" },
        ));
        // From the base's turn to 10 % of the way.
        let up = crossing(&data, "V(c)", sign * 0.4, 2e-6) - 2e-6;
        about(name, up, want, 0.15);
    }
}

/// onsemi NDS7002A/D (Figs. 5, 8, 10, table p. 3) and Infineon's IRLZ44NPbF and IRF540NPbF
/// (Figs. 1, 3, 6, 7).
#[test]
fn mosfets_follow_their_curves() {
    // The gate, the drain, the drain's current, and how near.
    type Points<'a> = &'a [(f64, f64, f64, f64)];
    // The drain's supply, its current, and the charges: while the drain falls, and up to a voltage.
    type Charge = (f64, f64, f64, f64, f64);
    let cases: [(&str, Points, Points, Charge); 3] = [
        (
            "2n7000",
            &[
                (3.0, 10.0, 0.05, 0.15),
                (4.0, 10.0, 0.32, 0.1),
                (5.0, 10.0, 0.7, 0.12),
                (10.0, 0.6, 0.5, 0.05),
                (4.5, 0.135, 0.075, 0.15),
            ],
            &[(0.01, 0.685, 0.0, 0.0), (0.5, 0.87, 0.0, 0.0)],
            (25.0, 0.5, 0.6e-9, 10.0, 1.72e-9),
        ),
        (
            "irlz44n",
            &[
                (2.25, 25.0, 1.0, 0.1),
                (3.0, 25.0, 18.0, 0.1),
                (5.0, 25.0, 96.0, 0.1),
                (4.0, 0.1, 4.4, 0.1),
                (10.0, 0.5, 31.0, 0.05),
            ],
            &[(10.0, 0.86, 0.0, 0.0), (50.0, 1.18, 0.0, 0.0)],
            (44.0, 25.0, 16e-9, 5.0, 32e-9),
        ),
        (
            "irf540n",
            &[
                (4.5, 50.0, 11.5, 0.1),
                (5.0, 50.0, 28.0, 0.1),
                (7.0, 50.0, 97.0, 0.1),
                (5.0, 0.5, 12.0, 0.1),
                (10.0, 1.0, 29.0, 0.05),
            ],
            &[(1.0, 0.74, 0.0, 0.0), (50.0, 1.19, 0.0, 0.0)],
            (80.0, 16.0, 13e-9, 10.0, 47e-9),
        ),
    ];
    for (name, on, diode, (supply, load, falling, up_to, total)) in cases {
        for &(vgs, vds, id, within) in on {
            let data = point(&format!("VG g 0 {vgs}\nVD d 0 {vds}\nX1 d g 0 {name}"));
            let what = format!("{name} at VGS {vgs} V, VDS {vds} V");
            about(&what, -value(&data, "I(VD)"), id, within);
        }
        for &(i, v, _, _) in diode {
            let data = point(&format!("I1 0 s {i}\nX1 0 s s {name}"));
            near(&format!("{name}'s diode"), value(&data, "V(s)"), v, 0.025);
        }
        // The gate's charge: a steady current into the gate, the drain's held by a source.
        let ig = total / 1e-6;
        let data = run(&format!(
            "VD s 0 {supply}\nID s d {load}\nD1 d s DC\n.model DC D(N=0.01)\nX1 d g 0 {name}\n\
             IG 0 g PULSE(0 {ig} 0 1n 1n 1 2)\n.ic V(g)=0\nRG g 0 1G\n.tran 1n 1.5u 0 1n",
        ));
        let low = crossing(&data, "V(d)", 0.1 * supply, 0.0);
        let high = crossing(&data, "V(d)", 0.9 * supply, 0.0);
        let fell = ig * (low - high) / 0.8;
        about(&format!("{name}'s falling charge"), fell, falling, 0.1);
        let charge = ig * crossing(&data, "V(g)", up_to, 0.0);
        about(&format!("{name}'s gate charge"), charge, total, 0.1);
    }
}

/// TI SNOSBT0L, p. 6 and Figs. 10 and 11, and Advanced Monolithic Systems' AMS1117, p. 3.
#[test]
fn fixed_regulators_hold_their_voltage() {
    let out = |name: &str, vin: f64, load: f64| {
        let data = point(&format!(
            "V1 in 0 {vin}\nX1 in 0 out {name}\nI1 out 0 {load}"
        ));
        (value(&data, "V(out)"), -value(&data, "I(V1)") - load)
    };
    let (v, own) = out("lm7805", 10.0, 5e-3);
    near("7805", v, 5.0, 1e-3);
    about("the 7805's own current", own, 5e-3 + 0.5e-3, 0.02);
    near(
        "line",
        out("lm7805", 25.0, 0.5).0 - out("lm7805", 7.0, 0.5).0,
        3e-3,
        1e-4,
    );
    near("load", v - out("lm7805", 10.0, 1.5).0, 10e-3, 1e-3);
    // 0.1 V lower with this much across it.
    for (load, drop) in [(0.5, 1.58), (1.0, 1.83)] {
        near("dropout", out("lm7805", 4.9 + drop, load).0, 4.9, 0.01);
    }
    // A short circuit, and none with no supply.
    let short = |name: &str, vin: f64| {
        let data = point(&format!("V1 in 0 {vin}\nX1 in 0 out {name}\nVS out 0 0"));
        value(&data, "I(VS)")
    };
    about("8 V across it", short("lm7805", 8.0), 2.4, 0.01);
    about("30 V across it", short("lm7805", 30.0), 0.9, 0.01);
    near("no supply", out("lm7805", 0.0, 0.0).0, 0.0, 1e-3);

    let (v, own) = out("ams1117_33", 4.8, 0.0);
    near("AMS1117", v, 3.3, 1e-3);
    about("the AMS1117's own current", own, 5e-3 + 0.33e-3, 0.02);
    near("load", v - out("ams1117_33", 4.8, 0.8).0, 3e-3, 1e-4);
    near("line", out("ams1117_33", 15.3, 0.0).0 - v, 0.5e-3, 5e-5);
    near("dropout", out("ams1117_33", 3.2 + 1.1, 0.8).0, 3.2, 0.01);
    about("its limit", short("ams1117_33", 4.8), 1.1, 0.01);
}

/// TI SLVS044Z: equation 2 (p. 16), the table of p. 8 and Figs. 6-18 and 6-20.
#[test]
fn the_lm317_follows_its_resistors() {
    // `load` is all that the output gives, its resistors included: ohms for about that at `v`.
    let run = |vin: f64, r1: f64, r2: f64, (v, load): (f64, f64)| {
        let load = v / (load - 1.25 / r1).max(1e-12);
        let data = point(&format!(
            "V1 in 0 {vin}\nX1 in adj out lm317\nR1 out adj {r1}\nR2 adj 0 {r2}\nRL out 0 {load}"
        ));
        value(&data, "V(out)")
    };
    for (r1, r2) in [(240.0, 720.0), (240.0, 1680.0), (120.0, 1e-3)] {
        let want = 1.25 * (1.0 + r2 / r1) + 50e-6 * r2;
        about(
            "its voltage",
            run(want + 5.0, r1, r2, (want, 0.01)),
            want,
            5e-4,
        );
    }
    // 1.5 A take 0.1 % off, and 35 V more across it add 0.35 %.
    let v = run(15.0, 240.0, 1680.0, (10.0, 0.01));
    let loaded = run(15.0, 240.0, 1680.0, (10.0, 1.5));
    near("load", (v - loaded) / v, 1e-3, 1e-4);
    let far = run(50.0, 240.0, 1680.0, (10.0, 0.01));
    near("line", (far - v) / v, 35e-4, 1e-4);
    // With 0.1 V less than its voltage it needs 2.02 V across it at 1 A.
    let v = run(3.2 + 2.02, 240.0, 390.6, (3.2, 1.0));
    near("dropout", v, 3.2, 0.02);
    // Without the least load the output rises. It gives 1.3 mA with 5 V across it and 3.5 mA with
    // 40 V, on a straight line, and ADJ 50 µA more into the 7.6 kΩ: 14.0 V.
    let v = run(20.0, 2400.0, 7600.0, (1.0, 0.0));
    near("without a load", v, 14.0, 0.1);
    let data = point("V1 in 0 9\nX1 in 0 out lm317\nVS out 0 0");
    about("its limit", value(&data, "I(VS)"), 2.2, 0.01);
}

/// Sharp D2-A03101EN, pp. 4 and 5, Figs. 7 and 13.
#[test]
fn an_optocoupler_passes_its_light() {
    for (i, v) in [(1e-3, 1.07), (0.01, 1.19), (0.05, 1.4)] {
        let data = point(&format!("I1 0 a {i}\nX1 a 0 c 0 pc817\nRC c 0 1k"));
        near("its light", value(&data, "V(a)"), v, 0.015);
    }
    for ctr in [80.0, 200.0, 600.0] {
        let data = point(&format!("I1 0 a 5m\nX1 a 0 c 0 pc817 ctr={ctr}\nVC c 0 5"));
        about(
            "its ratio",
            -value(&data, "I(VC)"),
            5e-3 * ctr / 100.0,
            0.02,
        );
    }
    let data = point("I1 0 a 20m\nX1 a 0 c 0 pc817\nI2 0 c 1m");
    near("fully on", value(&data, "V(c)"), 0.1, 0.02);
    // No wire joins its sides: 100 V between them move nothing.
    let data = point("I1 g a 5m\nVG g 0 100\nX1 a g c 0 pc817\nVC c 0 5");
    about("insulated", -value(&data, "I(VC)"), 10e-3, 0.02);
    // 10 % to 90 % of 2 mA, in 100 Ω and in 10 kΩ.
    for (rl, vcc, ic, rise, within) in [
        (100.0, 2.2, 2e-3, 4e-6, 0.3),
        (10e3, 7.0, 0.5e-3, 76e-6, 0.3),
    ] {
        let led = ic / 2.0;
        let data = run(&format!(
            "I1 0 a PULSE(0 {led} 0 10n 10n 1m 2m)\nX1 a 0 c 0 pc817\nVC s 0 {vcc}\nRL s c {rl}\n\
             .tran 0.1u 600u 0 0.2u"
        ));
        let v = &data.signal("V(c)").unwrap().values;
        let (from, to) = (vcc, *v.last().unwrap());
        let at = |part: f64| crossing(&data, "V(c)", from + part * (to - from), 0.0);
        about("its rise", at(0.9) - at(0.1), rise, within);
    }
}

/// TI SLCS005AH (pp. 8 and 10) and SLCS006Z (pp. 10 and 12).
#[test]
fn comparators_pull_down_in_time() {
    for (name, low, supply) in [("lm393", 0.13, 225e-6), ("lm339", 0.15, 200e-6)] {
        let out = |inp: f64, inn: f64, load: &str| {
            point(&format!(
                "VP p 0 {inp}\nVN n 0 {inn}\nVCC vcc 0 5\nX1 p n vcc 0 out {name}\n{load}"
            ))
        };
        let data = out(1.0, 2.0, "I1 0 out 4m");
        near("low", value(&data, "V(out)"), low, 1e-3);
        about("its supply", -value(&data, "I(VCC)"), supply, 0.01);
        let data = out(1.0, 2.0, "V1 out 0 1.5");
        about("the most it takes", -value(&data, "I(V1)"), 16e-3, 0.02);
        // Open, it follows the resistor, also above its own supply.
        let data = out(2.0, 1.0, "V1 up 0 12\nR1 up out 5.1k");
        near("high", value(&data, "V(out)"), 12.0, 1e-3);
        // Its table's gain is 200 V/mV: 50 µV turn a real one, and here no more are needed.
        let data = out(1.000_05, 1.0, "V1 up 0 5\nR1 up out 5.1k");
        near("+50 µV", value(&data, "V(out)"), 5.0, 0.01);
        let data = out(0.999_95, 1.0, "V1 up 0 5\nR1 up out 5.1k");
        assert!(value(&data, "V(out)") < 0.1);

        // It works from 2 V of supply, and with 1 V its output is open.
        for (supply, low) in [(2.0, true), (1.0, false)] {
            let data = point(&format!(
                "VP p 0 0.1\nVN n 0 0.5\nVCC vcc 0 {supply}\nX1 p n vcc 0 out {name}\n\
                 V1 up 0 5\nR1 up out 10k"
            ));
            assert_eq!(value(&data, "V(out)") < 0.1, low, "{name} at {supply} V");
        }

        // 5.1 kΩ to 5 V and 15 pF: a step of 100 mV that goes 5 mV beyond, and a large one.
        for (from, to, delay) in [(1.095, 0.995, 1.3e-6), (3.0, 0.0, 0.3e-6)] {
            let data = run(&format!(
                "VP p 0 PULSE({from} {to} 5u 1n 1n 1 2)\nVN n 0 1\nVCC vcc 0 5\n\
                 X1 p n vcc 0 out {name}\nR1 vcc out 5.1k\nC1 out 0 15p\n.tran 10n 10u 0 10n"
            ));
            let got = crossing(&data, "V(out)", 1.4, 5e-6) - 5e-6;
            about("its delay", got, delay, 0.1);
        }
    }
}

/// The outputs of several, tied together, are low while any is: what they are used for.
#[test]
fn comparators_share_a_wire() {
    for (a, b, high) in [(2.0, 2.0, true), (2.0, 0.5, false), (0.5, 0.5, false)] {
        let data = point(&format!(
            "VA a 0 {a}\nVB b 0 {b}\nVR r 0 1\nVCC vcc 0 5\nX1 a r vcc 0 out lm393\n\
             X2 b r vcc 0 out lm393\nR1 vcc out 10k"
        ));
        assert_eq!(value(&data, "V(out)") > 4.9, high, "{a} {b}");
    }
}

/// A motor from a pin, as everybody builds it, with the pin low: nothing flows, and that must be
/// found too. (A drain resistance of 0.24 mΩ once gave more rounding than the currents may have.)
#[test]
fn a_motor_that_is_off_has_an_operating_point() {
    for name in ["2n7000", "irlz44n", "irf540n", "tip120", "bc547"] {
        for supply in [6, 12, 48] {
            let data = point(&format!(
                "V1 v 0 {supply}\nXM1 v d dc_motor\nXD1 d v 1n4007\nR1 g 0 100\n\
                 XQ1 d g 0 {name}\nXLED1 n1 c led color=yellow\nR3 v n1 180\nRC c 0 1G"
            ));
            near(name, value(&data, "V(d)"), f64::from(supply), 1e-3);
        }
    }
}

/// A supply that rises in 1 µs, with a small load and no capacitor: the output rises to its
/// voltage and hardly beyond.
#[test]
fn a_regulator_keeps_a_supply_s_edge_from_its_output() {
    for (name, volts, rest) in [
        ("lm7805", 5.0, "X1 in 0 out lm7805"),
        ("ams1117_33", 3.3, "X1 in 0 out ams1117_33"),
        (
            "lm317",
            5.05,
            "X1 in adj out lm317\nR1 out adj 240\nR2 adj 0 720",
        ),
    ] {
        let data = run(&format!(
            "V1 in 0 PULSE(0 12 1u 1u 1u 1 2)\n{rest}\nRL out 0 1k\n.tran 10n 20u 0 10n"
        ));
        let out = &data.signal("V(out)").unwrap().values;
        let highest = out.iter().copied().fold(0.0, f64::max);
        about(name, *out.last().unwrap(), volts, 0.01);
        assert!(highest < 1.02 * volts, "{name}: {highest} V");
    }
}

/// A knob turned during a run takes a regulator into dropout and out of it, at once: its output
/// goes there, whatever the solver's first guess.
#[test]
fn a_regulator_goes_into_dropout_and_back() {
    for (name, netlist) in [
        // The LM317's voltage: at 0, 2 kΩ below it ask for more than the 12 V allow.
        (
            "lm317",
            "V1 s 0 12\nXD1 s in 1n5819\nX1 in adj out lm317\nR1 out adj 240\n\
             XP adj 0 nc potentiometer r=2k\nRL out 0 100",
        ),
        (
            "lm317",
            "V1 s 0 12\nXP s in 0 potentiometer r=20\nX1 in adj out lm317\nR1 out adj 240\n\
             R2 adj 0 720\nRL out 0 50",
        ),
        // The others' supply, through a divider with a load on the output.
        (
            "lm7805",
            "V1 s 0 12\nXP s in 0 potentiometer r=20\nX1 in 0 out lm7805\nRL out 0 50",
        ),
        (
            "ams1117_33",
            "V1 s 0 12\nXP s in 0 potentiometer r=20\nX1 in 0 out ams1117_33\nRL out 0 50",
        ),
    ] {
        // Its output at each tenth of the knob, by itself; the knob starts in the middle.
        let at_rest: Vec<f64> = (0..=10)
            .map(|k| {
                let turned = format!(" position={}", f64::from(k) / 10.0);
                let lines: Vec<String> = (netlist.lines())
                    .map(|l| l.to_string() + if l.starts_with("XP") { &turned } else { "" })
                    .collect();
                value(&point(&lines.join("\n")), "V(out)")
            })
            .collect();
        let (mut was, mut compared) = (5, 0);
        let options = simf_netlist::ParseOptions {
            live: vec!["XP.position".into()],
            ..Default::default()
        };
        let text = format!("a knob\n{netlist}\n.tran 1 1\n.end\n");
        let netlist = simf_netlist::parse_with(&text, std::path::Path::new("."), &options).unwrap();
        let mut sim = simf_netlist::prepare(&netlist, &Default::default()).unwrap();
        let spec = netlist.transient().unwrap();
        let mut run = sim.begin_transient(&spec).unwrap();
        let mut time = 0.0;
        for round in 0..20 {
            for k in [0, 7, 3, 1, 9, 2, 10, 4, 0, 5, 6, 0] {
                time += 1.37e-3 + 1e-5 * f64::from(round);
                sim.advance(&mut run, time)
                    .unwrap_or_else(|e| panic!("{name}, before {k}: {e}"));
                let data = run.take_points();
                // (None, if the step before went past this time.)
                if !data.signal("time").unwrap().values.is_empty() {
                    near(name, value(&data, "V(out)"), at_rest[was], 2e-3);
                    compared += 1;
                }
                was = k;
                let position = k as f64 / 10.0;
                netlist.live[0].set(&mut sim, &mut run, position).unwrap();
            }
        }
        assert!(compared > 200, "{name}: {compared}");
    }
}
