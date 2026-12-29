//! The BMP280 (pressure and temperature) and the BME280 (humidity too), on their I2C bus.
//!
//! Sources: Bosch Sensortec, "BMP280 Data sheet", BST-BMP280-DS001-26, revision 1.26, and
//! "BME280 Data sheet", BST-BME280-DS001, revision 1.23/1.24 (its pages and its cover differ);
//! P and E below, with their pages.
//!
//! They send what their converters read, and the program finds the values with the numbers that
//! the maker measured for each chip. Here the converters read what makes those formulas
//! (P p. 44, E p. 49) give the knobs' values.
//!
//! What the sheets do not give, and what is done here:
//!
//! - The chip's own numbers: P's example (p. 23) for the temperature and the pressure. For the
//!   humidity there is no example: numbers such as real chips have, an assumption.
//! - Noise and errors: none, only the steps of the resolution.
//! - A change of mode during a measurement waits for its end. A second one is then ignored by the
//!   sheets (P p. 17); here the last one counts, as the usual libraries expect, and
//!   so does what "ctrl_hum" is by then.
//! - The BMP280's filter codes and its times are the BME280's (E p. 30 and 51), which give the
//!   times of P's Table 13; its resolution with the filter on, too (E p. 17).
//! - The 2 ms after power-on in which it does not answer: none.

use simf_core::NodeId;

use crate::ModuleSystem;
use crate::device::{Device, I2cNodes, Levels, system};
use crate::module::Io;

/// Which one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoschKind {
    /// Pressure and temperature.
    Bmp280,
    /// Humidity as well.
    Bme280,
}

/// The numbers of the temperature (T1 to T3), of the pressure (P1 to P9), and of the humidity
/// (H1 to H6).
const T: [f64; 3] = [27504.0, 26435.0, -1000.0];
const P: [f64; 9] = [
    36477.0, -10685.0, 3024.0, 2855.0, 140.0, -7.0, 15500.0, -14600.0, 6000.0,
];
const H: [f64; 6] = [75.0, 362.0, 0.0, 313.0, 50.0, 30.0];

/// The temperature, in 1/5120 °C, that the code `adc` stands for.
fn fine(adc: f64) -> f64 {
    let a = adc / 131_072.0 - T[0] / 8192.0;
    (adc / 16384.0 - T[0] / 1024.0) * T[1] + a * a * T[2]
}

/// The pressure in Pa.
fn pressure(adc: f64, fine: f64) -> f64 {
    let a = fine / 2.0 - 64000.0;
    let b = a * a * P[5] / 32768.0 + a * P[4] * 2.0;
    let b = b / 4.0 + P[3] * 65536.0;
    let a = (P[2] * a * a / 524_288.0 + P[1] * a) / 524_288.0;
    let a = (1.0 + a / 32768.0) * P[0];
    let p = (1_048_576.0 - adc - b / 4096.0) * 6250.0 / a;
    p + (P[8] * p * p / 2_147_483_648.0 + p * P[7] / 32768.0 + P[6]) / 16.0
}

/// The relative humidity in percent, before it is kept from 0 to 100.
fn humidity(adc: f64, fine: f64) -> f64 {
    let a = fine - 76800.0;
    let b = 1.0 + H[5] / 67_108_864.0 * a * (1.0 + H[2] / 67_108_864.0 * a);
    let h = (adc - (H[3] * 64.0 + H[4] / 16384.0 * a)) * (H[1] / 65536.0 * b);
    h * (1.0 - H[0] * h / 524_288.0)
}

/// The code of `bits` bits for which `value` gives `wanted`. (`value` goes one way.)
fn code(bits: i32, wanted: f64, value: impl Fn(f64) -> f64) -> f64 {
    let (mut low, mut high) = (0.0, 2.0_f64.powi(bits) - 1.0);
    let rises = value(high) > value(low);
    for _ in 0..60 {
        let middle = (low + high) / 2.0;
        if (value(middle) < wanted) == rises {
            low = middle;
        } else {
            high = middle;
        }
    }
    low
}

const ID: u8 = 0xD0;
const RESET: u8 = 0xE0;
const CTRL_HUM: u8 = 0xF2;
const STATUS: u8 = 0xF3;
const CTRL_MEAS: u8 = 0xF4;
const CONFIG: u8 = 0xF5;
const DATA: u8 = 0xF7;

/// What a skipped measurement reads, and the registers after a reset.
const EMPTY: [u8; 8] = [0x80, 0, 0, 0x80, 0, 0, 0x80, 0];

/// How often a value is measured, from its three bits.
fn oversampling(bits: u8) -> f64 {
    [0.0, 1.0, 2.0, 4.0, 8.0, 16.0, 16.0, 16.0][usize::from(bits & 7)]
}

