//! The LED PWM controller, LEDC (TRM v5.9 chapter 28): eight high-speed and eight
//! low-speed channels, each group with four timers, each output on its GPIO-matrix signal
//! (`ledc_hs_sig_out0–7` 71–78, `ledc_ls_sig_out0–7` 79–86) as pin changes at their ticks:
//! a PWM costs a few events a period, not one a count.
//!
//! - **Timers** (§28.2.2): the divider A + B/256 makes a count of A or A + 1 cycles, B of
//!   each 256 of A + 1, "evenly distributed": count k comes at ⌊k·(256·A + B)/256⌋ cycles
//!   (an assumption: the TRM gives no algorithm). The clock is REF_TICK (1 MHz), or with
//!   TICK_SEL the APB clock; a low-speed timer's then is SLOW_CLOCK, 8 MHz or, with
//!   LEDC_APB_CLK_SEL, the APB clock. RST holds the count at 0; PAUSE holds it. A new
//!   divider or resolution waits for the next overflow; a low-speed timer's for PARA_UP
//!   too.
//! - **Channels** (§28.2.3): high when the counter equals HPOINT, low when it equals
//!   HPOINT + DUTY[24:4], both latched at an overflow; a DUTY of 0 is always low and one
//!   the counter never reaches always high. DUTY[3:0] lengthens that many of every 16
//!   periods by a count (which ones is an assumption). Without SIG_OUT_EN the output is
//!   IDLE_LV.
//! - **When a channel takes its registers**: a high-speed one at the next overflow, a
//!   low-speed one at the next overflow after PARA_UP; at once while its timer does not
//!   count. DUTY_START begins a fade there and clears itself; every DUTY_CYCLE overflows
//!   the duty moves by DUTY_SCALE, DUTY_NUM times, then DUTY_CHNG_END. The driver sets the
//!   duty with a "fade" of one step of 0.
//! - **Interrupts**: INT_RAW bits 0–3 and 4–7 the high- and low-speed timers' overflows,
//!   8–15 and 16–23 the ends of the high- and low-speed fades.

use crate::chip::{TICK_HZ, Ticks};

/// Channel n's signal in the GPIO matrix: this + n (low speed: from 8 on).
pub(crate) const SIGNAL: usize = 71;
pub(crate) const CHANNELS: usize = 16;
const TIMERS: usize = 8;

const TIMER_BASE: u32 = 0x140;
const INT_RAW: u32 = 0x180;
const CONF: u32 = 0x190;

const SIG_OUT_EN: u32 = 1 << 2;
const IDLE_LV: u32 = 1 << 3;
const CHANNEL_PARA_UP: u32 = 1 << 4;
const DUTY_START: u32 = 1 << 31;
const DUTY_INC: u32 = 1 << 30;
const DUTY_MAX: u32 = 0x1ff_ffff;

const PAUSE: u32 = 1 << 23;
const RST: u32 = 1 << 24;
const TICK_SEL: u32 = 1 << 25;
const TIMER_PARA_UP: u32 = 1 << 26;
/// The counter's width.
const MAX_RES: u32 = 20;

/// A timer counting: from `start`, count k comes ⌊k·d/256⌋ clocks of `clock` ticks in, and
/// the counter then reads (first + k) mod 2^res.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Run {
    start: Ticks,
    first: u64,
    d: u64,
    res: u32,
    clock: Ticks,
    /// The count of the next overflow.
    overflow: u64,
}

impl Run {
    fn new(start: Ticks, first: u64, d: u64, res: u32, clock: Ticks) -> Self {
        let first = first % (1 << res);
        Run {
            start,
            first,
            d,
            res,
            clock,
            overflow: (1 << res) - first,
        }
    }

    fn period(&self) -> u64 {
        1 << self.res
    }

    /// The tick of count `k`.
    fn tick(&self, k: u64) -> Ticks {
        self.start + k * self.d / 256 * self.clock
    }

    /// The counts made by `t`.
    fn counts(&self, t: Ticks) -> u64 {
        let cycles = t.saturating_sub(self.start) / self.clock;
        ((cycles + 1) * 256 - 1) / self.d
    }

