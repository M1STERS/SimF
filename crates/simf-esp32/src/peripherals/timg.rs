//! A timer group (TRM v5.9 chapter 10): two timers, the LACT timer, the watchdog's registers
//! and the RTC clock's calibration.

use crate::chip::{TICK_HZ, Ticks};

/// Ticks of the 80 MHz APB clock.
const APB: Ticks = TICK_HZ / 80_000_000;
/// The crystal's cycles and the RC slow clock's, for the calibration.
const XTAL_HZ: u64 = 40_000_000;

const EN: u32 = 1 << 31;
const INCREASE: u32 = 1 << 30;
const AUTORELOAD: u32 = 1 << 29;
const EDGE_INT: u32 = 1 << 12;
const LEVEL_INT: u32 = 1 << 11;
const ALARM_EN: u32 = 1 << 10;

#[derive(Debug, Clone, Default)]
struct Timer {
    config: u32,
    /// Its count at tick `at`.
    count: u64,
    at: Ticks,
    latched: u64,
    alarm: u64,
    load: u64,
    raw: bool,
    edge: bool,
}

impl Timer {
    fn period(&self) -> Ticks {
        // DIVIDER: 0 is 65536, 1 is 2.
        let divider = match self.config >> 13 & 0xffff {
            0 => 65536,
            1 => 2,
            n => u64::from(n),
        };
        APB * divider
    }

    fn now(&self, t: Ticks) -> u64 {
        if self.config & EN == 0 {
            return self.count;
        }
        let steps = t.saturating_sub(self.at) / self.period();
        if self.config & INCREASE != 0 {
            self.count.wrapping_add(steps)
        } else {
            self.count.wrapping_sub(steps)
        }
    }

    /// Counts from here: `count` at the last step before `t`.
    fn rebase(&mut self, t: Ticks) {
        let count = self.now(t);
        if self.config & EN != 0 {
            self.at += t.saturating_sub(self.at) / self.period() * self.period();
        } else {
            self.at = t;
        }
        self.count = count;
    }

    fn next_event(&self) -> Option<Ticks> {
        if self.config & (EN | ALARM_EN) != EN | ALARM_EN {
            return None;
        }
        let steps = if self.config & INCREASE != 0 {
            self.alarm.saturating_sub(self.count)
        } else {
            self.count.saturating_sub(self.alarm)
        };
        Some(
            self.at
                .saturating_add(steps.saturating_mul(self.period()))
                .max(self.at),
        )
    }

    fn advance(&mut self, now: Ticks) {
        while let Some(t) = self.next_event().filter(|&t| t <= now) {
            // The alarm turns itself off.
            self.rebase(t);
            self.config &= !ALARM_EN;
            self.raw |= self.config & LEVEL_INT != 0;
            self.edge |= self.config & EDGE_INT != 0;
            if self.config & AUTORELOAD != 0 {
                self.count = self.load;
                self.at = t;
            }
        }
    }

    fn load(&self, register: u32) -> u32 {
        match register {
            0 => self.config,
            1 => self.latched as u32,
            2 => (self.latched >> 32) as u32,
            4 => self.alarm as u32,
            5 => (self.alarm >> 32) as u32,
            6 => self.load as u32,
            7 => (self.load >> 32) as u32,
            _ => 0,
        }
    }

    fn store(&mut self, register: u32, value: u32, now: Ticks) {
        let low = |v: &mut u64| *v = *v >> 32 << 32 | u64::from(value);
        let high = |v: &mut u64| *v = *v & 0xffff_ffff | u64::from(value) << 32;
        match register {
            0 => {
                self.rebase(now);
                self.config = value;
            }
            3 => self.latched = self.now(now),
            4 | 5 => {
                // (An alarm already passed is due from now, not from when it was passed.)
                self.rebase(now);
                if register == 4 {
                    low(&mut self.alarm);
                } else {
                    high(&mut self.alarm);
                }
            }
            6 => low(&mut self.load),
            7 => high(&mut self.load),
            8 => {
                self.count = self.load;
                self.at = now;
            }
            _ => {}
        }
    }
}

/// One group.
#[derive(Debug, Clone, Default)]
pub(crate) struct Timg {
    /// T0, T1 and LACT.
    timers: [Timer; 3],
    enabled: u32,
    /// The watchdog's registers, kept.
    watchdog: [u32; 8],
    lact_rtc: u32,
    calibration: u32,
    calibrated_at: Ticks,
}

/// Which timer and which of its registers.
fn timer(offset: u32) -> Option<(usize, u32)> {
    match offset {
        0x00..=0x20 => Some((0, offset / 4)),
        0x24..=0x44 => Some((1, (offset - 0x24) / 4)),
        0x70 => Some((2, 0)),
        0x78..=0x94 => Some((2, (offset - 0x74) / 4)),
        _ => None,
    }
}

impl Timg {
    /// Whether a write at `offset` only latches a count for the program to read
    /// (T0UPDATE, T1UPDATE and LACTUPDATE).
    pub(crate) fn latches(offset: u32) -> bool {
        matches!(offset, 0x0c | 0x30 | 0x80)
    }

