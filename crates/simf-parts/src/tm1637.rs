//! The TM1637, a driver of displays of up to six digits on two wires.
//!
//! Source: Titan Micro Electronics, "LED Drive Control Special Circuit TM1637", V2.4 (English);
//! pages are that sheet's.
//!
//! What it drives is lights that belong to it: the scan of the digits is not on any pin, and a
//! light is as strong as its pulse width. No keys are read: a program that asks gets FF, no key
//! (p. 2).
//!
//! What the sheet does not give, and what is done here:
//!
//! - It works from 4.5 V, the least of its tables (p. 9), and stops at 4 V.
//! - What it holds at power-up: nothing, and the display off.
//! - What the lights take: 3 mA each on average at 14/16.
//! - A byte that is no command leaves it as it was. The test mode (B3) is not here.

use simf_core::{NodeId, Watch};

use crate::ModuleSystem;
use crate::lamps::Lamps;
use crate::module::{Chip, Drive, Io, Wiring};

/// Of the supply (p. 9).
const VIH: f64 = 0.7;
const VIL: f64 = 0.3;
/// 0.4 V at 4 mA (p. 9).
const DIO_SIEMENS: f64 = 4e-3 / 0.4;
/// From CLK to DIO, at most (p. 10): going low, and letting go.
const PULLS: f64 = 100e-9;
const LETS_GO: f64 = 300e-9;
/// The most it takes itself (p. 10), and a light.
const AMPS: f64 = 5e-3;
const LIGHT_AMPS: f64 = 3e-3;
/// The pulse widths of the display command, in sixteenths (p. 5).
const WIDTHS: [u8; 8] = [1, 2, 4, 10, 11, 12, 13, 14];

const DIO_OUTPUT: usize = 0;
const SUPPLY: usize = 1;
const CLK: usize = 0;
const DIO: usize = 1;

/// Its registers, and where the bytes of a transfer go.
#[derive(Debug, Clone, Default, PartialEq)]
struct Registers {
    shown: [u8; 6],
    address: usize,
    /// Whether the address stays after a byte.
    fixed: bool,
    width: u8,
    on: bool,
}

impl Registers {
    /// The first byte after a start. Gives back whether the keys are read next.
    fn command(&mut self, byte: u8) -> bool {
        match byte >> 6 {
            0b01 => {
                self.fixed = byte & 4 != 0;
                return byte & 3 == 2;
            }
            0b10 => {
                self.width = WIDTHS[usize::from(byte & 7)];
                self.on = byte & 8 != 0;
            }
            0b11 => self.address = usize::from(byte & 0xF),
            _ => {}
        }
        false
    }

    fn data(&mut self, byte: u8) {
        // (What goes beyond the last digit is ignored: p. 5.)
        if let Some(digit) = self.shown.get_mut(self.address) {
            *digit = byte;
        }
        if !self.fixed {
            self.address += 1;
        }
    }

    /// How strong each light of the first `digits` is: segments a to g and the point, digit by
    /// digit.
    fn lights(&self, digits: usize) -> Vec<u8> {
        let level = if self.on {
            (255.0 * f64::from(self.width) / 14.0).round() as u8
        } else {
            0
        };
        let bits = |byte: &u8| (0..8).map(|k| level * (byte >> k & 1)).collect::<Vec<_>>();
        self.shown[..digits].iter().flat_map(bits).collect()
    }

    /// What the digits read, a segment pattern that is no letter as `?`.
    fn words(&self, digits: usize) -> String {
        if !self.on {
            return "nothing".into();
        }
        let mut text = String::new();
        for byte in &self.shown[..digits] {
            let place = FONT.iter().position(|f| f == &(byte & 0x7F));
            text.push(place.map_or('?', |k| char::from(LETTERS[k])));
            if byte & 0x80 != 0 {
                text.push('.');
            }
        }
        format!("`{text}`")
    }
}

/// The segments, a in bit 0, of what a display of seven usually says.
const LETTERS: &[u8; 18] = b"0123456789AbCdEF -";
const FONT: [u8; 18] = [
    0x3F, 0x06, 0x5B, 0x4F, 0x66, 0x6D, 0x7D, 0x07, 0x7F, 0x6F, 0x77, 0x7C, 0x39, 0x5E, 0x79, 0x71,
    0x00, 0x40,
];

#[derive(Debug, Clone, Default)]
struct Tm1637 {
    registers: Registers,
    digits: usize,
    /// Between a start and a stop: the clocks of this byte so far, and how many bytes came.
    clocks: Option<u32>,
    bytes: u32,
    byte: u8,
    /// The keys are being read: what comes is no data.
    reads: bool,
    lamps: Lamps,
    powered: bool,
}

impl Chip for Tm1637 {
    fn copy(&self) -> Box<dyn Chip> {
        Box::new(self.clone())
    }

    fn power(&mut self, on: bool, _: &[bool], volts: &[f64], time: f64, io: &mut Io) {
        *self = Self {
            digits: self.digits,
            lamps: self.lamps.clone(),
            powered: on,
            ..Self::default()
        };
        if on {
            io.draw(SUPPLY, AMPS, volts[0], time);
        }
    }

