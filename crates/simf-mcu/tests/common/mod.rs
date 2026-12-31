//! A small processor for the tests, and circuits to run it in.
//!
//! The toy runs a list of operations, each of whole clock cycles of two ticks. As the
//! ATmega328P's synchronizer, an operation starting at tick `s` reads its inputs as they
//! were at tick `s - 1`, and a pin changes at the end of the operation that sets it. It
//! panics when an input is given at a tick it has already read: the scheduler must have
//! gone back to a snapshot instead.

#![allow(dead_code)]

use std::fmt;
use std::sync::{Arc, Mutex};

use simf_core::elements::{Capacitor, Resistor, VoltageSource};
use simf_core::waveform::SourceValue;
use simf_core::{Air, Circuit, NetworkInput, NetworkOutput, NodeId, SimOptions, Simulator};
use simf_mcu::{
    Activity, Change, Domain, Drive, Electrical, Input, Mcu, McuSystem, Speculation, Ticks, Wiring,
};

/// One operation of the toy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    /// Pin `0` drives `1`; one cycle.
    Set(usize, Drive),
    /// Nothing, for this many cycles.
    Wait(u64),
    /// Pin `to` drives high or low as input `from` reads; one cycle.
    Copy { from: usize, to: usize },
    /// Sleeps until input `input` reads `high`, then takes one cycle.
    Sleep { input: usize, high: bool },
    /// Goes on at operation `k`; one cycle.
    Goto(usize),
    /// Fails if input `input` reads `high`; one cycle otherwise.
    FailIf { input: usize, high: bool },
    /// Warns "the toy warned `id`" if input `input` reads `high`, the first time for
    /// that `id` (0 to 63); one cycle.
    WarnIf { input: usize, high: bool, id: u8 },
    /// Reports the event "the toy read high" (or low) of input `input`, dated `back`
    /// ticks before the operation's start, as a peripheral brought up to date late
    /// dates what it did; one cycle.
    Report { input: usize, back: Ticks },
    /// Tells the network [`NetworkOutput::Connected`] if input `input` reads `high`, else
    /// [`NetworkOutput::Disconnected`], dated at the operation's start; one cycle.
    Say { input: usize },
    /// Sends a packet to the other radios, dated at the operation's start; one cycle.
    Call,
    /// Starts a conversion of analog input `analog`: its voltage is sampled `hold` cycles
    /// after the operation's start (before it, when negative, so that the sample's instant
    /// is learned after it); one cycle.
    Sample { analog: usize, hold: i64 },
    /// Waits for the conversion's sample, then reports the event "the toy sampled {v}",
    /// dated at the sample's instant; one cycle.
    Take,
    /// One to three cycles, by how often it was run and where this run ends: a processor whose
    /// work depends on where its runs are cut, as one of two cores does.
    Uneven,
}

/// The toy's error: an operation that failed, and the tick it started at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failed(pub Ticks);

impl fmt::Display for Failed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the toy failed at tick {}", self.0)
    }
}

/// The toy: see the module documentation.
#[derive(Debug, Clone)]
pub struct Toy {
    program: Arc<Vec<Op>>,
    tick: f64,
    pc: usize,
    now: Ticks,
    /// The earliest tick it may not have read.
    unread: Ticks,
    asleep: bool,
    /// Each input's level from before the start.
    initial: Vec<bool>,
    /// Each input's changes (tick, level), in time order.
    inputs: Vec<Vec<(Ticks, bool)>>,
    drives: Vec<Drive>,
    changes: Vec<Change>,
    /// The ticks of its clock period, as it reports them.
    cycle: Ticks,
    /// How many times it was run.
    runs: u64,
    /// The operations it has executed.
    pub executed: u64,
    /// The ids it has warned of (bit `id`), and its warnings not taken yet.
    warned: u64,
    warnings: Vec<(Ticks, String)>,
    /// Its events not taken yet.
    events: Vec<(Ticks, String)>,
    /// What it told the network, not taken yet.
    network: Vec<(Ticks, NetworkOutput)>,
    /// The frames it was sent and has not reached, in time order.
    frames: Vec<(Ticks, NetworkOutput)>,
    /// The conversion under way: the analog input, and the tick of its sample.
    conversion: Option<(usize, Ticks)>,
    /// The voltages given for the conversion's sample.
    sampled: Option<Vec<f64>>,
}

