//! The HX711, a converter of 24 bits for a load cell.
//!
//! Source: AVIA Semiconductor, "HX711" (no number or date); pages, tables and figures are that
//! sheet's.
//!
//! What the sheet does not give, and what is done here:
//!
//! - The code for a voltage: `2^23 * gain * V / (0.5 * AVDD)`, from its full scale (p. 1 and 4).
//! - The levels of PD_SCK: high from 0.7 of the supply and low to 0.3. DOUT's strength: 100 Ω.
//! - DOUT stays high while the converter settles, for four conversions (the 400 ms and 50 ms of
//!   Table 2), after its supply comes up, a power-down and a change of input or gain.
//! - A conversion that ends while the last one is being read is lost; one that ends before the
//!   last one was read replaces it.
//! - More than 27 pulses count as 27, and fewer than 25 leave the reading open. The pulses are to
//!   end before the next conversion does, as the sheet asks for (p. 5): those after it count for
//!   the next reading.
//! - Its noise, 50 nV: none.

use simf_core::{NodeId, Watch};

use crate::ModuleSystem;
use crate::module::{Chip, Drive, Io, Wiring};

/// PD_SCK high for longer than this switches it off (p. 5).
const POWER_DOWN: f64 = 60e-6;
/// The conversions until it has settled (Table 2).
const SETTLES: f64 = 4.0;
const SIEMENS: f64 = 0.01;
/// Both supplies together (Table 2), and in power-down.
const AMPS: f64 = 1.5e-3;
const DOWN_AMPS: f64 = 0.5e-6;
/// From PD_SCK's rise to the bit on DOUT, at most (p. 5).
const BIT_DELAY: f64 = 0.1e-6;

const DOUT: usize = 0;
const SUPPLY: usize = 1;
/// High while it works: its regulator feeds the cell only then (p. 5).
const RUN: usize = 2;

/// What it converts: chosen by the pulses of the last reading (Table 3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Input {
    A128,
    B32,
    A64,
}

#[derive(Debug, Clone)]
struct Hx711 {
    /// The time of a conversion.
    period: f64,
    input: Input,
    /// When the next conversion ends.
    ends: f64,
    code: u32,
    /// The pulses since DOUT last fell; `None` while it has nothing to read.
    pulses: Option<u32>,
    /// When PD_SCK rose, while it is high, and when it last fell.
    rose: Option<f64>,
    pulsed: f64,
    down: bool,
    powered: bool,
}

/// The code for `volts` between the inputs, with this gain and AVDD.
fn code(volts: f64, gain: f64, avdd: f64) -> u32 {
    let full = 8_388_608.0;
    let value = if avdd > 0.0 {
        (full * gain * volts / (0.5 * avdd)).round()
    } else {
        0.0
    };
    value.clamp(-full, full - 1.0) as i32 as u32 & 0x00FF_FFFF
}

impl Hx711 {
    /// As after its reset: channel A with a gain of 128 (p. 5).
    fn restart(&mut self, time: f64, io: &mut Io) {
        self.input = Input::A128;
        self.pulses = None;
        self.ends = time + SETTLES * self.period;
        io.drive(DOUT, Drive::High(SIEMENS), time);
        io.drive(RUN, Drive::High(SIEMENS), time);
    }

    /// A conversion ends.
    fn converted(&mut self, volts: &[f64], io: &mut Io) {
        let time = self.ends;
        self.ends += self.period;
        let chosen = match self.pulses {
            // One that is being read stays.
            Some(1..25) => return,
            Some(25) => Input::A128,
            Some(26) => Input::B32,
            Some(27..) => Input::A64,
            Some(0) | None => self.input,
        };
        if chosen != self.input {
            self.input = chosen;
            self.pulses = None;
            self.ends = self.pulsed + SETTLES * self.period;
            return;
        }
        let (gain, volts, avdd) = match self.input {
            Input::A128 => (128.0, volts[1], volts[3]),
            Input::A64 => (64.0, volts[1], volts[3]),
            Input::B32 => (32.0, volts[2], volts[3]),
        };
        self.code = code(volts, gain, avdd);
        self.pulses = Some(0);
        io.drive(DOUT, Drive::Low(SIEMENS), time);
    }
}

impl Chip for Hx711 {
    fn copy(&self) -> Box<dyn Chip> {
        Box::new(self.clone())
    }

    fn power(&mut self, on: bool, inputs: &[bool], _: &[f64], time: f64, io: &mut Io) {
        self.powered = on;
        self.down = false;
        self.rose = inputs[0].then_some(time);
        if on {
            self.restart(time, io);
        }
    }

    fn changed(&mut self, _: usize, inputs: &[bool], time: f64, io: &mut Io) {
        if inputs[0] {
            self.rose = Some(time);
            if let Some(pulses) = &mut self.pulses {
                *pulses += 1;
                let bit = match *pulses {
                    n @ 1..=24 => self.code >> (24 - n) & 1 == 1,
                    _ => true,
                };
                let drive = if bit { Drive::High } else { Drive::Low };
                io.drive(DOUT, drive(SIEMENS), time + BIT_DELAY);
            }
            return;
        }
        self.rose = None;
        if self.down {
            self.down = false;
            self.restart(time, io);
        }
        self.pulsed = time;
    }

