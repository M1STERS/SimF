//! The two SAR ADCs as the RTC controller runs them, one conversion at a time (TRM v5.9
//! §31.3): what Arduino's `analogRead` uses.
//!
//! A conversion takes 5 µs, the datasheet's 200 ksps (Table 4-3), and reads the voltage at
//! its end. **The code** for a voltage is the one Espressif's calibration gives that voltage
//! for: a line, and above code 2880 a table, for a chip whose reference is the nominal
//! 1.1 V (ESP-IDF v5.5.5, `components/esp_adc/esp32/adc_cali_line_fitting.c`). So 0 dB of
//! attenuation reads 0 up to 75 mV and 4095 from about 1.04 V, and 11 dB reads 0 up to
//! 142 mV and 4095 from about 3.1 V, as the real converters do. No noise is modeled.
//!
//! Not modeled: the digital controller (`analogContinuous`), the Hall sensor and the
//! low-noise amplifier.

use crate::chip::{TICK_HZ, Ticks};

/// The pads, by unit and channel (Table 6.11-2).
const PADS: [[Option<u8>; 10]; 2] = [
    [
        Some(36),
        Some(37),
        Some(38),
        Some(39),
        Some(32),
        Some(33),
        Some(34),
        Some(35),
        None,
        None,
    ],
    [
        Some(4),
        Some(0),
        Some(2),
        Some(15),
        Some(13),
        Some(12),
        Some(14),
        Some(27),
        Some(25),
        Some(26),
    ],
];

/// The pads an ADC reads, in the order the circuit gives their voltages.
pub(crate) const ANALOG: [usize; 18] = [
    36, 37, 38, 39, 32, 33, 34, 35, 4, 0, 2, 15, 13, 12, 14, 27, 25, 26,
];

// The calibration's constants, by unit and attenuation.
const SCALE: [[u32; 4]; 2] = [
    [57431, 76236, 105_481, 196_602],
    [57236, 76175, 105_678, 197_170],
];
const OFFSET: [[u32; 4]; 2] = [[75, 78, 107, 142], [63, 66, 89, 128]];
/// The curves at 11 dB from code 2880 on, a point each 64 codes, for references of 1000 mV
/// and 1200 mV.
const CURVES: [[[u32; 20]; 2]; 2] = [
    [
        [
            2240, 2297, 2352, 2405, 2457, 2512, 2564, 2616, 2664, 2709, 2754, 2795, 2832, 2868,
            2903, 2937, 2969, 3000, 3030, 3060,
        ],
        [
            2667, 2706, 2745, 2780, 2813, 2844, 2873, 2901, 2928, 2956, 2982, 3006, 3032, 3059,
            3084, 3110, 3135, 3160, 3184, 3209,
        ],
    ],
    [
        [
            2238, 2293, 2347, 2399, 2451, 2507, 2561, 2613, 2662, 2710, 2754, 2792, 2831, 2869,
            2904, 2937, 2968, 2999, 3029, 3059,
        ],
        [
            2657, 2698, 2738, 2774, 2807, 2838, 2867, 2894, 2921, 2946, 2971, 2996, 3020, 3043,
            3067, 3092, 3116, 3139, 3162, 3185,
        ],
    ],
];
/// The reference, in millivolts.
const VREF: f64 = 1100.0;

/// The voltage, in millivolts, whose code is `code`.
fn millivolts(unit: usize, attenuation: usize, code: u32) -> f64 {
    let c = f64::from(code);
    let line = c * VREF * f64::from(SCALE[unit][attenuation]) / 4096.0 / 65536.0
        + f64::from(OFFSET[unit][attenuation]);
    if attenuation != 3 || code < 2880 {
        return line;
    }
    let k = ((code - 2880) / 64) as usize;
    let x = f64::from((code - 2880) % 64) / 64.0;
    let curve = |k: usize| {
        let [low, high] = CURVES[unit];
        0.5 * f64::from(low[k] + high[k])
    };
    let table = curve(k) * (1.0 - x) + curve((k + 1).min(19)) * x;
    // The first 64 codes go over from the line to the table.
    if k == 0 {
        line * (1.0 - x) + table * x
    } else {
        table
    }
}

/// The 12-bit code of a voltage.
pub(crate) fn code(unit: usize, attenuation: usize, volts: f64) -> u32 {
    let (mut low, mut high) = (0, 4096);
    // The last code whose voltage is not above it.
    while high - low > 1 {
        let middle = (low + high) / 2;
        if millivolts(unit, attenuation, middle) <= volts * 1000.0 {
            low = middle;
        } else {
            high = middle;
        }
    }
    low
}

