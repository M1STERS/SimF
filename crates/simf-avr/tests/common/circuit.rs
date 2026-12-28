//! An ATmega328P for the tests: by hand, through its `Mcu` methods, or in a circuit
//! built in Rust, with its supplies and a load on each pin it needs.

use std::sync::{Arc, Mutex};

use simf_avr::{Atmega328p, BOD_INPUT, Config, Fuses, Nodes, PINOUT, POR_INPUT, Pin, Program};
use simf_core::elements::{Capacitor, Resistor, VoltageSource};
use simf_core::waveform::{PiecewiseLinear, SourceValue, Waveform};
use simf_core::{Circuit, Dataset, NodeId, SimOptions, Simulator};
use simf_devices::{Diode, DiodeModel};
use simf_mcu::{Activity, Change, Drive, Mcu, McuSystem, Speculation, Ticks};

/// The Uno's fuses with an external clock instead of the crystal, whose start-up from
/// reset is 6 CK + 14 CK (Table 9-16, "BOD enabled"): 40 ticks, so that short runs
/// start at once. The BOD is on at 2.7 V.
pub const FAST: Fuses = Fuses {
    low: 0xC0,
    high: 0xDF,
    extended: 0xFD,
};

/// [`FAST`] with the BOD off, for supplies below 2.76 V.
pub const FAST_NO_BOD: Fuses = Fuses {
    low: 0xC0,
    high: 0xDF,
    extended: 0xFF,
};

/// The start-up of [`FAST`] in ticks: 20 clock cycles.
pub const FAST_START: Ticks = 40;

/// Where a start-up counts from when the last reset source lets go at `t`: the clock
/// source's next rising edge, an even tick.
pub fn edge(t: Ticks) -> Ticks {
    (t + 1) & !1
}

/// 16 MHz: a tick is 31.25 ns.
pub const MHZ16: f64 = 16e6;

// I/O addresses (IN, OUT, SBI, CBI, SBIS, SBIC).
pub const PINB: u8 = 0x03;
pub const DDRB: u8 = 0x04;
pub const PORTB: u8 = 0x05;
pub const PINC: u8 = 0x06;
pub const DDRC: u8 = 0x07;
pub const PORTC: u8 = 0x08;
pub const PIND: u8 = 0x09;
pub const DDRD: u8 = 0x0a;
pub const PORTD: u8 = 0x0b;
pub const PCIFR: u8 = 0x1b;
pub const EIFR: u8 = 0x1c;
pub const EIMSK: u8 = 0x1d;
pub const SMCR: u8 = 0x33;
pub const MCUSR: u8 = 0x34;
pub const MCUCR: u8 = 0x35;
// Data addresses (LDS, STS).
pub const CLKPR: u16 = 0x61;
pub const PCICR: u16 = 0x68;
pub const EICRA: u16 = 0x69;
pub const PCMSK0: u16 = 0x6b;
pub const PCMSK1: u16 = 0x6c;
pub const PCMSK2: u16 = 0x6d;

/// `ldi r16, value` then `sts address, r16`: three words, three cycles.
pub fn store(address: u16, value: u8) -> [u16; 3] {
    let [a, b] = super::sts(address, 16);
    [super::ldi(16, value), a, b]
}

/// `ldi r16, value` then `out address, r16`: two words, two cycles.
pub fn put(address: u8, value: u8) -> [u16; 2] {
    [super::ldi(16, value), super::out(address, 16)]
}

/// SMCR's SE, then SLEEP: Idle until an interrupt (never, with I clear).
pub fn sleep_idle() -> [u16; 3] {
    let [a, b] = put(SMCR, 1);
    [a, b, super::sleep()]
}

/// A program with `main` from word 0x40, which a JMP at the reset vector reaches in 3
/// cycles, and each (vector, handler) at word 2·vector.
pub fn layout(main: &[u16], handlers: &[(usize, &[u16])]) -> Program {
    let mut words = vec![super::nop(); 0x40 + main.len()];
    words[..2].copy_from_slice(&super::jmp(0x40));
    for &(vector, handler) in handlers {
        for (k, &w) in handler.iter().enumerate() {
            words[2 * vector + k] = w;
        }
    }
    words[0x40..].copy_from_slice(main);
    Program::from_words(&words)
}

/// The index of `pin` among the chip's pins (and inputs).
pub fn index(pin: Pin) -> usize {
    simf_avr::pin_index(pin).unwrap()
}

