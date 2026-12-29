//! The MAX7219, a driver of 64 lights (eight digits of eight segments, or a matrix of 8 by 8).
//!
//! Source: Maxim, "MAX7219/MAX7221 Serially Interfaced, 8-Digit LED Display Drivers", 19-4452,
//! Rev 4, 7/03; pages and tables are that sheet's.
//!
//! What it drives is lights that belong to it: the scan of the digits, 800 Hz, is not on any pin,
//! and a light is as strong as its average.
//!
//! What the sheet does not give, and what is done here:
//!
//! - It works from 4 V (its least supply, p. 2) and stops at 3.8 V.
//! - What its registers hold at power-up but for what p. 7 says (shut down, blank, one digit
//!   scanned, no decoding, the least intensity): the digits, 0.
//! - Fewer digits scanned are each on for longer (p. 9), so they are brighter in proportion: here
//!   up to the strongest light of eight.

use simf_core::{NodeId, Watch};

use crate::ModuleSystem;
use crate::lamps::Lamps;
use crate::module::{Chip, Drive, Io, Wiring};

/// Table of p. 2 and 3: at least and at most, whatever the supply.
const VIH: f64 = 3.5;
const VIL: f64 = 0.8;
/// What is above this is meant as a high (its half way is 2.15 V).
const MEANT: f64 = 2.0;
/// So many clocks that are meant as high and are not read make a warning.
const UNREAD: u32 = 16;
/// 0.4 V at 1.6 mA, and from CLK's fall to DOUT (p. 3), at most.
const DOUT_SIEMENS: f64 = 1.6e-3 / 0.4;
const DOUT_DELAY: f64 = 25e-9;
/// Its own current with nothing lit, and shut down (p. 2); and a segment's with 9.53 kΩ.
const AMPS: f64 = 8e-3;
const DOWN_AMPS: f64 = 150e-6;
const SEGMENT_AMPS: f64 = 40e-3;

const DOUT: usize = 0;
const SUPPLY: usize = 1;
const CLK: usize = 0;
const LOAD: usize = 2;
const CLK_MEANT: usize = 3;

/// Table 5, DP to G: 0 to 9, -, E, H, L, P and a blank.
const CODE_B: [u8; 16] = [
    0x7E, 0x30, 0x6D, 0x79, 0x33, 0x5B, 0x5F, 0x70, 0x7F, 0x7B, 0x01, 0x4F, 0x37, 0x0E, 0x67, 0x00,
];

/// Its registers (Table 2).
#[derive(Debug, Clone, Default, PartialEq)]
struct Registers {
    digits: [u8; 8],
    decode: u8,
    intensity: u8,
    /// The last digit scanned, from 0.
    scan: u8,
    on: bool,
    test: bool,
}

impl Registers {
    /// Takes the 16 bits that were shifted in when LOAD rises.
    fn take(&mut self, word: u16) {
        let data = word as u8;
        match word >> 8 & 0xF {
            digit @ 1..=8 => self.digits[usize::from(digit) - 1] = data,
            0x9 => self.decode = data,
            0xA => self.intensity = data & 0xF,
            0xB => self.scan = data & 7,
            0xC => self.on = data & 1 == 1,
            0xF => self.test = data & 1 == 1,
            // (0 does nothing, and the sheet names no 0xD and 0xE.)
            _ => {}
        }
    }

    /// The segments that are lit of each digit, DP in bit 7 and G in bit 0.
    fn lit(&self) -> [u8; 8] {
        if self.test {
            return [0xFF; 8];
        }
        std::array::from_fn(|k| match self.digits[k] {
            _ if !self.on || k > usize::from(self.scan) => 0,
            data if self.decode >> k & 1 == 1 => data & 0x80 | CODE_B[usize::from(data & 0xF)],
            data => data,
        })
    }

    /// The part of its digit's turn for which a segment is lit (Table 7), and how many digits
    /// take turns.
    fn duty(&self) -> (f64, f64) {
        if self.test {
            (31.0 / 32.0, 8.0)
        } else {
            let on = 2.0 * f64::from(self.intensity) + 1.0;
            (on / 32.0, f64::from(self.scan) + 1.0)
        }
    }

    /// How strong each light is, digit by digit, from DP to G.
    fn lights(&self) -> Vec<u8> {
        let (duty, turns) = self.duty();
        let level = (duty * 32.0 / 31.0 * 8.0 / turns).min(1.0);
        let level = (255.0 * level).round() as u8;
        let bit = |byte: u8| (0..8).rev().map(move |k| level * (byte >> k & 1));
        self.lit().into_iter().flat_map(bit).collect()
    }

    fn amps(&self) -> f64 {
        if !self.on && !self.test {
            return DOWN_AMPS;
        }
        let lit: u32 = self.lit().iter().map(|d| d.count_ones()).sum();
        let (duty, turns) = self.duty();
        AMPS + SEGMENT_AMPS * f64::from(lit) * duty / turns
    }
}

#[derive(Debug, Clone, Default)]
struct Max7219 {
    registers: Registers,
    shift: u16,
    lamps: Lamps,
    powered: bool,
    /// The clocks meant as high since the last one read, and whether that was told.
    unread: u32,
    warned: bool,
}

impl Chip for Max7219 {
    fn copy(&self) -> Box<dyn Chip> {
        Box::new(self.clone())
    }

    fn power(&mut self, on: bool, _: &[bool], volts: &[f64], time: f64, io: &mut Io) {
        self.powered = on;
        self.registers = Registers::default();
        self.shift = 0;
        if on {
            io.drive(DOUT, Drive::Low(DOUT_SIEMENS), time);
            io.draw(SUPPLY, self.registers.amps(), volts[0], time);
        }
    }

