//! The pins' electrical values: typical, at 25 °C, read off the ATmega328P's plots in
//! DS40002061B §31.8 (pp.509–518) to about ±0.01 V (outputs) and ±0.03 V (thresholds),
//! and the supply monitors' levels (Table 29-11, p.314; Figs 31-362 to 31-364).
//!
//! The datasheet's plots go from 1.8 V to 5.5 V, the output plots only at 3 V and 5 V,
//! the pull-up plots at 1.8, 2.7 and 5 V. Between a table's points the values are
//! linear in the supply, and outside them they are held (the thresholds as fractions of
//! the supply), so the pull-ups hold from 5 V up; the output resistances follow the line
//! through their 3 V and 5 V values from 1.8 V to 5.5 V, and are held outside. Held
//! values are what applies at 0 V, where an analysis starts. PC3:0 take these values
//! from AVCC, the other pins from VCC (§1.1.7).

use simf_mcu::Electrical;

/// The supplies the plots cover.
const LOWEST: f64 = 1.8;
const HIGHEST: f64 = 5.5;

/// Output low at 3 V (Fig 31-352, p.512) and 5 V (Fig 31-353, p.513): (current A,
/// level V).
const VOL_3V: [(f64, f64); 4] = [(5e-3, 0.155), (10e-3, 0.32), (15e-3, 0.495), (20e-3, 0.69)];
const VOL_5V: [(f64, f64); 4] = [(5e-3, 0.115), (10e-3, 0.235), (15e-3, 0.35), (20e-3, 0.47)];
/// Output high at 3 V (Fig 31-354, p.513) and 5 V (Fig 31-355, p.514).
const VOH_3V: [(f64, f64); 4] = [(5e-3, 2.82), (10e-3, 2.63), (15e-3, 2.42), (20e-3, 2.165)];
const VOH_5V: [(f64, f64); 4] = [(5e-3, 4.87), (10e-3, 4.745), (15e-3, 4.61), (20e-3, 4.48)];

/// The I/O pull-up, from the pull-up current plots (Figs 31-346 to 31-348, pp.509–510):
/// the resistance in the middle of the range where the currents at 0 V and at VCC/2 both
/// lie in the plots' bands (which cover the four temperatures, 25 °C not apart).
const PULL_UP: [(f64, f64); 3] = [(1.8, 37.9e3), (2.7, 35.8e3), (5.0, 36.6e3)];

/// An I/O pin's input thresholds (VCC, VIH, VIL): Fig 31-356 (VIH, p.514) and Fig
/// 31-357 (VIL, p.515), the 25 °C curves.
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

