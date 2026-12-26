//! What sets one AVR chip of SimF apart from another: its memories, its ports, which
//! peripherals it has, and their pins, registers and interrupt vectors.
//!
//! The core ([`crate::Core`]) is compiled once for each chip, with that chip's
//! [`Chip`] as a constant: one source, and each chip pays only for what it has.
//!
//! The ATmega328P's numbers are from DS40002061B; the ATmega2560's from DS40002211A
//! (Register Summary §33, Table 14-1 for the vectors, §13 for the pins).

use std::fmt::Debug;
use std::ops::IndexMut;

use simf_mcu::Electrical;

use crate::electrical;
use crate::port::{Pin, PortId};
use crate::registers::{self, Register};
use crate::timer::{self, Spec};
use crate::usart::{self, Unit};
use crate::{AvrChip, AvrError, Core, Step, Ticks};

/// A fixed number of `T`s: one a port, a timer, a USART.
pub trait List<T>: IndexMut<usize, Output = T> + Clone + Debug + Send + Sync {
    /// Each item from its index.
    fn from_fn(item: impl FnMut(usize) -> T) -> Self;
    /// All of them.
    fn all(&self) -> &[T];
    /// All of them, to change.
    fn all_mut(&mut self) -> &mut [T];
}

impl<T: Clone + Debug + Send + Sync, const N: usize> List<T> for [T; N] {
    fn from_fn(item: impl FnMut(usize) -> T) -> Self {
        std::array::from_fn(item)
    }

    fn all(&self) -> &[T] {
        self
    }

    fn all_mut(&mut self) -> &mut [T] {
        self
    }
}

/// A program address in words, as wide as the chip's program counter needs.
pub trait Word: Copy + Debug + Eq {
    /// From 32 bits; those the type does not have are dropped.
    fn from_u32(word: u32) -> Self;
    /// As 32 bits.
    fn to_u32(self) -> u32;
}

impl Word for u16 {
    fn from_u32(word: u32) -> Self {
        word as u16
    }

    fn to_u32(self) -> u32 {
        self.into()
    }
}

impl Word for u32 {
    fn from_u32(word: u32) -> Self {
        word
    }

    fn to_u32(self) -> u32 {
        self
    }
}

/// Pins of one port whose changes one PCMSK register enables.
#[derive(Debug)]
pub(crate) struct PinChanges {
    /// The PCICR and PCIFR bit, and the PCMSK register's number.
    pub(crate) group: usize,
    /// The port's index, its pins, and how far left they go to their PCMSK bits.
    pub(crate) port: usize,
    pub(crate) pins: u8,
    pub(crate) shift: u8,
}

impl PinChanges {
    /// The port's pins that the PCMSK value `mask` enables.
    pub(crate) fn enabled(&self, mask: u8) -> u8 {
        mask >> self.shift & self.pins
    }
}

/// A digital input disable register: its bits `bits` are the pins of the port with index
/// `port` that are `shift` places to the left.
#[derive(Debug)]
pub(crate) struct Didr {
    pub(crate) address: u16,
    pub(crate) bits: u8,
    pub(crate) port: usize,
    pub(crate) shift: u8,
}

/// The interrupt vectors that are the core's to know (the timers' are in their
/// [`Spec`], the USARTs' in their [`Unit`]), numbered from 0 at the reset: vector k is at
/// word 2k. INTn is vector 1 + n.
#[derive(Debug)]
pub(crate) struct Vectors {
    pub(crate) pin_change_0: usize,
    pub(crate) watchdog: usize,
    pub(crate) spi: usize,
    pub(crate) adc: usize,
    pub(crate) eeprom: usize,
    pub(crate) comparator: usize,
    pub(crate) twi: usize,
    /// How many there are, the reset's included.
    pub(crate) count: usize,
}

/// SPI's pins.
#[derive(Debug)]
pub(crate) struct SpiPins {
    pub(crate) ss: Pin,
    pub(crate) sck: Pin,
    pub(crate) mosi: Pin,
    pub(crate) miso: Pin,
}