/// A chip as it powers up, with VCC above the power-on and brown-out levels and RESET
/// high from before the start (what a transient gives it at a 5 V operating point).
pub fn powered(program: &Program, fuses: Fuses, clock: f64) -> Atmega328p {
    let mut chip = Atmega328p::new(
        program,
        Config {
            clock,
            fuses,
            tosc: Config::TOSC,
        },
    )
    .unwrap();
    chip.set_initial_input(index(Pin::c(6)), true);
    chip.set_initial_input(POR_INPUT, true);
    chip.set_initial_input(BOD_INPUT, true);
    chip
}

/// Runs `chip` up to `until` (the instructions that start before it), and returns the
/// changes of its pins.
pub fn run_to(chip: &mut Atmega328p, until: Ticks) -> Vec<Change> {
    let mut changes = Vec::new();
    for _ in 0..10_000_000 {
        chip.run(until).unwrap();
        chip.take_changes(&mut changes);
        if chip.now() >= until {
            return changes;
        }
    }
    panic!(
        "the chip never reached tick {until}: it is at {}",
        chip.now()
    );
}

/// A change of `pin` at `ticks`.
pub fn change(ticks: Ticks, pin: Pin, drive: Drive) -> Change {
    Change {
        ticks,
        pin: index(pin),
        drive,
    }
}

/// Floating, as every pin of a chip in reset.
pub const FLOATS: Drive = Drive::Input { pull_up: false };

/// The name of `pin`'s node, for the chip whose nodes start with `prefix`.
pub fn node(prefix: &str, pin: Pin) -> String {
    format!("{prefix}{}", pin.to_string().to_lowercase())
}

/// What a pin's node has on it besides the chip.
#[derive(Debug, Clone)]
pub enum Load {
    /// A resistor to ground, of this many ohms.
    Resistor(f64),
    /// A resistor to VCC, of this many ohms.
    ToSupply(f64),
    /// A source driving the node through `ohms` (0: directly), with `farads` from the
    /// node to ground (0: none).
    Source {
        value: SourceValue,
        ohms: f64,
        farads: f64,
    },
    /// A resistor of this many ohms, then a red LED to ground.
    Led(f64),
    /// A low-pass filter: `ohms` to the node `c<tag>`, `farads` from there to ground.
    Rc { ohms: f64, farads: f64 },
}

/// A red LED: about 1.9 V at 10 mA, with its junction's 20 pF.
pub fn red_led() -> DiodeModel {
    DiodeModel {
        is: 1e-20,
        n: 1.8,
        rs: 5.0,
        cjo: 20e-12,
        ..DiodeModel::default()
    }
}

/// Adds `load` on node `name` of `c`, its devices named after `tag`.
pub fn add_load(c: &mut Circuit, name: &str, load: &Load, tag: &str) {
    let node = c.node(name);
    let vcc = c.node("vcc");
    match load {
        Load::Resistor(ohms) => {
            c.add_device(Resistor::new(format!("R{tag}"), node, NodeId::GROUND, *ohms).unwrap())
                .unwrap();
        }
        Load::ToSupply(ohms) => {
            c.add_device(Resistor::new(format!("R{tag}"), node, vcc, *ohms).unwrap())
                .unwrap();
        }
        Load::Source {
            value,
            ohms,
            farads,
        } => {
            let at = if *ohms == 0.0 {
                node
            } else {
                let s = c.node(&format!("s{tag}"));
                c.add_device(Resistor::new(format!("RS{tag}"), s, node, *ohms).unwrap())
                    .unwrap();
                s
            };
            c.add_device(
                VoltageSource::with_value(format!("V{tag}"), at, NodeId::GROUND, value.clone())
                    .unwrap(),
            )
            .unwrap();
            if *farads > 0.0 {
                c.add_device(
                    Capacitor::new(format!("C{tag}"), node, NodeId::GROUND, *farads).unwrap(),
                )
                .unwrap();
            }
        }
        Load::Led(ohms) => {
            let anode = c.node(&format!("a{tag}"));
            c.add_device(Resistor::new(format!("R{tag}"), node, anode, *ohms).unwrap())
                .unwrap();
            c.add_device(
                Diode::new(format!("D{tag}"), anode, NodeId::GROUND, red_led(), 1.0).unwrap(),
            )
            .unwrap();
        }
        Load::Rc { ohms, farads } => {
            let filtered = c.node(&format!("c{tag}"));
            c.add_device(Resistor::new(format!("R{tag}"), node, filtered, *ohms).unwrap())
                .unwrap();
            c.add_device(
                Capacitor::new(format!("C{tag}"), filtered, NodeId::GROUND, *farads).unwrap(),
            )
            .unwrap();
        }
    }
}

