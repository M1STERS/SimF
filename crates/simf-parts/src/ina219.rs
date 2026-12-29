//! The INA219, which measures the voltage over a shunt and that of a supply, and gives the
//! current and the power, on its I2C bus.
//!
//! Source: Texas Instruments, "INA219", SBOS448G, revised December 2015; pages, tables and
//! figures are that sheet's.
//!
//! What the sheet does not give, and what is done here:
//!
//! - Its converters average over the time of a conversion: the mean of two moments of each
//!   532 µs.
//! - With fewer than 12 bits, the steps are 2, 4 and 8 times as large.
//! - Equations 4 and 5 (p. 12) are cut off towards 0, and the power has no sign.
//! - OVF is set when one of them does not fit its register, which then has its lowest 16 bits.
//! - CNVR is cleared by a write of the configuration and by a read of the power (p. 23; p. 10
//!   names a register that it does not have).
//! - The bus voltage stops at the full scale that BRNG chooses.

use simf_core::NodeId;

use crate::ModuleSystem;
use crate::device::{Device, I2cNodes, Levels, system};
use crate::module::Io;

/// The configuration after a reset (Table 2).
const DEFAULT: u16 = 0x399F;

#[derive(Debug, Clone)]
struct Ina219 {
    address: u8,
    configuration: u16,
    calibration: u16,
    shunt: i16,
    /// In 4 mV.
    bus: u16,
    current: i16,
    power: u16,
    ready: bool,
    overflow: bool,
    pointer: u8,
    /// The bytes written since the start, and the first of a register's two.
    written: usize,
    high: u8,
    /// The low byte of the register that is being read.
    low: Option<u8>,
    /// The conversion that is on: whether it is the bus's, its moments left, their sum and
    /// number, and the next one.
    bus_now: bool,
    left: u32,
    sum: f64,
    taken: u32,
    next: Option<f64>,
}

/// A conversion's time, its moments, and how much larger its steps are, from the four bits of
/// SADC or BADC (Table 5).
fn conversion(bits: u16) -> (f64, u32, f64) {
    match bits & 15 {
        b @ (0..=2 | 4..=6) => {
            let place = usize::from(b & 3);
            let time = [84e-6, 148e-6, 276e-6][place];
            (time, 1, [8.0, 4.0, 2.0][place])
        }
        b @ 9..=15 => {
            let samples = 1 << (b - 8);
            (532e-6 * f64::from(samples), 2 * samples, 1.0)
        }
        _ => (532e-6, 2, 1.0),
    }
}

impl Ina219 {
    fn new(address: u8) -> Self {
        Self {
            address,
            configuration: DEFAULT,
            calibration: 0,
            shunt: 0,
            bus: 0,
            current: 0,
            power: 0,
            ready: false,
            overflow: false,
            pointer: 0,
            written: 0,
            high: 0,
            low: None,
            bus_now: false,
            left: 0,
            sum: 0.0,
            taken: 0,
            next: None,
        }
    }

    fn mode(&self) -> u16 {
        self.configuration & 7
    }

    fn converter(&self) -> (f64, u32, f64) {
        conversion(self.configuration >> if self.bus_now { 7 } else { 3 })
    }

    /// Starts to convert at `time`, the bus or the shunt.
    fn convert(&mut self, bus: bool, time: f64) {
        self.bus_now = bus;
        let (takes, moments, _) = self.converter();
        (self.left, self.sum, self.taken) = (moments, 0.0, 0);
        self.next = Some(time + takes / f64::from(moments));
    }

    /// Starts what the mode asks for: the shunt first (p. 9).
    fn begin(&mut self, time: f64) {
        self.next = None;
        if self.mode() & 3 != 0 {
            self.convert(self.mode() & 1 == 0, time);
        }
    }

    /// A moment of a conversion: `shunt` and `bus` are the voltages.
    fn moment(&mut self, shunt: f64, bus: f64, time: f64) {
        self.sum += if self.bus_now { bus } else { shunt };
        self.taken += 1;
        self.left -= 1;
        let (takes, moments, coarse) = self.converter();
        if self.left > 0 {
            self.next = Some(time + takes / f64::from(moments));
            return;
        }
        let steps = |volts: f64, step: f64, low: f64, high: f64| {
            ((volts / (step * coarse)).round() * coarse).clamp(low, high)
        };
        let mean = self.sum / f64::from(self.taken);
        self.next = None;
        if self.bus_now {
            let full = if self.configuration & 0x2000 != 0 {
                8000.0
            } else {
                4000.0
            };
            self.bus = steps(mean, 4e-3, 0.0, full) as u16;
        } else {
            // (±40 mV to ±320 mV: Table 7.)
            let full = 4000.0 * f64::from(1 << (self.configuration >> 11 & 3));
            self.shunt = steps(mean, 10e-6, -full, full) as i16;
            if self.mode() & 2 != 0 {
                self.convert(true, time);
                return;
            }
        }
        self.calculate();
        self.ready = true;
        if self.mode() & 4 != 0 {
            self.begin(time);
        }
    }

