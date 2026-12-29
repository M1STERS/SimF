//! The MPU-6050, an accelerometer and a gyroscope of three axes, on its I2C bus.
//!
//! Sources: InvenSense, "MPU-6000 and MPU-6050 Register Map and Descriptions", RM-MPU-6000A-00,
//! Rev 4.0, 03/09/2012 (R below), and "Product Specification", PS-MPU-6000A-00, Rev 3.3,
//! 5/16/2012 (S).
//!
//! What the sheets do not give, and what is done here:
//!
//! - A value over the full scale: the largest code.
//! - What the registers of the measurements read in sleep: the last ones.
//! - How long a reset takes: no time.
//! - Errors, noise and the filter's delay: none.
//! - The scales are 131 and 16384 divided by 2, 4 and 8: the sheet prints 32.75 as 32.8 and 16.375
//!   as 16.4 (R p. 32).
//! - A sample is what is felt when the program first reads it, not when it was taken.
//!
//! Not modeled: the FIFO, the processor inside (DMP), the bus for other sensors, motion
//! detection, the self-test. A program that switches one on gets a warning.

use simf_core::NodeId;

use crate::ModuleSystem;
use crate::device::{Device, I2cNodes, Levels, OWN_OUTPUT, system};
use crate::module::{Drive, Io};

const SMPLRT_DIV: usize = 0x19;
const CONFIG: usize = 0x1A;
const GYRO_CONFIG: usize = 0x1B;
const ACCEL_CONFIG: usize = 0x1C;
const FIFO_EN: usize = 0x23;
const INT_PIN_CFG: usize = 0x37;
const INT_ENABLE: usize = 0x38;
const INT_STATUS: usize = 0x3A;
const ACCEL_XOUT: usize = 0x3B;
const USER_CTRL: usize = 0x6A;
const PWR_MGMT_1: usize = 0x6B;
const PWR_MGMT_2: usize = 0x6C;
const WHO_AM_I: usize = 0x75;

/// The supply that its pins have: the module's regulator gives it 3.3 V.
const LOGIC: f64 = 3.3;
/// The interrupt's pulse (S p. 15).
const PULSE: f64 = 50e-6;
/// Strengths: SDA's 3 mA at 0.4 V at most (S p. 15); INT's is an assumption.
const SDA_SIEMENS: f64 = 0.01;
const INT_SIEMENS: f64 = 0.01;
/// The measurements are taken this long after a transfer starts, long before they can be read.
const LOOK: f64 = 1e-6;

#[derive(Debug, Clone)]
struct Mpu6050 {
    registers: [u8; 128],
    pointer: usize,
    points: bool,
    /// When it takes the measurements.
    look: Option<f64>,
    /// When its sampling began, and the samples whose interrupt has been cleared.
    began: f64,
    cleared: f64,
    /// The last sample that the registers have.
    taken: f64,
    at: f64,
    /// The interrupt is latched, and its pin is as told.
    latched: bool,
    supply: f64,
    /// A warning to give, and whether one was given.
    warning: Option<&'static str>,
    warned: bool,
    /// INT has to be set anew.
    touched: bool,
}

impl Mpu6050 {
    fn new() -> Self {
        let mut chip = Self {
            registers: [0; 128],
            pointer: 0,
            points: true,
            look: None,
            began: 0.0,
            cleared: 0.0,
            taken: 0.0,
            at: 0.0,
            latched: false,
            supply: 0.0,
            warning: None,
            warned: false,
            touched: true,
        };
        chip.reset(0.0);
        chip
    }

    /// The reset values (R p. 8).
    fn reset(&mut self, time: f64) {
        self.registers = [0; 128];
        self.registers[PWR_MGMT_1] = 0x40;
        self.registers[WHO_AM_I] = 0x68;
        self.latched = false;
        self.touched = true;
        self.restart(time);
    }

    /// Its samples are counted from now.
    fn restart(&mut self, time: f64) {
        self.began = time;
        self.cleared = 0.0;
        self.taken = 0.0;
    }

