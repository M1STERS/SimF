//! The AVR chips as microcontrollers in a circuit: a chip's core behind
//! [`simf_mcu::Mcu`], its pins in its package's order, its supplies, the reset logic and
//! the start-up the fuses select.

use std::sync::Arc;

use simf_core::NodeId;
use simf_mcu::{Change, Delay, Domain, Drive, Input, Mcu, Probe, Ticks, Wiring};

use crate::analog;
use crate::cpu::{CoreSetup, PORF, WDRF};
use crate::error::without_references;
use crate::fuses::{ClockSource, Config, ConfigError, Setup};
use crate::model::{M328p, M2560, MAX_PORTS, Model};
use crate::reset::{ResetLogic, Source};
use crate::tosc::TimerOscillator;
use crate::{AvrError, Core, Pin, PinChange, PortId, Program, Step, electrical};

/// The chip's I/O pins in the order of the 28-pin PDIP (DS40002061B Figure 1-1, p.12),
/// each with its DIP pin number: pin `k` of the [`Mcu`] and input `k` are the `k`-th.
/// The supply pins are [`SUPPLY_PINS`].
pub const PINOUT: [(u8, Pin); 23] = [
    (1, Pin::c(6)),
    (2, Pin::d(0)),
    (3, Pin::d(1)),
    (4, Pin::d(2)),
    (5, Pin::d(3)),
    (6, Pin::d(4)),
    (9, Pin::b(6)),
    (10, Pin::b(7)),
    (11, Pin::d(5)),
    (12, Pin::d(6)),
    (13, Pin::d(7)),
    (14, Pin::b(0)),
    (15, Pin::b(1)),
    (16, Pin::b(2)),
    (17, Pin::b(3)),
    (18, Pin::b(4)),
    (19, Pin::b(5)),
    (23, Pin::c(0)),
    (24, Pin::c(1)),
    (25, Pin::c(2)),
    (26, Pin::c(3)),
    (27, Pin::c(4)),
    (28, Pin::c(5)),
];

/// The supply pins of the 28-pin PDIP, by DIP number.
pub const SUPPLY_PINS: [(u8, &str); 5] = [
    (7, "VCC"),
    (8, "GND"),
    (20, "AVCC"),
    (21, "AREF"),
    (22, "GND"),
];

/// The input of the power-on reset: VCC against VPOT, after the 23 pins.
pub const POR_INPUT: usize = 23;
/// The input of the brown-out detector: VCC against VBOT (not wired with the BOD off).
pub const BOD_INPUT: usize = 24;
/// How many inputs the chip in the 28-pin PDIP reads: from input 25 on, the analog
/// comparator's 14 comparisons, input `25 + k` being comparison `k` of
/// [`Avr::set_compare`](crate::Avr::set_compare): the positive input `k / 7` (AIN0, the
/// bandgap) against the negative input `k % 7` (AIN1, ADC0 to ADC5).
pub const INPUTS: usize = 39;

/// The I/O pins of the ATmega328P in the 32-pin TQFP, in [`PINOUT`]'s order, each with
/// its pin number there (DS40002061B Figure 1-1): the same pins, and two that are only
/// ADC inputs, ADC6 and ADC7.
pub const PINOUT_TQFP32: [(u8, Pin); 23] = [
    (29, Pin::c(6)),
    (30, Pin::d(0)),
    (31, Pin::d(1)),
    (32, Pin::d(2)),
    (1, Pin::d(3)),
    (2, Pin::d(4)),
    (7, Pin::b(6)),
    (8, Pin::b(7)),
    (9, Pin::d(5)),
    (10, Pin::d(6)),
    (11, Pin::d(7)),
    (12, Pin::b(0)),
    (13, Pin::b(1)),
    (14, Pin::b(2)),
    (15, Pin::b(3)),
    (16, Pin::b(4)),
    (17, Pin::b(5)),
    (23, Pin::c(0)),
    (24, Pin::c(1)),
    (25, Pin::c(2)),
    (26, Pin::c(3)),
    (27, Pin::c(4)),
    (28, Pin::c(5)),
];

