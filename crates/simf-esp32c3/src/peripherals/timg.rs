//! A timer group (TRM v1.4 chapter 11; §12.2.2.3): its timer T0 ([`super::timg_t0`]), its
//! interrupt registers, its RTC slow clock calibration and its watchdog's registers.
//!
//! **Interrupts** (§11.2.6, Registers 11.24–11.27): bit 0 is T0's, bit 1 the watchdog's.
//! An alarm sets RAW whatever ENA is; RAW stays set until INT_CLR (or a 1 written to RAW,
//! WTC) clears it; ST is RAW masked by ENA, a level source (T0: 32 for TIMG0, 34 for
//! TIMG1). REGCLK's TIMER_CLK_IS_ACTIVE gates T0's clock; CLK_EN (the register clock)
//! is stored.
//!
//! **Calibration** (§11.2.5, §11.3.4, Registers 11.18–11.20): XTAL_CLK's cycles are
//! counted while the selected slow clock counts RTC_CALI_MAX cycles. SimF's slow clocks
//! are their nominal frequencies (§6.2.3): RC_SLOW_CLK 136 kHz, RC_FAST_DIV_CLK 17.5 MHz
//! / 256; XTAL32K_CLK never counts, as on a board without a 32 kHz crystal (a DevKit's),
//! nor does CLK_SEL 3. A clock's k-th edge is at ⌈k / frequency⌉ ticks from power-on, as
//! the RTC watchdog's, and XTAL_CLK's every 12 ticks. A measurement started (START set,
//! or START_CYCLING set: periodic, as at reset) runs from the slow clock's first edge
//! after its start (an assumption: the TRM does not say where it begins) to the edge
//! RTC_CALI_MAX cycles later; there RDY (one-shot) or CYCLING_DATA_VLD (periodic) is set
//! and RTC_CALI_VALUE holds XTAL_CLK's edges between the two, which stays until the next
//! ends: 16 cycles of RC_SLOW_CLK, 4705.88 of XTAL_CLK, count 4705 or 4706 by where they
//! start. A periodic one starts again at the edge the last ended at. RDY clears with
//! START. TIMEOUT is set while the measurement running has taken more than
//! TIMEOUT_THRES XTAL_CLK cycles, the first one's from its start on (an assumption: the
//! TRM does not say what the timeout counts; esp-hal sets the threshold to 1 to end a
//! periodic measurement this way). TIMEOUT_RST_CNT is stored only.
//!
//! **Watchdog** ([`super::timg_wdt`]): WDTCONFIG0–5 and WDTFEED take a write only while
//! WDTWPROTECT holds the key 0x50D83AA1, its reset (unprotected); otherwise the write is
//! ignored (§12.2.2.3: "any other register of the same watchdog timer"). Its interrupt
//! is bit 1 (sources 33 for TIMG0, 35 for TIMG1). REGCLK's WDT_CLK_IS_ACTIVE gates its
//! clock.

use simf_mcu::Ticks;

use crate::chip::TICK_HZ;

use super::reset::Reset;
use super::timg_t0::{self, T0};
use super::timg_wdt::{self, Ended, Mwdt};

pub(crate) const TIMG0: u32 = 0x6001_F000;
pub(crate) const TIMG1: u32 = 0x6002_0000;

const WDTCONFIG: u32 = 0x48;
const WDTFEED: u32 = 0x60;
const WDTWPROTECT: u32 = 0x64;
const RTCCALICFG: u32 = 0x68;
const RTCCALICFG1: u32 = 0x6C;
const RTCCALICFG2: u32 = 0x80;
const INT_ENA: u32 = 0x70;
const INT_RAW: u32 = 0x74;
const INT_ST: u32 = 0x78;
const INT_CLR: u32 = 0x7C;
const NTIMERS_DATE: u32 = 0xF8;
const REGCLK: u32 = 0xFC;
/// T0's and the watchdog's interrupt bits.
const INT_BITS: u32 = 3;
/// NTIMERS_DATE's 28 bits and reset (Register 11.28).
const DATE_BITS: u32 = 0x0FFF_FFFF;
const DATE_RESET: u32 = 0x0200_6191;
/// REGCLK: CLK_EN, TIMER_CLK_IS_ACTIVE, WDT_CLK_IS_ACTIVE; the last two set at reset.
const REGCLK_BITS: u32 = 7 << 29;
const REGCLK_RESET: u32 = 3 << 29;
const TIMER_CLK_IS_ACTIVE: u32 = 1 << 30;
const WDT_CLK_IS_ACTIVE: u32 = 1 << 29;

