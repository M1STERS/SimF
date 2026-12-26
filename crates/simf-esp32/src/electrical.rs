//! The pins' electrical values, from the ESP32 datasheet v5.3's DC characteristics (Table
//! 5-3, at 3.3 V and 25 °C), and the chip's place in a circuit.
//!
//! - **Thresholds**: the datasheet gives only VIH ≥ 0.75·VDD and VIL ≤ 0.25·VDD, with no
//!   typical and no hysteresis: both are taken at 0.5·VDD (an assumption, as for the
//!   ESP32-C3).
//! - **Outputs**: given at the strongest drive, FUN_DRV's 3: IOH 40 mA at VOH 2.64 V (the
//!   pads on VDD3P3_CPU and VDD3P3_RTC) and IOL 28 mA at VOL 0.495 V, which make 16.5 Ω
//!   to the supply and 17.7 Ω to ground. The weaker strengths (20, 10 and 5 mA) are taken
//!   as 2, 4 and 8 times those (an assumption). The pads on VDD_SDIO (GPIO6 to 11, 16 and
//!   17), which the table gives half the current, are taken as the others.
//! - **Pulls**: RPU and RPD, 45 kΩ each.
//! - **EN** (CHIP_PU): it falls at VIL_nRST, 0.6 V, taken as 0.6/3.3 of the supply; the
//!   level that starts the chip is 0.75·VDD (Table 2-4's note). No internal pull.
//! - **VDD**: the brown-out detector's default level, 2.43 V (TRM v5.9 Register 9.39:
//!   2.43 V ± 0.05 V, the setting ESP-IDF uses).

use std::sync::Arc;

use simf_core::NodeId;
use simf_mcu::{Domain, Electrical, Input, SupplyRange, Wiring};

use crate::chip::{ANALOG_PADS, EN, PADS, VDD_INPUT};

/// The output resistances (to the supply, to ground) at strength 3: (3.3 − 2.64) V /
/// 40 mA and 0.495 V / 28 mA.
pub const STRONGEST: (f64, f64) = ((3.3 - 2.64) / 40e-3, 0.495 / 28e-3);

/// How many times weaker strengths 0 to 3 are than strength 3 (5, 10, 20, 40 mA).
const WEAKER: [f64; 4] = [8.0, 4.0, 2.0, 1.0];

/// RPU and RPD.
pub const PULL: f64 = 45e3;

/// VDD's level for the brown-out detector, which holds the chip in reset below it.
pub const BROWN_OUT_LEVEL: f64 = 2.43;

/// VDD's range: the recommended operating conditions (datasheet v5.3, Table 5-2).
pub const SUPPLY_RANGE: SupplyRange = SupplyRange {
    low: 3.0,
    high: 3.6,
    source: "datasheet v5.3, Table 5-2",
};

/// The GPIOs' values at a supply of `vdd` volts: the same at every supply.
pub fn pads(_vdd: f64) -> Electrical {
    let (rhigh, rlow) = STRONGEST;
    Electrical {
        rhigh,
        rlow,
        pull_up: PULL,
        pull_down: PULL,
        strengths: WEAKER.map(|k| (k * rhigh, k * rlow)),
        strong_pull_ups: [PULL, PULL],
        rising: 0.5,
        falling: 0.5,
    }
}

/// EN's values: its thresholds; it drives nothing and has no pull.
pub fn en(vdd: f64) -> Electrical {
    Electrical {
        pull_up: f64::INFINITY,
        pull_down: f64::INFINITY,
        rising: 0.75,
        falling: 0.6 / 3.3,
        ..pads(vdd)
    }
}

/// Where a chip's pins are in a circuit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Nodes {
    /// The GPIOs, in the order of [`PADS`].
    pub gpio: [NodeId; PADS.len()],
    /// CHIP_PU, which boards call EN.
    pub en: NodeId,
    /// VDD: the supply pins, tied together.
    pub vdd: NodeId,
    /// GND.
    pub ground: NodeId,
}

/// The chip's wiring in a circuit, as `name`, at `nodes`: the GPIOs and EN, each its own
/// domain on VDD; the inputs the GPIOs' levels, EN's, and VDD's against
/// [`BROWN_OUT_LEVEL`]; the analog nodes the ADCs sample, in [`ANALOG_PADS`]' order.
pub fn wiring(name: &str, nodes: &Nodes) -> Wiring {
    let mut pins: Vec<(NodeId, usize)> = nodes.gpio.iter().map(|&n| (n, 0)).collect();
    pins.push((nodes.en, 1));
    let mut inputs: Vec<Option<Input>> = (0..=EN).map(|k| Some(Input::Pin(k))).collect();
    debug_assert_eq!(inputs.len(), VDD_INPUT);
    inputs.push(Some(Input::Level {
        node: nodes.vdd,
        rising: BROWN_OUT_LEVEL,
        falling: BROWN_OUT_LEVEL,
    }));
    let pad = |gpio: &usize| PADS.iter().position(|n| n == gpio);
    Wiring {
        name: name.to_string(),
        ground: nodes.ground,
        domains: vec![
            Domain {
                device: format!("{name} GPIO pins"),
                supply: nodes.vdd,
                electrical: Arc::new(pads),
                range: Some(SUPPLY_RANGE),
            },
            Domain {
                device: format!("{name} EN pin"),
                supply: nodes.vdd,
                electrical: Arc::new(en),
                // The same supply: said once, by the GPIOs' domain.
                range: None,
            },
        ],
        pins,
        inputs,
        analog: ANALOG_PADS
            .iter()
            .map(|n| pad(n).map_or(nodes.ground, |k| nodes.gpio[k]))
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use simf_core::Circuit;

    use super::*;

    #[test]
    fn the_strongest_drive_is_the_datasheets_and_the_others_scale() {
        let e = pads(3.3);
        // 40 mA from 3.3 V leaves 2.64 V; 28 mA into ground makes 0.495 V.
        assert!((3.3 - 40e-3 * e.strengths[3].0 - 2.64).abs() < 1e-12);
        assert!((28e-3 * e.strengths[3].1 - 0.495).abs() < 1e-12);
        for (k, times) in [8.0, 4.0, 2.0].into_iter().enumerate() {
            assert!((e.strengths[k].0 - times * 16.5).abs() < 1e-9);
        }
        assert_eq!((e.pull_up, e.pull_down), (45e3, 45e3));
        // EN: 0.6 V at 3.3 V, and 0.75 of the supply.
        let en = en(3.3);
        assert!((en.falling * 3.3 - 0.6).abs() < 1e-12);
        assert!((en.rising * 3.3 - 2.475).abs() < 1e-12);
        assert!(en.pull_up.is_infinite());
    }

    #[test]
    fn the_adcs_read_the_pads_they_are_named_after() {
        let mut circuit = Circuit::new();
        let gpio = PADS.map(|n| circuit.node(&format!("io{n}")));
        let nodes = Nodes {
            gpio,
            en: circuit.node("en"),
            vdd: circuit.node("vdd"),
            ground: NodeId::GROUND,
        };
        let wiring = wiring("X", &nodes);
        assert_eq!(wiring.analog.len(), 18);
        // GPIO36, ADC1's channel 0, is PADS' 31st; GPIO4, ADC2's, the fifth.
        assert_eq!(PADS[30], 36);
        let at = |n: usize| ANALOG_PADS.iter().position(|&p| p == n);
        assert_eq!(wiring.analog[at(36).unwrap_or(99)], gpio[30]);
        assert_eq!(wiring.analog[at(4).unwrap_or(99)], gpio[4]);
        assert_eq!(wiring.pins[EN], (nodes.en, 1));
    }
}
