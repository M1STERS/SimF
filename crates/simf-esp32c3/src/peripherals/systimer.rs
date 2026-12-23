//! SYSTIMER (TRM v1.4 chapter 10, Registers 10.1–10.24): two counters and three alarms.
//!
//! - **Counting**: 52 bits, one count per edge of CNT_CLK, which is XTAL_CLK (40 MHz)
//!   divided by 3 and by 2 in turn: 16 MHz on average (§10.3). The TRM does not give the
//!   phase; SimF's first edge is 3 XTAL_CLK cycles after reset. Unit 0 works from reset,
//!   unit 1 once its WORK_EN is set (CONF's reset, 0x4600_0000); a stopped unit keeps its
//!   count.
//! - **Reading**: an UPDATE (OP bit 30) latches the count into VALUE_HI/LO and sets
//!   VALUE_VALID (OP bit 29), at once (the TRM gives no latency); the values stay until
//!   the next UPDATE (§10.4.1). The bits are those of esp32c3's PAC 0.33 (Espressif's
//!   SVD), which esp-hal uses; the TRM's diagram is read both ways.
//! - **Loading**: LOAD_HI/LO, then UNITn_LOAD, sets the count. A core or system reset
//!   starts both counts from 0 again; a CPU reset leaves them.
//! - **The alarms** (§10.4.2–10.4.4): comparator x compares the count of the unit its
//!   TARGETx_CONF selects with the value COMPx_LOAD took from TARGETx_HI/LO (target
//!   mode), or with its start count plus n periods (period mode; the period too is taken
//!   at COMPx_LOAD, Table 10.4-3). It works while CONF's TARGETx_WORK_EN is set. In
//!   target mode it fires when the count reaches the target, or **at once** if the
//!   target is already behind the count by less than 2⁵¹ − 1 (Table 10.4-2); further
//!   behind, it fires after the count wraps. A target alarm fires once, until the
//!   comparator starts again. **The start** (COMPx_LOAD, TARGETx_WORK_EN set, or a
//!   change of PERIOD_MODE or TIMER_UNIT_SEL; the TRM does not say which counts as
//!   "t1" in period mode) takes the count then: an assumption.
//!   A period of 0 never fires (the TRM does not say; firing would raise an alarm
//!   before COMPx_LOAD takes the period, when PERIOD_MODE is set first). Each alarm
//!   sets its raw interrupt
//!   bit, held until INT_CLR (or a 1 written to INT_RAW, R/WTC) clears it; INT_ST is
//!   RAW & ENA (stated for the timer groups, assumed here) and drives sources 37–39.
//!   CORE0_STALL_EN is stored: SimF never stalls the CPU.

use simf_mcu::Ticks;

pub(crate) const BASE: u32 = 0x6002_3000;
const CONF: u32 = 0x00;
const OP: [u32; 2] = [0x04, 0x08];
const LOAD_HI: [u32; 2] = [0x0C, 0x14];
const LOAD_LO: [u32; 2] = [0x10, 0x18];
const TARGET_HI: [u32; 3] = [0x1C, 0x24, 0x2C];
const TARGET_LO: [u32; 3] = [0x20, 0x28, 0x30];
const TARGET_CONF: [u32; 3] = [0x34, 0x38, 0x3C];
const VALUE_HI: [u32; 2] = [0x40, 0x48];
const VALUE_LO: [u32; 2] = [0x44, 0x4C];
const COMP_LOAD: [u32; 3] = [0x50, 0x54, 0x58];
const LOAD: [u32; 2] = [0x5C, 0x60];
const INT_ENA: u32 = 0x64;
const INT_RAW: u32 = 0x68;
const INT_CLR: u32 = 0x6C;
const INT_ST: u32 = 0x70;
const DATE: u32 = 0xFC;
const DATE_VALUE: u32 = 0x0200_6171;

const CONF_RESET: u32 = 0x4600_0000;
/// CONF's bits 31:22 (21:0 are reserved).
const CONF_BITS: u32 = 0xFFC0_0000;
/// UNITn_WORK_EN.
const WORK_EN: [u32; 2] = [1 << 30, 1 << 29];
/// TARGETx_WORK_EN.
const TARGET_WORK_EN: [u32; 3] = [1 << 24, 1 << 23, 1 << 22];
const UPDATE: u32 = 1 << 30;
const VALUE_VALID: u32 = 1 << 29;
/// TARGETx_CONF: TIMER_UNIT_SEL, PERIOD_MODE, PERIOD (Register 10.16).
const UNIT_SEL: u32 = 1 << 31;
const PERIOD_MODE: u32 = 1 << 30;
const PERIOD: u32 = 0x3FF_FFFF;
const TARGET_CONF_BITS: u32 = UNIT_SEL | PERIOD_MODE | PERIOD;
/// The three alarms' interrupt bits.
const INT_BITS: u32 = 7;

const MASK: u64 = (1 << 52) - 1;
/// How far behind the count a target may lie and still fire at once (Table 10.4-2).
const BEHIND: u64 = (1 << 51) - 1;
/// Ticks of 480 MHz an XTAL_CLK cycle.
const XTAL_TICKS: Ticks = 12;

