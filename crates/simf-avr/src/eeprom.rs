//! The EEPROM (DS40002061B §8.4, §8.6): 1 KB (4 KB on the ATmega2560) written a byte at a time through EEAR, EEDR
//! and EECR.
//!
//! - **A write** needs EEMPE set, then EEPE set "within four clock cycles" (§8.6.3); it
//!   takes EEAR, EEDR and EEPM at the end of the store that sets EEPE, and lasts Table
//!   8-1's time for its mode (atomic 3.4 ms, erase only 1.8 ms, write only 1.8 ms), timed
//!   by the calibrated RC oscillator: seconds, whatever the CPU's clock. EEPE reads 1
//!   until it ends. The byte is changed when the write starts: nothing can read it before
//!   the write ends (a read waits, §8.6.3), so when does not show.
//! - **A read** (EERE) puts the byte in EEDR at the end of its store.
//! - **The CPU halts** two cycles after a store that starts a write and four after one
//!   that reads (§8.4.1): [`Eeprom::write`] says how many.
//! - **EE_READY** is a level: requested while EERIE is set and no write runs.
//!
//! The 7g2a rulings where the datasheet is silent: the four cycles count as CLKPCE's do
//! (the store that sets EEPE must end at most four cycles after the one that set EEMPE);
//! a store setting EEMPE and EEPE together only opens the window; EEPE set during a write
//! is ignored; EEDR written during a write, and a write-only onto a bit that is not
//! erased, are errors (the datasheet does not say what they do).

use std::sync::Arc;

use crate::port::Ticks;

/// EECR, EEDR, EEARL and EEARH's data addresses (§8.6).
pub(crate) const EECR: u16 = 0x3f;
pub(crate) const EEDR: u16 = 0x40;
pub(crate) const EEARL: u16 = 0x41;
pub(crate) const EEARH: u16 = 0x42;

const EERE: u8 = 1 << 0;
const EEPE: u8 = 1 << 1;
const EEMPE: u8 = 1 << 2;
const EERIE: u8 = 1 << 3;
const EEPM: u8 = 0b11 << 4;

/// Whether `address` is one of the EEPROM's registers.
#[inline]
pub(crate) fn owns(address: u16) -> bool {
    (EECR..=EEARH).contains(&address)
}

/// A write under way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Writing {
    /// The tick it ends at: EEPE reads 1 before it.
    end: Ticks,
}

/// What a store to the EEPROM's registers did that the CPU must know of.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Outcome {
    /// The cycles the CPU halts after the store.
    pub(crate) halt: u64,
    /// A refused access the program should hear of: (register, what happened).
    pub(crate) warning: Option<(&'static str, &'static str)>,
}

/// Why a store to the EEPROM's registers stops the program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Problem {
    /// A value the datasheet reserves.
    Reserved(String),
    /// Something whose result the datasheet does not give.
    Unspecified(String),
}

/// The EEPROM and its registers.
#[derive(Debug, Clone)]
pub(crate) struct Eeprom {
    /// The contents: shared by snapshots until one writes.
    bytes: Arc<[u8]>,
    eear: u16,
    eedr: u8,
    /// EEPM1:0 and EERIE, as stored in EECR.
    eepm: u8,
    eerie: bool,
    /// The tick EEMPE's window closes at: a store ending at or before it may set EEPE.
    eempe_until: Option<Ticks>,
    writing: Option<Writing>,
}

impl Eeprom {
    /// Of `size` bytes (a power of two), erased.
    #[inline]
    pub(crate) fn new(size: usize) -> Self {
        Self::holding(vec![0xff; size].into())
    }

    /// Its registers as a power-up leaves them, with the contents `bytes`.
    fn holding(bytes: Arc<[u8]>) -> Self {
        Self {
            bytes,
            eear: 0,
            eedr: 0,
            eepm: 0,
            eerie: false,
            eempe_until: None,
            writing: None,
        }
    }

    /// The contents.
    #[inline]
    pub(crate) fn bytes(&self) -> &[u8] {
        &self.bytes[..]
    }

    /// Replaces the contents with `bytes`.
    ///
    /// # Panics
    ///
    /// If `bytes` is not as long as the EEPROM.
    #[inline]
    pub(crate) fn load(&mut self, bytes: &[u8]) {
        assert_eq!(
            bytes.len(),
            self.bytes.len(),
            "the EEPROM's image must be {} bytes, not {}",
            self.bytes.len(),
            bytes.len()
        );
        self.bytes = bytes.into();
    }

    /// Whether a write runs at `t`.
    #[inline]
    pub(crate) fn busy(&self, t: Ticks) -> bool {
        self.writing.is_some_and(|w| t < w.end)
    }

    /// Where a write under way ends, if one does at or after `t`.
    #[inline]
    pub(crate) fn busy_until(&self, t: Ticks) -> Option<Ticks> {
        self.writing.map(|w| w.end).filter(|&end| t < end)
    }

    /// Whether EE_READY is requested at `t`.
    #[inline]
    pub(crate) fn requests(&self, t: Ticks) -> bool {
        self.eerie && !self.busy(t)
    }

    /// When EE_READY will be requested, if it is not at `t` and will be: the end of the
    /// write under way, with EERIE set.
    #[inline]
    pub(crate) fn next_request(&self, t: Ticks) -> Option<Ticks> {
        if self.eerie { self.busy_until(t) } else { None }
    }

    /// A register as it reads at `t`.
    pub(crate) fn read(&self, address: u16, t: Ticks) -> u8 {
        match address {
            EECR => {
                let eempe = self.eempe_until.is_some_and(|close| t < close);
                self.eepm
                    | if self.eerie { EERIE } else { 0 }
                    | if eempe { EEMPE } else { 0 }
                    | if self.busy(t) { EEPE } else { 0 }
            }
            EEDR => self.eedr,
            EEARL => self.eear as u8,
            _ => (self.eear >> 8) as u8,
        }
    }