/// TWI's pins.
#[derive(Debug)]
pub(crate) struct TwiPins {
    pub(crate) sda: Pin,
    pub(crate) scl: Pin,
}

/// A chip's description.
#[derive(Debug)]
pub struct Chip {
    /// The datasheet's name.
    pub(crate) name: &'static str,
    /// Its flash and EEPROM, in bytes.
    pub(crate) flash_bytes: usize,
    pub(crate) eeprom_bytes: usize,
    /// The first and the last SRAM address.
    pub(crate) sram_start: u16,
    pub(crate) ramend: u16,
    /// Its program counter needs three bytes on the stack: calls, returns and interrupts
    /// take a cycle more, and it has ELPM, EIJMP and EICALL with RAMPZ and EIND.
    pub(crate) long_pc: bool,
    /// Its ports, in alphabetical order with no gap from the first, and each one's I/O
    /// pins. The first `low_ports` have their registers from PINx at data address
    /// `first_port` on, three a port; the others from 0x100 on.
    pub(crate) ports: &'static [PortId],
    pub(crate) port_pins: &'static [u8],
    pub(crate) first_port: u16,
    pub(crate) low_ports: usize,
    /// INT0, INT1, ...: the port's index and the bit of each.
    pub(crate) external: &'static [(usize, u8)],
    /// The rising edges from the falling edge that latches INTn's change to its flag's.
    pub(crate) external_edges: &'static [u64],
    pub(crate) pin_changes: &'static [PinChanges],
    pub(crate) vectors: Vectors,
    pub(crate) timers: &'static [&'static Spec],
    pub(crate) usarts: &'static [&'static Unit],
    /// TOSC1: the port's index and the bit.
    pub(crate) tosc1: (usize, u8),
    /// TOSC2's bit in the same port.
    pub(crate) tosc2: u8,
    /// MCUCR has BODS and BODSE, which turn the BOD off while asleep; otherwise it has
    /// JTD.
    pub(crate) bod_sleep: bool,
    /// The pin of the output compare modulator, which joins OC0A and OC1C: the port's index
    /// and the bit.
    pub(crate) modulated: Option<(usize, u8)>,
    pub(crate) spi: &'static SpiPins,
    pub(crate) twi: &'static TwiPins,
    /// The ADC's single-ended inputs of the silicon, ADC0 on.
    pub(crate) adc_channels: usize,
    /// It selects them with MUX5 (in ADCSRB) too, and has the 2.56 V reference.
    pub(crate) wide_mux: bool,
    pub(crate) didr: &'static [Didr],
    /// The bits PRR (PRR0) and, 8 places to the left, PRR1 have.
    pub(crate) power_bits: u16,
    /// The comparator's AIN0 and AIN1, and the ADC inputs that are I/O pins too.
    pub(crate) ain: [Pin; 2],
    pub(crate) adc_pins: &'static [Pin],
    /// PC6 can be the RESET pin and PB7:6 the crystal's, as the fuses select; otherwise
    /// they have pins of their own.
    pub(crate) shared_pins: bool,
    /// The port's index and the pins that AVCC supplies.
    pub(crate) avcc_pins: (usize, u8),
    /// The boot section's start in words, by BOOTSZ1:0.
    pub(crate) boot: [u32; 4],
    /// The electrical values of an I/O pin and of the RESET pin at a supply, and the
    /// brown-out thresholds by BODLEVEL2:0.
    pub(crate) io_pins: fn(f64) -> Electrical,
    pub(crate) reset_pin: fn(f64) -> Electrical,
    pub(crate) bod: fn(u8) -> Option<(f64, f64)>,
    /// Its registers that SimF does not model, by address, and its reserved addresses
    /// (first and last of each run).
    pub(crate) unmodeled: &'static [Register],
    pub(crate) reserved: &'static [(u16, u16)],
}