/// WDTCONFIG0–5's resets (Registers 11.10–11.15) and the bits a program writes
/// (CONF_UPDATE_EN and DIVCNT_RST are write-only triggers).
const WDT_RESET: [u32; 6] = [
    0x0004_C000,
    0x0001_0000,
    0x018C_BA80,
    0x07FF_FFFF,
    0x000F_FFFF,
    0x000F_FFFF,
];
const WDT_BITS: [u32; 6] = [0xFFBF_F000, 0xFFFF_0000, !0, !0, !0, !0];
pub(crate) const WDT_KEY: u32 = 0x50D8_3AA1;
/// WDTCONFIG0's TIMG_WDT_FLASHBOOT_MOD_EN.
const FLASHBOOT_MOD_EN: u32 = 1 << 14;

const START: u32 = 1 << 31;
const RDY: u32 = 1 << 15;
const START_CYCLING: u32 = 1 << 12;
/// RTCCALICFG: START, MAX, CLK_SEL, START_CYCLING (RDY is read only).
const CFG_BITS: u32 = 0xFFFF_7000;
const CFG_RESET: u32 = 1 << 16 | 1 << 13 | START_CYCLING;
/// RTCCALICFG2: TIMEOUT_THRES, TIMEOUT_RST_CNT (TIMEOUT is read only).
const CFG2_BITS: u32 = 0xFFFF_FFF8;
const CFG2_RESET: u32 = 0x1ff_ffff << 7 | 3 << 3;
const VLD: u32 = 1;
const TIMEOUT: u32 = 1;

/// XTAL_CLK's cycle in ticks of 480 MHz.
const XTAL_TICKS: Ticks = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Idle,
    OneShot,
    Periodic,
}

#[derive(Debug, Clone)]
struct Calibration {
    cfg: u32,
    cfg2: u32,
    /// When the measurement, or the first of the periodic ones, was started.
    started: Ticks,
    /// RTC_CALI_VALUE.
    value: u32,
}

impl Calibration {
    fn mode(&self) -> Mode {
        if self.cfg & START_CYCLING != 0 {
            Mode::Periodic
        } else if self.cfg & START != 0 {
            Mode::OneShot
        } else {
            Mode::Idle
        }
    }

    fn max(&self) -> u64 {
        u64::from(self.cfg >> 16 & 0x7fff)
    }

    /// The selected clock's frequency as a fraction (Hz = num / den); None if it does
    /// not count.
    fn clock(&self) -> Option<(u128, u128)> {
        match self.cfg >> 13 & 3 {
            0 => Some((136_000, 1)),
            1 => Some((17_500_000, 256)),
            _ => None,
        }
    }

    /// The selected clock's edge the last measurement ended at by `now` (the first one's
    /// begin, if none has), and how many have ended; None if the clock does not
    /// count or nothing measures.
    fn edges(&self, now: Ticks) -> Option<(u64, u64)> {
        let (num, den) = self.clock()?;
        let passed = |t: Ticks| (u128::from(t) * num / (u128::from(TICK_HZ) * den)) as u64;
        // The first edge after the start.
        let first = passed(self.started) + 1;
        let ended = match (self.mode(), passed(now).checked_sub(first)) {
            (Mode::Idle, _) => return None,
            (_, None) => 0,
            (Mode::OneShot, Some(since)) => u64::from(since >= self.max()),
            // No cycles to count: each ends where it begins.
            (Mode::Periodic, Some(since)) => since.checked_div(self.max()).unwrap_or(1),
        };
        Some((first + ended * self.max(), ended))
    }

