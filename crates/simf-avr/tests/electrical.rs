//! The pins' electrical values (DS40002061B §31.8, the ATmega328P's typical
//! characteristics at 25 °C), and the chip's pins in circuits at several supplies.
//!
//! The plot values below are typed here from the datasheet, separately from SimF's
//! code, so that a wrong value there fails a test.

mod common;

use common::circuit::*;
use common::*;
use simf_avr::electrical::{io_pins, reset_pin};
use simf_avr::{Config, Pin};
use simf_core::Transient;
use simf_core::waveform::SourceValue;
use simf_mcu::Electrical;

/// Output low (Figs 31-352, 31-353) and high (Figs 31-354, 31-355), 25 °C: current in
/// amperes, level in volts.
const VOL3: [(f64, f64); 4] = [(5e-3, 0.155), (10e-3, 0.32), (15e-3, 0.495), (20e-3, 0.69)];
const VOH3: [(f64, f64); 4] = [(5e-3, 2.82), (10e-3, 2.63), (15e-3, 2.42), (20e-3, 2.165)];
const VOL5: [(f64, f64); 4] = [(5e-3, 0.115), (10e-3, 0.235), (15e-3, 0.35), (20e-3, 0.47)];
const VOH5: [(f64, f64); 4] = [(5e-3, 4.87), (10e-3, 4.745), (15e-3, 4.61), (20e-3, 4.48)];

/// The plots are read to ±0.01 V.
const READING: f64 = 0.01;

/// The least-squares resistance through the origin of a curve's drops.
fn fit(points: &[(f64, f64)], drop: impl Fn(f64) -> f64) -> f64 {
    let num: f64 = points.iter().map(|&(i, v)| i * drop(v)).sum();
    let den: f64 = points.iter().map(|&(i, _)| i * i).sum();
    num / den
}

fn close(a: f64, b: f64, tolerance: f64) -> bool {
    (a - b).abs() <= tolerance
}

#[test]
fn the_output_resistances_are_the_plots_least_squares() {
    let e3 = io_pins(3.0);
    let e5 = io_pins(5.0);
    let rlow3 = fit(&VOL3, |v| v);
    let rhigh3 = fit(&VOH3, |v| 3.0 - v);
    let rlow5 = fit(&VOL5, |v| v);
    let rhigh5 = fit(&VOH5, |v| 5.0 - v);
    for (got, want, what) in [
        (e3.rlow, rlow3, "rlow at 3 V"),
        (e3.rhigh, rhigh3, "rhigh at 3 V"),
        (e5.rlow, rlow5, "rlow at 5 V"),
        (e5.rhigh, rhigh5, "rhigh at 5 V"),
    ] {
        assert!(close(got, want, 1e-9 * want), "{what}: {got} Ω, not {want}");
    }
    assert!(close(rlow5, 23.433, 1e-3) && close(rhigh3, 40.0, 1e-9));
    // Linear in VCC, from 1.8 V to 5.5 V, held beyond.
    let line = |r3: f64, r5: f64, v: f64| r3 + (v - 3.0) * (r5 - r3) / 2.0;
    for v in [1.8, 2.4, 4.0, 5.5] {
        let e = io_pins(v);
        assert!(close(e.rlow, line(rlow3, rlow5, v), 1e-9), "rlow at {v} V");
        assert!(
            close(e.rhigh, line(rhigh3, rhigh5, v), 1e-9),
            "rhigh at {v} V"
        );
    }
    for (v, held) in [(0.0, 1.8), (1.0, 1.8), (6.0, 5.5)] {
        assert_eq!(io_pins(v).rlow, io_pins(held).rlow, "at {v} V");
        assert_eq!(io_pins(v).rhigh, io_pins(held).rhigh, "at {v} V");
    }
}

#[test]
fn levels_under_load_match_the_plots() {
    // Every point of the four plots, within 1 % of VCC plus the plots' reading.
    for (vcc, vol, voh) in [(3.0, VOL3, VOH3), (5.0, VOL5, VOH5)] {
        let e = io_pins(vcc);
        for &(i, level) in &vol {
            let model = vcc * e.rlow / (e.rlow + (vcc - level) / i);
            assert!(
                close(model, level, 0.01 * vcc + READING),
                "VOL at {vcc} V, {i} A: {model} V against {level}"
            );
        }
        for &(i, level) in &voh {
            let model = vcc * (level / i) / (e.rhigh + level / i);
            assert!(
                close(model, level, 0.01 * vcc + READING),
                "VOH at {vcc} V, {i} A: {model} V against {level}"
            );
        }
    }
}