    /// Equations 4 and 5 (p. 12).
    fn calculate(&mut self) {
        let current = i64::from(self.shunt) * i64::from(self.calibration) / 4096;
        let power = current.abs() * i64::from(self.bus) / 5000;
        self.overflow = i16::try_from(current).is_err() || u16::try_from(power).is_err();
        self.current = current as i16;
        self.power = power as u16;
    }

    fn register(&self) -> u16 {
        match self.pointer {
            0 => self.configuration,
            1 => self.shunt as u16,
            2 => self.bus << 3 | u16::from(self.ready) << 1 | u16::from(self.overflow),
            3 => self.power,
            4 => self.current as u16,
            5 => self.calibration,
            _ => 0,
        }
    }

    fn set_register(&mut self, value: u16, time: f64) {
        match self.pointer {
            0 if value & 0x8000 != 0 => {
                *self = Self::new(self.address);
                self.begin(time);
            }
            0 => {
                self.configuration = value & 0xBFFF;
                // (Not by the modes that convert nothing.)
                if self.mode() & 3 != 0 {
                    self.ready = false;
                }
                self.begin(time);
            }
            5 => {
                self.calibration = value & 0xFFFE;
                self.calculate();
            }
            _ => {}
        }
    }
}

impl Device for Ina219 {
    fn power(&mut self, on: bool, _: &[bool], _: &[f64], time: f64) {
        *self = Self::new(self.address);
        if on {
            self.begin(time);
        }
    }

    fn address(&self, _: &[bool]) -> u8 {
        self.address
    }

    fn start(&mut self, _: f64) {
        self.written = 0;
        self.low = None;
    }

    fn write(&mut self, byte: u8, time: f64) {
        match self.written {
            0 => self.pointer = byte,
            1 => self.high = byte,
            2 => self.set_register(u16::from_be_bytes([self.high, byte]), time),
            _ => {}
        }
        self.written += 1;
    }

    fn read(&mut self, _: f64) -> u8 {
        if let Some(low) = self.low.take() {
            return low;
        }
        let [high, low] = self.register().to_be_bytes();
        self.low = Some(low);
        if self.pointer == 3 {
            self.ready = false;
        }
        high
    }

    /// p. 5, typical.
    fn amps(&self) -> f64 {
        if self.mode() == 0 { 6e-6 } else { 0.7e-3 }
    }

    fn next_look(&self) -> Option<f64> {
        self.next
    }

    fn advance(&mut self, time: f64, volts: &[f64], _: &mut Io) {
        if self.next.is_some_and(|at| at <= time) {
            self.moment(volts[1], volts[2], time);
        }
    }
}

/// An INA219 named `name` with the address `address`. `inputs` are IN+ and IN-.
pub fn ina219(
    name: impl Into<String>,
    nodes: &I2cNodes,
    (plus, minus): (NodeId, NodeId),
    address: u8,
) -> ModuleSystem {
    let levels = Levels {
        works: (3.0, 2.9),
        high: 0.7,
        low: 0.3,
        of_supply: true,
        // (0.15 V at 3 mA, typical: p. 6.)
        siemens: 0.02,
    };
    // (The bus voltage is that of IN-.)
    let own: (&[_], &[_], &[_]) = (&[], &[], &[(plus, minus), (minus, nodes.gnd)]);
    system(name.into(), nodes, &levels, own, Ina219::new(address))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Table 5: the time of each setting, and the size of its step.
    #[test]
    fn it_takes_as_long_as_the_sheet_says() {
        for (bits, time, step) in [
            (0b0000, 84e-6, 8.0),
            (0b0001, 148e-6, 4.0),
            (0b0110, 276e-6, 2.0),
            (0b0011, 532e-6, 1.0),
            (0b1000, 532e-6, 1.0),
            (0b1001, 1.06e-3, 1.0),
            (0b1010, 2.13e-3, 1.0),
            (0b1100, 8.51e-3, 1.0),
            (0b1111, 68.10e-3, 1.0),
        ] {
            let (takes, _, coarse) = conversion(bits);
            assert!((takes / time - 1.0).abs() < 5e-3, "{bits:04b}: {takes}");
            assert_eq!(coarse, step, "{bits:04b}");
        }
    }

    /// p. 23: a power that does not fit sets OVF; and a reading of 9 bits goes in steps of 8.
    #[test]
    fn it_tells_when_it_cannot_calculate() {
        let mut chip = Ina219::new(0x40);
        (chip.shunt, chip.bus, chip.calibration) = (4000, 3000, 4096);
        chip.calculate();
        assert!(!chip.overflow);
        assert_eq!((chip.current, chip.power), (4000, 2400));
        chip.calibration = 0xFFFE;
        chip.calculate();
        assert!(chip.overflow);
    }

    /// p. 23: a read of the power clears CNVR, and one of the bus voltage leaves it.
    #[test]
    fn a_read_of_the_power_clears_cnvr() {
        let mut chip = Ina219::new(0x40);
        chip.ready = true;
        let mut read = |register: u8| {
            chip.start(0.0);
            chip.write(register, 0.0);
            chip.start(0.0);
            [chip.read(0.0), chip.read(0.0)]
        };
        assert_eq!([2, 2, 3, 2].map(|r| read(r)[1]), [2, 2, 0, 0]);
    }
}
