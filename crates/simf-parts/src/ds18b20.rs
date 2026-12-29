//! The DS18B20, a thermometer on a 1-Wire bus: one line for the data both ways, on which each
//! bit is a slot that the master starts by pulling it low.
//!
//! Source: Maxim, "DS18B20", REV 042208; pages, tables and figures are that sheet's.
//!
//! What the sheet does not give, and what is done here:
//!
//! - It reads what is written 30 µs into a slot, the typical one of Fig. 14 (15 to 60), and holds
//!   a 0 that it sends as long.
//! - Its presence pulse starts 30 µs after the reset (15 to 60) and lasts 120 µs (60 to 240).
//! - A low of 450 µs or more is a reset, a little before the 480 µs that a master must give.
//! - A conversion takes its longest time (Table 2 has no other), and the temperature is what it
//!   is at its end.
//! - The bits that a lower resolution leaves undefined are 0.
//! - The EEPROM: TH and TL are 75 and 70 °C and the resolution 12 bits. The reserved byte 6 is
//!   0Ch.
//! - After the ninth byte of the scratchpad it sends ones.
//!
//! It needs its supply pin: power from the data line ("parasite", p. 5) is not modeled.

use simf_core::{NodeId, Watch};

use crate::ModuleSystem;
use crate::module::{Chip, Drive, Io, Wiring};

/// When it reads, or lets go of, the line in a slot.
const SAMPLE: f64 = 30e-6;
const RESET: f64 = 450e-6;
const PRESENCE: (f64, f64) = (30e-6, 150e-6);
/// The slots of the master start after this from a reset, at the earliest (480 µs, p. 20): what
/// falls before is a presence pulse.
const QUIET: f64 = 300e-6;
/// From the line's fall to its own pull.
const PULL_DELAY: f64 = 1e-6;
/// 100 Ω (Fig. 10).
const SIEMENS: f64 = 0.01;
/// The current of a conversion, and at rest (p. 19, typical).
const ACTIVE_AMPS: f64 = 1e-3;
const REST_AMPS: f64 = 750e-9;
/// How long a copy to the EEPROM takes (p. 20, typical).
const COPY: f64 = 2e-3;

/// What the master has to do next.
#[derive(Debug, Clone, PartialEq)]
enum Step {
    /// Reset: it was not called, or has nothing more to say.
    Out,
    RomCommand,
    /// Reads its code (of the only one on the bus).
    ReadRom,
    /// The code of the one it calls.
    Match,
    /// A bit of the code, its complement, and the way the master goes: at `bit`, `turn`.
    Search {
        bit: usize,
        turn: u8,
    },
    Command,
    /// TH, TL and the configuration.
    WriteScratchpad,
    /// Reads these bits, then ones.
    Send(Vec<u8>),
    /// Reads whether it is done.
    Status,
    /// Reads whether it has a supply: it has.
    PowerSupply,
}

#[derive(Debug, Clone, PartialEq)]
struct Ds18b20 {
    code: [u8; 8],
    step: Step,
    /// The bits of this step so far.
    count: usize,
    shift: u64,
    /// The temperature register.
    temperature: i16,
    /// TH, TL and the configuration, and what the EEPROM has of them.
    settings: [u8; 3],
    eeprom: [u8; 3],
    alarm: bool,
    /// When it is done with what it does.
    busy_until: f64,
    /// When the conversion ends, if one is on.
    converts: Option<f64>,
    fell: Option<f64>,
    quiet_until: f64,
    powered: bool,
}

/// The check that both the code and the scratchpad end with: X8 + X5 + X4 + 1, the lowest bit
/// first (p. 8).
fn crc(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0, |crc, byte| {
        (0..8).fold(crc ^ byte, |crc, _| {
            if crc & 1 == 1 {
                crc >> 1 ^ 0x8C
            } else {
                crc >> 1
            }
        })
    })
}

