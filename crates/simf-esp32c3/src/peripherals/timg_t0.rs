//! A timer group's timer T0 (TRM v1.4 §11.2, Registers 11.1–11.9).
//!
//! - **Its clock**: XTAL_CLK (USE_XTAL 1) or APB_CLK (0), on while REGCLK's
//!   TIMER_CLK_IS_ACTIVE is set, divided by the prescaler: DIVIDER 2–65535 as written, 1
//!   as 2, 0 as 65536 (§11.2.1). XTAL_CLK's edges come every 12 ticks from 0; APB_CLK's
//!   every APB cycle from the last change of its rate, which the chip applies at the end
//!   of the step that wrote the clock registers, as the CPU's.
//! - **The count**: 54 bits, up or down (INCREASE, which turns it at once), wrapping, on
//!   each edge of the prescaler's output while EN is set; frozen otherwise. The prescaler
//!   counts only while the timer counts, and keeps its count across a change of clock or
//!   direction and across a reload (assumptions: the TRM does not say). DIVIDER_RST
//!   clears its count. The TRM says a divider changed while EN is set gives an
//!   unpredictable result: SimF applies it at once (a count past the new divider counts
//!   at the next edge), and warns.
//! - **Reading**: a write to T0UPDATE latches the count into T0LO/T0HI at once, and
//!   T0UPDATE reads 0 at once (the TRM gives no latency); the latch holds until the next
//!   write.
//! - **Reloading**: T0LOAD loads LOADHI/LOADLO at once (§11.2.4).
//! - **The alarm** (§11.2.3), while ALARM_EN is set: Tables 11.2-1 and 11.2-2 are one
//!   rule in 54-bit arithmetic, counting up it fires at once if (count − alarm) mod 2⁵⁴
//!   < 2⁵³, otherwise when the count reaches the alarm; counting down, the same with
//!   (alarm − count). It compares only while EN is set too, as
//!   esp-hal's one-shot needs (it sets ALARM_EN with the timer stopped at 0 and the
//!   alarm at 0; the TRM does not say). It clears ALARM_EN, sets the raw interrupt bit,
//!   and with AUTORELOAD reloads the count.

use simf_mcu::Ticks;

pub(super) const T0CONFIG: u32 = 0x00;
const T0LO: u32 = 0x04;
const T0HI: u32 = 0x08;
const T0UPDATE: u32 = 0x0C;
const T0ALARMLO: u32 = 0x10;
const T0ALARMHI: u32 = 0x14;
const T0LOADLO: u32 = 0x18;
const T0LOADHI: u32 = 0x1C;
pub(super) const T0LOAD: u32 = 0x20;

const EN: u32 = 1 << 31;
const INCREASE: u32 = 1 << 30;
const AUTORELOAD: u32 = 1 << 29;
const DIVIDER: u32 = 0xFFFF << 13;
const DIVIDER_RST: u32 = 1 << 12;
const ALARM_EN: u32 = 1 << 10;
const USE_XTAL: u32 = 1 << 9;
const CONFIG_BITS: u32 = EN | INCREASE | AUTORELOAD | DIVIDER | ALARM_EN | USE_XTAL;
/// INCREASE, AUTORELOAD, DIVIDER 1 (Register 11.1).
const CONFIG_RESET: u32 = 0x6000_2000;

const MASK: u64 = (1 << 54) - 1;
const HALF: u64 = 1 << 53;
/// The high registers' 22 bits.
const HI_BITS: u32 = 0x3F_FFFF;
const XTAL_TICKS: Ticks = 12;

#[derive(Debug, Clone)]
pub(super) struct T0 {
    config: u32,
    /// The count at the base, the last time the timer's state changed.
    value: u64,
    /// The clock's edges by the base.
    base_edge: u64,
    /// The prescaler's count at the base.
    pre: u64,
    /// APB_CLK's cycle in ticks, and when it last changed.
    apb: Ticks,
    apb_since: Ticks,
    /// REGCLK's TIMER_CLK_IS_ACTIVE.
    clock_on: bool,
    alarm: u64,
    load: u64,
    latched: u64,
    /// When an alarm found passed fires.
    at_once: Option<Ticks>,
}

impl T0 {
    /// From a reset at `since`, APB_CLK's cycle `apb` ticks from there.
    pub(super) fn new(apb: Ticks, since: Ticks) -> Self {
        T0 {
            config: CONFIG_RESET,
            value: 0,
            base_edge: 0,
            pre: 0,
            apb,
            apb_since: since,
            clock_on: true,
            alarm: 0,
            load: 0,
            latched: 0,
            at_once: None,
        }
    }

    /// The clock's first-edge origin and its period.
    fn clock(&self) -> (Ticks, Ticks) {
        if self.config & USE_XTAL != 0 {
            (0, XTAL_TICKS)
        } else {
            (self.apb_since, self.apb)
        }
    }

    /// The clock's edges by `t`.
    fn edges(&self, t: Ticks) -> u64 {
        let (origin, period) = self.clock();
        t.saturating_sub(origin) / period
    }