    fn sleeps(&self) -> bool {
        self.registers[PWR_MGMT_1] & 0x40 != 0
    }

    /// The time from sample to sample (R p. 12 and 13).
    fn period(&self) -> f64 {
        let fast = matches!(self.registers[CONFIG] & 7, 0 | 7);
        let rate = if fast { 8000.0 } else { 1000.0 };
        (1.0 + f64::from(self.registers[SMPLRT_DIV])) / rate
    }

    /// The samples taken by `time`.
    fn samples(&self, time: f64) -> f64 {
        if self.sleeps() {
            return self.cleared;
        }
        ((time - self.began) / self.period() + 1e-6)
            .floor()
            .max(0.0)
    }

    fn interrupts(&self) -> bool {
        self.registers[INT_ENABLE] & 1 != 0 && !self.sleeps()
    }

    fn latches(&self) -> bool {
        self.registers[INT_PIN_CFG] & 0x20 != 0
    }

    /// Takes the measurements: the accelerations in g, the temperature in 100 °C and the
    /// speeds in 1000 °/s, as x, y and z.
    fn measure(&mut self, volts: &[f64]) {
        if self.sleeps() {
            return;
        }
        let off = self.registers[PWR_MGMT_2];
        let accel = 16384.0 / f64::from(1 << (self.registers[ACCEL_CONFIG] >> 3 & 3));
        let gyro = 131.0 / f64::from(1 << (self.registers[GYRO_CONFIG] >> 3 & 3));
        let values = [
            (volts[0] * accel, 0x20),
            (volts[1] * accel, 0x10),
            (volts[2] * accel, 0x08),
            // (R p. 31. TEMP_DIS is in the other register.)
            ((100.0 * volts[3] - 36.53) * 340.0, 0),
            (1000.0 * volts[4] * gyro, 0x04),
            (1000.0 * volts[5] * gyro, 0x02),
            (1000.0 * volts[6] * gyro, 0x01),
        ];
        for (k, (value, standby)) in values.into_iter().enumerate() {
            let stopped = k == 3 && self.registers[PWR_MGMT_1] & 8 != 0;
            if off & standby == 0 && !stopped {
                let code = value.round().clamp(-32768.0, 32767.0) as i16;
                let place = ACCEL_XOUT + 2 * k;
                self.registers[place..place + 2].copy_from_slice(&code.to_be_bytes());
            }
        }
    }

    fn set(&mut self, register: usize, byte: u8, time: f64) {
        match register {
            PWR_MGMT_1 if byte & 0x80 != 0 => return self.reset(time),
            // What is measured, the status and its name are not written.
            INT_STATUS..=0x60 | 0x72..=WHO_AM_I => return,
            _ => {}
        }
        self.registers[register] = byte;
        let missing = match register {
            FIFO_EN if byte != 0 => Some("its FIFO"),
            USER_CTRL if byte & 0x80 != 0 => Some("the processor inside it (DMP)"),
            USER_CTRL if byte & 0x40 != 0 => Some("its FIFO"),
            USER_CTRL if byte & 0x20 != 0 => Some("its bus for other sensors"),
            INT_ENABLE if byte & 0x40 != 0 => Some("its motion detection"),
            GYRO_CONFIG | ACCEL_CONFIG if byte & 0xE0 != 0 => Some("its self-test"),
            _ => None,
        };
        if register == USER_CTRL {
            // (The resets clear themselves.)
            self.registers[register] &= 0xF8;
        }
        if missing.is_some() && !self.warned {
            self.warned = true;
            self.warning = missing;
        }
        if matches!(register, SMPLRT_DIV | CONFIG | PWR_MGMT_1) {
            self.restart(time);
        }
        self.touched |= matches!(register, INT_PIN_CFG | INT_ENABLE | PWR_MGMT_1);
    }

    fn clear(&mut self, time: f64) {
        self.cleared = self.samples(time);
        self.touched |= std::mem::take(&mut self.latched);
    }

