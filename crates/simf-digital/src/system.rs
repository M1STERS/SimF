//! The digital part of a circuit, as `simf-core` simulates it: the engine, and the
//! bridges between its nets and the analog nodes.

use simf_core::{
    AcSolution, Complex64, DriverOutput, NodeId, Segment, Settling, SimError, Solution, Subsystem,
    Watch,
};

use std::fmt;

use crate::{DigitalError, Engine, Logic, NetId, PartId, Timing, Transition};

/// The conductance of an output that floats (Z) on an analog node: an open switch, 1 TΩ,
/// as SPICE3's `roff`, so that the node keeps a DC path.
pub const FLOATING: f64 = 1e-12;

/// How much a sampled conductance must change, relatively, to count as a change: at a DC
/// solution the circuit is then solved again.
const RESAMPLE_TOLERANCE: f64 = 1e-9;

/// The conductances behind a driver's level (siemens), for each value it can drive.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Conductances {
    /// When it drives low.
    pub low: f64,
    /// When it drives high.
    pub high: f64,
    /// When its value is unknown (X).
    pub unknown: f64,
}

impl Conductances {
    fn of(&self, value: Logic) -> f64 {
        match value {
            Logic::Zero => self.low,
            Logic::One => self.high,
            Logic::X => self.unknown,
            // A floating output drives almost nothing.
            Logic::Z => FLOATING,
        }
    }

    /// Whether `other` differs from these beyond rounding.
    fn differs(&self, other: &Conductances) -> bool {
        [
            (self.low, other.low),
            (self.high, other.high),
            (self.unknown, other.unknown),
        ]
        .iter()
        .any(|&(a, b)| (a - b).abs() > RESAMPLE_TOLERANCE * a.abs().max(b.abs()))
    }
}

/// What a part's supply sets: its delays and ramps, the conductances behind its outputs
/// on analog nodes, and its input thresholds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SupplyTiming {
    /// The delays and ramps.
    pub timing: Timing,
    /// The conductances behind its outputs.
    pub conductances: Conductances,
    /// The input thresholds (rising, falling), fractions of the supply.
    pub thresholds: (f64, f64),
}

/// A part whose timing follows a supply.
struct Timed {
    part: PartId,
    /// The part's name, for messages.
    name: String,
    /// Its supply, an index in the system's supplies.
    supply: usize,
    /// Its outputs on analog nodes, indices in the system's drivers.
    drivers: Vec<usize>,
    /// The watches its inputs read, indices in the system's watches.
    watches: Vec<usize>,
    /// Its timing at a supply voltage.
    timing: Box<dyn Fn(f64) -> SupplyTiming + Send + Sync>,
}

impl fmt::Debug for Timed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Timed")
            .field("part", &self.part)
            .field("name", &self.name)
            .field("supply", &self.supply)
            .field("drivers", &self.drivers)
            .field("watches", &self.watches)
            .finish_non_exhaustive()
    }
}

/// An output that drives an analog node, through a
/// [`DigitalDriver`](simf_core::elements::DigitalDriver) device.
#[derive(Debug)]
struct Driver {
    /// The engine's net of the output: only it drives that net.
    net: NetId,
    /// The part, for messages.
    part: String,
    conductances: Conductances,
    /// How many of the net's transitions the device has.
    pushed: usize,
}

/// The digital part of a circuit: an [`Engine`] whose nets meet the analog nodes
/// through watches and drivers (see [`simf_core::subsystem`]).
///
/// - A **digital net** connects only digital pins; it has no unknown in the circuit's
///   equations, and is reported as `V(net)`: its level, relative to its parts' common
///   terminal, plus that terminal's voltage.
/// - An **input on an analog node** reads a watch: the engine net it feeds is set to the
///   value the watch reads, at the time the analog voltage crosses its threshold.
/// - An **output on an analog node** drives an engine net of its own, which nothing
///   else drives or reads, whose level a driver device puts on the node.
///
/// A part can follow a **supply**: its levels and thresholds are then fractions of the
/// supply (levels 0 and 1), its watches and drivers are supplied by it, and its delays,
/// ramps, output conductances and thresholds are a function of the supply's voltage
/// ([`timed`](Self::timed)), sampled at every solution; a change takes those in effect
/// when it starts.
#[derive(Debug, Default)]
pub struct DigitalSystem {
    engine: Engine,
    watches: Vec<Watch>,
    watch_nets: Vec<NetId>,
    driver_outputs: Vec<DriverOutput>,
    drivers: Vec<Driver>,
    signals: Vec<String>,
    /// The net, the common node and the supply, if any, of each signal.
    reported: Vec<(NetId, NodeId, Option<NodeId>)>,
    /// The voltages the timed parts follow.
    supplies: Vec<(NodeId, NodeId)>,
    timed: Vec<Timed>,
}