impl Toy {
    /// The toy running `program` at `hertz` (ticks of half a period), with `pins` pins,
    /// all inputs, and `inputs` inputs.
    pub fn new(program: Vec<Op>, hertz: f64, pins: usize, inputs: usize) -> Self {
        Self {
            program: Arc::new(program),
            tick: 0.5 / hertz,
            pc: 0,
            now: 0,
            unread: 0,
            asleep: false,
            initial: vec![false; inputs],
            inputs: vec![Vec::new(); inputs],
            drives: vec![Drive::Input { pull_up: false }; pins],
            changes: Vec::new(),
            cycle: 2,
            runs: 0,
            executed: 0,
            warned: 0,
            warnings: Vec::new(),
            events: Vec::new(),
            network: Vec::new(),
            frames: Vec::new(),
            conversion: None,
            sampled: None,
        }
    }

    /// Reporting a clock period of `cycle` ticks (its operations still take two).
    pub fn with_cycle(mut self, cycle: Ticks) -> Self {
        self.cycle = cycle;
        self
    }

    /// With pin `pin` driving `drive` as it starts.
    pub fn with_drive(mut self, pin: usize, drive: Drive) -> Self {
        self.drives[pin] = drive;
        self
    }

    /// What input `input` reads at tick `t`.
    fn reads(&self, input: usize, t: Ticks) -> bool {
        let changes = &self.inputs[input];
        let k = changes.partition_point(|&(at, _)| at <= t);
        if k == 0 {
            self.initial[input]
        } else {
            changes[k - 1].1
        }
    }

    /// What an operation starting at `start` reads from input `input`: its level at the
    /// tick before (at tick 0, its level from before the start, or a change at 0).
    fn read_at(&self, input: usize, start: Ticks) -> bool {
        self.reads(input, start.saturating_sub(1))
    }

    /// The first even tick at or after `from` at which an operation would read `high`
    /// from input `input`.
    fn wake(&self, input: usize, high: bool, from: Ticks) -> Option<Ticks> {
        if self.read_at(input, from) == high {
            return Some(from);
        }
        self.inputs[input]
            .iter()
            .filter(|&&(at, level)| level == high && at + 1 > from)
            .map(|&(at, _)| (at + 2) & !1)
            .find(|&s| self.read_at(input, s) == high)
    }

    fn set(&mut self, pin: usize, drive: Drive) {
        if self.drives[pin] != drive {
            self.drives[pin] = drive;
            self.changes.push(Change {
                ticks: self.now,
                pin,
                drive,
            });
        }
    }
}

impl Mcu for Toy {
    type Error = Failed;

    fn tick(&self) -> f64 {
        self.tick
    }

    fn cycle(&self) -> Ticks {
        self.cycle
    }

    fn pins(&self) -> usize {
        self.drives.len()
    }

    fn inputs(&self) -> usize {
        self.inputs.len()
    }

    fn now(&self) -> Ticks {
        self.now
    }

    fn earliest_input(&self) -> Ticks {
        self.unread
    }

    fn next_step(&self) -> Option<Ticks> {
        if !self.asleep {
            return Some(self.now);
        }
        // Asleep: when the inputs it has been given wake it.
        match self.program[self.pc] {
            Op::Sleep { input, high } => self.wake(input, high, self.now),
            op => unreachable!("asleep on {op:?}"),
        }
    }

