//! The fuses (DS40002061B §28.2, Tables 28-6, 28-8, 28-9) and what they select: the
//! clock source and its start-up times (§9, Tables 9-1 to 9-16), CKDIV8, the brown-out
//! level, the RESET pin and the reset vector (Tables 12-7, 27-13). A fuse bit is
//! programmed when it is 0.
//!
//! From a reset, the program starts after the time-out (timed by the watchdog
//! oscillator, at the 5 V values the tables print) and then the oscillator's start-up
//! (the column "from power-down") and the extra clock cycles (14 CK, or 4 CK for the
//! low-frequency crystal), §9.2.2: "The start-up sequence for the clock includes both the
//! time-out delay and the start-up time when the device starts up from reset."

use std::fmt;

use crate::model::{Chip, M328p, M2560, Model};

/// The three fuse bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fuses {
    /// lfuse: CKDIV8, CKOUT, SUT1:0, CKSEL3:0.
    pub low: u8,
    /// hfuse: RSTDISBL, DWEN, SPIEN, WDTON, EESAVE, BOOTSZ1:0, BOOTRST.
    pub high: u8,
    /// efuse: BODLEVEL2:0 (bits 7:3 unused).
    pub extended: u8,
}

/// Where the clock comes from (CKSEL3:0, Table 9-1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClockSource {
    /// The low power crystal oscillator, CKSEL 1000–1111 (on PB6 and PB7).
    LowPowerCrystal,
    /// The full swing crystal oscillator, CKSEL 0110–0111 (on PB6 and PB7).
    FullSwingCrystal,
    /// The 32.768 kHz crystal oscillator, CKSEL 0100–0101 (on PB6 and PB7).
    LowFrequencyCrystal,
    /// The 128 kHz internal oscillator, CKSEL 0011.
    Internal128k,
    /// The calibrated internal RC oscillator, 8 MHz, CKSEL 0010.
    InternalRc,
    /// An external clock on XTAL1 (PB6), CKSEL 0000.
    External,
}

impl ClockSource {
    /// The frequency of an internal oscillator (its nominal value; OSCCAL changes
    /// nothing in SimF); `None` for a crystal or an external clock, whose frequency is
    /// given.
    pub fn nominal(self) -> Option<f64> {
        match self {
            ClockSource::Internal128k => Some(128e3),
            ClockSource::InternalRc => Some(8e6),
            _ => None,
        }
    }

    /// The pins of port B it takes from I/O (Table 14-4): PB6 and PB7 for a crystal, PB6
    /// for an external clock.
    pub fn pins(self) -> u8 {
        match self {
            ClockSource::LowPowerCrystal
            | ClockSource::FullSwingCrystal
            | ClockSource::LowFrequencyCrystal => 0xc0,
            ClockSource::External => 0x40,
            ClockSource::Internal128k | ClockSource::InternalRc => 0,
        }
    }
}

/// The start-ups the fuses select: from a reset, the time-out then clock cycles of the
/// source; from Power-down and Power-save, clock cycles only.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StartUp {
    /// From a reset, the oscillator's start-up and the extra cycles, in cycles of the
    /// clock source.
    pub clock_cycles: u32,
    /// The time-out, in seconds (0, about 4.1 ms or about 65 ms, at VCC = 5 V).
    pub time_out: f64,
    /// From Power-down and Power-save, in cycles of the clock source: the tables' column
    /// "Start-up Time from Power-down and Power-save" (258, 1K or 16K CK for a crystal,
    /// 1K or 32K for the low-frequency crystal, 6 for the others).
    pub from_power_down: u32,
}

/// What the fuses select.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Setup {
    /// The clock source.
    pub source: ClockSource,
    /// The start-up from a reset.
    pub start_up: StartUp,
    /// CKDIV8 programmed: the clock divided by 8 from reset.
    pub ckdiv8: bool,
    /// The brown-out detector's thresholds (rising, falling), if it is on.
    pub bod: Option<(f64, f64)>,
    /// RSTDISBL unprogrammed: PC6 is the RESET pin (the ATmega2560 has a pin for it).
    pub reset_pin: bool,
    /// Where the program starts after a reset, in words: 0, or the boot section's start
    /// with BOOTRST programmed.
    pub reset_vector: u32,
    /// WDTON programmed (hfuse bit 4): the watchdog always on, in system reset mode
    /// (§11.8.2).
    pub wdton: bool,
}

/// A chip's frequency and fuses.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Config {
    /// The clock source's frequency, in hertz.
    pub clock: f64,
    /// The fuses.
    pub fuses: Fuses,
    /// The frequency of the crystal on TOSC1 and TOSC2 that clocks Timer/Counter2 when
    /// ASSR's AS2 is set (and EXCLK is not), in hertz: an ideal clock from power-up.
    pub tosc: f64,
}

