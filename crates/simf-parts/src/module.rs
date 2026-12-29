//! A chip of a module in a circuit: what is the same for all of them. Its pins read watches and
//! drive a supplied driver; what the chip does is behind [`Chip`].

use std::fmt;

use simf_core::elements::DigitalDriver;
use simf_core::{
    AcSolution, Complex64, DriverOutput, NodeId, Screen, Segment, Settling, SimError, Solution,
    Subsystem, Watch,
};

/// The conductance of a pin that drives nothing, 1 TΩ.
const FLOATING: f64 = 1e-12;
/// The watch of the supply, the first one of every chip.
const POWER: usize = 0;

/// What an output does.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Drive {
    Off,
    /// To the ground, through so many siemens.
    Low(f64),
    /// To the supply.
    High(f64),
    /// To this part of the supply.
    Part(f64, f64),
}

impl Drive {
    fn segment(self, start: f64) -> Segment {
        let (level, conductance) = match self {
            Self::Off => (0.0, FLOATING),
            Self::Low(siemens) => (0.0, siemens),
            Self::High(siemens) => (1.0, siemens),
            Self::Part(level, siemens) => (level, siemens),
        };
        Segment {
            start,
            ..Segment::constant(level, conductance)
        }
    }
}

/// What a chip does to its surroundings.
#[derive(Debug, Default)]
pub(crate) struct Io {
    /// What each output does, once every change is made.
    drives: Vec<Drive>,
    /// The changes to come, in time order: when, which output, what.
    pending: Vec<(f64, usize, Drive)>,
    /// By output that is the supply's current: the last one, and the voltage it was set for.
    draws: Vec<(f64, f64)>,
    pub(crate) screens: Vec<(f64, Screen)>,
    pub(crate) events: Vec<(f64, String)>,
    pub(crate) warnings: Vec<String>,
}

/// How far the supply may move, as a part of itself, before a chip's current is set again: it is
/// a conductance, so in between it follows the supply that much.
const SAME_SUPPLY: f64 = 0.02;

impl Io {
    pub(crate) fn new(outputs: usize) -> Self {
        Self {
            drives: vec![Drive::Off; outputs],
            draws: vec![(0.0, 0.0); outputs],
            ..Self::default()
        }
    }

    /// Output `output`, which is on the supply, takes `amps` from it now that it is at `volts`.
    pub(crate) fn draw(&mut self, output: usize, amps: f64, volts: f64, time: f64) {
        let (before, set) = self.draws[output];
        // (At an operating point too: with a resistance in the supply, no two solutions have
        // the same voltage to the last bit.)
        let same = before == amps && (volts - set).abs() <= SAME_SUPPLY * set;
        let set = if same { set } else { volts };
        self.draws[output] = (amps, set);
        let drive = if amps > 0.0 && set > 0.0 {
            Drive::Low(amps / set)
        } else {
            Drive::Off
        };
        self.drive(output, drive, time);
    }

    /// Output `output` does `drive` from `time` on. Changes set before for a later time are
    /// forgotten.
    pub(crate) fn drive(&mut self, output: usize, drive: Drive, time: f64) {
        self.pending.retain(|&(t, k, _)| k != output || t < time);
        let before = self.pending.iter().rev().find(|p| p.1 == output);
        if before.map_or(self.drives[output], |p| p.2) != drive {
            let at = self.pending.partition_point(|p| p.0 <= time);
            self.pending.insert(at, (time, output, drive));
        }
    }
}

/// What makes a chip of a module: its reactions to its pins and to time. Its inputs are the
/// module's watches after the supply's, from 0.
pub(crate) trait Chip: fmt::Debug + Send + Sync {
    /// Another one in the same state.
    fn copy(&self) -> Box<dyn Chip>;

    /// Its supply comes up or goes, with its inputs at `inputs` and the voltages it asks for at
    /// `volts`. The outputs are off by then.
    fn power(&mut self, on: bool, inputs: &[bool], volts: &[f64], time: f64, io: &mut Io);

    /// Input `input` changes, while it has its supply.
    fn changed(&mut self, input: usize, inputs: &[bool], time: f64, io: &mut Io);

    /// When it does something by itself that changes an output.
    fn next_event(&self) -> Option<f64> {
        None
    }

    /// When it does something by itself that changes no output.
    fn next_look(&self) -> Option<f64> {
        None
    }

    /// The time is now `time`, and the voltages it asked for were `volts`.
    fn advance(&mut self, time: f64, volts: &[f64], io: &mut Io);
}