impl DigitalSystem {
    /// No parts yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// The engine, to create nets and add parts.
    pub fn engine_mut(&mut self) -> &mut Engine {
        &mut self.engine
    }

    /// The engine.
    pub fn engine(&self) -> &Engine {
        &self.engine
    }

    /// Reports `net` as the voltage `V(name)`: its level relative to `com` plus the
    /// voltage of `com`, or, with a `supply`, that fraction of `V(supply) - V(com)`.
    pub fn report(&mut self, net: NetId, com: NodeId, supply: Option<NodeId>) {
        self.signals
            .push(format!("V({})", self.engine.net_name(net)));
        self.reported.push((net, com, supply));
    }

    /// The net that inputs reading `V(p) - V(n)` with these thresholds read (fractions
    /// of `V(supply) - V(n)` with a supply): the same net for the same watch.
    pub fn watch(
        &mut self,
        p: NodeId,
        n: NodeId,
        supply: Option<NodeId>,
        rising: f64,
        falling: f64,
    ) -> NetId {
        let watch = Watch {
            p,
            n,
            supply,
            rising,
            falling,
        };
        if let Some(k) = self.watches.iter().position(|w| *w == watch) {
            return self.watch_nets[k];
        }
        self.add_watch(watch)
    }

    /// A net that inputs reading `V(p) - V(n)` read, as [`watch`](Self::watch) gives,
    /// but from a watch of its own, which no other call returns: for the inputs of a
    /// part whose thresholds follow its supply ([`timed`](Self::timed)). Inputs whose
    /// thresholds are the same formulas of the same supply may share one.
    pub fn unshared_watch(
        &mut self,
        p: NodeId,
        n: NodeId,
        supply: Option<NodeId>,
        rising: f64,
        falling: f64,
    ) -> NetId {
        self.add_watch(Watch {
            p,
            n,
            supply,
            rising,
            falling,
        })
    }

    fn add_watch(&mut self, watch: Watch) -> NetId {
        let net = self.engine.net(&format!("watch {}", self.watches.len()));
        self.watches.push(watch);
        self.watch_nets.push(net);
        net
    }

    /// A net for an output of `part` that output `output` of the driver device `device`
    /// puts on an analog node, behind `conductances`.
    pub fn driver(
        &mut self,
        device: &str,
        output: usize,
        part: &str,
        conductances: Conductances,
    ) -> NetId {
        // Not a name a netlist's net can have.
        let net = self.engine.net(&format!("{device} output {output}"));
        self.driver_outputs.push(DriverOutput {
            device: device.to_string(),
            output,
        });
        self.drivers.push(Driver {
            net,
            part: part.to_string(),
            conductances,
            pushed: 0,
        });
        net
    }

    /// Makes `part`'s delays, ramps, output conductances and input thresholds follow the
    /// voltage of `supply`, `V(p) - V(n)`, through `timing`: they are sampled at every DC
    /// solution and every time point, and a change takes those in effect when it starts.
    /// Its outputs on analog nodes are the drivers already made for it, and the watches
    /// its inputs read take its thresholds: they must be [unshared
    /// ones](Self::unshared_watch), or shared only by parts with the same thresholds.
    pub fn timed(
        &mut self,
        part: PartId,
        supply: (NodeId, NodeId),
        timing: impl Fn(f64) -> SupplyTiming + Send + Sync + 'static,
    ) {
        let index = match self.supplies.iter().position(|&s| s == supply) {
            Some(k) => k,
            None => {
                self.supplies.push(supply);
                self.supplies.len() - 1
            }
        };
        let name = self.engine.part_name(part).to_string();
        let drivers = (0..self.drivers.len())
            .filter(|&k| self.drivers[k].part == name)
            .collect();
        let inputs = self.engine.part_inputs(part);
        let watches = (0..self.watch_nets.len())
            .filter(|&k| inputs.contains(&Some(self.watch_nets[k])))
            .collect();
        self.timed.push(Timed {
            part,
            name,
            supply: index,
            drivers,
            watches,
            timing: Box::new(timing),
        });
        // Until a solution gives the supply's voltage: as at 0 V.
        let zeros = vec![0.0; self.supplies.len()];
        self.apply_samples(&zeros);
    }

    /// Gives the timed parts the supply voltages `values`. Returns the names of the
    /// parts whose output conductances changed. (A watch whose thresholds changed reads
    /// with them at once: at a DC solution, watches are read after sampling.)
    fn apply_samples(&mut self, values: &[f64]) -> Vec<String> {
        let mut changed = Vec::new();
        for timed in &self.timed {
            let now = (timed.timing)(values[timed.supply]);
            self.engine.set_timing(timed.part, now.timing);
            let (rising, falling) = now.thresholds;
            self.engine.set_thresholds(timed.part, rising, falling);
            for &k in &timed.watches {
                self.watches[k].rising = rising;
                self.watches[k].falling = falling;
            }
            for &k in &timed.drivers {
                let driver = &mut self.drivers[k];
                if driver.conductances.differs(&now.conductances) {
                    driver.conductances = now.conductances;
                    if !changed.contains(&timed.name) {
                        changed.push(timed.name.clone());
                    }
                }
            }
        }
        changed
    }
}