impl Config {
    /// The timer oscillator's crystal unless one is given: 32.768 kHz, the watch crystal
    /// it "is optimized for" (§18.10).
    pub const TOSC: f64 = 32768.0;

    /// An Arduino Uno's chip: a 16 MHz crystal, [`Fuses::UNO`], the 32.768 kHz timer
    /// crystal (unused: the Uno's clock is a crystal, and Timer2 can then not run
    /// asynchronously).
    pub fn uno() -> Self {
        Self {
            clock: 16e6,
            fuses: Fuses::UNO,
            tosc: Self::TOSC,
        }
    }

    /// An Arduino Mega 2560's chip: a 16 MHz resonator, [`Fuses::MEGA`], and a 32.768 kHz
    /// timer crystal on PG4 and PG3 if the program uses one.
    pub fn mega() -> Self {
        Self {
            clock: 16e6,
            fuses: Fuses::MEGA,
            tosc: Self::TOSC,
        }
    }

    /// The CPU's clock after a reset, in hertz: the clock source's frequency, divided by
    /// 8 when CKDIV8 is programmed (§9.12). This is the F_CPU a program's delays are
    /// compiled for.
    pub fn cpu_clock(&self) -> f64 {
        // CKDIV8 is bit 7 of the low byte, programmed when 0 (Table 28-9).
        if self.fuses.low & 1 << 7 == 0 {
            self.clock / 8.0
        } else {
            self.clock
        }
    }
}

/// A configuration SimF cannot run.
#[derive(Debug, Clone, PartialEq)]
pub enum ConfigError {
    /// A fuse setting the datasheet reserves.
    Reserved(String),
    /// A fuse setting whose effect SimF does not model.
    NotModeled(String),
    /// An internal oscillator selected with another frequency.
    Clock {
        /// The oscillator.
        source: ClockSource,
        /// Its frequency.
        nominal: f64,
        /// The frequency given.
        given: f64,
    },
    /// A frequency that is not a positive number.
    Frequency(f64),
    /// A timer crystal (`tosc`) that is not a positive frequency.
    TimerCrystal(f64),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConfigError::Reserved(what) => write!(f, "{what} is reserved in the datasheet"),
            ConfigError::NotModeled(what) => write!(f, "{what}, which SimF does not model"),
            ConfigError::Clock {
                source,
                nominal,
                given,
            } => write!(
                f,
                "the fuses select the {source:?} oscillator, which runs at {nominal} Hz, but the clock is {given} Hz"
            ),
            ConfigError::Frequency(hz) => {
                write!(f, "the clock must be a positive frequency, got {hz} Hz")
            }
            ConfigError::TimerCrystal(hz) => write!(
                f,
                "the timer crystal (tosc) must be a positive frequency, got {hz} Hz"
            ),
        }
    }
}

impl std::error::Error for ConfigError {}

impl Fuses {
    /// An Arduino Uno's fuses without its boot loader: lfuse 0xFF (a crystal of 8 MHz or
    /// more, the slowest start-up: 16K CK + 14 CK + 65 ms), hfuse 0xDF (the program from
    /// address 0), efuse 0xFD (the BOD at 2.7 V).
    pub const UNO: Fuses = Fuses {
        low: 0xff,
        high: 0xdf,
        extended: 0xfd,
    };

    /// An Arduino Mega 2560's fuses without its boot loader: lfuse 0xFF and efuse 0xFD as
    /// the Uno's, hfuse 0xD9 (JTAG off, the program from address 0).
    pub const MEGA: Fuses = Fuses {
        low: 0xff,
        high: 0xd9,
        extended: 0xfd,
    };

    /// The factory's: the RC oscillator at 8 MHz divided by 8, the BOD off (lfuse 0x62,
    /// hfuse 0xD9, efuse 0xFF; the datasheet gives the bits, not the bytes).
    pub const FACTORY: Fuses = Fuses {
        low: 0x62,
        high: 0xd9,
        extended: 0xff,
    };

    /// What the fuses select in an ATmega328P, or why SimF cannot run them.
    pub fn decode(&self) -> Result<Setup, ConfigError> {
        self.decode_for(&M328p::CHIP)
    }

    /// What the fuses select in an ATmega2560, or why SimF cannot run them.
    pub fn decode_2560(&self) -> Result<Setup, ConfigError> {
        self.decode_for(&M2560::CHIP)
    }