    /// What INT does when it is active, or not (R p. 27).
    fn interrupt(&self, active: bool) -> Drive {
        let config = self.registers[INT_PIN_CFG];
        let high = active != (config & 0x80 != 0);
        match (high, config & 0x40 != 0) {
            (false, _) => Drive::Low(INT_SIEMENS),
            (true, true) => Drive::Off,
            (true, false) => {
                let level = if self.supply > LOGIC {
                    LOGIC / self.supply
                } else {
                    1.0
                };
                Drive::Part(level, INT_SIEMENS)
            }
        }
    }
}

impl Device for Mpu6050 {
    fn power(&mut self, _: bool, _: &[bool], volts: &[f64], time: f64) {
        let warned = self.warned;
        *self = Self {
            warned,
            supply: volts[0],
            ..Self::new()
        };
        self.restart(time);
    }

    /// AD0 chooses it.
    fn address(&self, pins: &[bool]) -> u8 {
        0x68 | u8::from(pins[0])
    }

    fn start(&mut self, time: f64) {
        self.points = true;
        self.look = Some(time + LOOK);
    }

    fn write(&mut self, byte: u8, time: f64) {
        if std::mem::take(&mut self.points) {
            self.pointer = usize::from(byte & 0x7F);
            return;
        }
        self.set(self.pointer, byte, time);
        self.pointer = (self.pointer + 1) & 0x7F;
    }

    fn read(&mut self, time: f64) -> u8 {
        let register = self.pointer;
        self.pointer = (self.pointer + 1) & 0x7F;
        let ready = u8::from(self.samples(time) > self.cleared);
        if register == INT_STATUS || self.registers[INT_PIN_CFG] & 0x10 != 0 {
            self.clear(time);
        }
        if register == INT_STATUS {
            return ready;
        }
        self.registers[register]
    }

    /// S p. 14.
    fn amps(&self) -> f64 {
        if self.sleeps() { 5e-6 } else { 3.8e-3 }
    }

    fn next_event(&self) -> Option<f64> {
        if !self.interrupts() || self.latched {
            return None;
        }
        Some(self.began + self.period() * (self.samples(self.at) + 1.0))
    }

    fn next_look(&self) -> Option<f64> {
        self.look
    }

    fn advance(&mut self, time: f64, volts: &[f64], io: &mut Io) {
        self.supply = volts[0];
        if self.look.is_some_and(|at| at <= time) {
            self.look = None;
            let sample = self.samples(time);
            if sample > self.taken {
                self.taken = sample;
                self.measure(&volts[1..]);
            }
        }
        if let Some(what) = self.warning.take() {
            io.warnings.push(format!(
                "the program switches on {what}, which is not modeled"
            ));
        }
        let new = self.samples(time) > self.samples(self.at);
        self.at = time;
        if std::mem::take(&mut self.touched) {
            io.drive(OWN_OUTPUT, self.interrupt(self.latched), time);
        }
        if new && self.interrupts() && !self.latched {
            io.drive(OWN_OUTPUT, self.interrupt(true), time);
            if self.latches() {
                self.latched = true;
            } else {
                io.drive(OWN_OUTPUT, self.interrupt(false), time + PULSE);
            }
        }
    }
}

/// What an MPU-6050 measures: voltages to its ground, for x, y and z.
#[derive(Debug, Clone)]
pub struct Motion {
    /// 1 V for each g.
    pub acceleration: [NodeId; 3],
    /// 10 mV for each °C.
    pub temperature: NodeId,
    /// 1 mV for each °/s.
    pub rotation: [NodeId; 3],
}