    fn next_event(&self) -> Option<f64> {
        if !self.powered || self.down {
            return None;
        }
        let down = self.rose.map(|rose| rose + POWER_DOWN);
        down.into_iter().chain([self.ends]).reduce(f64::min)
    }

    fn next_look(&self) -> Option<f64> {
        (self.powered && !self.down).then_some(self.ends)
    }

    fn advance(&mut self, time: f64, volts: &[f64], io: &mut Io) {
        if !self.powered {
            return;
        }
        if !self.down && self.rose.is_some_and(|rose| rose + POWER_DOWN <= time) {
            self.down = true;
            self.pulses = None;
            io.drive(DOUT, Drive::High(SIEMENS), time);
            io.drive(RUN, Drive::Off, time);
        }
        if !self.down && self.ends <= time {
            self.converted(volts, io);
        }
        let amps = if self.down { DOWN_AMPS } else { AMPS };
        io.draw(SUPPLY, amps, volts[0], time);
    }
}

/// Where an HX711 is in a circuit.
#[derive(Debug, Clone)]
pub struct Hx711Nodes {
    /// The supply of its pins and of itself.
    pub vdd: NodeId,
    /// The ground.
    pub gnd: NodeId,
    /// PD_SCK.
    pub sck: NodeId,
    /// DOUT.
    pub dout: NodeId,
    /// AVDD, which feeds the load cell and sets the full scale.
    pub avdd: NodeId,
    /// High while it is not in power-down: it switches AVDD's regulator.
    pub run: NodeId,
    /// Channel A: INA+ and INA-.
    pub a: (NodeId, NodeId),
    /// Channel B: INB+ and INB-.
    pub b: (NodeId, NodeId),
}

/// An HX711 named `name`, which gives `rate` readings a second: 10 or 80, as its pin RATE.
pub fn hx711(name: impl Into<String>, nodes: &Hx711Nodes, rate: u32) -> ModuleSystem {
    let gnd = nodes.gnd;
    let wiring = Wiring {
        vdd: nodes.vdd,
        gnd,
        works: (2.6, 2.5),
        inputs: vec![Watch {
            p: nodes.sck,
            n: gnd,
            supply: Some(nodes.vdd),
            rising: 0.7,
            falling: 0.3,
        }],
        outputs: vec![(nodes.dout, 10e-12), (nodes.vdd, 0.0), (nodes.run, 0.0)],
        volts: vec![(nodes.vdd, gnd), nodes.a, nodes.b, (nodes.avdd, gnd)],
        resolution: 0.1e-6,
        too_low: Some("it does not answer"),
    };
    let chip = Hx711 {
        period: 1.0 / f64::from(rate),
        input: Input::A128,
        ends: 0.0,
        code: 0,
        pulses: None,
        rose: None,
        pulsed: 0.0,
        down: false,
        powered: false,
    };
    ModuleSystem::new(name.into(), wiring, Box::new(chip))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// p. 1 and 4: at a gain of 128 and 5 V the full scale is 20 mV; beyond it the code stops at
    /// 7FFFFF and 800000.
    #[test]
    fn its_codes_stop_at_the_full_scale() {
        // (Half of 0.5 * 5 V / 128, which is 19.5 mV.)
        let half = 2.5 / 256.0;
        for (volts, expected) in [
            (0.0, 0),
            (half, 0x40_0000),
            (-half, 0xC0_0000),
            (0.021, 0x7F_FFFF),
            (-0.021, 0x80_0000),
        ] {
            assert_eq!(code(volts, 128.0, 5.0), expected, "{volts}");
        }
        assert_eq!(code(0.01, 128.0, 0.0), 0);
    }

    /// Table 3: 25 pulses are channel A at 128, 26 channel B at 32 and 27 channel A at 64; and
    /// p. 5: a new one takes 400 ms to settle.
    #[test]
    fn the_pulses_choose_what_comes_next() {
        let mut chip = Hx711 {
            period: 0.1,
            input: Input::A128,
            ends: 1.0,
            code: 0,
            pulses: None,
            rose: None,
            pulsed: 0.0,
            down: false,
            powered: true,
        };
        let mut io = Io::new(2);
        // The supply, A, B and AVDD.
        let volts = [5.0, 5e-3, 20e-3, 4.0];
        for (pulses, gain, volts_in) in [(26, 32.0, 20e-3), (27, 64.0, 5e-3), (25, 128.0, 5e-3)] {
            chip.pulses = Some(pulses);
            chip.pulsed = chip.ends - 0.05;
            let settled = chip.pulsed + 0.4;
            chip.converted(&volts, &mut io);
            assert_eq!((chip.pulses, chip.ends), (None, settled), "{pulses}");
            chip.converted(&volts, &mut io);
            assert_eq!(chip.pulses, Some(0));
            // 2^24 * gain * V / AVDD.
            let expected = 16_777_216.0 * gain * volts_in / 4.0;
            assert!((f64::from(chip.code) - expected).abs() <= 0.5, "{pulses}");
        }
    }
}