/// PB5 driving `high` (or low) into `load`, on supply `vcc`: its level once settled.
fn level(vcc: f64, high: bool, load: Load) -> f64 {
    let mut words = vec![sbi(DDRB, 5)];
    if high {
        words.push(sbi(PORTB, 5));
    }
    words.extend(sleep_idle());
    let fuses = if vcc < 2.8 { FAST_NO_BOD } else { FAST };
    let config = Config {
        clock: MHZ16,
        fuses,
        tosc: Config::TOSC,
    };
    let mut bench = bench(
        &program(&[&words]),
        config,
        SourceValue::dc(vcc),
        None,
        &[(Pin::b(5), load)],
        None,
    );
    let tran = bench.sim.transient(&Transient::new(0.0, 10e-6)).unwrap();
    *values(&tran, "V(pb5)").last().unwrap()
}

#[test]
fn a_pin_in_a_circuit_has_the_plots_levels() {
    for (vcc, vol, voh) in [(3.0, VOL3, VOH3), (5.0, VOL5, VOH5)] {
        for &(i, want) in &vol {
            let got = level(vcc, false, Load::ToSupply((vcc - want) / i));
            assert!(
                close(got, want, 0.01 * vcc + READING),
                "low at {vcc} V, {i} A: {got} V, not {want}"
            );
        }
        for &(i, want) in &voh {
            let got = level(vcc, true, Load::Resistor(want / i));
            assert!(
                close(got, want, 0.01 * vcc + READING),
                "high at {vcc} V, {i} A: {got} V, not {want}"
            );
        }
    }
    // Between the plots, the resistances are interpolated: at 4 V into 200 Ω.
    let e = io_pins(4.0);
    let got = level(4.0, true, Load::Resistor(200.0));
    let want = 4.0 * 200.0 / (200.0 + e.rhigh);
    assert!(close(got, want, 1e-6), "{got} against {want}");
}

/// The pull-up resistance read off Figs 31-346 to 31-348: where the currents at 0 V
/// and at VCC/2 both lie inside the plots' bands (which cover the four temperatures).
/// A range of currents, in amperes.
type Band = (f64, f64);

const PULL_UP: [(f64, Band, Band); 3] = [
    (1.8, (46e-6, 49e-6), (23e-6, 25e-6)),
    (2.7, (73e-6, 77e-6), (37e-6, 39e-6)),
    (5.0, (135e-6, 143e-6), (66e-6, 69e-6)),
];

#[test]
fn the_pull_up_current_matches_the_plots() {
    for (vcc, at_0, at_half) in PULL_UP {
        let r = io_pins(vcc).pull_up;
        for (v, (low, high)) in [(0.0, at_0), (vcc / 2.0, at_half)] {
            let i = (vcc - v) / r;
            assert!(
                (low..=high).contains(&i),
                "at {vcc} V, pin at {v} V: {i} A outside {low}..{high}"
            );
        }
        // In a circuit: PB5 with its pull-up on, into a source at 0 V.
        let words = [&[sbi(PORTB, 5)][..], &sleep_idle()].concat();
        let config = Config {
            clock: MHZ16,
            fuses: FAST_NO_BOD,
            tosc: Config::TOSC,
        };
        let load = Load::Source {
            value: SourceValue::dc(0.0),
            ohms: 0.0,
            farads: 0.0,
        };
        let mut bench = bench(
            &program(&[&words]),
            config,
            SourceValue::dc(vcc),
            None,
            &[(Pin::b(5), load)],
            None,
        );
        let tran = bench.sim.transient(&Transient::new(0.0, 10e-6)).unwrap();
        let i = values(&tran, "I(V0)").last().unwrap().abs();
        assert!(close(i, vcc / r, 1e-9), "at {vcc} V: {i} A");
    }
}

/// VIH and VIL of an I/O pin at 25 °C (Figs 31-356 and 31-357, pp.514-515).
const THRESHOLDS: [(f64, f64, f64); 12] = [
    (1.8, 1.01, 0.54),
    (2.0, 1.09, 0.66),
    (2.2, 1.20, 0.78),
    (2.5, 1.32, 0.97),
    (2.7, 1.42, 1.09),
    (3.0, 1.57, 1.22),
    (3.3, 1.73, 1.37),
    (3.5, 1.83, 1.44),
    (4.0, 2.09, 1.67),
    (4.5, 2.36, 1.87),
    (5.0, 2.64, 2.09),
    (5.5, 2.90, 2.30),
];

