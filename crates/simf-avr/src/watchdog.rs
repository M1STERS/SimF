//! The watchdog (DS40002061B §11.8, §11.9.2): a counter of its own 128 kHz oscillator's
//! cycles that interrupts, resets the chip, or both, when it reaches the period WDP3:0
//! selects (Table 11-2: 2K to 1024K cycles), unless WDR restarts it first.
//!
//! - **The oscillator** runs at 128 kHz (answer 4 of the 7g2a plan; §11.8.2: "a separate
//!   on-chip 128kHz oscillator"), whatever CLKPR or CKDIV8 do to the CPU's clock. A
//!   time-out comes exactly N of its cycles after the count's restart (answer 7: no
//!   oscillator phase), and the CPU sees it at its next rising edge.
//! - **The modes** (Table 11-1): WDE and WDIE 00 stopped, 01 interrupt, 10 system reset,
//!   11 interrupt then system reset: the vector clears WDIE and WDIF, and the next
//!   time-out resets. With WDTON programmed, WDE and WDIE are "locked to 1 and 0" (§11.8.2):
//!   system reset mode. MCUSR's WDRF set forces WDE (§11.9.2).
//! - **The timed sequence** (§11.8.2): a store of WDCE and WDE together, then within four
//!   cycles a store with WDCE 0 that writes WDE and WDP3:0 as it wants. Outside it, a
//!   store can set WDE but not clear it, and cannot change WDP3:0.
//!
//! The 7g2a rulings where the datasheet is silent: WDIE, WDIF and setting WDE need no
//! sequence (C13); the four cycles count as CLKPCE's (C1); the count restarts at WDR's
//! end, at a store that turns a stopped watchdog on and at the program's start (C7), and
//! at each interrupt-mode time-out (C8); a WDP change keeps it (answer 7); in interrupt
//! then reset mode a time-out with WDIF still set (its interrupt not taken) resets (C14).

use crate::clock::Clock;
use crate::eeprom::ticks_of;
use crate::port::Ticks;

/// WDTCSR's data address (§11.9.2).
pub(crate) const WDTCSR: u16 = 0x60;

const WDIF: u8 = 0x80;
const WDIE: u8 = 0x40;
const WDP3: u8 = 0x20;
const WDCE: u8 = 0x10;
const WDE: u8 = 0x08;
const WDP2_0: u8 = 0x07;

/// The oscillator's frequency, in hertz.
pub(crate) const OSCILLATOR: f64 = 128e3;

/// The watchdog.
#[derive(Debug, Clone)]
pub(crate) struct Watchdog {
    wdif: bool,
    wdie: bool,
    /// WDE as stored; WDRF and WDTON force it on besides.
    wde: bool,
    /// WDP3:0, 0 to 9.
    wdp: u8,
    /// The tick the window a WDCE-and-WDE store opened closes at.
    wdce_until: Option<Ticks>,
    /// Whether the count runs, and the tick it started at.
    running: bool,
    restart: Ticks,
    /// The tick of the next time-out, as the oscillator reaches it.
    timeout: Ticks,
    /// WDTON programmed.
    wdton: bool,
    /// Ticks in a second (of the clock source).
    per_second: f64,
}

impl Watchdog {
    /// A stopped watchdog, of a chip whose clock source makes `per_second` ticks a
    /// second, with WDTON programmed or not.
    pub(crate) fn new(wdton: bool, per_second: f64) -> Self {
        Self {
            wdif: false,
            wdie: false,
            wde: false,
            wdp: 0,
            wdce_until: None,
            running: false,
            restart: 0,
            timeout: Ticks::MAX,
            wdton,
            per_second,
        }
    }

    /// The clock source's ticks in a second.
    #[inline]
    pub(crate) fn set_ticks_per_second(&mut self, per_second: f64) {
        self.per_second = per_second;
    }

    /// The period WDP3:0 selects, in ticks.
    fn period(&self) -> Ticks {
        let cycles = (2048u64 << self.wdp) as f64;
        ticks_of(cycles / OSCILLATOR, self.per_second)
    }

    /// WDE as it reads and acts: stored, or forced by WDRF or WDTON.
    fn wde(&self, wdrf: bool) -> bool {
        self.wde || wdrf || self.wdton
    }

    /// WDIE as it reads and acts (WDTON locks it to 0).
    fn wdie(&self) -> bool {
        self.wdie && !self.wdton
    }

    fn enabled(&self, wdrf: bool) -> bool {
        self.wde(wdrf) || self.wdie()
    }

    /// Where the next time-out is seen: at the first rising edge of `sync`, the CPU
    /// clock, at or after it; at its own tick without one (asleep in a mode that stops
    /// the clocks, where it wakes the chip asynchronously: the 7g2b call C3).
    fn seen(&self, sync: Option<&Clock>) -> Ticks {
        sync.map_or(self.timeout, |clock| clock.edge_from(self.timeout))
    }

    /// Where the next time-out is seen (`Ticks::MAX` if stopped), as [`Watchdog::seen`].
    #[inline]
    pub(crate) fn due(&self, sync: Option<&Clock>) -> Ticks {
        if self.running {
            self.seen(sync)
        } else {
            Ticks::MAX
        }
    }