/// The I/O pins of the ATmega2560 in the 100-pin TQFP (DS40002211A Figure 1-1), each with
/// its pin number. RESET (pin 30) is not one of them: it is the [`Mcu`]'s pin after these.
pub const PINOUT_2560: [(u8, Pin); 86] = [
    (1, Pin::new(PortId::G, 5)),
    (2, Pin::new(PortId::E, 0)),
    (3, Pin::new(PortId::E, 1)),
    (4, Pin::new(PortId::E, 2)),
    (5, Pin::new(PortId::E, 3)),
    (6, Pin::new(PortId::E, 4)),
    (7, Pin::new(PortId::E, 5)),
    (8, Pin::new(PortId::E, 6)),
    (9, Pin::new(PortId::E, 7)),
    (12, Pin::new(PortId::H, 0)),
    (13, Pin::new(PortId::H, 1)),
    (14, Pin::new(PortId::H, 2)),
    (15, Pin::new(PortId::H, 3)),
    (16, Pin::new(PortId::H, 4)),
    (17, Pin::new(PortId::H, 5)),
    (18, Pin::new(PortId::H, 6)),
    (19, Pin::new(PortId::B, 0)),
    (20, Pin::new(PortId::B, 1)),
    (21, Pin::new(PortId::B, 2)),
    (22, Pin::new(PortId::B, 3)),
    (23, Pin::new(PortId::B, 4)),
    (24, Pin::new(PortId::B, 5)),
    (25, Pin::new(PortId::B, 6)),
    (26, Pin::new(PortId::B, 7)),
    (27, Pin::new(PortId::H, 7)),
    (28, Pin::new(PortId::G, 3)),
    (29, Pin::new(PortId::G, 4)),
    (35, Pin::new(PortId::L, 0)),
    (36, Pin::new(PortId::L, 1)),
    (37, Pin::new(PortId::L, 2)),
    (38, Pin::new(PortId::L, 3)),
    (39, Pin::new(PortId::L, 4)),
    (40, Pin::new(PortId::L, 5)),
    (41, Pin::new(PortId::L, 6)),
    (42, Pin::new(PortId::L, 7)),
    (43, Pin::new(PortId::D, 0)),
    (44, Pin::new(PortId::D, 1)),
    (45, Pin::new(PortId::D, 2)),
    (46, Pin::new(PortId::D, 3)),
    (47, Pin::new(PortId::D, 4)),
    (48, Pin::new(PortId::D, 5)),
    (49, Pin::new(PortId::D, 6)),
    (50, Pin::new(PortId::D, 7)),
    (51, Pin::new(PortId::G, 0)),
    (52, Pin::new(PortId::G, 1)),
    (53, Pin::new(PortId::C, 0)),
    (54, Pin::new(PortId::C, 1)),
    (55, Pin::new(PortId::C, 2)),
    (56, Pin::new(PortId::C, 3)),
    (57, Pin::new(PortId::C, 4)),
    (58, Pin::new(PortId::C, 5)),
    (59, Pin::new(PortId::C, 6)),
    (60, Pin::new(PortId::C, 7)),
    (63, Pin::new(PortId::J, 0)),
    (64, Pin::new(PortId::J, 1)),
    (65, Pin::new(PortId::J, 2)),
    (66, Pin::new(PortId::J, 3)),
    (67, Pin::new(PortId::J, 4)),
    (68, Pin::new(PortId::J, 5)),
    (69, Pin::new(PortId::J, 6)),
    (70, Pin::new(PortId::G, 2)),
    (71, Pin::new(PortId::A, 7)),
    (72, Pin::new(PortId::A, 6)),
    (73, Pin::new(PortId::A, 5)),
    (74, Pin::new(PortId::A, 4)),
    (75, Pin::new(PortId::A, 3)),
    (76, Pin::new(PortId::A, 2)),
    (77, Pin::new(PortId::A, 1)),
    (78, Pin::new(PortId::A, 0)),
    (79, Pin::new(PortId::J, 7)),
    (82, Pin::new(PortId::K, 7)),
    (83, Pin::new(PortId::K, 6)),
    (84, Pin::new(PortId::K, 5)),
    (85, Pin::new(PortId::K, 4)),
    (86, Pin::new(PortId::K, 3)),
    (87, Pin::new(PortId::K, 2)),
    (88, Pin::new(PortId::K, 1)),
    (89, Pin::new(PortId::K, 0)),
    (90, Pin::new(PortId::F, 7)),
    (91, Pin::new(PortId::F, 6)),
    (92, Pin::new(PortId::F, 5)),
    (93, Pin::new(PortId::F, 4)),
    (94, Pin::new(PortId::F, 3)),
    (95, Pin::new(PortId::F, 2)),
    (96, Pin::new(PortId::F, 1)),
    (97, Pin::new(PortId::F, 0)),
];

/// A package of a chip: where its pins are, and which of the silicon's come out.
#[derive(Debug)]
pub struct Package {
    /// Its name, as the datasheet's.
    pub name: &'static str,
    /// The I/O pins, each with its number: pin `k` of the [`Mcu`] and input `k` are the
    /// `k`-th.
    pub pins: &'static [(u8, Pin)],
    /// The number of the RESET pin, when it is not one of the I/O pins. It is then the
    /// [`Mcu`]'s pin after them.
    pub reset: Option<u8>,
    /// The pins that are only inputs of the ADC, each with its channel, after those of
    /// the I/O pins.
    pub analog: &'static [(u8, usize)],
    /// The supply pins, by number.
    pub supplies: &'static [(u8, &'static str)],
}

/// The ATmega328P in the 28-pin PDIP.
pub static PDIP28: Package = Package {
    name: "28-pin PDIP",
    pins: &PINOUT,
    reset: None,
    analog: &[],
    supplies: &SUPPLY_PINS,
};

