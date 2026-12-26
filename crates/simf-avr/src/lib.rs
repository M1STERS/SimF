//! # simf-avr
//!
//! SimF's emulator of the AVR ATmega328P and ATmega2560: the core, memories, I/O ports,
//! external interrupts, the timer/counters, its serial interfaces, the ADC and the analog
//! comparator, the EEPROM, the watchdog and the six sleep modes, running the program in
//! its flash an instruction at a time, each with its cycles; and the chip in a circuit,
//! behind [`simf_mcu::Mcu`].
//!
//! What follows describes the ATmega328P (§ and figures: DS40002061B). The ATmega2560
//! ([`Avr2560`], [`Atmega2560`]) is the same code with another [`model::Model`]: its
//! memories, a program counter of 17 bits (ELPM, EICALL, EIJMP, RAMPZ, EIND), eleven
//! ports, eight external interrupts, six timers, four USARTs and sixteen ADC inputs, from
//! its own datasheet (DS40002211A).
//!
//! - **The core** is AVRe+ (the AVR Instruction Set Manual, DS40002198C): every
//!   instruction the ATmega328P has, with the AVRe column's cycles. Each word of flash is
//!   decoded once, when the program is loaded. An instruction the chip does not have, or
//!   a form whose result the manual leaves undefined, stops the program with an error.
//! - **Interrupts** follow the datasheet (DS40002061B §7.7): four cycles to enter, the
//!   lowest vector first, one instruction after RETI, and after an instruction that
//!   turns I on (SEI, or a store to SREG), before the next interrupt; four more cycles
//!   to wake from sleep.
//! - **External interrupts** (§13): INT0 and INT1 on a level or an edge, and the pin
//!   change interrupts of the three ports, from the pins as the interrupt logic latches
//!   them, with the flags' timing of the datasheet's Figure 13-1.
//! - **Time** is counted in ticks, half periods of the clock source, so that the ports'
//!   synchronizer, which latches on the clock's falling edge, is exact. The system clock
//!   prescaler (CLKPR, CKDIV8) makes a cycle longer.
//! - **I/O registers** are written through a mask of the bits written: SBI and CBI
//!   change one bit only, and an interrupt flag is cleared by writing 1 to it.
//! - **The ports** B, C and D: direction, output or pull-up, and the input synchronizer;
//!   what drives an input from outside is a list of changes in time, which may lie
//!   ahead of the processor.
//! - **The timer/counters** (§15 to §18): every mode, their compare outputs on their
//!   pins, their flags and interrupts, Timer1's 16-bit access through TEMP and its input
//!   capture (ICP1, with the noise canceler), T0 and T1 as clocks, the free-running
//!   prescalers and GTCCR, counted lazily from one event to the next. Timer2 can also
//!   run asynchronously, from the timer crystal or an external clock on TOSC1, with
//!   ASSR's latched writes and synchronized flags. PRR's PRTIMn bits stop their timer
//!   (PRTIM2 not while Timer2 is asynchronous).
//! - **The serial interfaces** (§19 to §22): USART0 (asynchronous, synchronous, and as
//!   an SPI master), SPI and TWI, on their pins, brought up to date lazily as the timers
//!   are, reading their input pins through the synchronizer; what they send and receive
//!   is reported as events ([`Avr::take_events`]). PRR's PRUSART0, PRSPI and PRTWI stop
//!   them.
//! - **The ADC and the analog comparator** (§23, §24): ideal conversions of the voltages
//!   at each sample's instant, with Table 24-1's timing, free running and the auto
//!   triggers ([`Avr::set_analog_source`] on its own; joined, [`Avr::sample_needed`] and
//!   [`Avr::set_sample`]); the comparator's 14 comparisons given from outside
//!   ([`Avr::set_compare`]) through its synchronizer, as ACO, ACI and Timer1's capture
//!   input. DIDR0 and DIDR1 disable the pins' digital inputs; PRR's PRADC stops the ADC.
//! - **The EEPROM** (§8.4, §8.6): 1 KB, erased or loaded ([`Avr::load_eeprom`],
//!   [`eeprom_from_hex`]), its timed write sequence and Table 8-1's write times in
//!   seconds, the CPU's halts and EE_READY. **The watchdog** (§11.8): its 128 kHz
//!   oscillator, interrupt and reset modes, WDR, the timed sequence, WDRF and WDTON; on
//!   its own a watchdog reset restarts the program ([`Step::Reset`]).
//! - **The chip** ([`Atmega328p`]): its pins in DIP-28 order ([`PINOUT`]), their
//!   electrical values over the supply ([`electrical`]), the fuses ([`Fuses`]) with the
//!   clock source and start-up they select, the power-on reset, the brown-out detector,
//!   the RESET pin and the watchdog's reset, and time passing while it sleeps.
//!
//! A copy of an [`Avr`] or an [`Atmega328p`] is a snapshot of it: the flash is shared.

mod analog;
mod chip;
mod clock;
mod cpu;
mod decode;
mod eeprom;
pub mod electrical;
mod error;
mod fuses;
mod hex;
pub mod model;
mod port;
mod prescaler;
pub mod registers;
mod reset;
mod serial;
mod spi;
mod timer;
mod tosc;
mod twi;
mod usart;
mod watchdog;

pub use chip::{
    Atmega328p, Atmega2560, AvrChip, BOD_INPUT, INPUTS, Nodes, PDIP28, PINOUT, PINOUT_2560,
    PINOUT_TQFP32, POR_INPUT, Package, PackageNodes, SUPPLY_PINS, TQFP32, TQFP100, pin_index,
};
pub use cpu::{Avr, Avr2560, Core, RAMEND, Step};
pub use error::{AvrError, HexError};
pub use fuses::{ClockSource, Config, ConfigError, Fuses, Setup, StartUp};
pub use hex::{
    EEPROM_BYTES, EEPROM_BYTES_2560, FLASH_BYTES, FLASH_BYTES_2560, Program, eeprom_from_hex,
    eeprom_from_hex_in,
};
pub use port::{Drive, Pin, PinChange, PortId, Ticks};
pub use registers::Warning;
pub use usart::{usart_received, usart_received_by, usart_sent, usart_sent_by};