    fn run(&mut self, until: Ticks) -> Result<(), Failed> {
        self.runs += 1;
        while self.now < until {
            let op = self.program[self.pc];
            if self.asleep {
                let Op::Sleep { input, high } = op else {
                    unreachable!("asleep on {op:?}")
                };
                match self.wake(input, high, self.now) {
                    Some(s) if s < until => {
                        self.now = s;
                        self.asleep = false;
                    }
                    _ => {
                        // It has read every tick up to `until - 2`.
                        self.unread = self.unread.max(until - 1);
                        self.now = (until + 1) & !1;
                        return Ok(());
                    }
                }
            }
            if op == Op::Take && self.sampled.is_none() {
                // It cannot go on without the sample: the scheduler gives it.
                return Ok(());
            }
            let start = self.now;
            self.unread = start;
            let reached = self.frames.partition_point(|&(at, _)| at <= start);
            self.network.extend(self.frames.drain(..reached));
            let before = self.changes.len();
            match op {
                Op::Set(pin, drive) => {
                    self.now += 2;
                    self.set(pin, drive);
                    self.pc += 1;
                }
                Op::Wait(cycles) => {
                    self.now += 2 * cycles;
                    self.pc += 1;
                }
                Op::Copy { from, to } => {
                    let high = self.read_at(from, start);
                    self.now += 2;
                    self.set(to, if high { Drive::High } else { Drive::Low });
                    self.pc += 1;
                }
                Op::Sleep { input, high } => {
                    if self.wake(input, high, start) == Some(start) {
                        self.now += 2;
                        self.pc += 1;
                    } else {
                        self.asleep = true;
                        continue;
                    }
                }
                Op::Goto(k) => {
                    self.now += 2;
                    self.pc = k;
                }
                Op::FailIf { input, high } => {
                    if self.read_at(input, start) == high {
                        return Err(Failed(start));
                    }
                    self.now += 2;
                    self.pc += 1;
                }
                Op::WarnIf { input, high, id } => {
                    if self.read_at(input, start) == high && self.warned & 1 << id == 0 {
                        self.warned |= 1 << id;
                        self.warnings.push((start, format!("the toy warned {id}")));
                    }
                    self.now += 2;
                    self.pc += 1;
                }
                Op::Report { input, back } => {
                    let level = if self.read_at(input, start) {
                        "high"
                    } else {
                        "low"
                    };
                    self.events
                        .push((start - back, format!("the toy read {level}")));
                    self.now += 2;
                    self.pc += 1;
                }
                Op::Say { input } => {
                    let what = if self.read_at(input, start) {
                        NetworkOutput::Connected { name: "toy".into() }
                    } else {
                        NetworkOutput::Disconnected
                    };
                    self.network.push((start, what));
                    self.now += 2;
                    self.pc += 1;
                }
                Op::Call => {
                    let air = Air::AccessPointOff { mac: [2; 6] };
                    self.network.push((start, NetworkOutput::Air(air)));
                    self.now += 2;
                    self.pc += 1;
                }
                Op::Sample { analog, hold } => {
                    let at = start
                        .checked_add_signed(2 * hold)
                        .expect("a sample before 0");
                    self.conversion = Some((analog, at));
                    self.sampled = None;
                    self.now += 2;
                    self.pc += 1;
                }
                Op::Uneven => {
                    self.now += 2 * (1 + (self.runs + until) % 3);
                    self.pc += 1;
                }
                Op::Take => {
                    let (analog, at) = self.conversion.take().expect("a Take with no Sample");
                    let volts = self.sampled.take().unwrap()[analog];
                    self.events.push((at, format!("the toy sampled {volts:e}")));
                    self.now += 2;
                    self.pc += 1;
                }
            }
            self.executed += 1;
            if self.changes.len() > before {
                return Ok(());
            }
        }
        Ok(())
    }

    fn set_initial_input(&mut self, input: usize, high: bool) {
        assert_eq!(
            self.now, 0,
            "an input's level from before the start, given after it"
        );
        self.initial[input] = high;
    }

    fn set_input(&mut self, input: usize, high: bool, at: Ticks) {
        assert!(
            at >= self.unread,
            "input {input} changed at tick {at}, but the toy has read up to tick {}",
            self.unread
        );
        let changes = &mut self.inputs[input];
        let k = changes.partition_point(|&(t, _)| t < at);
        if changes.get(k).is_some_and(|&(t, _)| t == at) {
            changes[k].1 = high;
        } else {
            changes.insert(k, (at, high));
        }
    }

    /// Its port `toy port` moves input 0: each byte is its level from then on.
    fn takes_bytes(&self, port: &str) -> Result<(), String> {
        match port {
            "toy port" => Ok(()),
            _ => Err(format!("it has no {port}")),
        }
    }