#[derive(Debug, Clone)]
struct Bosch {
    kind: BoschKind,
    ctrl_hum: u8,
    /// What of it counts: that of the last write to "ctrl_meas" (E p. 28).
    humidity: u8,
    ctrl_meas: u8,
    config: u8,
    data: [u8; 8],
    /// The data as they were at the last start: a burst reads one measurement (P p. 20).
    copy: [u8; 8],
    /// The filter's memory: temperature and pressure.
    filter: [Option<f64>; 2],
    /// When the measurement that is on ends, and when the next one starts (in normal mode).
    ends: Option<f64>,
    starts: Option<f64>,
    /// The mode's register, written during a measurement.
    waiting: Option<u8>,
    register: u8,
    /// The next byte written is a register's address, not its value.
    points: bool,
}

impl Bosch {
    fn new(kind: BoschKind) -> Self {
        Self {
            kind,
            ctrl_hum: 0,
            humidity: 0,
            ctrl_meas: 0,
            config: 0,
            data: EMPTY,
            copy: EMPTY,
            filter: [None; 2],
            ends: None,
            starts: None,
            waiting: None,
            register: 0,
            points: true,
        }
    }

    /// The oversampling of the temperature, the pressure and the humidity.
    fn samples(&self) -> [f64; 3] {
        let humidity = match self.kind {
            BoschKind::Bmp280 => 0.0,
            BoschKind::Bme280 => oversampling(self.humidity),
        };
        let meas = self.ctrl_meas;
        [oversampling(meas >> 5), oversampling(meas >> 2), humidity]
    }

    /// How long a measurement takes, typically (E p. 51).
    fn takes(&self) -> f64 {
        let [t, p, h] = self.samples();
        let with = |n: f64| if n > 0.0 { 2.0 * n + 0.5 } else { 0.0 };
        1e-3 * (1.0 + 2.0 * t + with(p) + with(h))
    }

    /// The pause between measurements in normal mode (P Table 11, E Table 27).
    fn standby(&self) -> f64 {
        let last = match self.kind {
            BoschKind::Bmp280 => [2000.0, 4000.0],
            BoschKind::Bme280 => [10.0, 20.0],
        };
        let times = [0.5, 62.5, 125.0, 250.0, 500.0, 1000.0, last[0], last[1]];
        1e-3 * times[usize::from(self.config >> 5)]
    }

    fn set_mode(&mut self, byte: u8, time: f64) {
        self.ctrl_meas = byte;
        self.humidity = self.ctrl_hum;
        self.starts = None;
        if byte & 3 != 0 {
            self.ends = Some(time + self.takes());
        }
    }

    /// The measurement ends: `volts` are the humidity, the temperature and the pressure.
    fn measured(&mut self, volts: &[f64], time: f64) {
        self.ends = None;
        let samples = self.samples();
        let coefficient =
            [1.0, 2.0, 4.0, 8.0, 16.0, 16.0, 16.0, 16.0][usize::from(self.config >> 2 & 7)];
        let celsius = (100.0 * volts[1]).clamp(-40.0, 85.0);
        let hectopascals = (1000.0 * volts[2]).clamp(300.0, 1100.0);
        let true_fine = 5120.0 * celsius;
        let codes = [
            code(20, true_fine, fine),
            code(20, 100.0 * hectopascals, |adc| pressure(adc, true_fine)),
        ];
        self.data = EMPTY;
        for (k, place) in [(0, 3), (1, 0)] {
            if samples[k] == 0.0 {
                continue;
            }
            let old = self.filter[k].unwrap_or(codes[k]);
            let value = (old * (coefficient - 1.0) + codes[k]) / coefficient;
            self.filter[k] = Some(value);
            // 16 bits with one sample, and one more each time they double (E p. 18).
            let bits = if coefficient > 1.0 {
                20
            } else {
                16 + samples[k].log2() as i32
            };
            let step = 2.0_f64.powi(20 - bits);
            let value = ((value / step).round() * step).min(1_048_575.0) as u32;
            self.data[place..place + 3].copy_from_slice(&(value << 12).to_be_bytes()[..3]);
        }
        if samples[2] > 0.0 {
            let wanted = (100.0 * volts[0]).clamp(0.0, 100.0);
            let value = code(16, wanted, |adc| humidity(adc, true_fine)).round() as u16;
            self.data[6..].copy_from_slice(&value.to_be_bytes());
        }
        if self.ctrl_meas & 3 == 3 {
            self.starts = Some(time + self.standby());
        } else {
            self.ctrl_meas &= !3;
        }
        if let Some(byte) = self.waiting.take() {
            self.set_mode(byte, time);
        }
    }

