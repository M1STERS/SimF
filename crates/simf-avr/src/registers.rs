//! The registers of the data space 0x20–0xFF that SimF does not model yet, and the
//! reserved addresses (DS40002061B §36, Register Summary, pp. 621–624, and each
//! register's description).
//!
//! A program may write them: the register keeps what it can hold, as on the chip, with
//! its reset value, its read-only and reserved bits, and its flags cleared by writing 1;
//! nothing else happens. The first write that sets a bit of a peripheral's registers
//! gives a [`Warning`], so that a program waiting on a timer that never counts says why.
//! So does a write to a reserved address, which the datasheet says must never be
//! written (§36, note 1).

use std::fmt;

use crate::port::Ticks;

/// What an unmodeled register belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Peripheral {
    /// The internal oscillator's calibration: OSCCAL (§9.12.1).
    Oscillator,
    /// Self-programming: SPMCSR (§27.9.1).
    SelfProgramming,
}

impl Peripheral {
    /// Its bit in a set of peripherals.
    pub(crate) fn bit(self) -> u16 {
        1 << self as u16
    }
}

impl fmt::Display for Peripheral {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Peripheral::Oscillator => "the oscillator's calibration",
            Peripheral::SelfProgramming => "self-programming",
        })
    }
}

/// A register SimF does not model yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Register {
    /// Its data address.
    pub address: u16,
    /// Its name in the datasheet.
    pub name: &'static str,
    /// What it belongs to.
    pub peripheral: Peripheral,
    /// Its value after a reset. The datasheet gives a few bits as X (undefined): 0 here,
    /// as OSCCAL's factory calibration, for which it gives no number.
    pub reset: u8,
    /// The bits a write stores: those the datasheet marks R/W.
    pub stored: u8,
    /// The flags cleared by writing 1 to them.
    pub flags: u8,
}

const fn reg(
    address: u16,
    name: &'static str,
    peripheral: Peripheral,
    reset: u8,
    stored: u8,
) -> Register {
    Register {
        address,
        name,
        peripheral,
        reset,
        stored,
        flags: 0,
    }
}

use Peripheral::*;

/// Every register of 0x20–0xFF that SimF does not model, by address, with its reset
/// value and bits from its description in DS40002061B (the page of each in the
/// comments).
pub const UNMODELED: [Register; 2] = [
    reg(0x57, "SPMCSR", SelfProgramming, 0, 0xbf), // RWWSB read-only; p. 287
    reg(0x66, "OSCCAL", Oscillator, 0, 0xff),      // device specific; p. 46
];

/// The unmodeled register at data address `address`, if there is one.
pub fn unmodeled(address: u16) -> Option<&'static Register> {
    UNMODELED
        .binary_search_by_key(&address, |r| r.address)
        .ok()
        .map(|k| &UNMODELED[k])
}

/// Whether data address `address` is reserved (§36): no register is there.
pub fn is_reserved(address: u16) -> bool {
    matches!(
        address,
        0x20..=0x22
            | 0x2c..=0x34
            | 0x38..=0x3a
            | 0x49
            | 0x4f
            | 0x51..=0x52
            | 0x56
            | 0x58..=0x5c
            | 0x62..=0x63
            | 0x65
            | 0x67
            | 0x6a
            | 0x71..=0x77
            | 0x7d
            | 0x83
            | 0x8c..=0xaf
            | 0xb5
            | 0xb7
            | 0xbe..=0xbf
            | 0xc3
            | 0xc7..=0xff
    )
}