    fn divisor(&self) -> u64 {
        match self.config >> 13 & 0xFFFF {
            0 => 65536,
            1 | 2 => 2,
            n => u64::from(n),
        }
    }

    fn counting(&self) -> bool {
        self.config & EN != 0 && self.clock_on
    }

    fn up(&self) -> bool {
        self.config & INCREASE != 0
    }

    fn value_at(&self, t: Ticks) -> u64 {
        if !self.counting() {
            return self.value;
        }
        let counts = (self.edges(t) - self.base_edge + self.pre) / self.divisor();
        if self.up() {
            self.value.wrapping_add(counts) & MASK
        } else {
            self.value.wrapping_sub(counts) & MASK
        }
    }

    /// Moves the base to `t`, before the timer's state changes.
    fn rebase(&mut self, t: Ticks) {
        if self.counting() {
            let n = self.edges(t) - self.base_edge + self.pre;
            self.value = self.value_at(t);
            self.pre = n % self.divisor();
        }
        self.base_edge = self.edges(t);
    }

    /// Whether the alarm is behind the count `v` by Tables 11.2-1 and 11.2-2.
    fn passed(&self, v: u64) -> bool {
        let behind = if self.up() {
            v.wrapping_sub(self.alarm)
        } else {
            self.alarm.wrapping_sub(v)
        };
        behind & MASK < HALF
    }

    /// After a change at `now`: an enabled alarm found passed fires at once.
    fn check(&mut self, now: Ticks) {
        let on = self.config & (ALARM_EN | EN) == ALARM_EN | EN;
        let passed = on && self.passed(self.value_at(now));
        self.at_once = passed.then_some(now);
    }

    /// When the alarm fires, if it will.
    pub(super) fn next_event(&self) -> Option<Ticks> {
        if self.config & (ALARM_EN | EN) != ALARM_EN | EN {
            return None;
        }
        if self.at_once.is_some() {
            return self.at_once;
        }
        if !self.counting() {
            return None;
        }
        let ahead = if self.up() {
            self.alarm.wrapping_sub(self.value)
        } else {
            self.value.wrapping_sub(self.alarm)
        } & MASK;
        let edge = u128::from(self.base_edge) + u128::from(ahead) * u128::from(self.divisor())
            - u128::from(self.pre);
        let (origin, period) = self.clock();
        Ticks::try_from(u128::from(origin) + edge * u128::from(period)).ok()
    }

    /// Fires the alarm if it is due at `at`; true if it fired.
    pub(super) fn fire(&mut self, at: Ticks) -> bool {
        if self.next_event() != Some(at) {
            return false;
        }
        self.rebase(at);
        self.config &= !ALARM_EN;
        self.at_once = None;
        if self.config & AUTORELOAD != 0 {
            self.value = self.load;
        }
        true
    }

    /// APB_CLK's new cycle, from `now`.
    pub(super) fn clock_applied(&mut self, now: Ticks, apb: Ticks) {
        if apb == self.apb {
            return;
        }
        self.rebase(now);
        self.apb = apb;
        self.apb_since = now;
        self.base_edge = self.edges(now);
    }

    /// REGCLK's TIMER_CLK_IS_ACTIVE, from `now`.
    pub(super) fn set_clock_on(&mut self, now: Ticks, on: bool) {
        self.rebase(now);
        self.clock_on = on;
        self.check(now);
    }

    pub(super) fn read(&self, offset: u32) -> Option<u32> {
        Some(match offset {
            T0CONFIG => self.config,
            T0LO => self.latched as u32,
            T0HI => (self.latched >> 32) as u32,
            T0ALARMLO => self.alarm as u32,
            T0ALARMHI => (self.alarm >> 32) as u32,
            T0LOADLO => self.load as u32,
            T0LOADHI => (self.load >> 32) as u32,
            T0UPDATE | T0LOAD => 0,
            _ => return None,
        })
    }

    /// A write; true if it changed the divider while the timer counts.
    pub(super) fn write(&mut self, now: Ticks, offset: u32, value: u32) -> bool {
        let lo = |v: u64| v & !0xFFFF_FFFF | u64::from(value);
        let hi = |v: u64| v & 0xFFFF_FFFF | u64::from(value & HI_BITS) << 32;
        let mut divider_changed = false;
        match offset {
            T0CONFIG => {
                self.rebase(now);
                let new = value & CONFIG_BITS;
                divider_changed = self.counting() && (new ^ self.config) & DIVIDER != 0;
                if value & DIVIDER_RST != 0 {
                    self.pre = 0;
                }
                self.config = new;
                self.base_edge = self.edges(now);
                self.pre = self.pre.min(self.divisor() - 1);
            }
            T0UPDATE => self.latched = self.value_at(now),
            T0ALARMLO => self.alarm = lo(self.alarm),
            T0ALARMHI => self.alarm = hi(self.alarm),
            T0LOADLO => self.load = lo(self.load),
            T0LOADHI => self.load = hi(self.load),
            T0LOAD => {
                self.rebase(now);
                self.value = self.load;
            }
            _ => return false,
        }
        self.check(now);
        divider_changed
    }
}