/// The ATmega328P in the 32-pin TQFP, as an Arduino Nano has it.
pub static TQFP32: Package = Package {
    name: "32-pin TQFP",
    pins: &PINOUT_TQFP32,
    reset: None,
    analog: &[(19, 6), (22, 7)],
    supplies: &[
        (3, "GND"),
        (4, "VCC"),
        (5, "GND"),
        (6, "VCC"),
        (18, "AVCC"),
        (20, "AREF"),
        (21, "GND"),
    ],
};

/// The ATmega2560 in the 100-pin TQFP.
pub static TQFP100: Package = Package {
    name: "100-pin TQFP",
    pins: &PINOUT_2560,
    reset: Some(30),
    analog: &[],
    supplies: &[
        (10, "VCC"),
        (11, "GND"),
        (31, "VCC"),
        (32, "GND"),
        (61, "VCC"),
        (62, "GND"),
        (80, "VCC"),
        (81, "GND"),
        (98, "AREF"),
        (99, "GND"),
        (100, "AVCC"),
    ],
};

impl Package {
    /// How many pins the [`Mcu`] has: the I/O pins, and RESET when it is apart.
    pub fn mcu_pins(&self) -> usize {
        self.pins.len() + usize::from(self.reset.is_some())
    }

    /// The index of `pin` among its I/O pins, if it has it.
    pub fn index(&self, pin: Pin) -> Option<usize> {
        self.pins.iter().position(|&(_, p)| p == pin)
    }
}

/// The index of `pin` in [`PINOUT`], if it is one of the chip's.
pub fn pin_index(pin: Pin) -> Option<usize> {
    PINOUT.iter().position(|&(_, p)| p == pin)
}

/// Where an ATmega328P's supplies and pins are in a circuit.
#[derive(Debug, Clone, Copy)]
pub struct Nodes {
    /// VCC (DIP 7).
    pub vcc: NodeId,
    /// AVCC (DIP 20), which supplies PC3:0.
    pub avcc: NodeId,
    /// AREF (DIP 21): the ADC's external reference, only read (the 7g1 answer).
    pub aref: NodeId,
    /// GND (DIP 8 and 22).
    pub ground: NodeId,
    /// Each pin of [`PINOUT`], in its order.
    pub pins: [NodeId; 23],
}

/// Where a chip's supplies and pins are in a circuit, in any [`Package`].
#[derive(Debug, Clone)]
pub struct PackageNodes {
    /// VCC.
    pub vcc: NodeId,
    /// AVCC, which supplies the ADC and the pins beside it.
    pub avcc: NodeId,
    /// AREF: the ADC's external reference, only read.
    pub aref: NodeId,
    /// GND.
    pub ground: NodeId,
    /// Each of [`Package::pins`], then RESET when the package has it apart.
    pub pins: Vec<NodeId>,
    /// Each of [`Package::analog`].
    pub analog: Vec<NodeId>,
}

/// What holds the chip, or that it runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// A reset source is active.
    Held,
    /// Every source has let go; the program starts at `start`.
    Counting { start: Ticks },
    /// The program runs.
    Running,
}

/// What the reset logic does next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Event {
    Activate(Ticks, Source),
    Release(Ticks),
    Start(Ticks),
}

impl Event {
    fn at(self) -> Ticks {
        match self {
            Event::Activate(t, _) | Event::Release(t) | Event::Start(t) => t,
        }
    }
}

/// The ticks of `seconds` at `tick`: the first at or after it (a time within rounding of
/// a tick is that tick).
fn ticks_of(seconds: f64, tick: f64) -> Ticks {
    let x = seconds / tick;
    let nearest = x.round();
    if (x - nearest).abs() <= 1e-9 * x.max(1.0) {
        nearest as Ticks
    } else {
        x.ceil() as Ticks
    }
}

/// In [`AvrChip::indices`]: the package does not have the pin.
const NO_PIN: u8 = u8::MAX;

/// An ATmega328P: an [`AvrChip`] with that chip's core.
pub type Atmega328p = AvrChip<M328p>;

/// An ATmega2560: an [`AvrChip`] with that chip's core.
pub type Atmega2560 = AvrChip<M2560>;