    pub(crate) fn load(&self, offset: u32, now: Ticks) -> u32 {
        if let Some((k, register)) = timer(offset) {
            return self.timers[k].load(register);
        }
        match offset {
            0x48..=0x64 => self.watchdog[(offset as usize - 0x48) / 4],
            // RTCCALICFG: RDY once the cycles asked for have passed.
            0x68 => {
                let ready = u32::from(now >= self.calibrated_at) << 15;
                self.calibration & !(1 << 15) | ready
            }
            0x6c => {
                // The crystal's cycles in RTC_CALI_MAX of the slow clock's.
                let cycles = u64::from(self.calibration >> 16 & 0x7fff);
                let slow = match self.calibration >> 13 & 3 {
                    // RTC_MUX (the 150 kHz oscillator), 8 MHz / 256, the 32 kHz crystal.
                    1 => 8_000_000 / 256,
                    2 => 32_768,
                    _ => super::RTC_SLOW_HZ,
                };
                (((cycles * XTAL_HZ + slow / 2) / slow) as u32) << 7
            }
            0x74 => self.lact_rtc,
            0x98 => self.enabled,
            0x9c => self.raw(),
            0xa0 => self.raw() & self.enabled,
            0xf8 => 0x0160_4290,
            _ => 0,
        }
    }

    pub(crate) fn store(&mut self, offset: u32, value: u32, now: Ticks) {
        if let Some((k, register)) = timer(offset) {
            return self.timers[k].store(register, value, now);
        }
        match offset {
            0x48..=0x64 => self.watchdog[(offset as usize - 0x48) / 4] = value,
            0x68 => {
                if value & !self.calibration & 1 << 31 != 0 {
                    let cycles = u64::from(value >> 16 & 0x7fff);
                    self.calibrated_at = now + cycles * (TICK_HZ / super::RTC_SLOW_HZ);
                }
                self.calibration = value;
            }
            0x74 => self.lact_rtc = value,
            0x98 => self.enabled = value & 15,
            // INT_CLR: T0, T1, the watchdog, LACT.
            0xa4 => {
                for (k, bit) in [0, 1, 3].into_iter().enumerate() {
                    if value & 1 << bit != 0 {
                        self.timers[k].raw = false;
                    }
                }
            }
            _ => {}
        }
    }

    fn raw(&self) -> u32 {
        [0, 1, 3]
            .into_iter()
            .zip(&self.timers)
            .fold(0, |raw, (bit, t)| raw | u32::from(t.raw) << bit)
    }

    /// The level interrupts asked for: T0, T1, the watchdog, LACT.
    pub(crate) fn requests(&self) -> u32 {
        self.raw() & self.enabled
    }

    pub(crate) fn next_event(&self) -> Option<Ticks> {
        self.timers.iter().filter_map(Timer::next_event).min()
    }

    pub(crate) fn advance(&mut self, now: Ticks) {
        for t in &mut self.timers {
            t.advance(now);
        }
    }
}

impl super::unit::Timed for Timg {
    fn due(&self, _now: Ticks) -> Option<Ticks> {
        self.next_event()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Microseconds, with a divider of 80.
    const US: Ticks = TICK_HZ / 1_000_000;

    fn group(config: u32, alarm: u32) -> Timg {
        let mut g = Timg::default();
        g.store(0x98, 1, 0);
        g.store(0x18, 1000, 0);
        g.store(0x20, 1, 0);
        g.store(0x10, alarm, 0);
        g.store(0x00, config | 80 << 13 | LEVEL_INT | ALARM_EN | EN, 0);
        g
    }

    fn count(g: &mut Timg, now: Ticks) -> u32 {
        g.store(0x0c, 1, now);
        g.load(0x04, now)
    }

    /// Up from 1000 and down from it, to alarms 50 away, with and without AUTORELOAD (TRM
    /// v5.9 §10.2.3 and §10.2.4).
    #[test]
    fn a_timer_counts_both_ways_and_reloads() {
        for (config, alarm, after) in [
            (INCREASE, 1050, 1060),
            (INCREASE | AUTORELOAD, 1050, 1010),
            (0, 950, 940),
            (AUTORELOAD, 950, 990),
        ] {
            let mut g = group(config, alarm);
            assert_eq!(g.next_event(), Some(50 * US));
            g.advance(50 * US);
            assert_eq!(g.requests(), 1);
            assert_eq!(count(&mut g, 60 * US), after);
            // The alarm turns itself off.
            assert_eq!(g.next_event(), None);
        }
    }

    /// An alarm set behind the count is due at once, not when the count was there.
    #[test]
    fn an_alarm_already_passed_is_due_now() {
        let mut g = group(INCREASE | AUTORELOAD, 5000);
        g.store(0x10, 1100, 300 * US);
        let due = g.next_event().unwrap();
        assert!((299 * US..=300 * US).contains(&due), "{due}");
        g.advance(300 * US);
        assert_eq!(count(&mut g, 310 * US), 1010);
    }
}