/// The RESET pin's thresholds (VCC, VIL, hysteresis): VIL from Fig 31-360 (p.516), the
/// hysteresis from Fig 31-361 (p.517), whose curves are labelled; VIH is their sum (Fig
/// 31-359's 25 °C curve agrees within its reading, but is hard to tell from the others).
const RESET_THRESHOLDS: [(f64, f64, f64); 11] = [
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

/// The RESET pin's pull-up, from its current at 0 V (Figs 31-349 to 31-351, pp.511–512):
/// the curves bend down to 0 near VCC − 0.1 V, so the resistance holds where a button or
/// a resistor pulls the pin low.
const RESET_PULL_UP: [(f64, f64); 3] = [(1.8, 51.1e3), (2.7, 49.1e3), (5.0, 46.1e3)];

/// The power-on reset's thresholds (VPOT, Table 29-11): rising, falling.
pub const POR: (f64, f64) = (1.4, 1.3);

/// The brown-out detector's thresholds by BODLEVEL2:0 (rising VBOT+, falling VBOT−),
/// from the 25 °C plots (Figs 31-362 to 31-364, pp.517–518), whose midpoints are Table
/// 29-12's typical VBOT; `None` for 111, the BOD off, and the reserved codes.
pub fn bod(bodlevel: u8) -> Option<(f64, f64)> {
    match bodlevel & 0b111 {
        0b110 => Some((1.829, 1.797)),
        0b101 => Some((2.760, 2.688)),
        0b100 => Some((4.350, 4.274)),
        _ => None,
    }
}

/// How long VCC must stay below VBOT− for a brown-out reset (tBOD, Table 29-11).
pub const T_BOD: f64 = 2e-6;

/// How long RESET must stay low for an external reset (tRST, Table 29-11: printed in the
/// Max column, the pulse every chip is ensured to reset on, whatever VCC).
pub const T_RST: f64 = 2.5e-6;

/// The analog comparator's propagation delay, typical (Table 30-1's tACID: 750 ns at
/// VCC = 2.7 V, 500 ns at 4.0 V), as (VCC, seconds): linear in VCC between the two, the
/// nearest's outside them (the 7g1 answer).
pub const COMPARATOR_DELAY: [(f64, f64); 2] = [(2.7, 750e-9), (4.0, 500e-9)];

/// The least-squares resistance through the origin of a curve's points, its drop from
/// the rail a function of the level.
fn fit(points: &[(f64, f64)], drop: impl Fn(f64) -> f64) -> f64 {
    let num: f64 = points.iter().map(|&(i, v)| i * drop(v)).sum();
    let den: f64 = points.iter().map(|&(i, _)| i * i).sum();
    num / den
}

/// The points (x, y) that `point` takes from `table`'s rows, interpolated linearly at
/// `x`, held outside.
fn interpolate<T: Copy>(table: &[T], x: f64, point: impl Fn(T) -> (f64, f64)) -> f64 {
    let (first, last) = (point(table[0]), point(table[table.len() - 1]));
    if x <= first.0 {
        return first.1;
    }
    if x >= last.0 {
        return last.1;
    }
    let k = table.partition_point(|&row| point(row).0 <= x);
    let ((x0, y0), (x1, y1)) = (point(table[k - 1]), point(table[k]));
    y0 + (x - x0) * (y1 - y0) / (x1 - x0)
}

/// The output resistances (low, high) at `supply`, held outside 1.8–5.5 V.
fn outputs(supply: f64) -> (f64, f64) {
    outputs_of([&VOL_3V, &VOL_5V, &VOH_3V, &VOH_5V], supply)
}

/// As [`outputs`], from the points of the levels low at 3 V and 5 V, and high at both.
fn outputs_of([low3, low5, high3, high5]: [&[(f64, f64)]; 4], supply: f64) -> (f64, f64) {
    let v = supply.clamp(LOWEST, HIGHEST);
    let line = |at3: f64, at5: f64| at3 + (v - 3.0) * (at5 - at3) / 2.0;
    let rlow = line(fit(low3, |l| l), fit(low5, |l| l));
    let rhigh = line(fit(high3, |l| 3.0 - l), fit(high5, |l| 5.0 - l));
    (rlow, rhigh)
}

/// An I/O pin's values at a supply of `supply` volts (VCC, or AVCC for PC3:0).
pub fn io_pins(supply: f64) -> Electrical {
    let v = supply.clamp(LOWEST, HIGHEST);
    let (rlow, rhigh) = outputs(supply);
    Electrical {
        rhigh,
        rlow,
        pull_up: interpolate(&PULL_UP, supply, |p| p),
        // No pull-down, and one output stage: a pad's values are never used.
        pull_down: f64::INFINITY,
        strengths: [(rhigh, rlow); 4],
        strong_pull_ups: [f64::INFINITY; 2],
        rising: interpolate(&THRESHOLDS, v, |(s, h, _)| (s, h)) / v,
        falling: interpolate(&THRESHOLDS, v, |(s, _, l)| (s, l)) / v,
    }
}

/// The RESET pin's values at VCC = `vcc`: its pull-up and thresholds (its outputs are
/// those of an I/O pin, which it never drives as RESET).
pub fn reset_pin(vcc: f64) -> Electrical {
    let v = vcc.clamp(LOWEST, HIGHEST);
    let (rlow, rhigh) = outputs(vcc);
    Electrical {
        rhigh,
        rlow,
        pull_up: interpolate(&RESET_PULL_UP, vcc, |p| p),
        // No pull-down, and one output stage: a pad's values are never used.
        pull_down: f64::INFINITY,
        strengths: [(rhigh, rlow); 4],
        strong_pull_ups: [f64::INFINITY; 2],
        rising: interpolate(&RESET_THRESHOLDS, v, |(s, l, h)| (s, l + h)) / v,
        falling: interpolate(&RESET_THRESHOLDS, v, |(s, l, _)| (s, l)) / v,
    }
}

/// The ATmega2560's values: typical, at 25 °C, read off the plots of DS40002211A §32 as
/// the ATmega328P's are, and used the same way between and outside their points.
pub mod mega {
    use simf_mcu::Electrical;

    use super::{HIGHEST, LOWEST, interpolate, outputs_of};

    /// Output low at 3 V and 5 V (Figs 32-22 and 32-23, pp.385-386): (current A, level V).
    const VOL_3V: [(f64, f64); 4] = [
        (5e-3, 0.154),
        (10e-3, 0.315),
        (15e-3, 0.489),
        (20e-3, 0.680),
    ];
    const VOL_5V: [(f64, f64); 4] = [
        (5e-3, 0.114),
        (10e-3, 0.229),
        (15e-3, 0.346),
        (20e-3, 0.465),
    ];
    /// Output high at 3 V and 5 V (Figs 32-24 and 32-25, pp.386-387).
    const VOH_3V: [(f64, f64); 4] = [
        (5e-3, 2.824),
        (10e-3, 2.633),
        (15e-3, 2.422),
        (20e-3, 2.180),
    ];
    const VOH_5V: [(f64, f64); 4] = [
        (5e-3, 4.874),
        (10e-3, 4.743),
        (15e-3, 4.609),
        (20e-3, 4.471),
    ];

    /// The I/O pull-up (Figs 32-16 to 32-18, pp.382-383): the mean of the resistances that
    /// the currents at 0 V (47.7, 74.3 and 137.7 uA) and at VCC/2 (23.7, 36.6 and 67 uA)
    /// give. The plots do not say which of their curves is 25 °C: the middle one is taken.
    const PULL_UP: [(f64, f64); 3] = [(1.8, 37.9e3), (2.7, 36.6e3), (5.0, 36.8e3)];

    /// An I/O pin's input thresholds (VCC, VIH, VIL): Figs 32-26 and 32-27, pp.387-388.
    const THRESHOLDS: [(f64, f64, f64); 11] = [
        (1.8, 0.93, 0.59),
        (2.0, 1.07, 0.72),
        (2.5, 1.32, 1.00),
        (2.7, 1.42, 1.10),
        (3.0, 1.57, 1.25),
        (3.3, 1.73, 1.39),
        (3.5, 1.83, 1.48),
        (4.0, 2.09, 1.72),
        (4.5, 2.35, 1.95),
        (5.0, 2.61, 2.19),
        (5.5, 2.89, 2.42),
    ];

    /// The RESET pin's thresholds (VCC, VIH, VIL): Figs 32-29 and 32-30, p.389. At 5 V the
    /// two curves meet: no hysteresis can be read there.
    const RESET_THRESHOLDS: [(f64, f64, f64); 3] =
        [(1.8, 1.17, 0.76), (2.7, 1.38, 1.14), (5.0, 2.13, 2.13)];

    /// The RESET pin's pull-up, from its current at 0 V (Figs 32-19 to 32-21, pp.384-385:
    /// 36.3, 56.8 and 109.2 uA).
    const RESET_PULL_UP: [(f64, f64); 3] = [(1.8, 49.6e3), (2.7, 47.5e3), (5.0, 45.8e3)];

    /// The brown-out detector's thresholds by BODLEVEL2:0 (rising, falling), from Figs
    /// 32-32 to 32-34, pp.390-391; `None` for 111, the BOD off, and the reserved codes.
    pub fn bod(bodlevel: u8) -> Option<(f64, f64)> {
        match bodlevel & 0b111 {
            0b110 => Some((1.817, 1.787)),
            0b101 => Some((2.742, 2.670)),
            0b100 => Some((4.317, 4.247)),
            _ => None,
        }
    }

    fn pin(supply: f64, pull_up: &[(f64, f64)], thresholds: &[(f64, f64, f64)]) -> Electrical {
        let v = supply.clamp(LOWEST, HIGHEST);
        let (rlow, rhigh) = outputs_of([&VOL_3V, &VOL_5V, &VOH_3V, &VOH_5V], supply);
        Electrical {
            rhigh,
            rlow,
            pull_up: interpolate(pull_up, supply, |p| p),
            // No pull-down, and one output stage: a pad's values are never used.
            pull_down: f64::INFINITY,
            strengths: [(rhigh, rlow); 4],
            strong_pull_ups: [f64::INFINITY; 2],
            rising: interpolate(thresholds, v, |(s, h, _)| (s, h)) / v,
            falling: interpolate(thresholds, v, |(s, _, l)| (s, l)) / v,
        }
    }

    /// An I/O pin's values at a supply of `supply` volts (VCC, or AVCC for port F).
    pub fn io_pins(supply: f64) -> Electrical {
        pin(supply, &PULL_UP, &THRESHOLDS)
    }

    /// The RESET pin's values at VCC = `vcc`.
    pub fn reset_pin(vcc: f64) -> Electrical {
        pin(vcc, &RESET_PULL_UP, &RESET_THRESHOLDS)
    }
}