/// The nodes of a module's chip, and its electrical side.
#[derive(Debug)]
pub(crate) struct Wiring {
    pub(crate) vdd: NodeId,
    pub(crate) gnd: NodeId,
    /// The supply from which it works, and below which it stops.
    pub(crate) works: (f64, f64),
    /// Its other inputs. When two change at once, the first is told first.
    pub(crate) inputs: Vec<Watch>,
    /// Its outputs, each with its capacitance.
    pub(crate) outputs: Vec<(NodeId, f64)>,
    /// The voltages it is given at the moments it asks for.
    pub(crate) volts: Vec<(NodeId, NodeId)>,
    /// How precisely its edges must be told.
    pub(crate) resolution: f64,
    /// What comes of a supply that is too low, to warn of one. The first of `volts` is then
    /// the supply.
    pub(crate) too_low: Option<&'static str>,
}

/// How often the supply is looked at for one that is too low, how often in a row it must be found
/// so, and when to give up.
const LOOK: f64 = 1.37e-3;
const FOUND: u32 = 5;
const LOOKS: u32 = 3000;

/// Looks for a supply that is on, is steady, and is too low.
#[derive(Debug, Clone, Default)]
struct LowSupply {
    /// The looks left, and the next one.
    looks: u32,
    look: f64,
    /// What it was at the last one, and how often in a row it was too low and did not move.
    supply: f64,
    weak: u32,
}

impl LowSupply {
    fn new(looks: u32) -> Self {
        Self {
            looks,
            look: LOOK,
            ..Self::default()
        }
    }

    fn next(&self) -> Option<f64> {
        (self.looks > 0).then_some(self.look)
    }

    /// The supply is `supply` at `time`. Returns whether it is time to warn.
    fn found(&mut self, time: f64, supply: f64, powered: bool) -> bool {
        if self.looks == 0 || time < self.look {
            return false;
        }
        self.look = time + LOOK;
        self.looks -= 1;
        let steady = (supply - self.supply).abs() < 0.01 * supply;
        self.supply = supply;
        if powered || supply < 2.0 || !steady {
            self.weak = 0;
            return false;
        }
        self.weak += 1;
        if self.weak == FOUND {
            self.looks = 0;
        }
        self.weak == FOUND
    }
}

/// A chip of a module in a circuit, as a [`Subsystem`].
#[derive(Debug)]
pub struct ModuleSystem {
    name: String,
    wiring: Wiring,
    watches: Vec<Watch>,
    driver: Vec<DriverOutput>,
    pristine: Box<dyn Chip>,
    chip: Box<dyn Chip>,
    levels: Vec<bool>,
    volts: Vec<f64>,
    io: Io,
    low: LowSupply,
    changes: Vec<(usize, Segment)>,
}

impl ModuleSystem {
    pub(crate) fn new(name: String, wiring: Wiring, chip: Box<dyn Chip>) -> Self {
        let mut watches = vec![Watch {
            p: wiring.vdd,
            n: wiring.gnd,
            supply: None,
            rising: wiring.works.0,
            falling: wiring.works.1,
        }];
        watches.extend(&wiring.inputs);
        let outputs = wiring.outputs.len();
        let driver = (0..outputs).map(|output| DriverOutput {
            device: name.clone(),
            output,
        });
        Self {
            driver: driver.collect(),
            levels: vec![false; watches.len()],
            volts: vec![0.0; wiring.volts.len()],
            watches,
            pristine: chip.copy(),
            chip,
            io: Io::new(outputs),
            low: LowSupply::default(),
            changes: Vec::new(),
            wiring,
            name,
        }
    }

    /// The driver of its pins, to add to the circuit with it.
    pub fn device(&self) -> Result<DigitalDriver, SimError> {
        let mut device =
            DigitalDriver::new(self.name.clone(), self.wiring.gnd).supplied_by(self.wiring.vdd);
        for &(node, farads) in &self.wiring.outputs {
            device.add_output(node, farads)?;
        }
        Ok(device)
    }

    /// Its supply comes up or goes: its outputs change with it, with no delay.
    fn power(&mut self, on: bool, time: f64) {
        for output in 0..self.io.drives.len() {
            self.io.drive(output, Drive::Off, time);
        }
        let inputs = &self.levels[1..];
        self.chip.power(on, inputs, &self.volts, time, &mut self.io);
    }

    /// Makes the changes due by `time`.
    fn make(&mut self, time: f64) {
        let due = self.io.pending.partition_point(|p| p.0 <= time);
        for (at, output, drive) in self.io.pending.drain(..due) {
            self.io.drives[output] = drive;
            self.changes.push((output, drive.segment(at)));
        }
    }

    /// Puts it at what its inputs read, with no edge, as its supply has just come up (if it
    /// is up).
    fn restart(&mut self, inputs: &[bool]) {
        self.levels.copy_from_slice(inputs);
        self.chip = self.pristine.copy();
        self.io = Io {
            draws: std::mem::take(&mut self.io.draws),
            ..Io::new(self.io.drives.len())
        };
        self.low = LowSupply::new(self.wiring.too_low.map_or(0, |_| LOOKS));
        if self.levels[POWER] {
            self.power(true, 0.0);
        }
        self.make(0.0);
        self.changes.clear();
        for (output, drive) in self.io.drives.iter().enumerate() {
            self.changes.push((output, drive.segment(0.0)));
        }
    }
}