    /// A store of the bits `mask` of `value` to `address`, by an instruction ending at
    /// `end`; `close` is the tick four cycles after `end` (where a window it opens
    /// closes), `ticks_per_second` the clock source's ticks in a second.
    pub(crate) fn write(
        &mut self,
        address: u16,
        value: u8,
        mask: u8,
        end: Ticks,
        close: Ticks,
        ticks_per_second: f64,
    ) -> Result<Outcome, Problem> {
        let busy = self.busy(end);
        let written = value & mask;
        let mut outcome = Outcome::default();
        match address {
            EEDR => {
                if busy {
                    return Err(Problem::Unspecified(
                        "it wrote EEDR while an EEPROM write ran: the datasheet does not say \
                         whether the write takes the new byte (§8.6.3)"
                            .into(),
                    ));
                }
                self.eedr = self.eedr & !mask | written;
            }
            EEARL | EEARH => {
                if busy {
                    outcome.warning = Some((
                        if address == EEARL { "EEARL" } else { "EEARH" },
                        "while an EEPROM write ran: the datasheet says it is not possible \"to \
                         change the EEAR Register\" then (§8.6.3); SimF keeps EEAR",
                    ));
                } else if address == EEARL {
                    self.eear = self.eear & 0xff00 | u16::from(self.eear as u8 & !mask | written);
                } else {
                    let high = (self.eear >> 8) as u8 & !mask | written;
                    self.eear =
                        (self.eear & 0xff | u16::from(high) << 8) & (self.bytes.len() - 1) as u16;
                }
            }
            _ => {
                // EECR. EEPM, unless a write runs ("any write to EEPMn will be ignored").
                if mask & EEPM != 0 && !busy {
                    let eepm = self.eepm & !mask | written & EEPM;
                    if eepm == EEPM {
                        return Err(Problem::Reserved(
                            "the reserved EEPM1:0 value 11 in EECR (Table 8-1)".into(),
                        ));
                    }
                    self.eepm = eepm;
                }
                if mask & EERIE != 0 {
                    self.eerie = written & EERIE != 0;
                }
                let open = self.eempe_until.is_some_and(|close| end <= close);
                if written & EEPE != 0 && open && !busy {
                    // In the window, a store setting EEPE starts the write, with EEMPE
                    // written 1 too (a read-modify-write of EECR there writes it back).
                    self.start(end, ticks_per_second)?;
                    outcome.halt = 2;
                } else if written & EEMPE != 0 && !open {
                    // EEMPE opens the window (EEPE set with it starts nothing); setting
                    // it again in the window neither extends it nor closes it.
                    self.eempe_until = Some(close);
                }
                if written & EERE != 0 {
                    // Refused during a write, the one this store started included.
                    if self.busy(end) {
                        outcome.warning = Some((
                            "EECR",
                            "to read the EEPROM while a write ran: the datasheet says it is not \
                             possible (§8.6.3); SimF reads nothing and EEDR keeps its value",
                        ));
                    } else {
                        self.eedr = self.bytes[self.eear as usize];
                        outcome.halt = 4;
                    }
                }
            }
        }
        Ok(outcome)
    }

    /// Starts a write at `end`, in the mode EEPM selects (Table 8-1).
    fn start(&mut self, end: Ticks, ticks_per_second: f64) -> Result<(), Problem> {
        let address = self.eear as usize;
        let old = self.bytes[address];
        let (seconds, new) = match self.eepm >> 4 {
            0b00 => (3.4e-3, self.eedr),
            0b01 => (1.8e-3, 0xff),
            _ => {
                if self.eedr & !old != 0 {
                    return Err(Problem::Unspecified(format!(
                        "it wrote 0x{:02x} in write only mode (EEPM 10) onto the EEPROM's byte \
                         0x{address:03x}, which holds 0x{old:02x}: write only cannot erase a \
                         bit, and the datasheet does not say what the byte becomes (§8.6.3, \
                         Table 8-1)",
                        self.eedr
                    )));
                }
                (1.8e-3, self.eedr)
            }
        };
        Arc::make_mut(&mut self.bytes)[address] = new;
        self.writing = Some(Writing {
            end: end + ticks_of(seconds, ticks_per_second),
        });
        Ok(())
    }

    /// A reset becoming active at `at` (not a power-on reset: the caller refuses one
    /// during a write). The registers to their initial values but a write under way,
    /// which completes "provided that the power supply voltage is sufficient" (§8.4.2),
    /// with EEPM kept ("unless the EEPROM is busy programming", §8.6.3). The contents
    /// stay.
    #[inline]
    pub(crate) fn reset(&mut self, at: Ticks) {
        let busy = self.busy(at);
        self.eear = 0;
        self.eedr = 0;
        if !busy {
            self.eepm = 0;
            self.writing = None;
        }
        self.eerie = false;
        self.eempe_until = None;
    }

    /// The registers as a power-up leaves them, the contents kept: for a processor reset
    /// on its own, which starts its time again.
    #[inline]
    pub(crate) fn power_up(&mut self) {
        *self = Self::holding(Arc::clone(&self.bytes));
    }
}

/// `seconds` in ticks, `per_second` of them in a second: the first tick at or after it
/// (a time within rounding of a tick is that tick).
#[inline]
pub(crate) fn ticks_of(seconds: f64, per_second: f64) -> Ticks {
    let x = seconds * per_second;
    let nearest = x.round();
    if (x - nearest).abs() <= 1e-9 * x.max(1.0) {
        nearest as Ticks
    } else {
        x.ceil() as Ticks
    }
}