    /// The tick of the selected clock's edge `k`; 0 if it does not count.
    fn edge(&self, k: u64) -> Ticks {
        let (num, den) = self.clock().unwrap_or((1, 0));
        (u128::from(k) * u128::from(TICK_HZ) * den).div_ceil(num) as Ticks
    }

    /// Whether a measurement has ended by `now`.
    fn done(&self, now: Ticks) -> bool {
        self.edges(now).is_some_and(|(_, ended)| ended > 0)
    }

    /// Records the value of the last measurement that has ended: XTAL_CLK's edges between
    /// the two that bound it.
    fn settle(&mut self, now: Ticks) {
        if let Some((end, 1..)) = self.edges(now) {
            let crystal = |k: u64| self.edge(k) / XTAL_TICKS;
            self.value = (crystal(end) - crystal(end - self.max())) as u32;
        }
    }

    fn timed_out(&self, now: Ticks) -> bool {
        let since = match (self.mode(), self.edges(now)) {
            (Mode::Idle, _) | (Mode::OneShot, Some((_, 1..))) => return false,
            (Mode::Periodic, Some((begin, 1..))) if self.max() > 0 => self.edge(begin),
            _ => self.started,
        };
        (now - since) / XTAL_TICKS > u64::from(self.cfg2 >> 7)
    }

    fn write_cfg(&mut self, now: Ticks, value: u32) {
        self.settle(now);
        let new = value & CFG_BITS;
        let rose = |bit: u32| new & bit != 0 && self.cfg & bit == 0;
        if rose(START) || rose(START_CYCLING) {
            self.started = now;
        }
        self.cfg = new;
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Timg {
    t0: T0,
    int_ena: u32,
    int_raw: u32,
    date: u32,
    regclk: u32,
    wdt: Mwdt,
    key: u32,
    calibration: Calibration,
}

impl Timg {
    /// Group `group` from a reset at `since`, APB_CLK's cycle `apb` ticks from there.
    pub(crate) fn reset(group: usize, apb: Ticks, since: Ticks) -> Self {
        Timg {
            t0: T0::new(apb, since),
            int_ena: 0,
            int_raw: 0,
            date: DATE_RESET,
            regclk: REGCLK_RESET,
            wdt: Mwdt::new(group, WDT_RESET, apb, since),
            key: WDT_KEY,
            calibration: Calibration {
                cfg: CFG_RESET,
                cfg2: CFG2_RESET,
                started: since,
                value: 0,
            },
        }
    }
}

impl Timg {
    /// What ESP-IDF's bootloader does to TIMG0 (bootloader_config_wdt; its time is not
    /// modeled): the watchdog's FLASHBOOT_MOD_EN cleared and locked again; TIMG1's
    /// is untouched.
    pub(crate) fn boot(&mut self) {
        self.wdt.regs[timg_wdt::CONFIG0] &= !FLASHBOOT_MOD_EN;
        self.key = 0;
    }
}

/// The watchdog configuration register at `offset`, by number.
fn wdt_register(offset: u32) -> Option<usize> {
    (WDTCONFIG..WDTFEED)
        .contains(&offset)
        .then(|| ((offset - WDTCONFIG) / 4) as usize)
}

/// What a write to a timer group did that the chip must tell of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Notice {
    /// T0's divider was changed while it counts.
    DividerChanged,
}

impl Timg {
    /// INT_ST: RAW masked by ENA.
    pub(crate) fn int_st(&self) -> u32 {
        self.int_raw & self.int_ena
    }

    /// When T0's alarm fires or the watchdog's stage ends, whichever comes first.
    pub(crate) fn next_event(&self) -> Option<Ticks> {
        [self.t0.next_event(), self.wdt.next_event()]
            .into_iter()
            .flatten()
            .min()
    }