/// What a program did that SimF does not model, found as it ran.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Warning {
    /// It set bits of a register of a peripheral SimF does not model yet: the first
    /// time for that peripheral.
    Unmodeled {
        /// The first tick of the instruction that wrote it.
        ticks: Ticks,
        /// The register.
        register: &'static Register,
    },
    /// It wrote to a reserved address: the first time for that address.
    Reserved {
        /// The first tick of the instruction that wrote it.
        ticks: Ticks,
        /// The address.
        address: u16,
    },
    /// It changed ASSR's AS2 while Timer/Counter2's clock ran or a write to it was on
    /// its way: the datasheet says its registers "might be corrupted" (§18.9).
    As2Changed {
        /// The first tick of the instruction that wrote ASSR.
        ticks: Ticks,
    },
    /// It read or wrote a register of a timer, a serial interface or the ADC that PRR
    /// stops: the first time for that peripheral.
    Frozen {
        /// The first tick of the instruction that read or wrote it.
        ticks: Ticks,
        /// The register's name.
        register: &'static str,
        /// The peripheral's name ("Timer/Counter0", "USART0", "SPI", "TWI", "the ADC" …).
        peripheral: &'static str,
    },
    /// It wrote a serial interface's register in a way the datasheet says corrupts or
    /// loses data (a USART0 setting changed during a frame, UDR0 written while its
    /// buffer was full): SimF carries the write out as it says.
    Serial {
        /// The first tick of the instruction that wrote it.
        ticks: Ticks,
        /// The register's name.
        register: &'static str,
        /// What happened, as the end of a sentence "wrote {register} ...".
        what: &'static str,
    },
    /// It wrote an analog peripheral's register in a way the datasheet advises against
    /// (stopping the ADC with PRR while it is enabled, changing ACD or ACIS while the
    /// comparator's interrupt is enabled): SimF carries the write out as it says.
    Analog {
        /// The first tick of the instruction that wrote it.
        ticks: Ticks,
        /// The register's name.
        register: &'static str,
        /// What happened, as the end of a sentence "wrote {register} ...".
        what: &'static str,
    },
    /// It accessed the EEPROM in a way the datasheet says cannot be done while a write
    /// runs (reading it, changing EEAR): SimF refuses the access, as it says.
    Eeprom {
        /// The first tick of the instruction that wrote.
        ticks: Ticks,
        /// The register's name.
        register: &'static str,
        /// What happened, as the end of a sentence "wrote {register} ...".
        what: &'static str,
    },
    /// It started an ADC conversion with the ADC's clock outside the 50 to 1000 kHz of
    /// Table 29-15: the first time. SimF converts ideally all the same.
    AdcClock {
        /// The first tick of the instruction executing when the conversion started.
        ticks: Ticks,
        /// The ADC clock's frequency, in hertz.
        hertz: u64,
    },
    /// It entered a sleep mode that stops the clock of a unit with work under way (a
    /// USART0 frame, an SPI or TWI transfer, an ADC conversion): the first time for that
    /// unit. SimF stops the unit as it is; it resumes after the wake (the 7g2b answer A8).
    Asleep {
        /// The first tick of the SLEEP instruction.
        ticks: Ticks,
        /// The unit's name ("USART0", "SPI", "TWI", "the ADC").
        unit: &'static str,
        /// The sleep mode's name, as §10 gives it.
        mode: &'static str,
    },
}

impl Warning {
    /// When: the first tick of the instruction that wrote.
    pub fn ticks(&self) -> Ticks {
        match *self {
            Warning::Unmodeled { ticks, .. }
            | Warning::Reserved { ticks, .. }
            | Warning::As2Changed { ticks }
            | Warning::Frozen { ticks, .. }
            | Warning::Serial { ticks, .. }
            | Warning::Analog { ticks, .. }
            | Warning::Eeprom { ticks, .. }
            | Warning::AdcClock { ticks, .. }
            | Warning::Asleep { ticks, .. } => ticks,
        }
    }
}

impl fmt::Display for Warning {
    /// What the program did, as the end of a sentence that starts "the program".
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Warning::Unmodeled { register, .. } => write!(
                f,
                "set bits of {} ({}), which SimF does not model yet: the register keeps them \
                 and nothing else happens",
                register.name, register.peripheral
            ),
            Warning::Reserved { address, .. } => write!(
                f,
                "wrote to {address:#06x}, a reserved address that the datasheet says must \
                 never be written: SimF keeps the byte"
            ),
            Warning::As2Changed { .. } => f.write_str(
                "changed ASSR's AS2 while Timer/Counter2 ran or had a write on its way: the \
                 datasheet says TCNT2, OCR2x and TCCR2x might be corrupted (§18.9); SimF keeps \
                 them",
            ),
            Warning::Frozen {
                register,
                peripheral,
                ..
            } => write!(
                f,
                "read or wrote {register} while PRR stops {peripheral}: it reads 0 and ignores \
                 writes (§10.9: \"the I/O registers can not be read or written\")"
            ),
            Warning::Serial { register, what, .. }
            | Warning::Analog { register, what, .. }
            | Warning::Eeprom { register, what, .. } => write!(f, "wrote {register} {what}"),
            Warning::AdcClock { hertz, .. } => write!(
                f,
                "started an ADC conversion with the ADC's clock at {} kHz, outside the 50 to \
                 1000 kHz of Table 29-15: SimF converts as it would within them",
                *hertz as f64 / 1000.0
            ),
            Warning::Asleep { unit, mode, .. } => write!(
                f,
                "slept in {mode} while {unit} had work under way: the mode stops its clock \
                 (Table 10-1), so SimF stops it as it is, and it goes on after the wake"
            ),
        }
    }
}