impl Chip {
    /// The index of `port` among its ports.
    pub(crate) const fn port(&self, port: PortId) -> usize {
        port as usize - self.ports[0] as usize
    }

    /// The port and register (0 PIN, 1 DDR, 2 PORT) at a data address, if it is one.
    pub(crate) fn port_register(&self, address: u16) -> Option<(usize, u16)> {
        let low = self.first_port..self.first_port + 3 * self.low_ports as u16;
        if low.contains(&address) {
            let at = address - self.first_port;
            return Some(((at / 3) as usize, at % 3));
        }
        let high = 0x100..0x100 + 3 * (self.ports.len() - self.low_ports) as u16;
        high.contains(&address).then(|| {
            let at = address - 0x100;
            (self.low_ports + (at / 3) as usize, at % 3)
        })
    }

    /// The unmodeled register at data address `address`, if there is one.
    pub(crate) fn unmodeled(&self, address: u16) -> Option<&'static Register> {
        self.unmodeled.iter().find(|r| r.address == address)
    }

    /// Whether data address `address` is reserved: no register is there.
    pub(crate) fn is_reserved(&self, address: u16) -> bool {
        self.reserved
            .iter()
            .any(|&(first, last)| (first..=last).contains(&address))
    }
}

/// A chip the core is compiled for.
pub trait Model: Copy + Debug + Send + Sync + 'static {
    /// Its description.
    #[doc(hidden)]
    const CHIP: Chip;
    /// A program address.
    type Pc: Word;
    /// Its data space: one byte an address.
    type Data: List<u8>;
    /// One item for each of its ports, timers and USARTs.
    type PerPort<T: Clone + Debug + Send + Sync>: List<T>;
    /// See [`Model::PerPort`].
    type PerTimer<T: Clone + Debug + Send + Sync>: List<T>;
    /// See [`Model::PerPort`].
    type PerUsart<T: Clone + Debug + Send + Sync>: List<T>;

    // What the chip spends its time in, for this chip. The core's functions are generic,
    // so each crate that calls one would compile it again, with that crate's settings and
    // without what is inlined here; through these they are compiled in this crate, once
    // for each chip.
    /// [`Core::step`].
    #[doc(hidden)]
    fn step(core: &mut Core<Self>) -> Result<Step, AvrError>;
    /// [`Mcu::run`](simf_mcu::Mcu::run).
    #[doc(hidden)]
    fn run(chip: &mut AvrChip<Self>, until: Ticks) -> Result<(), AvrError>;
    /// [`Mcu::next_step`](simf_mcu::Mcu::next_step).
    #[doc(hidden)]
    fn next_step(chip: &AvrChip<Self>) -> Option<Ticks>;
}

/// The functions of [`Model`] that are compiled here, for one chip.
macro_rules! compiled_here {
    () => {
        fn step(core: &mut Core<Self>) -> Result<Step, AvrError> {
            core.step_here()
        }

        fn run(chip: &mut AvrChip<Self>, until: Ticks) -> Result<(), AvrError> {
            chip.run_here(until)
        }

        fn next_step(chip: &AvrChip<Self>) -> Option<Ticks> {
            chip.next_step_here()
        }
    };
}

/// The ATmega328P.
#[derive(Debug, Clone, Copy)]
pub struct M328p;

