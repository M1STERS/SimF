//! A chip that a program reads and writes over I2C, in a circuit: the bus, SDA's driver and the
//! supply's current. What its bytes mean is behind [`Device`].

use std::fmt;

use simf_core::{NodeId, Watch};

use crate::i2c::Target;
use crate::module::{Chip, Drive, Io, ModuleSystem, Wiring};

/// Where a chip on an I2C bus is in a circuit.
#[derive(Debug, Clone)]
pub struct I2cNodes {
    /// Its supply.
    pub vdd: NodeId,
    /// The ground.
    pub gnd: NodeId,
    /// The bus's clock.
    pub scl: NodeId,
    /// The bus's data.
    pub sda: NodeId,
}

/// The outputs that every one has; its own come after them.
const SDA_OUTPUT: usize = 0;
const SUPPLY_OUTPUT: usize = 1;
/// The first output of its own.
pub(crate) const OWN_OUTPUT: usize = 2;
// The clock comes before the data, so that when both fall at once it is no start.
const SCL: usize = 0;
const SDA: usize = 1;
/// Its other inputs come after the bus's.
const OWN_INPUT: usize = 2;

/// What makes a chip on the bus: its registers, and what it does by itself.
pub(crate) trait Device: fmt::Debug + Clone + Send + Sync + 'static {
    /// Its supply comes up or goes, with its own inputs at `pins` and the voltages it asks for
    /// at `volts`.
    fn power(&mut self, on: bool, pins: &[bool], volts: &[f64], time: f64);

    /// Its address, of seven bits, with its own inputs at `pins`.
    fn address(&self, pins: &[bool]) -> u8;

    /// A transfer starts on the bus, maybe with another chip.
    fn start(&mut self, time: f64);

    /// A byte is written to it: the first of a transfer comes first after [`start`](Self::start).
    fn write(&mut self, byte: u8, time: f64);

    /// The next byte that is read from it.
    fn read(&mut self, time: f64) -> u8;

    /// What it takes from its supply now.
    fn amps(&self) -> f64;

    /// When it does something by itself that changes an output.
    fn next_event(&self) -> Option<f64> {
        None
    }

    /// When it reads the voltages it asks for.
    fn next_look(&self) -> Option<f64>;

    /// The same without its supply: only what has a battery of its own does.
    fn next_rest(&self) -> Option<f64> {
        None
    }

    /// What it does then.
    fn rest(&mut self, _time: f64, _volts: &[f64]) {}

    /// The time is now `time`, and the voltages it asked for were `volts`: the supply first.
    /// Not without its supply. It drives its own outputs, from [`OWN_OUTPUT`] on.
    fn advance(&mut self, time: f64, volts: &[f64], io: &mut Io);
}

/// The electrical side of such a chip.
#[derive(Debug, Clone)]
pub(crate) struct Levels {
    /// The supply from which it works, and below which it stops.
    pub(crate) works: (f64, f64),
    /// What its inputs read as high from, and as low to: in volts, or as a part of the supply.
    pub(crate) high: f64,
    pub(crate) low: f64,
    pub(crate) of_supply: bool,
    /// SDA's strength.
    pub(crate) siemens: f64,
}

/// From SCL's fall to SDA (an assumption for all: the sheets give a hold of 0 at least, and
/// 0.9 µs at most at 400 kHz).
const SDA_DELAY: f64 = 0.3e-6;

/// Builds the chip `device` named `name`. `inputs` are its own inputs, `outputs` its own
/// outputs, and `volts` the voltages it asks for, after its supply's.
pub(crate) fn system(
    name: String,
    nodes: &I2cNodes,
    levels: &Levels,
    (inputs, outputs, volts): (&[NodeId], &[NodeId], &[(NodeId, NodeId)]),
    device: impl Device,
) -> ModuleSystem {
    let input = |&p: &NodeId| Watch {
        p,
        n: nodes.gnd,
        supply: levels.of_supply.then_some(nodes.vdd),
        rising: levels.high,
        falling: levels.low,
    };
    // (10 pF at each pin, the most the I2C bus allows: an assumption where a sheet gives none.)
    let output = |&p: &NodeId| (p, 10e-12);
    let mut outs = vec![(nodes.sda, 10e-12), (nodes.vdd, 0.0)];
    outs.extend(outputs.iter().map(output));
    let mut asked = vec![(nodes.vdd, nodes.gnd)];
    asked.extend(volts);
    let bus = [nodes.scl, nodes.sda];
    let wiring = Wiring {
        vdd: nodes.vdd,
        gnd: nodes.gnd,
        works: levels.works,
        inputs: bus.iter().chain(inputs).map(input).collect(),
        outputs: outs,
        volts: asked,
        resolution: 50e-9,
        too_low: Some("it does not answer"),
    };
    let chip = OnBus {
        bus: Target::new(true, true),
        siemens: levels.siemens,
        powered: false,
        device,
    };
    ModuleSystem::new(name, wiring, Box::new(chip))
}

/// A [`Device`] on its bus.
#[derive(Debug, Clone)]
struct OnBus<D> {
    bus: Target,
    siemens: f64,
    powered: bool,
    device: D,
}

impl<D: Device> Chip for OnBus<D> {
    fn copy(&self) -> Box<dyn Chip> {
        Box::new(self.clone())
    }

    fn power(&mut self, on: bool, inputs: &[bool], volts: &[f64], time: f64, _: &mut Io) {
        self.powered = on;
        self.bus = Target::new(inputs[SDA], inputs[SCL]);
        self.device.power(on, &inputs[OWN_INPUT..], volts, time);
    }

    fn changed(&mut self, input: usize, inputs: &[bool], time: f64, io: &mut Io) {
        let device = &mut self.device;
        match input {
            SCL => {
                let address = device.address(&inputs[OWN_INPUT..]);
                let next = || device.read(time);
                if let Some(byte) = self.bus.scl(inputs[SCL], |a| a == address, next) {
                    device.write(byte, time);
                }
            }
            SDA => {
                if self.bus.sda(inputs[SDA]) {
                    device.start(time);
                }
            }
            _ => return,
        }
        let drive = if self.bus.pulls_sda() {
            Drive::Low(self.siemens)
        } else {
            Drive::Off
        };
        io.drive(SDA_OUTPUT, drive, time + SDA_DELAY);
    }

    fn next_event(&self) -> Option<f64> {
        self.device.next_event().filter(|_| self.powered)
    }

    fn next_look(&self) -> Option<f64> {
        if self.powered {
            self.device.next_look()
        } else {
            self.device.next_rest()
        }
    }

    fn advance(&mut self, time: f64, volts: &[f64], io: &mut Io) {
        if self.powered {
            self.device.advance(time, volts, io);
            io.draw(SUPPLY_OUTPUT, self.device.amps(), volts[0], time);
        } else if self.device.next_rest().is_some_and(|at| at <= time) {
            self.device.rest(time, volts);
        }
    }
}
