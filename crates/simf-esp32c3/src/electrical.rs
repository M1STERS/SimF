//! The pins' electrical values, from the ESP32-C3 datasheet v2.5's DC characteristics
//! (the 10d plan's Q3, Q4 and D8), and the chip's place in a circuit.
//!
//! - **Thresholds**: the datasheet gives only VIH ≥ 0.75·VDD and VIL ≤ 0.25·VDD, with no
//!   typical and no hysteresis: both are taken at 0.5·VDD (Q3, an assumption).
//! - **Outputs**: given only at the strongest drive, FUN_DRV's 40 mA: IOH 40 mA at
//!   VOH 2.64 V and IOL 28 mA at VOL 0.495 V, both at VDD 3.3 V, which make 16.5 Ω to the
//!   supply and 17.7 Ω to ground. The weaker strengths, named 20, 10 and 5 mA by the TRM
//!   (Register 5.21's FUN_DRV), are taken as 2, 4 and 8 times those (Q4, an
//!   assumption).
//! - **Pulls**: RPU and RPD, 45 kΩ each. The USB pads' pull-up is 2.2 kΩ, or 1.1 kΩ with
//!   USB_SERIAL_JTAG_CONF0's PULLUP_VALUE (TRM Register 30.2).
//! - **EN** (CHIP_EN): VIH_nRST 0.75·VDD and VIL_nRST 0.25·VDD, the limits themselves
//!   (no typical given); no internal pull.
//! - **VDD**: the brown-out detector's 2.7 V (TRM §9.3.4.3, its default and the only
//!   level the documents give).
//!
//! The datasheet gives its values at 3.3 V only: outside VDD's 3.0–3.6 V
//! ([`SUPPLY_RANGE`]) a running chip is warned of. They are the same at
//! every supply, the thresholds as fractions of it. The input capacitance (CIN, 2 pF) is
//! not modeled, as the ATmega328P's is not.

use std::sync::Arc;

use simf_core::NodeId;
use simf_mcu::{Domain, Electrical, Input, SupplyRange, Wiring};

use crate::chip::{EN, GPIOS};

/// The output resistances (to the supply, to ground) at strength 3: (3.3 − 2.64) V /
/// 40 mA and 0.495 V / 28 mA.
pub const STRONGEST: (f64, f64) = ((3.3 - 2.64) / 40e-3, 0.495 / 28e-3);

/// How many times weaker strengths 0 to 3 are than strength 3 (5, 10, 20, 40 mA).
const WEAKER: [f64; 4] = [8.0, 4.0, 2.0, 1.0];

/// RPU and RPD.
pub const PULL: f64 = 45e3;

/// The USB pull-up: PULLUP_VALUE 0 and 1.
pub const USB_PULL_UP: [f64; 2] = [2.2e3, 1.1e3];

/// VDD's level for the brown-out detector, which holds the chip in reset below it.
pub const BROWN_OUT_LEVEL: f64 = 2.7;

/// VDD's range: the recommended operating conditions (datasheet v2.5, Table 5-2); its
/// upper end is also the absolute maximum (Table 5-1).
pub const SUPPLY_RANGE: SupplyRange = SupplyRange {
    low: 3.0,
    high: 3.6,
    source: "datasheet v2.5, Table 5-2",
};

/// tRST, EN's shortest low that resets the chip, in seconds (the datasheet's minimum).
pub const T_RST: f64 = 50e-6;

/// The GPIOs' values at a supply of `vdd` volts: the same at every supply.
pub fn pads(_vdd: f64) -> Electrical {
    let (rhigh, rlow) = STRONGEST;
    Electrical {
        rhigh,
        rlow,
        pull_up: PULL,
        pull_down: PULL,
        strengths: WEAKER.map(|k| (k * rhigh, k * rlow)),
        strong_pull_ups: USB_PULL_UP,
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
        falling: 0.25,
        ..pads(vdd)
    }
}

/// Where a chip's pins are in a circuit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Nodes {
    /// GPIO0 to GPIO21.
    pub gpio: [NodeId; GPIOS],
    /// CHIP_EN.
    pub en: NodeId,
    /// VDD: the supply pins, tied together.
    pub vdd: NodeId,
    /// GND.
    pub ground: NodeId,
}

/// The chip's wiring in a circuit, as `name`, at `nodes`: the GPIOs and EN, each its
/// own domain on VDD; the inputs the GPIOs' levels, EN's, and VDD's against
/// [`BROWN_OUT_LEVEL`]; the analog nodes the ADCs sample, GPIO0–5 then GND (for a chip set
/// to [`Esp32c3::sample_from_circuit`]).
///
/// [`Esp32c3::sample_from_circuit`]: crate::Esp32c3::sample_from_circuit
pub fn wiring(name: &str, nodes: &Nodes) -> Wiring {
    let mut pins: Vec<(NodeId, usize)> = nodes.gpio.iter().map(|&n| (n, 0)).collect();
    pins.push((nodes.en, 1));
    let mut inputs: Vec<Option<Input>> = (0..=EN).map(|k| Some(Input::Pin(k))).collect();
    inputs.push(Some(Input::Level {
        node: nodes.vdd,
        rising: BROWN_OUT_LEVEL,
        falling: BROWN_OUT_LEVEL,
    }));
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
        analog: nodes.gpio[..6]
            .iter()
            .copied()
            .chain([nodes.ground])
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_strongest_drive_is_the_datasheets_and_the_others_scale() {
        let e = pads(3.3);
        assert!((e.strengths[3].0 - 16.5).abs() < 1e-9);
        assert!((e.strengths[3].1 - 17.678_571_428_571).abs() < 1e-9);
        assert!((e.strengths[0].0 - 132.0).abs() < 1e-9);
        // 40 mA from 3.3 V leaves 2.64 V; 28 mA into ground makes 0.495 V.
        assert!((3.3 - 40e-3 * e.strengths[3].0 - 2.64).abs() < 1e-12);
        assert!((28e-3 * e.strengths[3].1 - 0.495).abs() < 1e-12);
        assert_eq!(pads(3.0), pads(3.6));
    }

    #[test]
    fn the_pulls_thresholds_and_en_are_the_rulings() {
        let e = pads(3.3);
        // PULLUP_VALUE 0 and 1 (TRM Register 30.2); RPU and RPD.
        assert_eq!(e.strong_pull_ups, [2.2e3, 1.1e3]);
        assert_eq!((e.pull_up, e.pull_down), (45e3, 45e3));
        // Q3: half the supply, both ways.
        assert_eq!((e.rising, e.falling), (0.5, 0.5));
        // VIH_nRST and VIL_nRST; no pull.
        let en = en(3.3);
        assert_eq!((en.rising, en.falling), (0.75, 0.25));
        assert!(en.pull_up.is_infinite() && en.pull_down.is_infinite());
    }
}