impl Model for M328p {
    const CHIP: Chip = Chip {
        name: "ATmega328P",
        flash_bytes: 32 * 1024,
        eeprom_bytes: 1024,
        sram_start: 0x100,
        ramend: 0x08ff,
        long_pc: false,
        ports: &[PortId::B, PortId::C, PortId::D],
        port_pins: &[0xff, 0x7f, 0xff],
        first_port: 0x23,
        low_ports: 3,
        external: &[(2, 2), (2, 3)],
        // The datasheet gives no figure: as a pin change's (Figure 13-1).
        external_edges: &[3, 3],
        pin_changes: &[
            PinChanges {
                group: 0,
                port: 0,
                pins: 0xff,
                shift: 0,
            },
            PinChanges {
                group: 1,
                port: 1,
                pins: 0xff,
                shift: 0,
            },
            PinChanges {
                group: 2,
                port: 2,
                pins: 0xff,
                shift: 0,
            },
        ],
        // Table 12-6.
        vectors: Vectors {
            pin_change_0: 3,
            watchdog: 6,
            spi: 17,
            adc: 21,
            eeprom: 22,
            comparator: 23,
            twi: 24,
            count: 26,
        },
        timers: &[&timer::TIMER0, &timer::TIMER1, &timer::TIMER2],
        usarts: &[&usart::USART0],
        tosc1: (0, 6),
        tosc2: 7,
        bod_sleep: true,
        modulated: None,
        spi: &SpiPins {
            ss: Pin::b(2),
            sck: Pin::b(5),
            mosi: Pin::b(3),
            miso: Pin::b(4),
        },
        twi: &TwiPins {
            sda: Pin::c(4),
            scl: Pin::c(5),
        },
        adc_channels: 8,
        wide_mux: false,
        // DIDR0's ADC5D:0 for PC5:0 (§24.9.5), DIDR1's AIN1D:0 for PD7:6 (§23.3.3).
        didr: &[
            Didr {
                address: 0x7e,
                bits: 0x3f,
                port: 1,
                shift: 0,
            },
            Didr {
                address: 0x7f,
                bits: 0x03,
                port: 2,
                shift: 6,
            },
        ],
        power_bits: 0x00ef,
        ain: [Pin::d(6), Pin::d(7)],
        adc_pins: &[
            Pin::c(0),
            Pin::c(1),
            Pin::c(2),
            Pin::c(3),
            Pin::c(4),
            Pin::c(5),
        ],
        shared_pins: true,
        avcc_pins: (1, 0x0f),
        // Table 27-13.
        boot: [0x3800, 0x3c00, 0x3e00, 0x3f00],
        io_pins: electrical::io_pins,
        reset_pin: electrical::reset_pin,
        bod: electrical::bod,
        unmodeled: &registers::UNMODELED,
        reserved: &registers::RESERVED_328P,
    };
    type Pc = u16;
    type Data = [u8; 0x900];
    type PerPort<T: Clone + Debug + Send + Sync> = [T; 3];
    type PerTimer<T: Clone + Debug + Send + Sync> = [T; 3];
    type PerUsart<T: Clone + Debug + Send + Sync> = [T; 1];

    compiled_here!();
}

/// The ATmega2560.
#[derive(Debug, Clone, Copy)]
pub struct M2560;

