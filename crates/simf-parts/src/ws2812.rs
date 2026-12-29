//! The WS2812B, a light of three colours with its driver, in a chain: each takes the first 24
//! bits it hears and passes the rest on.
//!
//! Source: Worldsemi, "WS2812B Intelligent control LED integrated light source" (5 pages, with
//! no number or date). Its times, on page 3 of the PDF:
//!
//! - a 0 is high for 0.4 µs and a 1 for 0.8 µs, each ± 150 ns; so what is high for less than
//!   0.6 µs, half way, is read as a 0 here;
//! - a low of 50 µs or more is the reset, after which the lights show what they took;
//! - the bits come as G7 to G0, R7 to R0, B7 to B0;
//! - what goes on is made anew ("reshaping"), 300 ns later at most.

use simf_core::{NodeId, Screen, Watch};

use crate::module::{Chip, Drive, Io, ModuleSystem, Wiring};

/// The time that parts a 0 from a 1.
const HALF_WAY: f64 = 0.6e-6;
/// The low that ends the data.
pub(crate) const RESET: f64 = 50e-6;
/// The delay from DIN to DOUT (the sheet gives only this, its most).
const DELAY: f64 = 300e-9;
/// How long DOUT is high for a 0 and for a 1.
const HIGH: [f64; 2] = [0.4e-6, 0.8e-6];

/// Several WS2812B, each with its DIN on the DOUT of the one before.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Chain {
    /// What each shows: red, green, blue.
    shown: Vec<[u8; 3]>,
    /// The bits taken since the last reset, at most 24 for each.
    bits: usize,
    /// What was taken, in the order it came: green, red, blue.
    taken: Vec<u8>,
    /// When DIN last rose, while it is high.
    rose: Option<f64>,
    /// When DIN last fell, until a reset has been seen.
    fell: Option<f64>,
}

/// An edge of DOUT to come.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Edge {
    pub(crate) time: f64,
    pub(crate) high: bool,
}

impl Chain {
    /// `count` of them as after power-on: dark (the sheet does not say, only that power
    /// resets them).
    pub(crate) fn new(count: usize) -> Self {
        Self {
            shown: vec![[0; 3]; count],
            bits: 0,
            taken: vec![0; 3 * count],
            rose: None,
            fell: None,
        }
    }

    /// What each shows: red, green, blue.
    pub(crate) fn shown(&self) -> &[[u8; 3]] {
        &self.shown
    }

    /// What each will show after the reset that comes next.
    pub(crate) fn next(&self) -> Vec<[u8; 3]> {
        let mut next = self.shown.clone();
        // (One that got only a part of its 24 bits keeps its colour: an assumption.)
        for (light, grb) in next
            .iter_mut()
            .zip(self.taken.chunks(3))
            .take(self.bits / 24)
        {
            *light = [grb[1], grb[0], grb[2]];
        }
        next
    }

    /// When its reset is complete, if DIN stays low; `None` with DIN high, or with nothing
    /// taken since the last one.
    pub(crate) fn reset_at(&self) -> Option<f64> {
        (self.bits > 0).then_some(())?;
        self.fell.map(|t| t + RESET)
    }

    /// DIN has been low for the whole of a reset.
    pub(crate) fn reset(&mut self) {
        self.shown = self.next();
        self.bits = 0;
        self.fell = None;
    }

    /// DIN rises, at `time`. Gives the edge of DOUT that it makes, once every light has its
    /// bits.
    pub(crate) fn rises(&mut self, time: f64) -> Option<Edge> {
        self.rose = Some(time);
        self.fell = None;
        self.is_full().then_some(Edge {
            time: time + DELAY,
            high: true,
        })
    }

    /// DIN falls, at `time`: a bit is whole.
    pub(crate) fn falls(&mut self, time: f64) -> Option<Edge> {
        // (A fall without a rise: DIN was high from the start, which is no bit.)
        let rose = self.rose.take()?;
        self.fell = Some(time);
        let one = time - rose >= HALF_WAY;
        if self.is_full() {
            return Some(Edge {
                time: (rose + DELAY + HIGH[usize::from(one)]).max(time),
                high: false,
            });
        }
        let byte = &mut self.taken[self.bits / 8];
        *byte = *byte << 1 | u8::from(one);
        self.bits += 1;
        None
    }

    fn is_full(&self) -> bool {
        self.bits == 8 * self.taken.len()
    }
}

/// Where a chain of WS2812B is in a circuit.
#[derive(Debug, Clone)]
pub struct Ws2812Nodes {
    /// The supply of all.
    pub vdd: NodeId,
    /// The ground.
    pub gnd: NodeId,
    /// The first one's data input.
    pub din: NodeId,
    /// The last one's data output.
    pub dout: NodeId,
}

