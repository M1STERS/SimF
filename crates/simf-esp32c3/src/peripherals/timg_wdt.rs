//! A timer group's watchdog, MWDT (TRM v1.4 §12.2, Registers 11.10–11.16), counting its
//! stages as [`super::wdt`] says.
//!
//! - **Its clock** (§12.2.2.1): APB_CLK (USE_XTAL 0) or XTAL_CLK (1), on while REGCLK's
//!   WDT_CLK_IS_ACTIVE is set, divided by WDT_CLK_PRESCALE; 0 divides by 65536 (an
//!   assumption, as T0's DIVIDER 0: the TRM does not say). DIVCNT_RST clears the
//!   prescaler's count at once.
//! - **What takes effect when** (the 10c2 plan's G6; the TRM does not say): EN at once;
//!   the stages' actions, the holds, the prescaler and USE_XTAL when a write to
//!   WDTCONFIG0 sets CONF_UPDATE_EN (as ESP-IDF writes them), the running stage then held to its new hold. The registers read what was
//!   written.
//! - **The actions**: 1 sets the interrupt's raw bit; 2 a CPU reset (cause 0x0B for
//!   TIMG0, 0x11 for TIMG1), 3 a core reset (0x07, 0x08), at the stage's end: the reset
//!   signal's length (CPU_RESET_LENGTH, SYS_RESET_LENGTH) is not modeled, nor does a
//!   reset wait for PROCPU_RESET_EN (the TRM does not say it gates the action). The TRM
//!   calls code 3 "reset system" in Register 11.10 and a core reset in §12.2.2.4, and
//!   gives the timer groups no system reset (§12.1): SimF takes the core reset.
//!   FLASHBOOT_MOD_EN is stored: SimF starts after the ROM, its flash boot over.

use simf_mcu::Ticks;

use super::reset::Reset;
use super::wdt::{Action, Stages};

pub(super) const CONFIG0: usize = 0;
pub(super) const CONFIG1: usize = 1;

const EN: u32 = 1 << 31;
const CONF_UPDATE_EN: u32 = 1 << 22;
const USE_XTAL: u32 = 1 << 21;
const DIVCNT_RST: u32 = 1;
const XTAL_TICKS: Ticks = 12;

/// What a stage's end did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Ended {
    Nothing,
    Interrupt,
    Reset(Reset),
}

#[derive(Debug, Clone)]
pub(super) struct Mwdt {
    group: usize,
    /// WDTCONFIG0–5 as written.
    pub(super) regs: [u32; 6],
    stages: Stages,
    /// USE_XTAL in effect.
    xtal: bool,
    /// APB_CLK's cycle in ticks, and when it last changed.
    apb: Ticks,
    apb_since: Ticks,
}

/// The stages' actions in a WDTCONFIG0 value.
fn actions(config0: u32) -> [Action; 4] {
    [29, 27, 25, 23].map(|shift| (config0 >> shift & 3) as Action)
}

/// The prescaler's divisor in a WDTCONFIG1 value.
fn divisor(config1: u32) -> u64 {
    match config1 >> 16 {
        0 => 65536,
        p => u64::from(p),
    }
}

impl Mwdt {
    /// From a reset at `since`, as if its reset values had been updated (every stage
    /// off), APB_CLK's cycle `apb` ticks from there.
    pub(super) fn new(group: usize, regs: [u32; 6], apb: Ticks, since: Ticks) -> Self {
        let holds = [2, 3, 4, 5].map(|n| u64::from(regs[n]));
        Mwdt {
            group,
            regs,
            stages: Stages::new(actions(regs[0]), holds, divisor(regs[1])),
            xtal: regs[0] & USE_XTAL != 0,
            apb,
            apb_since: since,
        }
    }

    /// The clock's edges by `t`.
    fn edges(&self, t: Ticks) -> u64 {
        if self.xtal {
            t / XTAL_TICKS
        } else {
            t.saturating_sub(self.apb_since) / self.apb
        }
    }

    /// The tick of the clock's edge `e`.
    fn edge_time(&self, e: u64) -> Option<Ticks> {
        let t = if self.xtal {
            u128::from(e) * u128::from(XTAL_TICKS)
        } else {
            u128::from(self.apb_since) + u128::from(e) * u128::from(self.apb)
        };
        Ticks::try_from(t).ok()
    }

    pub(super) fn next_event(&self) -> Option<Ticks> {
        self.edge_time(self.stages.end_edge()?)
    }

    /// Ends the running stage if it ends at `at`.
    pub(super) fn fire(&mut self, at: Ticks) -> Ended {
        if self.next_event() != Some(at) {
            return Ended::Nothing;
        }
        match self.stages.end(self.edges(at)) {
            1 => Ended::Interrupt,
            2 => Ended::Reset(Reset::mwdt(self.group, false)),
            3 => Ended::Reset(Reset::mwdt(self.group, true)),
            _ => Ended::Nothing,
        }
    }

    /// APB_CLK's new cycle, from `now`.
    pub(super) fn clock_applied(&mut self, now: Ticks, apb: Ticks) {
        if apb == self.apb {
            return;
        }
        self.stages.rebase(self.edges(now));
        self.apb = apb;
        self.apb_since = now;
        self.stages.reorigin(self.edges(now));
    }

    /// REGCLK's WDT_CLK_IS_ACTIVE, from `now`.
    pub(super) fn set_clock_on(&mut self, now: Ticks, on: bool) {
        self.stages.rebase(self.edges(now));
        self.stages.set_clocked(on);
    }

    /// A feed at `now`.
    pub(super) fn feed(&mut self, now: Ticks) {
        self.stages.rebase(self.edges(now));
        self.stages.feed();
    }

    /// A write of WDTCONFIG`n` (the key checked), `bits` its writable bits.
    pub(super) fn write(&mut self, now: Ticks, n: usize, value: u32, bits: u32) {
        self.stages.rebase(self.edges(now));
        self.regs[n] = value & bits;
        match n {
            CONFIG0 => {
                if value & CONF_UPDATE_EN != 0 {
                    self.update(now);
                }
                self.stages.set_enabled(value & EN != 0);
            }
            CONFIG1 if value & DIVCNT_RST != 0 => self.stages.clear_prescaler(),
            _ => {}
        }
    }

    /// CONF_UPDATE_EN at `now`, after the base moved there.
    fn update(&mut self, now: Ticks) {
        self.stages.actions = actions(self.regs[0]);
        self.stages.holds = [2, 3, 4, 5].map(|n| u64::from(self.regs[n]));
        self.stages.set_prescale(divisor(self.regs[1]));
        let xtal = self.regs[0] & USE_XTAL != 0;
        if xtal != self.xtal {
            self.xtal = xtal;
            self.stages.reorigin(self.edges(now));
        }
    }
}