    fn changed(&mut self, input: usize, inputs: &[bool], time: f64, io: &mut Io) {
        match input {
            CLK if inputs[CLK] => {
                self.unread = 0;
                self.shift = self.shift << 1 | u16::from(inputs[1]);
            }
            // The bit that came 16 clocks ago goes on.
            CLK => {
                let high = self.shift >> 15 == 1;
                let drive = if high { Drive::High } else { Drive::Low };
                io.drive(DOUT, drive(DOUT_SIEMENS), time + DOUT_DELAY);
            }
            LOAD if inputs[LOAD] => self.registers.take(self.shift),
            CLK_MEANT if inputs[CLK_MEANT] => {
                // (Read as high right after this, or not at all.)
                self.unread += 1;
                if self.unread > UNREAD && !self.warned {
                    self.warned = true;
                    io.warnings.push(format!(
                        "clocks come on CLK that are not read as high: that takes {VIH} V. A \
                         3.3 V chip needs a level converter before it"
                    ));
                }
            }
            _ => {}
        }
    }

    fn next_look(&self) -> Option<f64> {
        self.lamps.next()
    }

    fn advance(&mut self, time: f64, volts: &[f64], io: &mut Io) {
        let rows = || {
            let rows = self.registers.lit().map(|row| format!("{row:02X}"));
            rows.join(" ")
        };
        self.lamps.tell(self.registers.lights(), rows, time, io);
        self.lamps.settle(time, io);
        if self.powered {
            io.draw(SUPPLY, self.registers.amps(), volts[0], time);
        }
    }
}

/// Where a MAX7219 is in a circuit.
#[derive(Debug, Clone)]
pub struct Max7219Nodes {
    /// Its supply.
    pub vdd: NodeId,
    /// The ground.
    pub gnd: NodeId,
    /// The data, and its clock.
    pub din: NodeId,
    /// The clock.
    pub clk: NodeId,
    /// LOAD: what was shifted in is taken when it rises.
    pub load: NodeId,
    /// The data for the next one.
    pub dout: NodeId,
}

/// A MAX7219 named `name`, with its 64 lights: digit by digit, from DP to G.
pub fn max7219(name: impl Into<String>, nodes: &Max7219Nodes) -> ModuleSystem {
    let input = |p, rising| Watch {
        p,
        n: nodes.gnd,
        supply: None,
        rising,
        falling: VIL,
    };
    let wiring = Wiring {
        vdd: nodes.vdd,
        gnd: nodes.gnd,
        works: (4.0, 3.8),
        inputs: vec![
            input(nodes.clk, VIH),
            input(nodes.din, VIH),
            input(nodes.load, VIH),
            input(nodes.clk, MEANT),
        ],
        outputs: vec![(nodes.dout, 10e-12), (nodes.vdd, 0.0)],
        volts: vec![(nodes.vdd, nodes.gnd)],
        resolution: 20e-9,
        too_low: Some("the display stays dark"),
    };
    ModuleSystem::new(name.into(), wiring, Box::<Max7219>::default())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(words: &[u16]) -> Registers {
        let mut registers = Registers::default();
        words.iter().for_each(|&w| registers.take(w));
        registers
    }

    /// p. 7: at power-up it is shut down and dark; it takes data while it is, and the display
    /// test lights all in spite of it (p. 9).
    #[test]
    fn it_starts_dark_and_the_test_lights_all() {
        assert_eq!(with(&[0x01FF]).lights(), [0; 64]);
        assert_eq!(with(&[0x0F01]).lights(), [255; 64]);
        assert_eq!(with(&[0x0F01, 0x0F00]).lights(), [0; 64]);
        // One digit is scanned until the scan limit says more.
        let two = [0x01FF, 0x02FF, 0x0C01];
        assert_eq!(with(&two).lit(), [0xFF, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(
            with(&[&two[..], &[0x0B01]].concat()).lit()[..3],
            [0xFF, 0xFF, 0]
        );
        // The top four bits are not looked at (Table 1).
        assert_eq!(with(&[0xF155, 0xFC01]).lit()[0], 0x55);
    }

    /// Table 7: 1/32 to 31/32 in 16 steps, of the eighth of the time that a digit has.
    #[test]
    fn the_intensity_goes_in_16_steps() {
        for step in 0..16u16 {
            let r = with(&[0x0180, 0x0B07, 0x0C01, 0x0A00 | step]);
            let expected = 255.0 * f64::from(2 * step + 1) / 31.0;
            assert!((f64::from(r.lights()[0]) - expected).abs() <= 0.5, "{step}");
            let amps = 8e-3 + 40e-3 * f64::from(2 * step + 1) / 32.0 / 8.0;
            assert!((r.amps() - amps).abs() < 1e-12, "{step}");
        }
        // p. 2: with all lit it takes some 330 mA.
        let all: Vec<u16> = (1..=8).map(|d| d << 8 | 0xFF).collect();
        let r = with(&[&all[..], &[0x0B07, 0x0C01, 0x0A0F]].concat());
        assert!((r.amps() - 0.33).abs() < 0.02, "{}", r.amps());
    }

    /// Table 5: a decoded digit, with its point; the others as they come.
    #[test]
    fn code_b_makes_digits() {
        let r = with(&[0x0901, 0x0B07, 0x0C01, 0x0185, 0x0285]);
        // 5 is A, C, D, F and G.
        assert_eq!(r.lit()[..2], [0b1101_1011, 0x85]);
    }
}