impl Subsystem for ModuleSystem {
    fn name(&self) -> &str {
        &self.name
    }

    fn watches(&self) -> &[Watch] {
        &self.watches
    }

    fn drivers(&self) -> &[DriverOutput] {
        &self.driver
    }

    fn signals(&self) -> &[String] {
        &[]
    }

    fn reset(&mut self) {
        self.volts.fill(0.0);
        self.io.draws.fill((0.0, 0.0));
        self.restart(&vec![false; self.watches.len()]);
        self.changes.clear();
    }

    fn settle(&mut self, inputs: &[bool], _: Settling) -> Result<Vec<String>, SimError> {
        let before = self.io.drives.clone();
        self.restart(inputs);
        Ok(if before == self.io.drives {
            Vec::new()
        } else {
            vec![self.name.clone()]
        })
    }

    fn start(&mut self, inputs: &[bool]) -> Result<(), SimError> {
        self.restart(inputs);
        Ok(())
    }

    fn input_changed(&mut self, watch: usize, value: bool, time: f64) {
        self.levels[watch] = value;
        if watch == POWER {
            self.power(value, time);
        } else if self.levels[POWER] {
            let inputs = &self.levels[1..];
            self.chip.changed(watch - 1, inputs, time, &mut self.io);
        }
    }

    fn time_resolution(&self) -> Option<f64> {
        Some(self.wiring.resolution)
    }

    fn next_event(&mut self) -> Option<f64> {
        let pending = self.io.pending.first().map(|p| p.0);
        let own = self.chip.next_event();
        pending.into_iter().chain(own).reduce(f64::min)
    }

    fn next_corner(&mut self, _: f64) -> Option<f64> {
        None
    }

    fn next_look(&mut self) -> Option<f64> {
        let low = self.low.next();
        self.chip
            .next_look()
            .into_iter()
            .chain(low)
            .reduce(f64::min)
    }

    fn advance(&mut self, time: f64) -> Result<bool, SimError> {
        self.chip.advance(time, &self.volts, &mut self.io);
        self.make(time);
        if let Some(result) = self.wiring.too_low
            && self.low.found(time, self.volts[0], self.levels[POWER])
        {
            let (supply, works) = (self.volts[0], self.wiring.works.0);
            self.io.warnings.push(format!(
                "its supply is {supply:.2} V, and it works from {works} V: {result}"
            ));
        }
        Ok(false)
    }

    fn take_changes(&mut self, out: &mut Vec<(usize, Segment)>) {
        out.append(&mut self.changes);
    }

    fn take_warnings(&mut self, out: &mut Vec<String>) {
        let named = |text| format!("{}: {text}", self.name);
        out.extend(self.io.warnings.drain(..).map(named));
    }

    fn take_events(&mut self, out: &mut Vec<(f64, String)>) {
        let named = |(time, text)| (time, format!("{} {text}", self.name));
        out.extend(self.io.events.drain(..).map(named));
    }

    fn take_screens(&mut self, out: &mut Vec<(f64, Screen)>) {
        out.append(&mut self.io.screens);
    }

    fn record(&self, _: f64, _: Solution<'_>, _: &mut Vec<f64>) {}

    fn record_ac(&self, _: AcSolution<'_>, _: &mut Vec<Complex64>) {}

    fn supplies(&self) -> &[(NodeId, NodeId)] {
        &self.wiring.volts
    }

    fn is_momentary(&self, _: usize) -> bool {
        true
    }

    fn sample(&mut self, values: &[f64]) -> Vec<String> {
        self.volts.copy_from_slice(values);
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A change set later does not take back one that is due before it (a short pulse that is
    /// passed on), but it does one due after it.
    #[test]
    fn a_change_forgets_only_the_later_ones() {
        let mut io = Io::new(2);
        io.drives[0] = Drive::Low(1.0);
        io.drive(0, Drive::High(1.0), 1.0);
        io.drive(1, Drive::Low(1.0), 3.0);
        io.drive(0, Drive::Low(1.0), 2.0);
        let both = [(1.0, 0, Drive::High(1.0)), (2.0, 0, Drive::Low(1.0))];
        assert_eq!(io.pending[..2], both);
        assert_eq!(io.pending[2], (3.0, 1, Drive::Low(1.0)));
        // What it does already needs no change.
        io.drive(0, Drive::Low(1.0), 0.5);
        assert_eq!(io.pending, [(3.0, 1, Drive::Low(1.0))]);
    }
}