/// An AVR chip: its program, clock and fuses, as a [`Mcu`] for
/// [`McuSystem`](simf_mcu::McuSystem).
///
/// It powers up held in reset. Its time is in ticks, half periods of the clock source;
/// its pins are its package's (for the 28-pin ATmega328P, [`PINOUT`]'s) and its inputs
/// those pins, then the power-on reset, the brown-out detector (there, [`POR_INPUT`] and
/// [`BOD_INPUT`]) and the analog comparator's comparisons. When the last reset source lets go, it waits the start-up its fuses
/// select, then runs its program. A reset tri-states its pins at once (the RESET pin
/// keeps its pull-up); a reset that falls inside an instruction acts at its end.
#[derive(Debug, Clone)]
pub struct AvrChip<M: Model> {
    core: Core<M>,
    package: &'static Package,
    /// [`Package::index`] of each port's pins ([`NO_PIN`] for one that does not come out).
    indices: [[u8; 8]; MAX_PORTS],
    setup: Setup,
    tick: f64,
    reset: ResetLogic,
    phase: Phase,
    /// Held in reset: the tick it has run to.
    now: Ticks,
    /// Where the reset sources' activations are not handled yet: running, the tick after
    /// the last instruction's start (one may act at the end of an instruction it fell
    /// in).
    checked: Ticks,
    /// The time-out in ticks, and the clock cycles after it.
    time_out: Ticks,
    start_cycles: Ticks,
    /// Whether it runs plain instructions back to back ([`AvrChip::set_fast`]).
    fast: bool,
}

impl Atmega328p {
    /// The chip in the 28-pin PDIP running `program`, as it powers up.
    pub fn new(program: &Program, config: Config) -> Result<Self, ConfigError> {
        Self::in_package(program, config, &PDIP28)
    }

    /// The chip in the 32-pin TQFP, with ADC6 and ADC7.
    pub fn tqfp(program: &Program, config: Config) -> Result<Self, ConfigError> {
        Self::in_package(program, config, &TQFP32)
    }

    /// As [`AvrChip::wiring_at`], in the 28-pin PDIP.
    ///
    /// # Panics
    ///
    /// If the chip is in another package.
    pub fn wiring(&self, name: &str, nodes: &Nodes) -> Wiring {
        self.wiring_at(
            name,
            &PackageNodes {
                vcc: nodes.vcc,
                avcc: nodes.avcc,
                aref: nodes.aref,
                ground: nodes.ground,
                pins: nodes.pins.to_vec(),
                analog: Vec::new(),
            },
        )
    }
}

impl Atmega2560 {
    /// The chip in the 100-pin TQFP running `program`, as it powers up. The program comes
    /// from [`Program::from_hex_in`] with [`FLASH_BYTES_2560`](crate::FLASH_BYTES_2560).
    pub fn new(program: &Program, config: Config) -> Result<Self, ConfigError> {
        Self::in_package(program, config, &TQFP100)
    }
}

impl<M: Model> AvrChip<M> {
    fn in_package(
        program: &Program,
        config: Config,
        package: &'static Package,
    ) -> Result<Self, ConfigError> {
        let setup = config.fuses.decode_for(&M::CHIP)?;
        let hz = config.clock;
        if !(hz.is_finite() && hz > 0.0) {
            return Err(ConfigError::Frequency(hz));
        }
        if let Some(nominal) = setup.source.nominal()
            && (hz - nominal).abs() > 1e-9 * nominal
        {
            return Err(ConfigError::Clock {
                source: setup.source,
                nominal,
                given: hz,
            });
        }
        let tosc = config.tosc;
        if !(tosc.is_finite() && tosc > 0.0) {
            return Err(ConfigError::TimerCrystal(tosc));
        }
        let tick = 0.5 / hz;
        // The timer oscillator shares its pins with the clock's crystal: it runs only
        // when the calibrated RC oscillator is the clock (§9.10), unless it has pins of
        // its own.
        let timer_oscillator = (setup.source == ClockSource::InternalRc || !M::CHIP.shared_pins)
            .then(|| TimerOscillator::new(2.0 * hz / tosc))
            .flatten();
        let mut masks = CoreSetup::masks::<M>();
        if M::CHIP.shared_pins {
            masks[M::CHIP.port(PortId::B)] &= !setup.source.pins();
            if setup.reset_pin {
                masks[M::CHIP.port(PortId::C)] &= !(1 << 6);
            }
        }
        let core_setup = CoreSetup {
            joined: true,
            masks,
            adc_inputs: M::CHIP.adc_pins.len() + package.analog.len(),
            reset_vector: setup.reset_vector,
            ckdiv8: setup.ckdiv8,
            timer_oscillator,
            wdton: setup.wdton,
            source: setup.source,
            wake_cycles: setup.start_up.from_power_down,
            bod: setup.bod.is_some(),
        };
        let mut core = Core::<M>::for_chip(program, core_setup);
        core.reset_flags(PORF, 0);
        core.set_clock_hz(hz);
        let reset = ResetLogic::new(
            setup.bod.map(|_| ticks_of(electrical::T_BOD, tick)),
            setup.reset_pin.then(|| ticks_of(electrical::T_RST, tick)),
        );
        let mut indices = [[NO_PIN; 8]; MAX_PORTS];
        for (k, &(_, pin)) in package.pins.iter().enumerate() {
            indices[M::CHIP.port(pin.port)][pin.bit as usize] = k as u8;
        }
        Ok(Self {
            core,
            package,
            indices,
            setup,
            tick,
            reset,
            phase: Phase::Held,
            now: 0,
            checked: 0,
            time_out: ticks_of(setup.start_up.time_out, tick),
            start_cycles: Ticks::from(setup.start_up.clock_cycles),
            fast: true,
        })
    }