impl Ds18b20 {
    fn new(serial: u64) -> Self {
        let mut code = [0; 8];
        code[0] = 0x28;
        code[1..7].copy_from_slice(&serial.to_le_bytes()[..6]);
        code[7] = crc(&code[..7]);
        let settings = [75, 70, 0x7F];
        Self {
            code,
            step: Step::Out,
            count: 0,
            shift: 0,
            // 85 °C (p. 4).
            temperature: 0x0550,
            settings,
            eeprom: settings,
            alarm: false,
            busy_until: 0.0,
            converts: None,
            fell: None,
            quiet_until: 0.0,
            powered: false,
        }
    }

    fn resolution(&self) -> u32 {
        u32::from(self.settings[2] >> 5 & 3)
    }

    fn scratchpad(&self) -> [u8; 9] {
        let [low, high] = self.temperature.to_le_bytes();
        let [th, tl, configuration] = self.settings;
        let mut bytes = [low, high, th, tl, configuration, 0xFF, 0x0C, 0x10, 0];
        bytes[8] = crc(&bytes[..8]);
        bytes
    }

    /// The conversion ends, at `celsius`.
    fn converted(&mut self, celsius: f64) {
        self.converts = None;
        let undefined = 3 - self.resolution();
        let sixteenths = (16.0 * celsius).round().clamp(-880.0, 2000.0) as i16;
        self.temperature = sixteenths >> undefined << undefined;
        let whole = (self.temperature >> 4) as i8;
        let [th, tl] = [self.settings[0] as i8, self.settings[1] as i8];
        self.alarm = whole <= tl || whole >= th;
    }

    fn go(&mut self, step: Step) {
        self.step = step;
        self.count = 0;
        self.shift = 0;
    }

    fn code_bit(&self, bit: usize) -> bool {
        self.code[bit / 8] >> (bit % 8) & 1 == 1
    }

    /// The bit it sends in a slot that starts at `time`; `None` for one it reads.
    fn sends(&self, time: f64) -> Option<bool> {
        match &self.step {
            Step::Send(bytes) => {
                let byte = bytes.get(self.count / 8);
                Some(byte.is_none_or(|byte| byte >> (self.count % 8) & 1 == 1))
            }
            Step::ReadRom => Some(self.code_bit(self.count)),
            Step::Search { bit, turn: 0 } => Some(self.code_bit(*bit)),
            Step::Search { bit, turn: 1 } => Some(!self.code_bit(*bit)),
            Step::Status => Some(time >= self.busy_until),
            Step::PowerSupply => Some(true),
            _ => None,
        }
    }

    /// The line falls: a slot starts. Returns whether it is to hold it low.
    fn falls(&mut self, time: f64) -> bool {
        self.fell = Some(time);
        time >= self.quiet_until && self.sends(time) == Some(false)
    }

    /// The line rises. Returns whether that ends a reset.
    fn rises(&mut self, time: f64) -> bool {
        let Some(fell) = self.fell.take() else {
            return false;
        };
        if time - fell >= RESET {
            self.go(Step::RomCommand);
            self.quiet_until = time + QUIET;
            return true;
        }
        if fell < self.quiet_until {
            return false;
        }
        if self.sends(fell).is_some() {
            self.count += 1;
            match &mut self.step {
                Step::Search { turn, .. } => *turn += 1,
                // A function command follows (p. 10).
                Step::ReadRom if self.count == 64 => self.go(Step::Command),
                _ => {}
            }
        } else if self.step != Step::Out {
            self.take(time - fell < SAMPLE, time);
        }
        false
    }