    fn send_bytes(&mut self, port: &str, bytes: &[u8], at: Ticks) {
        assert_eq!(port, "toy port");
        for &b in bytes {
            self.set_input(0, b != 0, at);
        }
    }

    /// The network moves input 0: high when a device joins, low when it leaves. A frame is
    /// sent back at its tick, before what the operation there does.
    fn takes_network(&self) -> Result<(), String> {
        Ok(())
    }

    fn send_network(&mut self, input: &NetworkInput, at: Ticks) {
        match input {
            NetworkInput::Join { .. } => self.set_input(0, true, at),
            NetworkInput::Leave { .. } => self.set_input(0, false, at),
            NetworkInput::Around { .. } | NetworkInput::Air(_) => {}
            NetworkInput::Frame { side, bytes } => {
                let (side, bytes) = (*side, bytes.clone());
                self.frames.push((at, NetworkOutput::Frame { side, bytes }));
            }
        }
    }

    fn take_network(&mut self, out: &mut Vec<(Ticks, NetworkOutput)>) {
        out.append(&mut self.network);
    }

    fn take_changes(&mut self, out: &mut Vec<Change>) {
        out.append(&mut self.changes);
    }

    fn take_warnings(&mut self, out: &mut Vec<(Ticks, String)>) {
        out.append(&mut self.warnings);
    }

    fn take_events(&mut self, out: &mut Vec<(Ticks, String)>) {
        out.append(&mut self.events);
    }

    fn sample_needed(&self) -> Option<Ticks> {
        self.conversion
            .filter(|_| self.sampled.is_none())
            .map(|(_, at)| at)
    }

    fn set_sample(&mut self, at: Ticks, volts: &[f64]) {
        assert_eq!(
            self.sample_needed(),
            Some(at),
            "a sample the toy does not need"
        );
        self.sampled = Some(volts.to_vec());
    }

    fn drive(&self, pin: usize) -> Drive {
        self.drives[pin]
    }
}

/// The supply of the benches.
pub const VCC: f64 = 5.0;
/// The pins' values in the benches: outputs of 20 Ω high and 25 Ω low, a 40 kΩ
/// pull-up and a 50 kΩ pull-down (strong pull-ups of 2 and 1 kΩ), thresholds at 0.6 and 0.4 of the supply; a pad's
/// strengths 0–3 at 8, 4, 2 and 1 times the outputs.
pub const PINS: Electrical = Electrical {
    rhigh: 20.0,
    rlow: 25.0,
    pull_up: 40e3,
    pull_down: 50e3,
    strengths: [(160.0, 200.0), (80.0, 100.0), (40.0, 50.0), (20.0, 25.0)],
    strong_pull_ups: [2e3, 1e3],
    rising: 0.6,
    falling: 0.4,
};

/// A toy in a circuit, and its activity.
pub struct Bench {
    pub sim: Simulator,
    pub activity: Arc<Mutex<Activity>>,
}

/// What a toy's pin is connected to in a bench.
#[derive(Debug, Clone)]
pub enum Load {
    /// A resistor to ground, of this many ohms.
    Resistor(f64),
    /// A resistor to the supply, of this many ohms.
    ToSupply(f64),
    /// A source driving the node through `ohms` (0: directly), with `farads` from the
    /// node to ground (0: none).
    Source {
        value: SourceValue,
        ohms: f64,
        farads: f64,
    },
    /// Nothing but the pin.
    Open,
}

/// Adds `toy` to `circuit` as `name`, supplied by node `vcc`: pin `k` on node `nodes[k]`,
/// input `k` reading `inputs[k]`.
pub fn add_toy(
    circuit: &mut Circuit,
    name: &str,
    toy: Toy,
    nodes: &[&str],
    inputs: Vec<Option<Input>>,
    speculation: Option<Speculation>,
) -> Arc<Mutex<Activity>> {
    add_toy_sampling(circuit, name, toy, nodes, inputs, &[], speculation)
}