    /// Whether it runs plain instructions back to back while nothing but the CPU can act
    /// (as it does unless told not to), and skips at each step what nothing has touched. It
    /// changes only the time a run takes: off, a run can be compared with one that has it on.
    pub fn set_fast(&mut self, on: bool) {
        self.fast = on;
        self.core.set_thorough(!on);
    }

    /// The CPU cycles run back to back ([`AvrChip::set_fast`]) since it was made: next
    /// to [`Core::cycle`], how much of a program goes the fast way.
    pub fn fast_cycles(&self) -> u64 {
        self.core.fast_cycles()
    }

    /// Its core: registers, memories, ports.
    pub fn core(&self) -> &Core<M> {
        &self.core
    }

    /// Loads the EEPROM's contents, as a programmer would before the chip runs
    /// ([`Core::load_eeprom`]).
    ///
    /// # Panics
    ///
    /// If `bytes` is not as long as its EEPROM.
    pub fn load_eeprom(&mut self, bytes: &[u8]) {
        self.core.load_eeprom(bytes);
    }

    /// What its fuses select.
    pub fn setup(&self) -> &Setup {
        &self.setup
    }

    /// Whether a reset holds it, or its start-up has not ended.
    pub fn is_in_reset(&self) -> bool {
        self.phase != Phase::Running
    }