    /// Where the next time-out does something that shows while the CPU sleeps: a reset,
    /// or an interrupt it can take (I set). In interrupt mode with I clear the time-outs
    /// only set WDIF, every period: none.
    #[inline]
    pub(crate) fn next_visible(&self, i: bool, wdrf: bool, sync: Option<&Clock>) -> Option<Ticks> {
        (self.running && (self.wde(wdrf) || i && self.wdie())).then(|| self.seen(sync))
    }

    /// Starts counting at `t0`, the program's start after a reset, if WDRF or WDTON keep
    /// it on (the store before the reset is gone): WDRF sets WDE, which stays when WDRF
    /// is cleared (§11.9.2: "To clear WDE, WDRF must be cleared first").
    #[inline]
    pub(crate) fn start(&mut self, t0: Ticks, wdrf: bool) {
        self.wde |= wdrf;
        self.running = false;
        self.sync(t0, wdrf);
    }

    /// Starts the count at `at` if the watchdog has just been turned on, or stops it.
    fn sync(&mut self, at: Ticks, wdrf: bool) {
        let enabled = self.enabled(wdrf);
        if enabled && !self.running {
            self.running = true;
            self.restart = at;
            self.timeout = at + self.period();
        } else if !enabled {
            self.running = false;
        }
    }

    /// MCUSR's WDRF changed at `at` (a store to MCUSR): it may have turned it on.
    #[inline]
    pub(crate) fn wdrf_written(&mut self, at: Ticks, wdrf: bool) {
        self.sync(at, wdrf);
    }

    /// WDR at `at`: the count starts again (§11.8.2).
    #[inline]
    pub(crate) fn restart(&mut self, at: Ticks) {
        if self.running {
            self.restart = at;
            self.timeout = at + self.period();
        }
    }

    /// The time-outs the CPU has seen by `t`: each sets WDIF (interrupt mode) and the
    /// count starts again, or resets the chip; returns the reset's tick if one came. The
    /// watchdog is left as the reset found it.
    pub(crate) fn catch_up(&mut self, t: Ticks, wdrf: bool, sync: Option<&Clock>) -> Option<Ticks> {
        while self.running {
            let due = self.seen(sync);
            if due > t {
                break;
            }
            let wde = self.wde(wdrf);
            if !self.wdie() || wde && self.wdif {
                return Some(due);
            }
            self.wdif = true;
            self.restart = self.timeout;
            self.timeout = self.restart + self.period();
        }
        None
    }

    /// Whether its interrupt is requested.
    #[inline]
    pub(crate) fn requests(&self) -> bool {
        self.wdif && self.wdie()
    }

    /// Its vector is entered: WDIF cleared, and WDIE too in interrupt then reset mode
    /// (§11.9.2: "the Watchdog goes to System Reset Mode").
    #[inline]
    pub(crate) fn enter(&mut self, wdrf: bool) {
        self.wdif = false;
        if self.wde(wdrf) {
            self.wdie = false;
        }
    }

    /// WDTCSR as it reads at `t` (caught up to it).
    #[inline]
    pub(crate) fn read(&self, t: Ticks, wdrf: bool) -> u8 {
        let wdce = self.wdce_until.is_some_and(|close| t < close);
        let bit = |on: bool, mask: u8| if on { mask } else { 0 };
        bit(self.wdif, WDIF)
            | bit(self.wdie(), WDIE)
            | bit(self.wdp & 8 != 0, WDP3)
            | bit(wdce, WDCE)
            | bit(self.wde(wdrf), WDE)
            | self.wdp & WDP2_0
    }

    /// A store of the bits `mask` of `value` to WDTCSR by an instruction ending at `end`
    /// (caught up to it); `close` is the tick four cycles later. Errs with what it wrote
    /// if WDP3:0 would take a reserved value.
    pub(crate) fn write(
        &mut self,
        value: u8,
        mask: u8,
        end: Ticks,
        close: Ticks,
        wdrf: bool,
    ) -> Result<(), String> {
        let written = value & mask;
        let open = self.wdce_until.is_some_and(|c| end <= c);
        if written & WDIF != 0 {
            self.wdif = false;
        }
        if mask & WDIE != 0 {
            self.wdie = written & WDIE != 0;
        }
        let sets_wde = written & WDE != 0;
        if written & WDCE != 0 {
            // The sequence's first store (WDCE with WDE): the window opens; WDP3:0 are
            // not written. In the window it is neither extended nor closed.
            if sets_wde {
                self.wde = true;
                if !open {
                    self.wdce_until = Some(close);
                }
            }
        } else if open {
            // The second store: WDE and WDP3:0 as written ("This must be done in one
            // operation").
            if mask & WDE != 0 {
                self.wde = sets_wde || wdrf;
            }
            let old = (self.wdp & 8) << 2 | self.wdp & WDP2_0;
            let bits = old & !mask | written & (WDP3 | WDP2_0);
            let wdp = (bits & WDP3) >> 2 | bits & WDP2_0;
            if wdp > 9 {
                return Err(format!(
                    "the reserved WDP3:0 value {wdp:04b} in WDTCSR (Table 11-2)"
                ));
            }
            self.wdce_until = None;
            if wdp != self.wdp {
                self.wdp = wdp;
                if self.running {
                    // The count goes on: a shorter period it has passed times out now.
                    self.timeout = (self.restart + self.period()).max(end);
                }
            }
        } else if sets_wde {
            self.wde = true;
        }
        self.sync(end, wdrf);
        Ok(())
    }
}