/// Whether `address` is UNIT0_OP or UNIT1_OP.
pub(crate) fn is_op(address: u32) -> bool {
    OP.iter().any(|o| BASE + o == address)
}

/// CNT_CLK's edges by `now`: two in every 5 XTAL_CLK cycles, after the 3rd and the 5th.
fn edges(now: Ticks) -> u64 {
    let x = now / XTAL_TICKS;
    2 * (x / 5) + u64::from(x % 5 >= 3)
}

/// The tick of CNT_CLK's `e`-th edge (1 = the first), the inverse of [`edges`].
fn edge_time(e: u64) -> Ticks {
    if e == 0 {
        return 0;
    }
    let j = (e - 1) / 2;
    let x = if (e - 1).is_multiple_of(2) {
        5 * j + 3
    } else {
        5 * j + 5
    };
    XTAL_TICKS * x
}

#[derive(Debug, Clone, Copy, Default)]
struct Unit {
    /// The count at `since` (in edges).
    count: u64,
    since: u64,
    load: u64,
    latched: u64,
    valid: bool,
}

#[derive(Debug, Clone, Copy, Default)]
struct Comparator {
    hi: u32,
    lo: u32,
    conf: u32,
    /// What COMPx_LOAD took.
    target: u64,
    period: u64,
    /// Waiting for its alarm.
    armed: bool,
    /// The count its alarm fires at.
    alarm: u64,
    /// When it fires at once, if it does.
    at_once: Option<Ticks>,
}

impl Comparator {
    fn unit(&self) -> usize {
        usize::from(self.conf & UNIT_SEL != 0)
    }