/// The input hysteresis at 25 °C (Fig 31-358, p.515; its axis says mV, its values are
/// volts). Not at 2.2 V, where it shows 0.36 V and Figs 31-356 and 31-357 0.42 V.
const HYSTERESIS: [(f64, f64); 10] = [
    (1.8, 0.473),
    (2.0, 0.42),
    (2.5, 0.34),
    (2.7, 0.337),
    (3.0, 0.35),
    (3.5, 0.39),
    (4.0, 0.435),
    (4.5, 0.48),
    (5.0, 0.55),
    (5.5, 0.595),
];

fn thresholds(e: Electrical, vcc: f64) -> (f64, f64) {
    (e.rising * vcc, e.falling * vcc)
}

#[test]
fn the_input_thresholds_follow_vcc() {
    for (vcc, vih, vil) in THRESHOLDS {
        let (rising, falling) = thresholds(io_pins(vcc), vcc);
        assert!(close(rising, vih, 1e-9), "VIH at {vcc} V: {rising}");
        assert!(close(falling, vil, 1e-9), "VIL at {vcc} V: {falling}");
    }
    // Linear between the points; the fractions held outside.
    let (rising, falling) = thresholds(io_pins(4.2), 4.2);
    assert!(close(rising, 2.09 + 0.4 * 0.27, 1e-9), "{rising}");
    assert!(close(falling, 1.67 + 0.4 * 0.20, 1e-9), "{falling}");
    let (rising, _) = thresholds(io_pins(6.0), 6.0);
    assert!(close(rising, 2.90 / 5.5 * 6.0, 1e-9), "{rising}");
    let (rising, _) = thresholds(io_pins(0.0), 1.0);
    assert!(close(rising, 1.01 / 1.8, 1e-9), "{rising}");
    for (vcc, h) in HYSTERESIS {
        let (rising, falling) = thresholds(io_pins(vcc), vcc);
        assert!(
            close(rising - falling, h, 0.02),
            "hysteresis at {vcc} V: {} against {h}",
            rising - falling
        );
    }
}

/// The RESET pin at 25 °C: VIL (Fig 31-360, p.516) and the hysteresis (Fig 31-361,
/// p.517, whose curves are labelled).
const RESET: [(f64, f64, f64); 11] = [
    (1.8, 0.75, 0.42),
    (2.0, 0.84, 0.39),
    (2.5, 1.06, 0.30),
    (2.7, 1.14, 0.245),
    (3.0, 1.27, 0.19),
    (3.3, 1.40, 0.12),
    (3.5, 1.49, 0.075),
    (4.0, 1.70, 0.0725),
    (4.5, 1.91, 0.08),
    (5.0, 2.12, 0.075),
    (5.5, 2.335, 0.08),
];

#[test]
fn the_reset_pin_has_its_own_thresholds_and_pull_up() {
    for (vcc, vil, h) in RESET {
        let (rising, falling) = thresholds(reset_pin(vcc), vcc);
        assert!(close(falling, vil, 1e-9), "VIL at {vcc} V: {falling}");
        assert!(close(rising, vil + h, 1e-9), "VIH at {vcc} V: {rising}");
    }
    // Its pull-up from the current at 0 V (Figs 31-349 to 31-351): the curves bend,
    // reaching 0 just below VCC, so the resistance holds where a button pulls it low.
    for (vcc, (low, high)) in [
        (1.8, (34e-6, 36.5e-6)),
        (2.7, (53e-6, 57e-6)),
        (5.0, (105e-6, 112e-6)),
    ] {
        let i = vcc / reset_pin(vcc).pull_up;
        assert!((low..=high).contains(&i), "at {vcc} V: {i} A");
    }
}

/// A triangle from 0 V to `vcc` and back over 2 ms on PD2 (and on PC0, PC6), the chip
/// asleep on a supply of `vcc` (AVCC `avcc`): the inputs' changes recorded.
fn triangle(vcc: f64, avcc: Option<f64>) -> simf_mcu::Activity {
    let top = avcc.unwrap_or(vcc);
    let source = |v: f64| Load::Source {
        value: pwl(&[(0.0, 0.0), (1e-3, v), (2e-3, 0.0)]),
        ohms: 0.0,
        farads: 0.0,
    };
    let fuses = if vcc < 2.8 { FAST_NO_BOD } else { FAST };
    let mut bench = bench(
        &program(&[&sleep_idle()]),
        Config {
            clock: MHZ16,
            fuses,
            tosc: Config::TOSC,
        },
        SourceValue::dc(vcc),
        avcc.map(SourceValue::dc),
        &[
            (Pin::d(2), source(vcc)),
            (Pin::c(0), source(top)),
            (Pin::c(6), source(vcc)),
        ],
        None,
    );
    bench.sim.transient(&Transient::new(0.0, 2e-3)).unwrap();
    snapshot(&bench.activity)
}

