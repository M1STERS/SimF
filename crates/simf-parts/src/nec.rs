//! An infrared receiver and the remote control that is pointed at it, whose keys send the NEC
//! code.
//!
//! Sources: Vishay, "TSOP382.., TSOP384..", document 82491, Rev. 2.1, 27-May-2025, for the receiver; Vishay, "Data
//! Formats for IR Remote Control", document 80071, Rev. 2.3, 26-Jun-2024, p. 2, for the code; and
//! NEC's repeat, whose pause that page does not give, from the Arduino library IRremote
//! (`ir_NEC.hpp`): a leader with half its pause, 2.25 ms, and one burst.
//!
//! The light is not here: the output is what the receiver makes of the bursts, low during each.
//! It is made at once and as long as the burst; a real one is 7 to 13 periods of the carrier late
//! and up to 5 longer or shorter (82491, p. 3).
//!
//! What they do not give, and what is done here: a transfer that has begun goes to its end when
//! the key is let go; the address and the command go from their lowest bit, as the libraries
//! read them; the output is high through 30 kΩ and low through 200 Ω (0.1 V at 0.5 mA).

use simf_core::{NodeId, Watch};

use crate::ModuleSystem;
use crate::module::{Chip, Drive, Io, Wiring};

/// The leader's burst and pause, and the shorter pause of a repeat.
const LEADER: [f64; 2] = [9e-3, 4.5e-3];
const REPEAT_PAUSE: f64 = 2.25e-3;
/// A bit's burst, and from one burst to the next for a 0 and for a 1.
const BURST: f64 = 0.5625e-3;
const DISTANCE: [f64; 2] = [1.125e-3, 2.25e-3];
/// From one transfer to the next while the key is held.
const EVERY: f64 = 108e-3;
/// From the key to the first burst: the remote sees that it is pressed (an assumption).
const WAKES: f64 = 1e-3;

/// The pull-up inside, and what pulls the output low.
const HIGH_SIEMENS: f64 = 1.0 / 30e3;
const LOW_SIEMENS: f64 = 1.0 / 200.0;
/// Typical (82491, p. 2).
const AMPS: f64 = 0.35e-3;

const OUT: usize = 0;
const SUPPLY: usize = 1;

/// The bursts of a transfer: when each begins after the first, and how long it is.
fn bursts(address: u8, command: u8) -> Vec<(f64, f64)> {
    let mut bursts = vec![(0.0, LEADER[0])];
    let mut at = LEADER[0] + LEADER[1];
    for byte in [address, !address, command, !command] {
        for bit in 0..8 {
            bursts.push((at, BURST));
            at += DISTANCE[usize::from(byte >> bit & 1)];
        }
    }
    bursts.push((at, BURST));
    bursts
}

fn repeat() -> Vec<(f64, f64)> {
    vec![(0.0, LEADER[0]), (LEADER[0] + REPEAT_PAUSE, BURST)]
}

#[derive(Debug, Clone)]
struct Remote {
    address: u8,
    /// The command that was sent last, while its key is held.
    held: Option<u8>,
    /// When the next transfer begins, if a key is held then.
    next: Option<f64>,
    powered: bool,
}

impl Remote {
    fn send(&mut self, bursts: &[(f64, f64)], from: f64, io: &mut Io) {
        // (Without its supply the receiver hears nothing.)
        if self.powered {
            for &(at, long) in bursts {
                io.drive(OUT, Drive::Low(LOW_SIEMENS), from + at);
                io.drive(OUT, Drive::High(HIGH_SIEMENS), from + at + long);
            }
        }
        self.next = Some(from + EVERY);
    }
}

impl Chip for Remote {
    fn copy(&self) -> Box<dyn Chip> {
        Box::new(self.clone())
    }

    fn power(&mut self, on: bool, inputs: &[bool], volts: &[f64], time: f64, io: &mut Io) {
        self.powered = on;
        self.held = None;
        self.next = (on && inputs[0]).then_some(time + WAKES);
        if on {
            io.drive(OUT, Drive::High(HIGH_SIEMENS), time);
            io.draw(SUPPLY, AMPS, volts[0], time);
        }
    }

    fn changed(&mut self, _: usize, inputs: &[bool], time: f64, _: &mut Io) {
        if inputs[0] {
            // A key again before the last transfer's time is over waits for it.
            let soonest = time + WAKES;
            self.next = Some(self.next.map_or(soonest, |next| next.max(soonest)));
        }
        self.held = None;
    }

    fn next_event(&self) -> Option<f64> {
        self.next
    }

    fn next_look(&self) -> Option<f64> {
        self.next
    }

    fn advance(&mut self, time: f64, volts: &[f64], io: &mut Io) {
        if let Some(from) = self.next.take_if(|next| *next <= time) {
            // 1 V more than the command: 0 V is no key.
            let key = volts[1].round();
            if key >= 1.0 {
                let command = (key - 1.0) as u8;
                if self.held == Some(command) {
                    self.send(&repeat(), from, io);
                } else {
                    self.send(&bursts(self.address, command), from, io);
                    self.held = Some(command);
                    let address = self.address;
                    io.events.push((
                        from,
                        format!("sends address 0x{address:02X}, command 0x{command:02X}"),
                    ));
                }
            } else {
                self.held = None;
            }
        }
        if self.powered {
            io.draw(SUPPLY, AMPS, volts[0], time);
        }
    }
}

/// Where an infrared receiver is in a circuit.
#[derive(Debug, Clone)]
pub struct NecNodes {
    /// Its supply.
    pub vdd: NodeId,
    /// The ground.
    pub gnd: NodeId,
    /// Its output.
    pub out: NodeId,
    /// The key of the remote that is held: 1 V, and 1 V more for each step of its command; 0 V
    /// for none.
    pub key: NodeId,
}

/// An infrared receiver named `name`, and its remote, which sends `address`.
pub fn nec_remote(name: impl Into<String>, nodes: &NecNodes, address: u8) -> ModuleSystem {
    let wiring = Wiring {
        vdd: nodes.vdd,
        gnd: nodes.gnd,
        // (From 2 V: p. 2. That it stops at 1.9 V is an assumption.)
        works: (2.0, 1.9),
        inputs: vec![Watch {
            p: nodes.key,
            n: nodes.gnd,
            supply: None,
            rising: 0.6,
            falling: 0.4,
        }],
        outputs: vec![(nodes.out, 10e-12), (nodes.vdd, 0.0)],
        volts: vec![(nodes.vdd, nodes.gnd), (nodes.key, nodes.gnd)],
        resolution: 1e-6,
        too_low: None,
    };
    let chip = Remote {
        address,
        held: None,
        next: None,
        powered: false,
    };
    ModuleSystem::new(name.into(), wiring, Box::new(chip))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Document 80071, p. 2: the word takes 67.5 ms with its leader, whatever it says, as each
    /// byte comes with its inverse; and a burst ends it.
    #[test]
    fn a_word_takes_the_same_time_whatever_it_says() {
        for (address, command) in [(0, 0), (0xFF, 0x45), (0x37, 0x1A)] {
            let word = bursts(address, command);
            assert_eq!(word.len(), 34);
            let (at, long) = word[33];
            assert!((at - 67.5e-3).abs() < 1e-9 && long == BURST, "{at}");
        }
        // 0x45 from its lowest bit: 1, 0, 1, 0, 0, 0, 1, 0.
        let word = bursts(0, 0x45);
        let command = word[17..26].windows(2).map(|w| w[1].0 - w[0].0 > 2e-3);
        let expected = [true, false, true, false, false, false, true, false];
        assert_eq!(command.collect::<Vec<_>>(), expected);
    }
}