    fn value(&self, t: Ticks) -> u64 {
        (self.first + self.counts(t)) % self.period()
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct Timer {
    conf: u32,
    run: Option<Run>,
    /// The count while it does not count.
    held: u64,
    /// A new divider or resolution waits for the next overflow.
    update: bool,
}

#[derive(Debug, Clone, Copy)]
struct Fade {
    up: bool,
    left: u32,
    cycle: u32,
    scale: u32,
    count: u32,
}

#[derive(Debug, Clone, Default)]
struct Channel {
    conf0: u32,
    hpoint: u32,
    duty: u32,
    conf1: u32,
    // What the last latch took.
    on: bool,
    h: u64,
    current: u32,
    fade: Option<Fade>,
    /// The registers wait for the next overflow.
    update: bool,
    level: bool,
    /// The period's index since the latch, for the dither.
    period: u64,
    /// The level changes to come in this period, the last first.
    edges: Vec<(Ticks, bool)>,
}

impl Channel {
    fn output(&self) -> bool {
        if self.on {
            self.level
        } else {
            self.conf0 & IDLE_LV != 0
        }
    }

    /// The level changes of the period whose count 0 is count `base` of `run`, those at or
    /// after count `from`.
    fn plan(&mut self, run: &Run, base: i64, from: u64) {
        self.edges.clear();
        if !self.on {
            return;
        }
        let fraction = u64::from(self.current & 15);
        let k = self.period % 16;
        let dither = (k + 1) * fraction / 16 - k * fraction / 16;
        let high = self.h;
        let low = high + u64::from(self.current >> 4) + dither;
        let mut at = |count: u64, level: bool| {
            let k = base + count as i64;
            if count < run.period() && k >= from as i64 {
                self.edges.push((run.tick(k as u64), level));
            }
        };
        at(low, false);
        if low != high {
            at(high, true);
        }
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Ledc {
    conf: u32,
    raw: u32,
    enabled: u32,
    timers: [Timer; TIMERS],
    channels: [Channel; CHANNELS],
}

/// A channel's timer: of its own group.
fn timer_of(n: usize, conf0: u32) -> usize {
    n / 8 * 4 + (conf0 & 3) as usize
}

impl Ledc {
    pub(crate) fn new() -> Self {
        let mut ledc = Ledc::default();
        for t in &mut ledc.timers {
            t.conf = RST;
        }
        ledc
    }

    /// The channels' outputs now.
    pub(crate) fn outputs(&self) -> u16 {
        (0..CHANNELS).fold(0, |bits, n| {
            bits | u16::from(self.channels[n].output()) << n
        })
    }

    pub(crate) fn requests(&self) -> bool {
        self.raw & self.enabled != 0
    }

    pub(crate) fn load(&self, offset: u32, now: Ticks) -> u32 {
        match offset {
            0..TIMER_BASE => {
                let c = &self.channels[(offset / 0x14) as usize];
                match offset % 0x14 {
                    0x00 => c.conf0,
                    0x04 => c.hpoint,
                    0x08 => c.duty,
                    0x0c => c.conf1,
                    _ => c.current,
                }
            }
            TIMER_BASE..INT_RAW => {
                let t = &self.timers[((offset - TIMER_BASE) / 8) as usize];
                if offset.is_multiple_of(8) {
                    t.conf
                } else {
                    t.run.map_or(t.held, |r| r.value(now)) as u32
                }
            }
            INT_RAW => self.raw,
            0x184 => self.raw & self.enabled,
            0x188 => self.enabled,
            CONF => self.conf,
            _ => 0,
        }
    }

    pub(crate) fn store(&mut self, offset: u32, value: u32, now: Ticks) {
        match offset {
            0..TIMER_BASE => {
                let n = (offset / 0x14) as usize;
                let c = &mut self.channels[n];
                match offset % 0x14 {
                    0x00 => c.conf0 = value & !CHANNEL_PARA_UP,
                    0x04 => c.hpoint = value & 0xf_ffff,
                    0x08 => c.duty = value & DUTY_MAX,
                    0x0c => c.conf1 = value,
                    _ => return,
                }
                // A low-speed channel waits for PARA_UP; a high-speed one's DUTY for
                // DUTY_START, as the driver relies on.
                let takes = if n < 8 {
                    offset.is_multiple_of(0x14) || offset % 0x14 == 0x0c && value & DUTY_START != 0
                } else {
                    offset.is_multiple_of(0x14) && value & CHANNEL_PARA_UP != 0
                };
                if takes {
                    if self.timers[timer_of(n, self.channels[n].conf0)]
                        .run
                        .is_some()
                    {
                        self.channels[n].update = true;
                    } else {
                        self.latch(n);
                        self.replan(n, now);
                    }
                }
            }
            TIMER_BASE..INT_RAW if offset.is_multiple_of(8) => {
                let x = ((offset - TIMER_BASE) / 8) as usize;
                self.timers[x].conf = value & !TIMER_PARA_UP;
                if x < 4 || value & TIMER_PARA_UP != 0 {
                    self.timers[x].update = true;
                }
                self.restart(x, now);
            }
            0x188 => self.enabled = value & 0xff_ffff,
            0x18c => self.raw &= !value,
            CONF => {
                self.conf = value & 1;
                for x in 4..TIMERS {
                    self.restart(x, now);
                }
            }
            _ => {}
        }
    }

    /// Ticks a cycle of timer `x`'s clock.
    fn clock(&self, x: usize) -> Ticks {
        let apb = TICK_HZ / 80_000_000;
        if self.timers[x].conf & TICK_SEL == 0 {
            TICK_HZ / 1_000_000
        } else if x < 4 || self.conf & 1 != 0 {
            apb
        } else {
            TICK_HZ / 8_000_000
        }
    }

    /// The divider (in 256ths) and resolution of timer `x`; `None` while it does not count.
    fn setting(&self, x: usize) -> Option<(u64, u32)> {
        let conf = self.timers[x].conf;
        let d = u64::from(conf >> 5 & 0x3_ffff);
        (conf & (RST | PAUSE) == 0 && d >= 256).then(|| (d, (conf & 31).min(MAX_RES)))
    }

    /// Timer `x` after a change of its CONF or its clock.
    fn restart(&mut self, x: usize, now: Ticks) {
        let clock = self.clock(x);
        let setting = self.setting(x);
        let timer = &mut self.timers[x];
        match (timer.run, setting) {
            (Some(run), None) => {
                timer.held = run.value(now);
                timer.run = None;
            }
            (Some(run), Some(_)) if clock != run.clock => {
                timer.run = Some(Run::new(now, run.value(now), run.d, run.res, clock));
            }
            (None, Some((d, res))) => {
                timer.run = Some(Run::new(now, timer.held, d, res, clock));
                timer.update = false;
            }
            _ => {}
        }
        if timer.conf & RST != 0 {
            timer.held = 0;
        }
        for n in 0..CHANNELS {
            if timer_of(n, self.channels[n].conf0) == x {
                self.replan(n, now);
            }
        }
    }

    /// Channel `n` takes its registers.
    fn latch(&mut self, n: usize) {
        let c = &mut self.channels[n];
        c.update = false;
        c.on = c.conf0 & SIG_OUT_EN != 0;
        c.h = c.hpoint.into();
        if c.conf1 & DUTY_START != 0 || n >= 8 {
            c.current = c.duty;
            c.period = 0;
        }
        if c.conf1 & DUTY_START != 0 {
            c.conf1 &= !DUTY_START;
            let (left, cycle) = (c.conf1 >> 20 & 0x3ff, c.conf1 >> 10 & 0x3ff);
            c.fade = (left != 0 && cycle != 0).then_some(Fade {
                up: c.conf1 & DUTY_INC != 0,
                left,
                cycle,
                scale: c.conf1 & 0x3ff,
                count: 0,
            });
            if c.fade.is_none() {
                self.raw |= 1 << (8 + n);
            }
        }
    }

    /// Channel `n`'s edges from `now` on in its timer's period.
    fn replan(&mut self, n: usize, now: Ticks) {
        let c = &mut self.channels[n];
        match self.timers[timer_of(n, c.conf0)].run {
            Some(run) => {
                let counts = run.counts(now);
                let base = counts as i64 - run.value(now) as i64;
                c.plan(&run, base, counts);
            }
            None => c.edges.clear(),
        }
    }

    pub(crate) fn next_event(&self) -> Option<Ticks> {
        let overflows = self
            .timers
            .iter()
            .filter_map(|t| t.run.map(|r| r.tick(r.overflow)));
        let edges = self
            .channels
            .iter()
            .filter_map(|c| c.edges.last().map(|e| e.0));
        overflows.chain(edges).min()
    }

    /// Does what is due by `now`.
    pub(crate) fn advance(&mut self, now: Ticks) {
        while let Some(at) = self.next_event().filter(|&t| t <= now) {
            for x in 0..TIMERS {
                if let Some(run) = self.timers[x].run
                    && run.tick(run.overflow) == at
                {
                    self.overflow(x, run, at);
                }
            }
            for c in &mut self.channels {
                while let Some(&(t, level)) = c.edges.last()
                    && t <= at
                {
                    c.level = level;
                    c.edges.pop();
                }
            }
        }
    }

    /// Timer `x` overflows at `at`, at count `run.overflow`.
    fn overflow(&mut self, x: usize, mut run: Run, at: Ticks) {
        self.raw |= 1 << x;
        let setting = self.setting(x);
        let timer = &mut self.timers[x];
        match setting.filter(|_| std::mem::take(&mut timer.update)) {
            Some((d, res)) => run = Run::new(at, 0, d, res, run.clock),
            None => run.overflow += run.period(),
        }
        timer.run = Some(run);
        let base = run.counts(at);
        for n in x / 4 * 8..x / 4 * 8 + 8 {
            if timer_of(n, self.channels[n].conf0) != x {
                continue;
            }
            self.fade(n);
            if self.channels[n].update {
                self.latch(n);
            } else {
                self.channels[n].period += 1;
            }
            self.channels[n].plan(&run, base as i64, base);
        }
    }

    /// Channel `n`'s fade at an overflow.
    fn fade(&mut self, n: usize) {
        let c = &mut self.channels[n];
        let Some(f) = &mut c.fade else { return };
        f.count += 1;
        if f.count < f.cycle {
            return;
        }
        f.count = 0;
        c.current = if f.up {
            (c.current + (f.scale << 4)).min(DUTY_MAX)
        } else {
            c.current.saturating_sub(f.scale << 4)
        };
        f.left -= 1;
        if f.left == 0 {
            c.fade = None;
            self.raw |= 1 << (8 + n);
        }
    }
}

impl super::unit::Timed for Ledc {
    fn due(&self, _now: Ticks) -> Option<Ticks> {
        self.next_event()
    }
}