/// The voltages at which input `input` changed on a triangle to `top`.
fn crossings(a: &simf_mcu::Activity, input: usize, top: f64) -> Vec<(f64, bool)> {
    let tick = 0.5 / MHZ16;
    inputs_of(a, input)
        .into_iter()
        .map(|(t, high)| {
            let time = t as f64 * tick;
            let v = if time <= 1e-3 {
                top * time / 1e-3
            } else {
                top * (2e-3 - time) / 1e-3
            };
            (v, high)
        })
        .collect()
}

#[test]
fn an_input_switches_at_its_thresholds_whatever_vcc() {
    // A tick moves the triangle by at most 0.17 mV.
    for vcc in [1.8, 3.3, 4.2, 5.0] {
        let a = triangle(vcc, None);
        let (vih, vil) = thresholds(io_pins(vcc), vcc);
        let seen = crossings(&a, index(Pin::d(2)), vcc);
        assert_eq!(seen.len(), 2, "at {vcc} V: {seen:?}");
        assert!(
            seen[0].1 && close(seen[0].0, vih, 1e-3),
            "at {vcc} V: {seen:?}"
        );
        assert!(
            !seen[1].1 && close(seen[1].0, vil, 1e-3),
            "at {vcc} V: {seen:?}"
        );
        // The RESET pin, on its own thresholds.
        let (vih, vil) = thresholds(reset_pin(vcc), vcc);
        let seen = crossings(&a, 0, vcc);
        assert_eq!(seen.len(), 2, "RESET at {vcc} V: {seen:?}");
        assert!(close(seen[0].0, vih, 1e-3), "RESET at {vcc} V: {seen:?}");
        assert!(close(seen[1].0, vil, 1e-3), "RESET at {vcc} V: {seen:?}");
    }
}

#[test]
fn pc0_follows_avcc() {
    // VCC 5 V, AVCC 4.7 V: PC0 switches at the thresholds of 4.7 V, PD2 at those of 5 V.
    let a = triangle(5.0, Some(4.7));
    let (vih, vil) = thresholds(io_pins(4.7), 4.7);
    let seen = crossings(&a, index(Pin::c(0)), 4.7);
    assert_eq!(seen.len(), 2, "{seen:?}");
    assert!(
        close(seen[0].0, vih, 1e-3) && close(seen[1].0, vil, 1e-3),
        "{seen:?}"
    );
    assert!(close(vih, 2.36 + 0.4 * 0.28, 1e-9));
    let seen = crossings(&a, index(Pin::d(2)), 5.0);
    assert!(
        close(seen[0].0, 2.64, 1e-3) && close(seen[1].0, 2.09, 1e-3),
        "{seen:?}"
    );
    // And it drives high to AVCC.
    let words = [&[sbi(DDRC, 0), sbi(PORTC, 0)][..], &sleep_idle()].concat();
    let mut bench = bench(
        &program(&[&words]),
        Config {
            clock: MHZ16,
            fuses: FAST,
            tosc: Config::TOSC,
        },
        SourceValue::dc(5.0),
        Some(SourceValue::dc(4.7)),
        &[(Pin::c(0), Load::Resistor(1e6))],
        None,
    );
    let tran = bench.sim.transient(&Transient::new(0.0, 10e-6)).unwrap();
    let v = *values(&tran, "V(pc0)").last().unwrap();
    assert!(close(v, 4.7, 1e-3), "{v}");
}

#[test]
fn at_the_operating_point_the_pins_float_and_reset_is_pulled_up() {
    // PB5 with 10 kΩ to VCC; PC6 with 46.1 kΩ to ground, its own pull-up's value at
    // 5 V: half of VCC.
    let r = reset_pin(5.0).pull_up;
    let mut bench = bench(
        &program(&[&sleep_idle()]),
        Config::uno(),
        SourceValue::dc(5.0),
        None,
        &[
            (Pin::b(5), Load::ToSupply(10e3)),
            (Pin::c(6), Load::Resistor(r)),
        ],
        None,
    );
    let op = bench.sim.op().unwrap();
    assert!(close(values(&op, "V(pb5)")[0], 5.0, 1e-6));
    assert!(close(values(&op, "V(pc6)")[0], 2.5, 1e-6));
}