impl Model for M2560 {
    const CHIP: Chip = Chip {
        name: "ATmega2560",
        flash_bytes: 256 * 1024,
        eeprom_bytes: 4096,
        sram_start: 0x200,
        ramend: 0x21ff,
        long_pc: true,
        ports: &[
            PortId::A,
            PortId::B,
            PortId::C,
            PortId::D,
            PortId::E,
            PortId::F,
            PortId::G,
            PortId::H,
            PortId::J,
            PortId::K,
            PortId::L,
        ],
        // Port G has six pins.
        port_pins: &[
            0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x3f, 0xff, 0xff, 0xff, 0xff,
        ],
        first_port: 0x20,
        low_ports: 7,
        // INT3:0 on PD3:0, INT7:4 on PE7:4.
        external: &[
            (3, 0),
            (3, 1),
            (3, 2),
            (3, 3),
            (4, 4),
            (4, 5),
            (4, 6),
            (4, 7),
        ],
        // Measured on a board, against a pin change's three (the datasheet gives no figure;
        // §15 says that INT3:0's edges are detected asynchronously and INT7:4's are not).
        external_edges: &[2, 2, 2, 2, 1, 1, 1, 1],
        // PCINT7:0 on port B; PCINT8 on PE0 and PCINT15:9 on PJ6:0; PCINT23:16 on port K.
        pin_changes: &[
            PinChanges {
                group: 0,
                port: 1,
                pins: 0xff,
                shift: 0,
            },
            PinChanges {
                group: 1,
                port: 4,
                pins: 0x01,
                shift: 0,
            },
            PinChanges {
                group: 1,
                port: 8,
                pins: 0x7f,
                shift: 1,
            },
            PinChanges {
                group: 2,
                port: 9,
                pins: 0xff,
                shift: 0,
            },
        ],
        // Table 14-1, whose "Vector No." counts from 1.
        vectors: Vectors {
            pin_change_0: 9,
            watchdog: 12,
            spi: 24,
            adc: 29,
            eeprom: 30,
            comparator: 28,
            twi: 39,
            count: 57,
        },
        timers: &[
            &timer::MEGA_TIMER0,
            &timer::MEGA_TIMER1,
            &timer::MEGA_TIMER2,
            &timer::MEGA_TIMER3,
            &timer::MEGA_TIMER4,
            &timer::MEGA_TIMER5,
        ],
        usarts: &[
            &usart::MEGA_USART0,
            &usart::MEGA_USART1,
            &usart::MEGA_USART2,
            &usart::MEGA_USART3,
        ],
        tosc1: (6, 4),
        tosc2: 3,
        bod_sleep: false,
        modulated: Some((1, 7)),
        spi: &SpiPins {
            ss: Pin::b(0),
            sck: Pin::b(1),
            mosi: Pin::b(2),
            miso: Pin::b(3),
        },
        twi: &TwiPins {
            sda: Pin::d(1),
            scl: Pin::d(0),
        },
        adc_channels: 16,
        wide_mux: true,
        // DIDR2 for ADC15:8 (port K), DIDR0 for ADC7:0 (port F), DIDR1 for AIN1:0
        // (PE3:2).
        didr: &[
            Didr {
                address: 0x7d,
                bits: 0xff,
                port: 9,
                shift: 0,
            },
            Didr {
                address: 0x7e,
                bits: 0xff,
                port: 5,
                shift: 0,
            },
            Didr {
                address: 0x7f,
                bits: 0x03,
                port: 4,
                shift: 2,
            },
        ],
        power_bits: 0x3fef,
        ain: [Pin::new(PortId::E, 2), Pin::new(PortId::E, 3)],
        adc_pins: &[
            Pin::new(PortId::F, 0),
            Pin::new(PortId::F, 1),
            Pin::new(PortId::F, 2),
            Pin::new(PortId::F, 3),
            Pin::new(PortId::F, 4),
            Pin::new(PortId::F, 5),
            Pin::new(PortId::F, 6),
            Pin::new(PortId::F, 7),
            Pin::new(PortId::K, 0),
            Pin::new(PortId::K, 1),
            Pin::new(PortId::K, 2),
            Pin::new(PortId::K, 3),
            Pin::new(PortId::K, 4),
            Pin::new(PortId::K, 5),
            Pin::new(PortId::K, 6),
            Pin::new(PortId::K, 7),
        ],
        shared_pins: false,
        avcc_pins: (5, 0xff),
        // Table 29-13 (4096, 2048, 1024 and 512 words).
        boot: [0x1f000, 0x1f800, 0x1fc00, 0x1fe00],
        io_pins: electrical::mega::io_pins,
        reset_pin: electrical::mega::reset_pin,
        bod: electrical::mega::bod,
        unmodeled: &registers::UNMODELED_2560,
        reserved: &registers::RESERVED_2560,
    };
    type Pc = u32;
    type Data = [u8; 0x2200];
    type PerPort<T: Clone + Debug + Send + Sync> = [T; 11];
    type PerTimer<T: Clone + Debug + Send + Sync> = [T; 6];
    type PerUsart<T: Clone + Debug + Send + Sync> = [T; 4];

    compiled_here!();
}

/// The most ports, timers and USARTs a [`Model`] has.
pub(crate) const MAX_PORTS: usize = 11;
pub(crate) const MAX_TIMERS: usize = 6;
pub(crate) const MAX_USARTS: usize = 4;