    /// Its package.
    pub fn package(&self) -> &'static Package {
        self.package
    }

    /// The input of the power-on reset: VCC against VPOT, after the pins.
    fn por_input(&self) -> usize {
        self.package.mcu_pins()
    }

    /// The input of the brown-out detector.
    fn bod_input(&self) -> usize {
        self.por_input() + 1
    }

    /// The analog comparator's inputs: its comparisons, each of AIN0 and the bandgap
    /// against AIN1 and each input of the ADC.
    fn compare_inputs(&self) -> std::ops::Range<usize> {
        let first = self.bod_input() + 1;
        first..first + 2 * (self.adc_inputs() + 1)
    }

    /// How many inputs the ADC has in this package.
    fn adc_inputs(&self) -> usize {
        M::CHIP.adc_pins.len() + self.package.analog.len()
    }

    /// The [`Mcu`]'s RESET pin, unless the fuses make it an I/O pin.
    fn reset_index(&self) -> Option<usize> {
        if self.package.reset.is_some() {
            return Some(self.package.pins.len());
        }
        self.setup.reset_pin.then(|| self.index(Pin::c(6)))
    }

    /// The index of a pin that every package of the chip has.
    fn index(&self, pin: Pin) -> usize {
        self.package.index(pin).expect("a pin of the chip")
    }

    /// The tick its program starts at when the last reset source lets go at `release`:
    /// the time-out, from a rising edge of the clock source (the even ticks), then the
    /// start-up's clock cycles.
    fn start_after(&self, release: Ticks) -> Ticks {
        ((release + self.time_out + 1) & !1) + 2 * self.start_cycles
    }

    /// Its wiring in a circuit, as `name`, at `nodes`: VCC's pins, AVCC's and,
    /// unless RSTDISBL is programmed, the RESET pin's, each a domain with its electrical
    /// values; the inputs its pins, the power-on reset and the BOD (when on) on VCC.
    /// The pins an oscillator takes read nothing.
    ///
    /// # Panics
    ///
    /// If `nodes` does not have a node for each pin of the package.
    pub fn wiring_at(&self, name: &str, nodes: &PackageNodes) -> Wiring {
        assert_eq!(nodes.pins.len(), self.package.mcu_pins());
        assert_eq!(nodes.analog.len(), self.package.analog.len());
        let reset = self.reset_index();
        let io = Arc::new(M::CHIP.io_pins);
        let mut domains = vec![
            Domain {
                device: format!("{name} VCC pins"),
                supply: nodes.vcc,
                electrical: io.clone(),
                range: None,
            },
            Domain {
                device: format!("{name} AVCC pins"),
                supply: nodes.avcc,
                electrical: io,
                range: None,
            },
        ];
        if reset.is_some() {
            domains.push(Domain {
                device: format!("{name} RESET pin"),
                supply: nodes.vcc,
                electrical: Arc::new(M::CHIP.reset_pin),
                range: None,
            });
        }
        let taken = if M::CHIP.shared_pins {
            self.setup.source.pins()
        } else {
            0
        };
        let (avcc_port, avcc_pins) = M::CHIP.avcc_pins;
        let io_pin = |k: usize| self.package.pins.get(k).map(|&(_, pin)| pin);
        let pins = nodes.pins.iter().enumerate();
        let pins = pins
            .map(|(k, &node)| {
                let on_avcc = io_pin(k).is_some_and(|pin| {
                    M::CHIP.port(pin.port) == avcc_port && avcc_pins & 1 << pin.bit != 0
                });
                let domain = if Some(k) == reset {
                    2
                } else {
                    usize::from(on_avcc)
                };
                (node, domain)
            })
            .collect();
        let mut inputs: Vec<Option<Input>> = (0..nodes.pins.len())
            .map(|k| {
                let oscillator = |pin: Pin| pin.port == PortId::B && taken & 1 << pin.bit != 0;
                (!io_pin(k).is_some_and(oscillator)).then_some(Input::Pin(k))
            })
            .collect();
        let (rising, falling) = electrical::POR;
        inputs.push(Some(Input::Level {
            node: nodes.vcc,
            rising,
            falling,
        }));
        // The ATmega2560's BOD monitors AVCC (DS40002211A §12.2).
        let monitored = if M::CHIP.shared_pins {
            nodes.vcc
        } else {
            nodes.avcc
        };
        inputs.push(self.setup.bod.map(|(rising, falling)| Input::Level {
            node: monitored,
            rising,
            falling,
        }));
        // The comparator's comparisons, each with its propagation delay on VCC.
        let delay = Delay {
            domain: 0,
            points: electrical::COMPARATOR_DELAY,
        };
        let adc: Vec<NodeId> = M::CHIP
            .adc_pins
            .iter()
            .map(|&pin| nodes.pins[self.index(pin)])
            .chain(nodes.analog.iter().copied())
            .collect();
        let [ain0, ain1] = M::CHIP.ain.map(|pin| nodes.pins[self.index(pin)]);
        for plus in [Probe::Node(ain0), Probe::Volts(analog::BANDGAP)] {
            for &minus in std::iter::once(&ain1).chain(&adc) {
                inputs.push(Some(Input::Compare {
                    plus,
                    minus: Probe::Node(minus),
                    delay: Some(delay),
                }));
            }
        }
        let mut analog = adc;
        analog.extend([nodes.aref, nodes.avcc]);
        Wiring {
            name: name.to_string(),
            ground: nodes.ground,
            domains,
            pins,
            inputs,
            analog,
        }
    }

    /// What input `input` is: a pin of the core, a reset source, or nothing.
    fn input(&self, input: usize) -> Option<Result<Pin, Source>> {
        if input == self.por_input() {
            Some(Err(Source::PowerOn))
        } else if input == self.bod_input() {
            let on = self.reset.has(Source::BrownOut);
            on.then_some(Err(Source::BrownOut))
        } else if Some(input) == self.reset_index() {
            Some(Err(Source::External))
        } else {
            self.package.pins.get(input).map(|&(_, pin)| Ok(pin))
        }
    }

    /// The reset logic's next event from `now`, in the phase it is in.
    fn next_event(&self) -> Option<Event> {
        let activation = self
            .reset
            .next_activation(self.checked, self.core.bod_off())
            .map(|(t, s)| Event::Activate(t, s));
        let other = match self.phase {
            Phase::Held => self.reset.release(self.now).map(Event::Release),
            Phase::Counting { start } => Some(Event::Start(start)),
            Phase::Running => None,
        };
        // A source that becomes active as the program would start holds it.
        match (activation, other) {
            (Some(a), Some(o)) => Some(if a.at() <= o.at() { a } else { o }),
            (a, o) => a.or(o),
        }
    }

    /// `source` becomes active at `at`: MCUSR's flags (§11.9.1). A power-on reset sets
    /// PORF and clears the others; another sets its own, unless the power-on reset is
    /// active then.
    fn flag(&mut self, source: Source, at: Ticks) {
        const BORF: u8 = 1 << 2;
        const EXTRF: u8 = 1 << 1;
        const OTHERS: u8 = 0b1110;
        match source {
            Source::PowerOn => self.core.reset_flags(PORF, OTHERS),
            _ if self.reset.is_active(Source::PowerOn, at) => {}
            Source::BrownOut => self.core.reset_flags(BORF, 0),
            Source::External => self.core.reset_flags(EXTRF, 0),
        }
    }

    /// The sources that become active from `checked` to `to`, a reset at `at`: a
    /// power-on reset among them clears the memories (`core_reset` resets the core
    /// anyway, as when it runs), then each sets its flag. Returns whether there were any,
    /// or the error of a power-on reset during an EEPROM write.
    #[inline]
    fn activate(&mut self, to: Ticks, at: Ticks, core_reset: bool) -> Result<bool, AvrError> {
        if self.reset.is_still() {
            return Ok(false);
        }
        self.activate_moving(to, at, core_reset)
    }

    /// [`AvrChip::activate`] with an input of the reset logic that changes.
    fn activate_moving(
        &mut self,
        to: Ticks,
        at: Ticks,
        core_reset: bool,
    ) -> Result<bool, AvrError> {
        let found = self
            .reset
            .activations(self.checked, to, self.core.bod_off());
        if found.is_empty() {
            return Ok(false);
        }
        let power_on = found.iter().any(|&(_, s)| s == Source::PowerOn);
        if power_on || core_reset {
            self.core.internal_reset(at, power_on);
            if let Some(e) = self.core.take_fault() {
                return Err(e);
            }
        }
        for (t, source) in found {
            self.flag(source, t);
        }
        self.checked = to + 1;
        self.phase = Phase::Held;
        self.now = at;
        Ok(true)
    }

    /// The watchdog's time-out resets the chip at `at`, the end of the instruction it
    /// fell in (§11.6): the core reset (not a power-on reset), WDRF set (unless the
    /// power-on reset is active), then a pulse of one clock cycle, from whose end the
    /// start-up counts as from a reset source letting go (Figure 11-6).
    fn watchdog_reset(&mut self, at: Ticks) {
        self.core.internal_reset(at, false);
        if !self.reset.is_active(Source::PowerOn, at) {
            self.core.reset_flags(WDRF, 0);
        }
        self.phase = Phase::Counting {
            start: self.start_after(at + 2),
        };
        self.now = at;
    }

    /// Handles the reset logic's events before `until`, while held in reset; returns
    /// whether the program started.
    fn run_reset(&mut self, until: Ticks) -> Result<bool, AvrError> {
        while let Some(event) = self.next_event() {
            if event.at() >= until {
                break;
            }
            self.now = event.at();
            match event {
                Event::Activate(at, _) => {
                    self.activate(at, at, false)?;
                }
                Event::Release(at) => {
                    self.phase = Phase::Counting {
                        start: self.start_after(at),
                    };
                }
                Event::Start(t0) => {
                    self.core.start(t0);
                    self.phase = Phase::Running;
                    self.checked = t0;
                    return Ok(true);
                }
            }
        }
        self.now = until.max(self.now);
        // The program's first instruction reads the pins at the falling edge before it,
        // a cycle of the clock as divided at reset before its start (which is at or
        // after now): keep what may change from there.
        let division = if self.setup.ckdiv8 { 8 } else { 1 };
        self.core
            .forget_inputs_before(self.now.saturating_sub(division));
        self.reset.forget_before(self.now);
        Ok(false)
    }
}