    fn period_mode(&self) -> bool {
        self.conf & PERIOD_MODE != 0
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Systimer {
    conf: u32,
    units: [Unit; 2],
    comps: [Comparator; 3],
    int_ena: u32,
    int_raw: u32,
    /// CNT_CLK stopped: the chip is in light sleep.
    stopped: bool,
}

impl Systimer {
    /// From a reset at `now`: the counts start from 0 there.
    pub(crate) fn reset(now: Ticks) -> Self {
        let unit = Unit {
            since: edges(now),
            ..Unit::default()
        };
        Systimer {
            conf: CONF_RESET,
            units: [unit; 2],
            comps: [Comparator::default(); 3],
            int_ena: 0,
            int_raw: 0,
            stopped: false,
        }
    }
}

/// Whether `alarm` lies at or behind `count`, by less than [`BEHIND`].
fn passed(count: u64, alarm: u64) -> bool {
    count.wrapping_sub(alarm) & MASK < BEHIND
}

impl Systimer {
    fn running(&self, n: usize) -> bool {
        self.conf & WORK_EN[n] != 0 && !self.stopped
    }

    /// The crystal stops at `now` (light sleep): the counts hold.
    pub(crate) fn stop_clock(&mut self, now: Ticks) {
        for n in 0..2 {
            self.units[n].count = self.count(n, now);
        }
        self.stopped = true;
    }

    /// The crystal runs again from `now`: the counts go on from what they held, the
    /// edges in between lost.
    pub(crate) fn start_clock(&mut self, now: Ticks) {
        for u in &mut self.units {
            u.since = edges(now);
        }
        self.stopped = false;
    }

    fn count(&self, n: usize, now: Ticks) -> u64 {
        let u = &self.units[n];
        if self.running(n) {
            (u.count + edges(now) - u.since) & MASK
        } else {
            u.count
        }
    }

    /// The masked interrupt status, INT_ST: the alarms' sources (37 + x).
    pub(crate) fn int_st(&self) -> u32 {
        self.int_raw & self.int_ena
    }

    /// Comparator `x` starts at `now`: its alarm count from the target, or from the
    /// count now plus a period.
    fn start(&mut self, x: usize, now: Ticks) {
        let count = self.count(self.comps[x].unit(), now);
        let c = &mut self.comps[x];
        c.armed = true;
        c.at_once = None;
        if c.period_mode() {
            c.alarm = (count + c.period) & MASK;
            c.armed = c.period != 0;
        } else {
            c.alarm = c.target;
            if passed(count, c.alarm) {
                c.at_once = Some(now);
            }
        }
    }

    /// After a unit's count changed by a load or a stop/start: a target now passed fires
    /// at once.
    fn recheck(&mut self, now: Ticks) {
        for x in 0..3 {
            let count = self.count(self.comps[x].unit(), now);
            let c = &mut self.comps[x];
            if c.armed && c.at_once.is_none() && !c.period_mode() && passed(count, c.alarm) {
                c.at_once = Some(now);
            }
        }
    }

    /// When comparator `x` fires next, if it will.
    fn fire_time(&self, x: usize) -> Option<Ticks> {
        let c = &self.comps[x];
        if !c.armed || self.conf & TARGET_WORK_EN[x] == 0 {
            return None;
        }
        if c.at_once.is_some() {
            return c.at_once;
        }
        let n = c.unit();
        if !self.running(n) {
            return None;
        }
        let u = &self.units[n];
        let ahead = c.alarm.wrapping_sub(u.count) & MASK;
        Some(edge_time(u.since + ahead))
    }

    /// The next alarm's time, if any.
    pub(crate) fn next_event(&self) -> Option<Ticks> {
        (0..3).filter_map(|x| self.fire_time(x)).min()
    }

    /// Fires the alarms due at `at`.
    pub(crate) fn fire(&mut self, at: Ticks) {
        for x in 0..3 {
            if self.fire_time(x) != Some(at) {
                continue;
            }
            self.int_raw |= 1 << x;
            let c = &mut self.comps[x];
            c.at_once = None;
            if c.period_mode() {
                c.alarm = (c.alarm + c.period) & MASK;
            } else {
                c.armed = false;
            }
        }
    }

    pub(crate) fn read(&self, _now: Ticks, offset: u32) -> Option<u32> {
        let unit = |regs: [u32; 2]| regs.iter().position(|r| *r == offset);
        let comp = |regs: [u32; 3]| regs.iter().position(|r| *r == offset);
        match offset {
            CONF => return Some(self.conf),
            DATE => return Some(DATE_VALUE),
            INT_ENA => return Some(self.int_ena),
            INT_RAW => return Some(self.int_raw),
            INT_ST => return Some(self.int_st()),
            INT_CLR => return Some(0),
            _ => {}
        }
        if let Some(n) = unit(OP) {
            return Some(if self.units[n].valid { VALUE_VALID } else { 0 });
        }
        if let Some(n) = unit(LOAD_HI) {
            return Some((self.units[n].load >> 32) as u32);
        }
        if let Some(n) = unit(LOAD_LO) {
            return Some(self.units[n].load as u32);
        }
        if let Some(n) = unit(VALUE_HI) {
            return Some((self.units[n].latched >> 32) as u32);
        }
        if let Some(n) = unit(VALUE_LO) {
            return Some(self.units[n].latched as u32);
        }
        if unit(LOAD).is_some() || comp(COMP_LOAD).is_some() {
            return Some(0);
        }
        if let Some(x) = comp(TARGET_HI) {
            return Some(self.comps[x].hi);
        }
        if let Some(x) = comp(TARGET_LO) {
            return Some(self.comps[x].lo);
        }
        if let Some(x) = comp(TARGET_CONF) {
            return Some(self.comps[x].conf);
        }
        None
    }

    pub(crate) fn write(&mut self, now: Ticks, offset: u32, value: u32) {
        let unit = |regs: [u32; 2]| regs.iter().position(|r| *r == offset);
        let comp = |regs: [u32; 3]| regs.iter().position(|r| *r == offset);
        match offset {
            CONF => {
                // A unit stopped or started keeps its count from now.
                for n in 0..2 {
                    let count = self.count(n, now);
                    self.units[n].count = count;
                    self.units[n].since = edges(now);
                }
                let old = self.conf;
                self.conf = value & CONF_BITS;
                for (x, bit) in TARGET_WORK_EN.into_iter().enumerate() {
                    if self.conf & bit != 0 && old & bit == 0 {
                        self.start(x, now);
                    }
                }
                self.recheck(now);
                return;
            }
            INT_ENA => {
                self.int_ena = value & INT_BITS;
                return;
            }
            INT_RAW | INT_CLR => {
                self.int_raw &= !(value & INT_BITS);
                return;
            }
            _ => {}
        }
        if let Some(n) = unit(OP) {
            if value & UPDATE != 0 {
                // Writing UPDATE clears VALUE_VALID; the latch sets it again (WTC/SS).
                self.units[n].latched = self.count(n, now);
                self.units[n].valid = true;
            }
        } else if let Some(n) = unit(LOAD_HI) {
            let lo = self.units[n].load & 0xffff_ffff;
            self.units[n].load = u64::from(value & 0xf_ffff) << 32 | lo;
        } else if let Some(n) = unit(LOAD_LO) {
            let hi = self.units[n].load & !0xffff_ffff;
            self.units[n].load = hi | u64::from(value);
        } else if let Some(n) = unit(LOAD) {
            if value & 1 != 0 {
                self.units[n].count = self.units[n].load;
                self.units[n].since = edges(now);
                self.recheck(now);
            }
        } else if let Some(x) = comp(TARGET_HI) {
            self.comps[x].hi = value & 0xf_ffff;
        } else if let Some(x) = comp(TARGET_LO) {
            self.comps[x].lo = value;
        } else if let Some(x) = comp(TARGET_CONF) {
            let old = self.comps[x].conf;
            self.comps[x].conf = value & TARGET_CONF_BITS;
            if (old ^ self.comps[x].conf) & (UNIT_SEL | PERIOD_MODE) != 0 {
                self.start(x, now);
            }
        } else if let Some(x) = comp(COMP_LOAD)
            && value & 1 != 0
        {
            let c = &mut self.comps[x];
            c.target = u64::from(c.hi) << 32 | u64::from(c.lo);
            c.period = u64::from(c.conf & PERIOD);
            self.start(x, now);
        }
    }
}