/// As [`add_toy`], the toy sampling the voltages of nodes `analog`, in their order.
pub fn add_toy_sampling(
    circuit: &mut Circuit,
    name: &str,
    toy: Toy,
    nodes: &[&str],
    inputs: Vec<Option<Input>>,
    analog: &[&str],
    speculation: Option<Speculation>,
) -> Arc<Mutex<Activity>> {
    let vcc = circuit.node("vcc");
    let pins = nodes.iter().map(|n| (circuit.node(n), 0)).collect();
    let analog = analog.iter().map(|n| circuit.node(n)).collect();
    let wiring = Wiring {
        name: name.to_string(),
        ground: NodeId::GROUND,
        domains: vec![Domain {
            device: format!("{name} pins"),
            supply: vcc,
            electrical: Arc::new(|_| PINS),
            range: None,
        }],
        pins,
        inputs,
        analog,
    };
    let mut system = McuSystem::new(toy, wiring).unwrap().recording();
    if let Some(speculation) = speculation {
        system = system.with_speculation(speculation);
    }
    for device in system.devices().unwrap() {
        circuit.add_device(device).unwrap();
    }
    let activity = system.activity();
    circuit.add_subsystem(Box::new(system));
    activity
}

/// A circuit with a 5 V supply `vcc` and a node per pin, each with its load: pin `k`
/// is on node `p{k}`.
pub fn circuit_with(loads: &[Load]) -> (Circuit, Vec<String>) {
    let mut c = Circuit::new();
    let vcc = c.node("vcc");
    c.add_device(VoltageSource::new("VCC", vcc, NodeId::GROUND, VCC).unwrap())
        .unwrap();
    let mut names = Vec::new();
    for (k, load) in loads.iter().enumerate() {
        let name = format!("p{k}");
        let node = c.node(&name);
        match load {
            Load::Resistor(ohms) => {
                c.add_device(Resistor::new(format!("RL{k}"), node, NodeId::GROUND, *ohms).unwrap())
                    .unwrap();
            }
            Load::ToSupply(ohms) => {
                c.add_device(Resistor::new(format!("RL{k}"), node, vcc, *ohms).unwrap())
                    .unwrap();
            }
            Load::Source {
                value,
                ohms,
                farads,
            } => {
                if *ohms == 0.0 {
                    c.add_device(
                        VoltageSource::with_value(
                            format!("VS{k}"),
                            node,
                            NodeId::GROUND,
                            value.clone(),
                        )
                        .unwrap(),
                    )
                    .unwrap();
                } else {
                    let s = c.node(&format!("s{k}"));
                    c.add_device(
                        VoltageSource::with_value(
                            format!("VS{k}"),
                            s,
                            NodeId::GROUND,
                            value.clone(),
                        )
                        .unwrap(),
                    )
                    .unwrap();
                    c.add_device(Resistor::new(format!("RS{k}"), s, node, *ohms).unwrap())
                        .unwrap();
                }
                if *farads > 0.0 {
                    c.add_device(
                        Capacitor::new(format!("CS{k}"), node, NodeId::GROUND, *farads).unwrap(),
                    )
                    .unwrap();
                }
            }
            Load::Open => {}
        }
        names.push(name);
    }
    (c, names)
}

/// A bench: `toy` at 1 MHz in [`circuit_with`] `loads`, its input `k` reading pin
/// `reads[k]`.
pub fn bench(toy: Toy, loads: &[Load], reads: &[usize], speculation: Option<Speculation>) -> Bench {
    bench_with(toy, loads, reads, speculation, SimOptions::default())
}

/// [`bench`] with the simulator's `options`.
pub fn bench_with(
    toy: Toy,
    loads: &[Load],
    reads: &[usize],
    speculation: Option<Speculation>,
    options: SimOptions,
) -> Bench {
    let (mut c, names) = circuit_with(loads);
    let nodes: Vec<&str> = names.iter().map(String::as_str).collect();
    let inputs = reads.iter().map(|&p| Some(Input::Pin(p))).collect();
    let activity = add_toy(&mut c, "U1", toy, &nodes, inputs, speculation);
    Bench {
        sim: Simulator::with_options(c, options).unwrap(),
        activity,
    }
}