    fn value(&self, register: u8) -> u8 {
        let word = |number: f64, high: bool| {
            let bytes = (number as i32 as u16).to_le_bytes();
            bytes[usize::from(high)]
        };
        let humid = self.kind == BoschKind::Bme280;
        match register {
            0x88..=0x8D => word(T[usize::from(register - 0x88) / 2], register & 1 == 1),
            0x8E..=0x9F => word(P[usize::from(register - 0x8E) / 2], register & 1 == 1),
            0xA1 if humid => H[0] as u8,
            0xE1 | 0xE2 if humid => word(H[1], register == 0xE2),
            0xE3 if humid => H[2] as u8,
            // H4 and H5, of 12 bits, share the byte E5h (E p. 24).
            0xE4 if humid => (H[3] as i32 >> 4) as u8,
            0xE5 if humid => (H[3] as i32 & 15 | (H[4] as i32 & 15) << 4) as u8,
            0xE6 if humid => (H[4] as i32 >> 4) as u8,
            0xE7 if humid => H[5] as i32 as u8,
            ID if humid => 0x60,
            ID => 0x58,
            CTRL_HUM if humid => self.ctrl_hum,
            STATUS => u8::from(self.ends.is_some()) << 3,
            CTRL_MEAS => self.ctrl_meas,
            CONFIG => self.config,
            DATA..=0xFC => self.copy[usize::from(register - DATA)],
            0xFD | 0xFE if humid => self.copy[usize::from(register - DATA)],
            _ => 0,
        }
    }
}

impl Device for Bosch {
    fn power(&mut self, _: bool, _: &[bool], _: &[f64], _: f64) {
        *self = Self::new(self.kind);
    }

    /// SDO chooses it (P p. 28).
    fn address(&self, pins: &[bool]) -> u8 {
        0x76 | u8::from(pins[0])
    }

    fn start(&mut self, _: f64) {
        self.copy = self.data;
        self.points = true;
    }

    fn write(&mut self, byte: u8, time: f64) {
        self.points = !self.points;
        if !self.points {
            self.register = byte;
            return;
        }
        match self.register {
            RESET if byte == 0xB6 => {
                *self = Self {
                    points: true,
                    ..Self::new(self.kind)
                }
            }
            CTRL_HUM => self.ctrl_hum = byte & 7,
            CTRL_MEAS if self.ends.is_some() => self.waiting = Some(byte),
            CTRL_MEAS => self.set_mode(byte, time),
            CONFIG => {
                self.config = byte & 0xFD;
                self.filter = [None; 2];
            }
            _ => {}
        }
    }

    fn read(&mut self, _: f64) -> u8 {
        let byte = self.value(self.register);
        self.register = self.register.wrapping_add(1);
        byte
    }

    /// Its average (E p. 52), as its supply's capacitor sees it.
    fn amps(&self) -> f64 {
        let [t, p, h] = self.samples();
        let with = |amps: f64, n: f64| if n > 0.0 { amps * (2.0 * n + 0.5) } else { 0.0 };
        let measuring = 205.0 + 350.0 * 2.0 * t + with(714.0, p) + with(340.0, h);
        if self.ctrl_meas & 3 == 3 {
            1e-9 * measuring / (self.takes() + self.standby()) + 0.2e-6
        } else if self.ends.is_some() {
            1e-9 * measuring / self.takes()
        } else {
            0.1e-6
        }
    }

    fn next_look(&self) -> Option<f64> {
        self.ends.or(self.starts)
    }

    fn advance(&mut self, time: f64, volts: &[f64], _: &mut Io) {
        if self.ends.is_some_and(|at| at <= time) {
            self.measured(&volts[1..], time);
        }
        if self.starts.is_some_and(|at| at <= time) {
            self.starts = None;
            self.ends = Some(time + self.takes());
        }
    }
}

/// What a BMP280 or a BME280 measures: voltages to its ground.
#[derive(Debug, Clone)]
pub struct Air {
    /// 10 mV for each percent of relative humidity.
    pub humidity: NodeId,
    /// 10 mV for each °C.
    pub temperature: NodeId,
    /// 1 mV for each hPa.
    pub pressure: NodeId,
}