    /// A bit from the master.
    fn take(&mut self, bit: bool, time: f64) {
        self.shift |= u64::from(bit) << self.count.min(63);
        self.count += 1;
        let byte = self.shift as u8;
        match self.step.clone() {
            Step::Search { bit: at, .. } => {
                let step = match at {
                    _ if bit != self.code_bit(at) => Step::Out,
                    63 => Step::Command,
                    _ => Step::Search {
                        bit: at + 1,
                        turn: 0,
                    },
                };
                self.go(step);
            }
            Step::Match if self.count == 64 => {
                let mine = self.shift.to_le_bytes() == self.code;
                self.go(if mine { Step::Command } else { Step::Out });
            }
            Step::RomCommand if self.count == 8 => {
                let search = Step::Search { bit: 0, turn: 0 };
                self.go(match byte {
                    0xF0 => search,
                    0xEC if self.alarm => search,
                    0x33 => Step::ReadRom,
                    0x55 => Step::Match,
                    0xCC => Step::Command,
                    _ => Step::Out,
                });
            }
            Step::Command if self.count == 8 => self.command(byte, time),
            Step::WriteScratchpad if self.count.is_multiple_of(8) => {
                let place = self.count / 8 - 1;
                let byte = (self.shift >> (8 * place)) as u8;
                // Only the resolution of the configuration can be written (p. 8).
                self.settings[place] = if place == 2 { byte & 0x60 | 0x1F } else { byte };
                if place == 2 {
                    self.go(Step::Out);
                }
            }
            _ => {}
        }
    }

    /// A function command (p. 11).
    fn command(&mut self, byte: u8, time: f64) {
        let step = match byte {
            0x44 => {
                let takes = 93.75e-3 * f64::from(1 << self.resolution());
                self.busy_until = time + takes;
                self.converts = Some(self.busy_until);
                Step::Status
            }
            0x4E => Step::WriteScratchpad,
            0xBE => Step::Send(self.scratchpad().to_vec()),
            0x48 => {
                self.eeprom = self.settings;
                self.busy_until = time + COPY;
                Step::Status
            }
            0xB8 => {
                self.settings = self.eeprom;
                Step::Status
            }
            0xB4 => Step::PowerSupply,
            _ => Step::Out,
        };
        self.go(step);
    }
}

const LINE: usize = 0;
const SUPPLY: usize = 1;

impl Chip for Ds18b20 {
    fn copy(&self) -> Box<dyn Chip> {
        Box::new(self.clone())
    }

    fn power(&mut self, on: bool, inputs: &[bool], _: &[f64], time: f64, _: &mut Io) {
        let (code, eeprom) = (self.code, self.eeprom);
        *self = Self {
            code,
            eeprom,
            settings: eeprom,
            powered: on,
            fell: (!inputs[0]).then_some(time),
            ..Self::new(0)
        };
    }

    fn changed(&mut self, _: usize, inputs: &[bool], time: f64, io: &mut Io) {
        let pulse = if inputs[0] {
            self.rises(time)
                .then_some((time + PRESENCE.0, time + PRESENCE.1))
        } else {
            self.falls(time)
                .then_some((time + PULL_DELAY, time + SAMPLE))
        };
        if let Some((from, to)) = pulse {
            io.drive(LINE, Drive::Low(SIEMENS), from);
            io.drive(LINE, Drive::Off, to);
        }
    }

    fn next_look(&self) -> Option<f64> {
        self.converts
    }

    fn advance(&mut self, time: f64, volts: &[f64], io: &mut Io) {
        if self.converts.is_some_and(|at| at <= time) {
            self.converted(100.0 * volts[1]);
        }
        if self.powered {
            let busy = self.converts.is_some() || time < self.busy_until;
            let amps = if busy { ACTIVE_AMPS } else { REST_AMPS };
            io.draw(SUPPLY, amps, volts[0], time);
        }
    }
}

/// Where a DS18B20 is in a circuit.
#[derive(Debug, Clone)]
pub struct Ds18b20Nodes {
    /// Its supply.
    pub vdd: NodeId,
    /// The ground.
    pub gnd: NodeId,
    /// The bus.
    pub dq: NodeId,
    /// The temperature: 10 mV to its ground for each °C.
    pub temperature: NodeId,
}