impl<M: Model> AvrChip<M> {
    /// As [`Mcu::next_step`].
    pub(crate) fn next_step_here(&self) -> Option<Ticks> {
        match self.phase {
            Phase::Running if self.core.is_sleeping() => {
                let reset = self
                    .reset
                    .next_activation(self.checked, self.core.bod_off())
                    .map(|(t, _)| t);
                match (self.core.next_while_asleep(), reset) {
                    (Some(a), Some(b)) => Some(a.min(b)),
                    (a, b) => a.or(b),
                }
            }
            Phase::Running => Some(self.core.ticks()),
            _ => {
                // (An error on the way is the run's to report.)
                let mut copy = self.clone();
                matches!(copy.run_reset(Ticks::MAX), Ok(true)).then(|| copy.core.ticks())
            }
        }
    }

    /// As [`Mcu::run`].
    pub(crate) fn run_here(&mut self, until: Ticks) -> Result<(), AvrError> {
        if self.phase == Phase::Running {
            self.reset.forget_before(self.checked);
        }
        loop {
            if self.phase != Phase::Running {
                if !self.run_reset(until)? {
                    return Ok(());
                }
                continue;
            }
            // A reset due by now: one that came during the last instruction acts at its
            // end.
            let now = self.core.ticks();
            if self.activate(now, now, true)? {
                if self.core.has_changes() {
                    return Ok(());
                }
                continue;
            }
            // The ADC's sample whose voltages it has not been given: it waits for the
            // scheduler to give them.
            if self.core.sample_blocked() {
                return Ok(());
            }
            if self.core.is_sleeping() {
                let reset = self
                    .reset
                    .next_activation(self.checked, self.core.bod_off())
                    .map(|(t, _)| t);
                let limit = reset.map_or(until, |r| r.min(until));
                let woke = self.core.wait(limit);
                self.checked = self.core.ticks();
                // An error found as time passed (TOSC1's edges too fast, a reserved
                // setting latched): the run stops with it.
                if let Some(e) = self.core.take_fault() {
                    return Err(e);
                }
                if self.core.take_watchdog_reset().is_some() {
                    // The watchdog's time-out, where the wait stopped.
                    self.watchdog_reset(self.core.ticks());
                    if self.core.has_changes() {
                        return Ok(());
                    }
                    continue;
                }
                if self.core.sample_blocked() {
                    return Ok(());
                }
                if self.core.has_changes() {
                    // A timer changed a pin as it slept.
                    return Ok(());
                }
                if !woke {
                    if limit < until {
                        // The reset's moment.
                        continue;
                    }
                    return Ok(());
                }
                // Woken where the CPU clock runs again: a reset due there acts first (the
                // BOD turned off by BODS is on again there, C8).
                let now = self.core.ticks();
                if self.activate(now, now, true)? {
                    if self.core.has_changes() {
                        return Ok(());
                    }
                    continue;
                }
            } else if now >= until {
                return Ok(());
            }
            if self.fast {
                let reset = self
                    .reset
                    .next_activation(self.checked, self.core.bod_off())
                    .map_or(Ticks::MAX, |(t, _)| t);
                let ran = self.core.run_fast(until, reset)?;
                if let Some(last) = ran.last {
                    // As after a step.
                    self.checked = last + 1;
                }
                if !ran.step {
                    let end = self.core.ticks();
                    self.activate(end, end, true)?;
                    if self.core.has_changes() {
                        return Ok(());
                    }
                    continue;
                }
            }
            let start = self.core.ticks();
            if self.core.step_here()? == Step::Reset {
                // The watchdog's time-out, seen as this step began: the core did nothing.
                self.core.take_watchdog_reset();
                self.watchdog_reset(start);
                if self.core.has_changes() {
                    return Ok(());
                }
                continue;
            }
            self.checked = start + 1;
            let end = self.core.ticks();
            self.activate(end, end, true)?;
            if self.core.has_changes() {
                return Ok(());
            }
        }
    }
}