fn error(e: DigitalError) -> SimError {
    match e {
        // A transient starts such a loop from power-on instead.
        DigitalError::NoOperatingPoint { parts } => SimError::NoOperatingPoint {
            cause: DigitalError::loop_cause(&parts),
        },
        e => SimError::Subsystem(e.to_string()),
    }
}

fn segment(t: &Transition, conductances: &Conductances) -> Segment {
    Segment {
        start: t.start,
        from: t.from,
        to: t.to,
        duration: t.duration,
        tau: t.tau,
        conductance: conductances.of(t.value),
    }
}

impl DigitalSystem {
    /// Each watch's net takes what the watch reads.
    fn set_watches(&mut self, inputs: &[bool]) {
        for (&net, &value) in self.watch_nets.iter().zip(inputs) {
            self.engine.set(net, Logic::from(value));
        }
    }
}

impl Subsystem for DigitalSystem {
    fn name(&self) -> &str {
        "digital parts"
    }

    fn watches(&self) -> &[Watch] {
        &self.watches
    }

    fn drivers(&self) -> &[DriverOutput] {
        &self.driver_outputs
    }

    fn signals(&self) -> &[String] {
        &self.signals
    }

    fn reset(&mut self) {
        self.engine.reset();
        for driver in &mut self.drivers {
            driver.pushed = 0;
        }
        // Every analysis starts the same way, as at 0 V until the first solution.
        let zeros = vec![0.0; self.supplies.len()];
        self.apply_samples(&zeros);
    }

    fn settle(&mut self, inputs: &[bool], settling: Settling) -> Result<Vec<String>, SimError> {
        self.set_watches(inputs);
        let before: Vec<Logic> = self
            .drivers
            .iter()
            .map(|d| self.engine.value(d.net))
            .collect();
        match settling {
            Settling::FromScratch => self.engine.settle(),
            Settling::FromLastPoint => self.engine.settle_sweep_point(),
        }
        .map_err(error)?;
        let mut changed = Vec::new();
        for (driver, was) in self.drivers.iter_mut().zip(before) {
            // Every net is constant from time 0 again: the devices get it.
            driver.pushed = 0;
            if self.engine.value(driver.net) != was && !changed.contains(&driver.part) {
                changed.push(driver.part.clone());
            }
        }
        Ok(changed)
    }

    fn start(&mut self, inputs: &[bool]) -> Result<(), SimError> {
        self.set_watches(inputs);
        self.engine.start();
        for driver in &mut self.drivers {
            driver.pushed = 0;
        }
        Ok(())
    }

    fn input_changed(&mut self, watch: usize, value: bool, time: f64) {
        self.engine
            .drive(self.watch_nets[watch], Logic::from(value), time);
    }

    fn next_event(&mut self) -> Option<f64> {
        self.engine.next_event()
    }

    fn next_corner(&mut self, time: f64) -> Option<f64> {
        self.engine.next_corner(time)
    }

    fn advance(&mut self, time: f64) -> Result<bool, SimError> {
        self.engine.advance(time).map_err(error)?;
        Ok(self.engine.take_jumped())
    }

    fn take_changes(&mut self, out: &mut Vec<(usize, Segment)>) {
        for (k, driver) in self.drivers.iter_mut().enumerate() {
            let history = self.engine.transitions(driver.net);
            for t in &history[driver.pushed.min(history.len())..] {
                out.push((k, segment(t, &driver.conductances)));
            }
            driver.pushed = history.len();
        }
    }

    fn record(&self, time: f64, x: Solution<'_>, out: &mut Vec<f64>) {
        for &(net, com, supply) in &self.reported {
            let level = self.engine.level(net, time);
            let v = match supply {
                Some(s) => level * (x.voltage(s) - x.voltage(com)),
                None => level,
            };
            out.push(v + x.voltage(com));
        }
    }

    fn record_ac(&self, x: AcSolution<'_>, out: &mut Vec<Complex64>) {
        // A level is constant at the operating point: only its common terminal moves, and
        // its supply, of which it is a fixed fraction.
        for &(net, com, supply) in &self.reported {
            let v = match supply {
                Some(s) => {
                    let r = self.engine.level(net, 0.0);
                    x.voltage(s) * r + x.voltage(com) * (1.0 - r)
                }
                None => x.voltage(com),
            };
            out.push(v);
        }
    }

    fn supplies(&self) -> &[(NodeId, NodeId)] {
        &self.supplies
    }

    fn sample(&mut self, values: &[f64]) -> Vec<String> {
        self.apply_samples(values)
    }
}