/// A DS18B20 named `name`. Its serial number is `serial`, or with 0 one made from its name, so
/// that several on one bus differ.
pub fn ds18b20(name: impl Into<String>, nodes: &Ds18b20Nodes, serial: u64) -> ModuleSystem {
    let name = name.into();
    let serial = match serial {
        // (FNV-1a, of the name in lower case.)
        0 => name.bytes().fold(0xCBF2_9CE4_8422_2325, |hash: u64, byte| {
            (hash ^ u64::from(byte.to_ascii_lowercase())).wrapping_mul(0x0100_0000_01B3)
        }),
        serial => serial,
    };
    let gnd = nodes.gnd;
    let wiring = Wiring {
        vdd: nodes.vdd,
        gnd,
        works: (3.0, 2.9),
        // (p. 19.)
        inputs: vec![Watch {
            p: nodes.dq,
            n: gnd,
            supply: None,
            rising: 2.2,
            falling: 0.8,
        }],
        outputs: vec![(nodes.dq, 25e-12), (nodes.vdd, 0.0)],
        volts: vec![(nodes.vdd, gnd), (nodes.temperature, gnd)],
        resolution: 0.5e-6,
        too_low: Some("it does not answer"),
    };
    ModuleSystem::new(name, wiring, Box::new(Ds18b20::new(serial)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Table 1.
    #[test]
    fn it_has_the_codes_of_the_sheet() {
        let mut chip = Ds18b20::new(1);
        for (celsius, code) in [
            (125.0, 0x07D0_u16),
            (85.0, 0x0550),
            (25.0625, 0x0191),
            (10.125, 0x00A2),
            (0.5, 0x0008),
            (0.0, 0x0000),
            (-0.5, 0xFFF8),
            (-10.125, 0xFF5E),
            (-25.0625, 0xFE6F),
            (-55.0, 0xFC90),
            // Beyond its range.
            (200.0, 0x07D0),
            (-100.0, 0xFC90),
        ] {
            chip.converted(celsius);
            assert_eq!(chip.temperature as u16, code, "{celsius}");
        }
        // Table 2: 9 bits are halves of a degree.
        chip.settings[2] = 0x1F;
        chip.converted(25.4375);
        assert_eq!(chip.temperature, 0x0190);
    }

    /// The example of Maxim's application note 27: the code A2 00 00 00 01 B8 1C 02.
    #[test]
    fn its_check_is_that_of_the_maker() {
        assert_eq!(crc(&[0x02, 0x1C, 0xB8, 0x01, 0, 0, 0]), 0xA2);
    }

    /// p. 6: the whole degrees at TL or below, or at TH or above.
    #[test]
    fn it_has_an_alarm() {
        let mut chip = Ds18b20::new(1);
        (chip.settings[0], chip.settings[1]) = (30, -5_i8 as u8);
        for (celsius, alarm) in [
            (30.0, true),
            (29.9, false),
            (-4.0, false),
            (-5.0, true),
            (-40.0, true),
        ] {
            chip.converted(celsius);
            assert_eq!(chip.alarm, alarm, "{celsius}");
        }
    }

    /// Those on one line, at the level of its slots: it is low while anyone holds it.
    struct Bus {
        chips: Vec<Ds18b20>,
        time: f64,
    }

    impl Bus {
        fn slot(&mut self, low: f64) -> bool {
            let from = self.time;
            let held = self.chips.iter_mut().fold(false, |h, c| h | c.falls(from));
            let to = if held { SAMPLE.max(low) } else { low };
            for chip in &mut self.chips {
                chip.rises(from + to);
            }
            self.time += 70e-6;
            !held
        }

        fn reset(&mut self) {
            for chip in &mut self.chips {
                chip.falls(self.time);
                assert!(chip.rises(self.time + 480e-6));
            }
            self.time += 1e-3;
        }

        fn write(&mut self, byte: u8) {
            for bit in 0..8 {
                let one = byte >> bit & 1 == 1;
                self.slot(if one { 5e-6 } else { 60e-6 });
            }
        }

        /// The codes that a search finds (the maker's application note 187).
        fn search(&mut self, command: u8) -> Vec<[u8; 8]> {
            let (mut found, mut ways) = (Vec::new(), vec![Vec::new()]);
            while let Some(way) = ways.pop() {
                self.reset();
                self.write(command);
                let mut code = way.clone();
                for bit in 0..64 {
                    let (zero, one) = (!self.slot(5e-6), !self.slot(5e-6));
                    let go = match (zero, one) {
                        (false, false) => break,
                        _ if bit < way.len() => way[bit],
                        (true, true) => {
                            ways.push([code.clone(), vec![true]].concat());
                            code.push(false);
                            false
                        }
                        (true, false) | (false, true) => {
                            code.push(one);
                            one
                        }
                    };
                    self.slot(if go { 5e-6 } else { 60e-6 });
                }
                if code.len() == 64 {
                    let byte = |k: usize| (0..8).fold(0, |b, n| b | u8::from(code[8 * k + n]) << n);
                    found.push(std::array::from_fn(byte));
                }
            }
            found
        }
    }

    /// p. 10: a search finds each of them, and one for alarms only those that have one.
    #[test]
    fn a_search_finds_them_all() {
        let chips = [5, 6, 0x0001_0203].map(Ds18b20::new);
        let mut codes = chips.clone().map(|chip| chip.code);
        let mut bus = Bus {
            chips: chips.to_vec(),
            time: 1.0,
        };
        let mut found = bus.search(0xF0);
        found.sort_unstable();
        codes.sort_unstable();
        assert_eq!(found, codes);
        assert!(bus.search(0xEC).is_empty());
        bus.chips[1].converted(99.0);
        assert_eq!(bus.search(0xEC), [bus.chips[1].code]);
    }

    /// p. 7 and 8: what is written to the scratchpad is lost at power-off, unless it is copied.
    #[test]
    fn its_eeprom_keeps_the_settings() {
        let mut bus = Bus {
            chips: vec![Ds18b20::new(7)],
            time: 1.0,
        };
        let command = |bus: &mut Bus, bytes: &[u8]| {
            bus.reset();
            bytes.iter().for_each(|&byte| bus.write(byte));
            bus.chips[0].settings
        };
        // (Only the two bits of the resolution are taken.)
        let written = command(&mut bus, &[0xCC, 0x4E, 40, 10, 0x00]);
        assert_eq!(written, [40, 10, 0x1F]);
        assert_eq!(command(&mut bus, &[0xCC, 0xB8]), [75, 70, 0x7F]);
        command(&mut bus, &[0xCC, 0x4E, 41, 11, 0x20]);
        command(&mut bus, &[0xCC, 0x48]);
        let mut io = Io::default();
        for on in [false, true] {
            bus.chips[0].power(on, &[true], &[5.0, 0.2], bus.time, &mut io);
        }
        assert_eq!(bus.chips[0].settings, [41, 11, 0x3F]);
        assert_eq!(bus.chips[0].temperature, 0x0550);
    }

    /// p. 10: after its code is read, it takes a function command.
    #[test]
    fn it_takes_a_command_after_its_code() {
        let mut bus = Bus {
            chips: vec![Ds18b20::new(7)],
            time: 1.0,
        };
        let read = |bus: &mut Bus| (0..8).fold(0, |b, n| b | u8::from(bus.slot(5e-6)) << n);
        bus.reset();
        bus.write(0x33);
        let code: [u8; 8] = std::array::from_fn(|_| read(&mut bus));
        assert_eq!(code, bus.chips[0].code);
        bus.write(0xBE);
        // 85 °C, and ones after the ninth byte.
        let sent: [u8; 10] = std::array::from_fn(|_| read(&mut bus));
        assert_eq!((sent[..2].to_vec(), sent[9]), (vec![0x50, 0x05], 0xFF));
    }
}