    /// Fires T0's alarm and ends the watchdog's stage if due at `at`; the reset the
    /// watchdog starts, if it does.
    pub(crate) fn fire(&mut self, at: Ticks) -> Option<Reset> {
        if self.t0.fire(at) {
            self.int_raw |= 1;
        }
        match self.wdt.fire(at) {
            Ended::Nothing => None,
            Ended::Interrupt => {
                self.int_raw |= 2;
                None
            }
            Ended::Reset(reset) => Some(reset),
        }
    }

    /// The crystal and APB_CLK stop at `now` (light sleep): T0 and the watchdog hold
    /// their counts, as with REGCLK's clocks off.
    pub(crate) fn stop(&mut self, now: Ticks) {
        self.t0.set_clock_on(now, false);
        self.wdt.set_clock_on(now, false);
    }

    /// The clocks run again from `now`, as REGCLK has them; the cycles in between lost.
    pub(crate) fn start(&mut self, now: Ticks) {
        self.t0
            .set_clock_on(now, self.regclk & TIMER_CLK_IS_ACTIVE != 0);
        self.wdt
            .set_clock_on(now, self.regclk & WDT_CLK_IS_ACTIVE != 0);
    }

    /// APB_CLK's new cycle, from `now`.
    pub(crate) fn clock_applied(&mut self, now: Ticks, apb: Ticks) {
        self.t0.clock_applied(now, apb);
        self.wdt.clock_applied(now, apb);
    }

    pub(crate) fn read(&mut self, now: Ticks, offset: u32) -> Option<u32> {
        if offset <= timg_t0::T0LOAD {
            return self.t0.read(offset);
        }
        if let Some(n) = wdt_register(offset) {
            return Some(self.wdt.regs[n]);
        }
        let c = &mut self.calibration;
        c.settle(now);
        match offset {
            WDTFEED => Some(0),
            WDTWPROTECT => Some(self.key),
            RTCCALICFG => {
                let rdy = c.mode() == Mode::OneShot && c.done(now);
                Some(c.cfg | if rdy { RDY } else { 0 })
            }
            RTCCALICFG1 => {
                let vld = c.mode() == Mode::Periodic && c.done(now);
                Some(c.value << 7 | if vld { VLD } else { 0 })
            }
            RTCCALICFG2 => Some(c.cfg2 | if c.timed_out(now) { TIMEOUT } else { 0 }),
            INT_ENA => Some(self.int_ena),
            INT_RAW => Some(self.int_raw),
            INT_ST => Some(self.int_st()),
            INT_CLR => Some(0),
            NTIMERS_DATE => Some(self.date),
            REGCLK => Some(self.regclk),
            _ => None,
        }
    }

    /// A write, and what it did that the chip must tell of.
    pub(crate) fn write(&mut self, now: Ticks, offset: u32, value: u32) -> Option<Notice> {
        if offset <= timg_t0::T0LOAD {
            return self
                .t0
                .write(now, offset, value)
                .then_some(Notice::DividerChanged);
        }
        if let Some(n) = wdt_register(offset) {
            if self.key == WDT_KEY {
                self.wdt.write(now, n, value, WDT_BITS[n]);
            }
            return None;
        }
        match offset {
            WDTFEED if self.key == WDT_KEY => self.wdt.feed(now),
            WDTWPROTECT => self.key = value,
            RTCCALICFG => self.calibration.write_cfg(now, value),
            RTCCALICFG2 => self.calibration.cfg2 = value & CFG2_BITS,
            INT_ENA => self.int_ena = value & INT_BITS,
            INT_RAW | INT_CLR => self.int_raw &= !(value & INT_BITS),
            NTIMERS_DATE => self.date = value & DATE_BITS,
            REGCLK => {
                self.regclk = value & REGCLK_BITS;
                self.t0.set_clock_on(now, value & TIMER_CLK_IS_ACTIVE != 0);
                self.wdt.set_clock_on(now, value & WDT_CLK_IS_ACTIVE != 0);
            }
            _ => {}
        }
        None
    }
}