/// The supply it works from, and below which it stops here. (The sheet gives 3.5 to 5.3 V only
/// as absolute maximum ratings, p. 2, and its other values for 4.5 to 5.5 V: that it works from
/// 3.5 V is a reading of it.)
const WORKS: (f64, f64) = (3.5, 3.3);
/// DIN is high from this part of the supply, and low to the other (p. 3).
const VIH: f64 = 0.7;
const VIL: f64 = 0.3;
/// What is above this part of the supply is meant as a high (half way between the two is 0.5).
const MEANT: f64 = 0.45;
/// So many pulses that are meant as high and are not read, one light's bits, make a warning.
const UNREAD: u32 = 24;
/// DOUT's strength (an assumption: the sheet gives none).
const DOUT_SIEMENS: f64 = 0.01;
/// The current of one colour at its strongest, and of a dark light (assumptions: this sheet
/// gives neither, and 20 mA is what is usually reckoned with).
const COLOUR_AMPS: f64 = 20e-3;
const DARK_AMPS: f64 = 1e-3;
/// How long the colours must stay for the run's events to tell them.
const SETTLED: f64 = 0.1;

const DOUT: usize = 0;
const SUPPLY: usize = 1;

#[derive(Debug, Clone)]
struct Module {
    chain: Chain,
    powered: bool,
    told: Option<Vec<[u8; 3]>>,
    /// When the colours changed, until the run's events tell them.
    changed: Option<f64>,
    /// The pulses on DIN that were meant as high since the last one read, and whether that was
    /// told.
    unread: u32,
    warned: bool,
    supply: f64,
}

/// `count` WS2812B named `name`, one after the other.
pub fn ws2812(name: impl Into<String>, nodes: &Ws2812Nodes, count: usize) -> ModuleSystem {
    let input = |rising| Watch {
        p: nodes.din,
        n: nodes.gnd,
        supply: Some(nodes.vdd),
        rising,
        falling: VIL,
    };
    let wiring = Wiring {
        vdd: nodes.vdd,
        gnd: nodes.gnd,
        works: WORKS,
        inputs: vec![input(VIH), input(MEANT)],
        outputs: vec![(nodes.dout, 15e-12), (nodes.vdd, 0.0)],
        volts: vec![(nodes.vdd, nodes.gnd)],
        // (So that the longest 0, of 0.55 µs, is one.)
        resolution: 40e-9,
        too_low: Some("the lights stay dark"),
    };
    let chip = Module {
        chain: Chain::new(count),
        powered: false,
        told: None,
        changed: None,
        unread: 0,
        warned: false,
        supply: 0.0,
    };
    ModuleSystem::new(name.into(), wiring, Box::new(chip))
}

impl Module {
    /// Tells the colours, if they changed.
    fn tell(&mut self, time: f64, io: &mut Io) {
        let shown = self.chain.shown();
        if self.told.as_deref() == Some(shown) {
            return;
        }
        io.screens.push((time, Screen::Lights(shown.to_vec())));
        // (That they are dark at first is no news.)
        self.changed = self.told.is_some().then_some(time);
        self.told = Some(shown.to_vec());
    }
}

/// The current of lights with these colours.
fn amps(lights: &[[u8; 3]]) -> f64 {
    let sum: u32 = lights.iter().flatten().map(|&c| u32::from(c)).sum();
    DARK_AMPS * lights.len() as f64 + COLOUR_AMPS * f64::from(sum) / 255.0
}

/// The colours in words: `3 x #FF0000, #000000`.
fn words(lights: &[[u8; 3]]) -> String {
    let same = lights.chunk_by(|a, b| a == b);
    let words = same.map(|run| {
        let [r, g, b] = run[0];
        match run.len() {
            1 => format!("#{r:02X}{g:02X}{b:02X}"),
            n => format!("{n} x #{r:02X}{g:02X}{b:02X}"),
        }
    });
    words.collect::<Vec<_>>().join(", ")
}

impl Chip for Module {
    fn copy(&self) -> Box<dyn Chip> {
        Box::new(self.clone())
    }

    fn power(&mut self, on: bool, _: &[bool], volts: &[f64], time: f64, io: &mut Io) {
        self.powered = on;
        self.chain = Chain::new(self.chain.shown().len());
        self.told = None;
        if on {
            io.drive(DOUT, Drive::Low(DOUT_SIEMENS), time);
            io.draw(SUPPLY, amps(self.chain.shown()), volts[0], time);
        }
    }

    fn changed(&mut self, input: usize, inputs: &[bool], time: f64, io: &mut Io) {
        if input == 1 {
            // Meant as high; it is read as high right after this, or not at all.
            self.unread += u32::from(inputs[1]);
            if self.unread > UNREAD && !self.warned {
                self.warned = true;
                let least = VIH * self.supply;
                io.warnings.push(format!(
                    "pulses come on DIN that are not read as high: that takes 0.7 of the supply, \
                     {least:.2} V. A 3.3 V chip needs a level converter before lights at 5 V"
                ));
            }
            return;
        }
        self.unread = 0;
        let edge = if inputs[0] {
            self.chain.rises(time)
        } else {
            self.chain.falls(time)
        };
        if let Some(edge) = edge {
            let drive = if edge.high { Drive::High } else { Drive::Low };
            io.drive(DOUT, drive(DOUT_SIEMENS), edge.time);
        }
    }