/// An MPU-6050 named `name`, on the usual module: its regulator gives it 3.3 V. AD0 chooses its
/// address: 68h, or 69h when it is high; `int` is its INT.
pub fn mpu6050(
    name: impl Into<String>,
    nodes: &I2cNodes,
    (ad0, int): (NodeId, NodeId),
    motion: &Motion,
) -> ModuleSystem {
    let levels = Levels {
        works: (2.375, 2.3),
        high: 0.7 * LOGIC,
        low: 0.3 * LOGIC,
        of_supply: false,
        siemens: SDA_SIEMENS,
    };
    let [ax, ay, az] = motion.acceleration;
    let [gx, gy, gz] = motion.rotation;
    let volts = [ax, ay, az, motion.temperature, gx, gy, gz].map(|node| (node, nodes.gnd));
    let own: (&[_], &[_], &[_]) = (&[ad0], &[int], &volts);
    system(name.into(), nodes, &levels, own, Mpu6050::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// R p. 12 and 13: 8 kHz without the filter and 1 kHz with it, divided.
    #[test]
    fn it_samples_as_it_is_told() {
        let mut chip = Mpu6050::new();
        assert_eq!(chip.period(), 1.0 / 8000.0);
        chip.set(CONFIG, 3, 0.0);
        chip.set(SMPLRT_DIV, 4, 0.0);
        assert_eq!(chip.period(), 5e-3);
        // It sleeps after its reset.
        assert_eq!(chip.samples(1.0), 0.0);
        chip.set(PWR_MGMT_1, 0, 1.0);
        assert_eq!(chip.samples(1.0121), 2.0);
    }

    /// R p. 30: values over the scale stop at its end; what is in standby (p. 42) stays.
    #[test]
    fn its_codes_stop_at_the_full_scale() {
        let mut chip = Mpu6050::new();
        chip.set(PWR_MGMT_1, 0, 0.0);
        chip.set(PWR_MGMT_2, 0x08, 0.0);
        chip.measure(&[3.0, -3.0, 1.0, 0.3653, 0.0, 0.131, -0.3]);
        let word = |k: usize| {
            let place = ACCEL_XOUT + 2 * k;
            i16::from_be_bytes([chip.registers[place], chip.registers[place + 1]])
        };
        let words: Vec<i16> = (0..7).map(word).collect();
        assert_eq!(words, [32767, -32768, 0, 0, 0, 17161, -32768]);
    }

    /// R p. 30 and 32: every scale.
    #[test]
    fn it_has_every_scale() {
        for (bits, accel, gyro) in [
            (0, 16384, 13100),
            (1, 8192, 6550),
            (2, 4096, 3275),
            // (1637.5.)
            (3, 2048, 1638),
        ] {
            let mut chip = Mpu6050::new();
            chip.set(PWR_MGMT_1, 0, 0.0);
            chip.set(ACCEL_CONFIG, bits << 3, 0.0);
            chip.set(GYRO_CONFIG, bits << 3, 0.0);
            chip.measure(&[1.0, 0.0, 0.0, 0.0, 0.1, 0.0, 0.0]);
            let word = |place: usize| {
                i16::from_be_bytes([chip.registers[place], chip.registers[place + 1]])
            };
            assert_eq!((word(ACCEL_XOUT), word(0x43)), (accel, gyro));
        }
    }

    /// R p. 12: at 4 samples a second the registers change 4 times a second.
    #[test]
    fn its_registers_wait_for_a_sample() {
        let mut chip = Mpu6050::new();
        let mut io = Io::new(3);
        chip.set(PWR_MGMT_1, 0, 0.0);
        chip.set(CONFIG, 1, 0.0);
        chip.set(SMPLRT_DIV, 249, 0.0);
        let mut read = |time: f64, g: f64| {
            chip.start(time);
            chip.advance(
                time + LOOK,
                &[3.3, g, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
                &mut io,
            );
            i16::from_be_bytes([chip.registers[0x3B], chip.registers[0x3C]])
        };
        assert_eq!(read(0.1, 1.0), 0);
        assert_eq!(read(0.3, 1.0), 16384);
        assert_eq!(read(0.4, 0.5), 16384);
        assert_eq!(read(0.51, 0.5), 8192);
    }
}