    fn changed(&mut self, input: usize, inputs: &[bool], time: f64, io: &mut Io) {
        if input == DIO {
            // DIO moves with CLK high: a start or a stop. (Its own acknowledge moves it only
            // with CLK low.)
            if inputs[CLK] {
                self.clocks = (!inputs[DIO]).then_some(0);
                (self.bytes, self.reads) = (0, false);
            }
            return;
        }
        let Some(clocks) = &mut self.clocks else {
            return;
        };
        if inputs[CLK] {
            // (The ninth is the acknowledge's.)
            if *clocks < 8 {
                self.byte = self.byte >> 1 | u8::from(inputs[DIO]) << 7;
            }
            *clocks += 1;
            return;
        }
        match *clocks {
            8 => {
                if !self.reads {
                    if self.bytes == 0 {
                        self.reads = self.registers.command(self.byte);
                    } else {
                        self.registers.data(self.byte);
                    }
                }
                self.bytes += 1;
                io.drive(DIO_OUTPUT, Drive::Low(DIO_SIEMENS), time + PULLS);
            }
            9 => {
                *clocks = 0;
                io.drive(DIO_OUTPUT, Drive::Off, time + LETS_GO);
            }
            _ => {}
        }
    }

    fn next_look(&self) -> Option<f64> {
        self.lamps.next()
    }

    fn advance(&mut self, time: f64, volts: &[f64], io: &mut Io) {
        let lights = self.registers.lights(self.digits);
        let sum: f64 = lights.iter().map(|&l| f64::from(l) / 255.0).sum();
        let words = || self.registers.words(self.digits);
        self.lamps.tell(lights, words, time, io);
        self.lamps.settle(time, io);
        if self.powered {
            io.draw(SUPPLY, AMPS + LIGHT_AMPS * sum, volts[0], time);
        }
    }
}

/// Where a TM1637 is in a circuit.
#[derive(Debug, Clone)]
pub struct Tm1637Nodes {
    /// Its supply.
    pub vdd: NodeId,
    /// The ground.
    pub gnd: NodeId,
    /// The clock.
    pub clk: NodeId,
    /// The data, both ways.
    pub dio: NodeId,
}

/// A TM1637 named `name`, with the lights of its first `digits` digits: a to g and the point of
/// each.
pub fn tm1637(name: impl Into<String>, nodes: &Tm1637Nodes, digits: usize) -> ModuleSystem {
    let input = |p| Watch {
        p,
        n: nodes.gnd,
        supply: Some(nodes.vdd),
        rising: VIH,
        falling: VIL,
    };
    let wiring = Wiring {
        vdd: nodes.vdd,
        gnd: nodes.gnd,
        works: (4.5, 4.0),
        inputs: vec![input(nodes.clk), input(nodes.dio)],
        outputs: vec![(nodes.dio, 15e-12), (nodes.vdd, 0.0)],
        volts: vec![(nodes.vdd, nodes.gnd)],
        resolution: 50e-9,
        too_low: Some("the display stays dark"),
    };
    let chip = Tm1637 {
        digits,
        ..Tm1637::default()
    };
    ModuleSystem::new(name.into(), wiring, Box::new(chip))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// p. 5: 1/16 to 14/16 (against 14/16 here), and on or off.
    #[test]
    fn the_display_command_sets_the_light() {
        let mut r = Registers::default();
        r.command(0xC0);
        r.data(0x81);
        assert_eq!(r.lights(4), [0; 32]);
        for (step, width) in [1, 2, 4, 10, 11, 12, 13, 14].into_iter().enumerate() {
            r.command(0x88 | step as u8);
            let expected = 255.0 * f64::from(width) / 14.0;
            let lights = r.lights(4);
            assert!((f64::from(lights[0]) - expected).abs() <= 0.5, "{step}");
            assert_eq!((lights[1], lights[7]), (0, lights[0]));
        }
        r.command(0x87);
        assert_eq!(r.lights(4), [0; 32]);
    }

    /// p. 4 and 5: the address goes on or stays, and what is beyond C5 is ignored.
    #[test]
    fn the_bytes_go_to_their_digits() {
        let mut r = Registers::default();
        r.command(0x40);
        r.command(0xC4);
        [1, 2, 3].iter().for_each(|&b| r.data(b));
        assert_eq!(r.shown, [0, 0, 0, 0, 1, 2]);
        r.command(0x44);
        r.command(0xC1);
        [7, 8].iter().for_each(|&b| r.data(b));
        assert_eq!(r.shown, [0, 8, 0, 0, 1, 2]);
        assert!(r.command(0x42) && !r.command(0x40));
    }

    #[test]
    fn its_digits_are_told_in_words() {
        let mut r = Registers::default();
        assert_eq!(r.words(4), "nothing");
        r.command(0x8F);
        r.shown = [0x06, 0xDB, 0x40, 0x49, 0, 0];
        assert_eq!(r.words(4), "`12.-?`");
    }
}