    fn next_look(&self) -> Option<f64> {
        self.chain.reset_at()
    }

    fn advance(&mut self, time: f64, volts: &[f64], io: &mut Io) {
        if self.chain.reset_at().is_some_and(|at| at <= time) {
            self.chain.reset();
        }
        self.supply = volts[0];
        self.tell(time, io);
        if self.powered {
            io.draw(SUPPLY, amps(self.chain.shown()), volts[0], time);
        }
        if let Some(at) = self.changed
            && time - at >= SETTLED
        {
            self.changed = None;
            let shown = words(self.chain.shown());
            io.events.push((at, format!("shows {shown}")));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Sends `bits` from `time` on with these high times for a 0 and a 1; the edges of DOUT,
    /// and when DIN last fell.
    fn send(chain: &mut Chain, bits: &[u8], from: f64, high: [f64; 2]) -> (Vec<Edge>, f64) {
        let (mut edges, mut time) = (Vec::new(), from);
        for &bit in bits {
            edges.extend(chain.rises(time));
            let fall = time + high[usize::from(bit)];
            edges.extend(chain.falls(fall));
            time += 1.25e-6;
        }
        (
            edges,
            time - 1.25e-6 + high[usize::from(bits[bits.len() - 1])],
        )
    }

    fn bits(bytes: &[u8]) -> Vec<u8> {
        let bit = |byte: &u8| (0..8).rev().map(|k| byte >> k & 1).collect::<Vec<_>>();
        bytes.iter().flat_map(bit).collect()
    }

    /// Green, red, blue, each from its highest bit; shown only after the reset.
    #[test]
    fn each_light_takes_its_24_bits() {
        let mut chain = Chain::new(2);
        let data = bits(&[0x81, 0x02, 0x03, 0x10, 0xF0, 0x0F]);
        let (edges, fell) = send(&mut chain, &data, 1.0, HIGH);
        assert!(edges.is_empty(), "nothing is left to pass on: {edges:?}");
        assert_eq!(chain.shown(), [[0; 3]; 2]);
        assert!((chain.reset_at().unwrap() - (fell + 50e-6)).abs() < 1e-12);
        chain.reset();
        assert_eq!(chain.shown(), [[0x02, 0x81, 0x03], [0xF0, 0x10, 0x0F]]);
        assert_eq!(chain.reset_at(), None);
    }

    /// The ends of the sheet's times: 0.25 to 0.55 µs is a 0, 0.65 to 0.95 µs a 1.
    #[test]
    fn a_bit_is_read_within_the_times_of_the_sheet() {
        for high in [[0.25e-6, 0.65e-6], [0.55e-6, 0.95e-6]] {
            let mut chain = Chain::new(1);
            send(&mut chain, &bits(&[0xA5, 0x5A, 0xC3]), 0.0, high);
            chain.reset();
            assert_eq!(chain.shown(), [[0x5A, 0xA5, 0xC3]]);
        }
    }

    /// What comes after its own bits goes on, made anew: another chain reads it.
    #[test]
    fn what_is_left_goes_on_made_anew() {
        let mut first = Chain::new(1);
        let data = bits(&[1, 2, 3, 0xAA, 0x55, 0x0F]);
        let (edges, _) = send(&mut first, &data, 0.0, [0.3e-6, 0.9e-6]);
        assert_eq!(edges.len(), 48);
        let mut second = Chain::new(1);
        let mut last = 0.0;
        for pair in edges.chunks(2) {
            let ([rise, fall], true) = ([pair[0], pair[1]], pair[0].high && !pair[1].high) else {
                panic!("{pair:?}");
            };
            assert!(rise.time > last);
            let high = fall.time - rise.time;
            assert!(HIGH.iter().any(|h| (high - h).abs() < 1e-12), "{high}");
            second.rises(rise.time);
            second.falls(fall.time);
            last = fall.time;
        }
        second.reset();
        assert_eq!(second.shown(), [[0x55, 0xAA, 0x0F]]);
    }

    /// Fewer data than lights: the others keep their colours.
    #[test]
    fn a_light_without_data_keeps_its_colour() {
        let mut chain = Chain::new(2);
        send(&mut chain, &bits(&[9; 6]), 0.0, HIGH);
        chain.reset();
        send(&mut chain, &bits(&[7, 7, 7, 1]), 1.0, HIGH);
        chain.reset();
        assert_eq!(chain.shown(), [[7; 3], [9; 3]]);
    }

    #[test]
    fn a_line_that_was_high_from_the_start_is_no_bit() {
        let mut chain = Chain::new(1);
        chain.falls(1.0);
        assert_eq!((chain.reset_at(), chain.bits), (None, 0));
    }
}