/// Adds `chip` to `c` as `name`, supplied by nodes `vcc` and `avcc`: each pin on the node
/// [`node`]`(prefix, pin)`. Returns what its scheduler records.
pub fn add_chip(
    c: &mut Circuit,
    name: &str,
    prefix: &str,
    chip: Atmega328p,
    (vcc, avcc): (NodeId, NodeId),
    speculation: Option<Speculation>,
) -> Arc<Mutex<Activity>> {
    let pins: Vec<NodeId> = PINOUT
        .iter()
        .map(|&(_, p)| c.node(&node(prefix, p)))
        .collect();
    let nodes = Nodes {
        vcc,
        avcc,
        aref: c.node(&format!("{prefix}aref")),
        ground: NodeId::GROUND,
        pins: pins.try_into().unwrap(),
    };
    let wiring = chip.wiring(name, &nodes);
    let mut system = McuSystem::new(chip, wiring).unwrap().recording();
    if let Some(speculation) = speculation {
        system = system.with_speculation(speculation);
    }
    for device in system.devices().unwrap() {
        c.add_device(device).unwrap();
    }
    for leak in system.leaks().unwrap() {
        c.add_device(leak).unwrap();
    }
    let activity = system.activity();
    c.add_subsystem(Box::new(system));
    activity
}

/// A circuit with the supply `vcc` (and `avcc`, or AVCC on VCC), and `chip` on it.
pub struct Bench {
    pub sim: Simulator,
    pub activity: Arc<Mutex<Activity>>,
}

/// A bench: `program` with `config`, supplied by `vcc` (and `avcc`, or AVCC tied to
/// VCC), each pin of `loads` with its load.
pub fn bench(
    program: &Program,
    config: Config,
    vcc: SourceValue,
    avcc: Option<SourceValue>,
    loads: &[(Pin, Load)],
    speculation: Option<Speculation>,
) -> Bench {
    let options = SimOptions::default();
    bench_with(program, config, vcc, avcc, loads, speculation, options)
}

/// [`bench`] with the simulator's `options`.
pub fn bench_with(
    program: &Program,
    config: Config,
    vcc: SourceValue,
    avcc: Option<SourceValue>,
    loads: &[(Pin, Load)],
    speculation: Option<Speculation>,
    options: SimOptions,
) -> Bench {
    let mut c = Circuit::new();
    let supply = c.node("vcc");
    c.add_device(VoltageSource::with_value("VCC", supply, NodeId::GROUND, vcc).unwrap())
        .unwrap();
    let analog = match avcc {
        Some(value) => {
            let n = c.node("avcc");
            c.add_device(VoltageSource::with_value("VAVCC", n, NodeId::GROUND, value).unwrap())
                .unwrap();
            n
        }
        None => supply,
    };
    for (k, (pin, load)) in loads.iter().enumerate() {
        add_load(&mut c, &node("", *pin), load, &format!("{k}"));
    }
    let chip = Atmega328p::new(program, config).unwrap();
    let activity = add_chip(&mut c, "U1", "", chip, (supply, analog), speculation);
    Bench {
        sim: Simulator::with_options(c, options).unwrap(),
        activity,
    }
}

/// A piecewise-linear source.
pub fn pwl(points: &[(f64, f64)]) -> SourceValue {
    SourceValue::waveform(Waveform::PiecewiseLinear(PiecewiseLinear {
        points: points.to_vec(),
    }))
}

pub fn values<'a>(ds: &'a Dataset, name: &str) -> &'a [f64] {
    &ds.signal(name)
        .unwrap_or_else(|| panic!("no signal {name}"))
        .values
}

pub fn times(ds: &Dataset) -> &[f64] {
    &ds.axis.as_ref().unwrap().values
}

/// The value of signal `name` at the last point at or before `t`.
pub fn at(ds: &Dataset, name: &str, t: f64) -> f64 {
    let k = times(ds).iter().rposition(|&x| x <= t).unwrap();
    values(ds, name)[k]
}

pub fn snapshot(a: &Arc<Mutex<Activity>>) -> Activity {
    a.lock().unwrap().clone()
}

/// The changes of `pin` an activity recorded: tick and drive.
pub fn changes_of(a: &Activity, pin: Pin) -> Vec<(Ticks, Drive)> {
    let k = index(pin);
    a.changes
        .iter()
        .filter(|c| c.pin == k)
        .map(|c| (c.ticks, c.drive))
        .collect()
}

/// The changes of input `input` an activity recorded: tick and level.
pub fn inputs_of(a: &Activity, input: usize) -> Vec<(Ticks, bool)> {
    a.inputs
        .iter()
        .filter(|&&(_, k, _)| k == input)
        .map(|&(t, _, level)| (t, level))
        .collect()
}