/// A BMP280 or a BME280 named `name`, on the usual module: its regulator gives it 3.3 V. SDO
/// chooses its address: 76h, or 77h when it is high.
pub fn bosch(
    name: impl Into<String>,
    nodes: &I2cNodes,
    sdo: NodeId,
    air: &Air,
    kind: BoschKind,
) -> ModuleSystem {
    let levels = Levels {
        works: (1.71, 1.58),
        // (0.8 and 0.2 of 3.3 V: P p. 31.)
        high: 2.64,
        low: 0.66,
        of_supply: false,
        // (3 mA at 0.2 of 1.62 V, at most.)
        siemens: 0.01,
    };
    let gnd = nodes.gnd;
    let volts = [air.humidity, air.temperature, air.pressure].map(|node| (node, gnd));
    let own: (&[_], &[_], &[_]) = (&[sdo], &[], &volts);
    system(name.into(), nodes, &levels, own, Bosch::new(kind))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// BMP280, p. 23: with the same numbers, UT = 519888 and UP = 415148 are 25.08 °C and
    /// 100653.27 Pa.
    #[test]
    fn the_formulas_give_the_example_of_the_sheet() {
        let t = fine(519_888.0);
        assert!((t - 128_422.287).abs() < 0.01, "{t}");
        let p = pressure(415_148.0, t);
        assert!((p - 100_653.27).abs() < 0.01, "{p}");
        // And back.
        assert!((code(20, t, fine) - 519_888.0).abs() < 1e-3);
        assert!((code(20, p, |adc| pressure(adc, t)) - 415_148.0).abs() < 1e-3);
    }

    /// BME280, p. 51: 1 ms, 2 ms for each sample, and 0.5 ms more for the pressure and for the
    /// humidity. The last two pauses are not the same in both sheets.
    #[test]
    fn a_measurement_takes_its_time() {
        let mut chip = Bosch::new(BoschKind::Bme280);
        // Temperature 2 times, pressure 16 times, humidity once.
        (chip.ctrl_meas, chip.humidity) = (0b0101_0101, 1);
        assert!((chip.takes() - 40.0e-3).abs() < 1e-9);
        chip.kind = BoschKind::Bmp280;
        assert!((chip.takes() - 37.5e-3).abs() < 1e-9);
        chip.config = 0b110 << 5;
        assert_eq!(chip.standby(), 2.0);
        chip.kind = BoschKind::Bme280;
        assert_eq!(chip.standby(), 10e-3);
    }

    /// BMP280, p. 14: (old * (coefficient - 1) + new) / coefficient, from the first one on.
    #[test]
    fn the_filter_goes_slowly() {
        let mut chip = Bosch::new(BoschKind::Bmp280);
        // A coefficient of 4.
        (chip.ctrl_meas, chip.config) = (0b0010_0111, 0b010 << 2);
        let read = |chip: &Bosch| u32::from_be_bytes([0, chip.data[3], chip.data[4], chip.data[5]]);
        chip.measured(&[0.0, 0.20, 1.0], 0.0);
        let first = f64::from(read(&chip) >> 4);
        assert!((fine(first) / 5120.0 - 20.0).abs() < 1e-3);
        chip.measured(&[0.0, 0.30, 1.0], 1.0);
        let second = f64::from(read(&chip) >> 4);
        let last = code(20, 5120.0 * 30.0, fine);
        assert!((second - (3.0 * first + last) / 4.0).abs() < 1.0);
    }

    /// BMP280, p. 13 and 18: 16 bits with one sample, and 20 with 16.
    #[test]
    fn more_samples_give_finer_steps() {
        let mut chip = Bosch::new(BoschKind::Bmp280);
        let wanted = code(20, 5120.0 * 20.3, fine);
        for (meas, step) in [(0b0010_0101, 16), (0b0100_0101, 8), (0b1010_0101, 1)] {
            chip.ctrl_meas = meas;
            chip.measured(&[0.0, 0.203, 1.0], 0.0);
            let bytes = [0, chip.data[3], chip.data[4], chip.data[5]];
            let read = u32::from_be_bytes(bytes) >> 4;
            let nearest = (wanted / f64::from(step)).round() as u32 * step;
            assert_eq!(read, nearest, "{meas:08b}");
        }
    }

    /// BME280, p. 28: "ctrl_hum" counts from the next write to "ctrl_meas".
    #[test]
    fn the_humidity_is_set_by_the_next_register() {
        let mut chip = Bosch::new(BoschKind::Bme280);
        let set = |chip: &mut Bosch, register, value| {
            chip.start(0.0);
            chip.write(register, 0.0);
            chip.write(value, 0.0);
        };
        let volts = [0.5, 0.25, 1.0];
        set(&mut chip, CTRL_MEAS, 0b0010_0111);
        set(&mut chip, CTRL_HUM, 1);
        chip.measured(&volts, 0.01);
        assert_eq!(chip.data[6..], [0x80, 0]);
        set(&mut chip, CTRL_MEAS, 0b0010_0111);
        chip.measured(&volts, 0.02);
        assert_ne!(chip.data[6..], [0x80, 0]);
    }
}