    /// As [`Fuses::decode`], in `chip`.
    pub(crate) fn decode_for(&self, chip: &Chip) -> Result<Setup, ConfigError> {
        let low = self.low;
        let cksel = low & 0x0f;
        let sut = low >> 4 & 0b11;
        let programmed = |byte: u8, bit: u8| byte & 1 << bit == 0;
        if programmed(low, 6) {
            let pin = if chip.shared_pins { "PB0" } else { "PE7" };
            return Err(ConfigError::NotModeled(format!(
                "CKOUT (lfuse bit 6) puts the clock on {pin}"
            )));
        }
        if !chip.shared_pins {
            // The ATmega2560's two top bits (Table 30-4): JTAG has four of port F's pins.
            if programmed(self.high, 6) {
                return Err(ConfigError::NotModeled(
                    "JTAGEN (hfuse bit 6) gives PF7 to PF4 to the JTAG interface".into(),
                ));
            }
            if programmed(self.high, 7) {
                return Err(ConfigError::NotModeled(
                    "OCDEN (hfuse bit 7) turns the on-chip debugger on".into(),
                ));
            }
        } else if programmed(self.high, 6) {
            return Err(ConfigError::NotModeled(
                "DWEN (hfuse bit 6) makes the RESET pin debugWIRE".into(),
            ));
        }
        let rstdisbl = chip.shared_pins && programmed(self.high, 7);
        let reserved_sut = || {
            Err(ConfigError::Reserved(format!(
                "SUT1:0 = 11 with CKSEL {cksel:04b}"
            )))
        };
        // The oscillator's start-up (as from Power-down), then `extra` cycles from reset.
        let start_up = |from_power_down, extra, time_out| StartUp {
            clock_cycles: from_power_down + extra,
            time_out,
            from_power_down,
        };
        let (source, start_up) = match cksel {
            0b0110..=0b1111 => {
                // Tables 9-4 and 9-6, by CKSEL0 and SUT1:0.
                let (ck, time_out) = match (cksel & 1, sut) {
                    (0, 0b00) => (258, 4.1e-3),
                    (0, 0b01) => (258, 65e-3),
                    (0, 0b10) => (1024, 0.0),
                    (0, _) => (1024, 4.1e-3),
                    (_, 0b00) => (1024, 65e-3),
                    (_, 0b01) => (16384, 0.0),
                    (_, 0b10) => (16384, 4.1e-3),
                    (_, _) => (16384, 65e-3),
                };
                let source = if cksel >= 0b1000 {
                    ClockSource::LowPowerCrystal
                } else {
                    ClockSource::FullSwingCrystal
                };
                (source, start_up(ck, 14, time_out))
            }
            0b0100 | 0b0101 => {
                // Table 9-10 by CKSEL, Table 9-9 by SUT1:0 (the ATmega2560's Table 10-8
                // adds 14 CK from reset, not 4).
                let ck = if cksel == 0b0100 { 1024 } else { 32768 };
                let time_out = match sut {
                    0b00 => 0.0,
                    0b01 => 4.1e-3,
                    0b10 => 65e-3,
                    _ => return reserved_sut(),
                };
                (
                    ClockSource::LowFrequencyCrystal,
                    start_up(ck, if chip.shared_pins { 4 } else { 14 }, time_out),
                )
            }
            0b0011 | 0b0010 | 0b0000 => {
                // Tables 9-14 (128 kHz: 4 ms, 64 ms), 9-12 and 9-16: 6 CK, then 14 CK and
                // the time-out. With RSTDISBL programmed the "BOD enabled" row of the two
                // internal oscillators adds 4.1 ms (notes to Tables 9-12 and 9-14).
                let (source, short, long) = match cksel {
                    0b0011 => (ClockSource::Internal128k, 4e-3, 64e-3),
                    0b0010 => (ClockSource::InternalRc, 4.1e-3, 65e-3),
                    _ => (ClockSource::External, 4.1e-3, 65e-3),
                };
                let time_out = match sut {
                    0b00 if rstdisbl && source != ClockSource::External => 4.1e-3,
                    0b00 => 0.0,
                    0b01 => short,
                    0b10 => long,
                    _ => return reserved_sut(),
                };
                (source, start_up(6, 14, time_out))
            }
            _ => return Err(ConfigError::Reserved("CKSEL3:0 = 0001".into())),
        };
        let bodlevel = self.extended & 0b111;
        let bod = (chip.bod)(bodlevel);
        if bod.is_none() && bodlevel != 0b111 {
            return Err(ConfigError::Reserved(format!(
                "BODLEVEL2:0 = {bodlevel:03b}"
            )));
        }
        let reset_vector = if programmed(self.high, 0) {
            // By BOOTSZ1:0: the boot section's start, in words.
            chip.boot[usize::from(self.high >> 1 & 0b11)]
        } else {
            0
        };
        Ok(Setup {
            source,
            start_up,
            ckdiv8: programmed(low, 7),
            bod,
            reset_pin: !rstdisbl,
            reset_vector,
            wdton: programmed(self.high, 4),
        })
    }
}
