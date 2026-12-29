//! The DHT11 and the DHT22 (AM2302), which tell the humidity and the temperature on one line:
//! the master pulls it low, and they answer with 40 bits.
//!
//! Sources: Aosong, "DHT11", V1.3, 2017-03-31 (times: Table 10, p. 9, the typical ones), with
//! the older Chinese sheet for its resolution (1 %, 1 °C); and "AM2302/DHT22", no number or date
//! (p. 3 and 4).
//!
//! What is sent is always the measurement before: a start makes them measure for the next one
//! (DHT11, p. 6 and 7). The DHT22's sheet does not say; it does the same here.
//!
//! What the sheets do not give, and what is done here:
//!
//! - The DHT11's start: its Table 10 has 10 ms at least and its text (p. 6 and 8) 18 ms. Here it
//!   is 10 ms.
//! - What they read as high: from half the supply, and as low to 0.3 of it.
//! - The strength of their pull: 100 Ω.
//! - The low at the end of a DHT22's answer: 50 µs, as before each bit.
//! - Asked again before 2 s, which is too soon, they answer all the same.

use simf_core::{NodeId, Watch};

use crate::ModuleSystem;
use crate::module::{Chip, Drive, Io, Wiring};

/// Which one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DhtKind {
    /// The blue one: whole percents and degrees.
    Dht11,
    /// The white one, also called AM2302: tenths.
    Dht22,
}

/// Its times, in seconds.
struct Times {
    /// The start's low, at least.
    start: f64,
    /// From the start's end to the answer.
    release: f64,
    answer: (f64, f64),
    /// The low before each bit, and the high of a 0 and of a 1.
    low: f64,
    high: [f64; 2],
    measuring_amps: f64,
    resting_amps: f64,
}

const DHT11: Times = Times {
    start: 10e-3,
    release: 13e-6,
    answer: (83e-6, 87e-6),
    low: 54e-6,
    high: [24e-6, 71e-6],
    measuring_amps: 1e-3,
    resting_amps: 60e-6,
};
const DHT22: Times = Times {
    start: 1e-3,
    release: 30e-6,
    answer: (80e-6, 80e-6),
    low: 50e-6,
    high: [27e-6, 70e-6],
    measuring_amps: 1.25e-3,
    resting_amps: 45e-6,
};
/// A start may be this much shorter: a master's clock is not exact.
const SLACK: f64 = 0.95;
/// It says nothing for so long after its supply is up (both sheets).
const WAKES: f64 = 1.0;
const SIEMENS: f64 = 0.01;

const LINE: usize = 0;
const SUPPLY: usize = 1;

#[derive(Debug, Clone)]
struct Dht {
    kind: DhtKind,
    /// The bytes of the last measurement.
    measured: [u8; 5],
    /// When the next measurement is taken: at power-on, and after an answer.
    measures: Option<f64>,
    /// When it is ready for a start.
    ready: f64,
    fell: Option<f64>,
    powered: bool,
}

/// The five bytes for this humidity and temperature.
fn encode(kind: DhtKind, humidity: f64, celsius: f64) -> [u8; 5] {
    let mut bytes = [0; 5];
    match kind {
        DhtKind::Dht11 => {
            bytes[0] = humidity.round().clamp(5.0, 95.0) as u8;
            bytes[2] = celsius.round().clamp(0.0, 50.0) as u8;
        }
        DhtKind::Dht22 => {
            let tenths = (10.0 * humidity).round().clamp(0.0, 1000.0) as u16;
            bytes[..2].copy_from_slice(&tenths.to_be_bytes());
            // The highest bit is the sign, and the rest the size (p. 3).
            let tenths = (10.0 * celsius).round().clamp(-400.0, 800.0) as i16;
            let sign = u16::from(tenths < 0) << 15;
            bytes[2..4].copy_from_slice(&(sign | tenths.unsigned_abs()).to_be_bytes());
        }
    }
    bytes[4] = bytes[..4].iter().fold(0, |sum: u8, b| sum.wrapping_add(*b));
    bytes
}

impl Dht {
    fn times(&self) -> &'static Times {
        match self.kind {
            DhtKind::Dht11 => &DHT11,
            DhtKind::Dht22 => &DHT22,
        }
    }

    /// Answers a start that ended at `time`. Returns when the answer ends.
    fn answer(&self, time: f64, io: &mut Io) -> f64 {
        let times = self.times();
        let mut now = time + times.release;
        let mut pulse = |low: f64, high: f64| {
            io.drive(LINE, Drive::Low(SIEMENS), now);
            io.drive(LINE, Drive::Off, now + low);
            now += low + high;
        };
        pulse(times.answer.0, times.answer.1);
        for bit in (0..40).map(|k| self.measured[k / 8] >> (7 - k % 8) & 1) {
            pulse(times.low, times.high[usize::from(bit)]);
        }
        pulse(times.low, 0.0);
        now
    }
}