/// What every touch pad counts: SimF does not model touching them. A DevKit's pads with
/// nothing connected gave 1860 to 2360 with ESP-IDF v5.5.5's settings.
const UNTOUCHED: u32 = 2000;

/// A conversion's length.
const LENGTH: Ticks = TICK_HZ / 200_000;

#[derive(Debug, Clone, Copy)]
struct Conversion {
    ends: Ticks,
    pads: u32,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Adc {
    /// READ_CTRL and READ_CTRL2, START_FORCE, ATTEN1 and ATTEN2, MEAS_START1 and 2.
    control: [u32; 2],
    width: u32,
    attenuation: [u32; 2],
    start: [u32; 2],
    running: [Option<Conversion>; 2],
    /// SAR_TOUCH_CTRL2.
    touch: u32,
}

impl Adc {
    /// A register at an offset from SENS's base; `None` if it is not one of these.
    pub(crate) fn load(&self, offset: u32) -> Option<u32> {
        Some(match offset {
            0x00 => self.control[0],
            0x90 => self.control[1],
            0x2c => self.width,
            0x34 => self.attenuation[0],
            0x38 => self.attenuation[1],
            0x54 => self.start[0],
            0x94 => self.start[1],
            // The touch pads' counts, two in each of SAR_TOUCH_OUT1 to 5.
            0x70..=0x80 => UNTOUCHED << 16 | UNTOUCHED,
            // SAR_TOUCH_CTRL2: TOUCH_MEAS_DONE.
            0x84 => self.touch | 1 << 10,
            _ => return None,
        })
    }

    pub(crate) fn store(&mut self, offset: u32, value: u32, now: Ticks) -> bool {
        match offset {
            0x84 => self.touch = value & !(1 << 10),
            0x00 => self.control[0] = value,
            0x90 => self.control[1] = value,
            0x2c => self.width = value,
            0x34 => self.attenuation[0] = value,
            0x38 => self.attenuation[1] = value,
            0x54 | 0x94 => {
                let unit = usize::from(offset == 0x94);
                let old = self.start[unit];
                // DATA and DONE are the converter's; START_SAR's rise starts it.
                self.start[unit] = value & !0x1_ffff | old & 0x1_ffff;
                if value & !old & 1 << 17 != 0 {
                    self.start[unit] &= !0x1_ffff;
                    self.running[unit] = Some(Conversion {
                        ends: now + LENGTH,
                        pads: value >> 19 & 0xfff,
                    });
                }
            }
            _ => return false,
        }
        true
    }

    /// When a conversion next ends: it needs the voltages then.
    pub(crate) fn next_event(&self) -> Option<Ticks> {
        self.running.iter().flatten().map(|c| c.ends).min()
    }

    /// The conversions that end by `now` read `volts` (by [`ANALOG`]).
    pub(crate) fn sample(&mut self, now: Ticks, volts: &[f64; 18]) {
        for (unit, pads) in PADS.iter().enumerate() {
            let Some(c) = self.running[unit].filter(|c| c.ends <= now) else {
                continue;
            };
            self.running[unit] = None;
            let channel = c.pads.trailing_zeros() as usize;
            let pad = pads.get(channel).copied().flatten();
            let at = pad.and_then(|p| ANALOG.iter().position(|&a| a == usize::from(p)));
            let v = at.map_or(0.0, |k| volts[k]);
            let attenuation = self.attenuation[unit] >> (2 * channel.min(15)) & 3;
            let mut value = code(unit, attenuation as usize, v);
            // SAR_DATA_INV: the converter's own bits are inverted; the driver sets it to
            // turn them back.
            if self.control[unit] >> if unit == 0 { 28 } else { 29 } & 1 == 0 {
                value ^= 0xfff;
            }
            // SAR1_BIT_WIDTH, SAR2_BIT_WIDTH: 3 is 12 bits, 0 is 9.
            value >>= 3 - (self.width >> (2 * unit) & 3);
            self.start[unit] |= value | 1 << 16;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_give_their_voltages_back() {
        for unit in 0..2 {
            for attenuation in 0..4 {
                for k in 0..4096 {
                    let v = millivolts(unit, attenuation, k) / 1000.0 + 1e-9;
                    assert_eq!(code(unit, attenuation, v), k, "{unit} {attenuation}");
                }
            }
        }
    }

    #[test]
    fn eleven_decibels_reach_the_documented_ends() {
        assert_eq!(code(0, 3, 0.1), 0);
        assert_eq!(code(0, 3, 3.2), 4095);
        // The line: (1.65 V − 142 mV) / (1100 mV · 196602 / 4096 / 65536) = 1871.8.
        assert_eq!(code(0, 3, 1.65), 1871);
    }
}