impl<M: Model> Mcu for AvrChip<M> {
    type Error = AvrError;

    fn tick(&self) -> f64 {
        self.tick
    }

    fn cycle(&self) -> Ticks {
        // Undivided: the shortest period a prescaler allows.
        2
    }

    fn pins(&self) -> usize {
        self.package.mcu_pins()
    }

    fn inputs(&self) -> usize {
        self.compare_inputs().end
    }

    fn now(&self) -> Ticks {
        match self.phase {
            Phase::Running => self.core.ticks(),
            _ => self.now,
        }
    }

    fn earliest_input(&self) -> Ticks {
        match self.phase {
            Phase::Running => self.core.sampled(),
            _ => self.now,
        }
    }

    fn next_step(&self) -> Option<Ticks> {
        M::next_step(self)
    }

    fn run(&mut self, until: Ticks) -> Result<(), AvrError> {
        M::run(self, until).map_err(|error| {
            if M::CHIP.name == M328p::CHIP.name {
                error
            } else {
                AvrError::In {
                    chip: M::CHIP.name,
                    ramend: M::CHIP.ramend,
                    error: Box::new(error),
                }
            }
        })
    }
    fn set_initial_input(&mut self, input: usize, high: bool) {
        let compares = self.compare_inputs();
        if compares.contains(&input) {
            self.core.set_initial_compare(input - compares.start, high);
            return;
        }
        match self.input(input) {
            Some(Ok(pin)) => self.core.set_initial_input(pin, high),
            Some(Err(source)) => self.reset.set_initial(source, high),
            None => {}
        }
    }

    fn set_input(&mut self, input: usize, high: bool, at: Ticks) {
        let compares = self.compare_inputs();
        if compares.contains(&input) {
            self.core.set_compare(input - compares.start, high, at);
            return;
        }
        match self.input(input) {
            Some(Ok(pin)) => self.core.set_input(pin, high, at),
            Some(Err(source)) => self.reset.set(source, high, at),
            None => {}
        }
    }

    fn take_changes(&mut self, out: &mut Vec<Change>) {
        let first = out.len();
        let indices = &self.indices;
        self.core.drain_changes(|c: PinChange| {
            let index = indices[M::CHIP.port(c.pin.port)][c.pin.bit as usize];
            if index != NO_PIN {
                out.push(Change {
                    ticks: c.ticks,
                    pin: usize::from(index),
                    drive: c.drive,
                });
            }
        });
        out[first..].sort_by_key(|c| (c.ticks, c.pin));
    }

    fn take_warnings(&mut self, out: &mut Vec<(Ticks, String)>) {
        out.extend(self.core.take_warnings().into_iter().map(|w| {
            let words = format!("the program {w}");
            // The words cite the ATmega328P's datasheet.
            if M::CHIP.name == M328p::CHIP.name {
                (w.ticks(), words)
            } else {
                (w.ticks(), without_references(&words))
            }
        }));
    }

    fn take_events(&mut self, out: &mut Vec<(Ticks, String)>) {
        out.append(&mut self.core.take_events());
    }

    fn sample_needed(&self) -> Option<Ticks> {
        match self.phase {
            Phase::Running => self.core.sample_needed(),
            _ => None,
        }
    }

    fn set_sample(&mut self, at: Ticks, volts: &[f64]) {
        self.core.set_sample(at, volts);
    }

    fn drive(&self, pin: usize) -> Drive {
        if Some(pin) == self.reset_index() {
            Drive::Input { pull_up: true }
        } else {
            self.core.drive(self.package.pins[pin].1)
        }
    }
}