impl Chip for Dht {
    fn copy(&self) -> Box<dyn Chip> {
        Box::new(self.clone())
    }

    fn power(&mut self, on: bool, _: &[bool], _: &[f64], time: f64, _: &mut Io) {
        self.powered = on;
        self.fell = None;
        self.ready = time + WAKES;
        self.measures = on.then_some(self.ready);
    }

    fn changed(&mut self, _: usize, inputs: &[bool], time: f64, io: &mut Io) {
        if !inputs[0] {
            self.fell = Some(time);
            return;
        }
        let Some(fell) = self.fell.take() else {
            return;
        };
        if fell >= self.ready && time - fell >= SLACK * self.times().start {
            self.ready = self.answer(time, io);
            self.measures = Some(self.ready);
        }
    }

    fn next_look(&self) -> Option<f64> {
        self.measures
    }

    fn advance(&mut self, time: f64, volts: &[f64], io: &mut Io) {
        if self.measures.is_some_and(|at| at <= time) {
            self.measures = None;
            self.measured = encode(self.kind, 100.0 * volts[1], 100.0 * volts[2]);
        }
        if self.powered {
            let times = self.times();
            let amps = if self.measures.is_some() {
                times.measuring_amps
            } else {
                times.resting_amps
            };
            io.draw(SUPPLY, amps, volts[0], time);
        }
    }
}

/// Where a DHT11 or a DHT22 is in a circuit.
#[derive(Debug, Clone)]
pub struct DhtNodes {
    /// Its supply.
    pub vdd: NodeId,
    /// The ground.
    pub gnd: NodeId,
    /// Its line.
    pub data: NodeId,
    /// The relative humidity: 10 mV to its ground for each percent.
    pub humidity: NodeId,
    /// The temperature: 10 mV to its ground for each °C.
    pub temperature: NodeId,
}

/// A DHT11 or a DHT22 named `name`.
pub fn dht(name: impl Into<String>, nodes: &DhtNodes, kind: DhtKind) -> ModuleSystem {
    let gnd = nodes.gnd;
    let wiring = Wiring {
        vdd: nodes.vdd,
        gnd,
        // (3.3 V, less what a real supply may lack.)
        works: (3.1, 3.0),
        inputs: vec![Watch {
            p: nodes.data,
            n: gnd,
            supply: Some(nodes.vdd),
            rising: 0.5,
            falling: 0.3,
        }],
        outputs: vec![(nodes.data, 10e-12), (nodes.vdd, 0.0)],
        volts: vec![
            (nodes.vdd, gnd),
            (nodes.humidity, gnd),
            (nodes.temperature, gnd),
        ],
        resolution: 0.5e-6,
        too_low: Some("it does not answer"),
    };
    let chip = Dht {
        kind,
        measured: encode(kind, 0.0, 0.0),
        measures: None,
        ready: 0.0,
        fell: None,
        powered: false,
    };
    ModuleSystem::new(name.into(), wiring, Box::new(chip))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// DHT22, p. 3: 65.2 % and 35.1 °C; and 10.1 °C below 0 is 80 65.
    #[test]
    fn it_sends_the_bytes_of_the_sheets() {
        let dht22 = |h, t| encode(DhtKind::Dht22, h, t);
        assert_eq!(dht22(65.2, 35.1), [0x02, 0x8C, 0x01, 0x5F, 0xEE]);
        assert_eq!(dht22(65.2, -10.1)[2..4], [0x80, 0x65]);
        // Its range: 0 to 100 %, -40 to 80 °C.
        assert_eq!(dht22(120.0, 100.0)[..4], [0x03, 0xE8, 0x03, 0x20]);
        assert_eq!(dht22(-1.0, -50.0)[..4], [0, 0, 0x81, 0x90]);
        // DHT11 V1.3, p. 7: 53 % and 24 °C.
        let dht11 = |h, t| encode(DhtKind::Dht11, h, t);
        assert_eq!(dht11(53.0, 24.0), [0x35, 0, 0x18, 0, 0x4D]);
        assert_eq!(dht11(100.0, -5.0)[..4], [95, 0, 0, 0]);
    }
}
