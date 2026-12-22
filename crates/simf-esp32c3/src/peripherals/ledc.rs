//! The LED PWM controller, LEDC (TRM v1.4 chapter 32, `0x6001_9000`): four timers and
//! six channels, each channel's output on its GPIO-matrix signal (`ledc_ls_sig_out0–5`,
//! 45–50; Table 5.11-1) as pin changes at their ticks, so a PWM costs a few events a
//! period, not one per count.
//!
//! - **Timers** (§32.3.2): LEDC_CONF's APB_CLK_SEL picks the clock of all four (1 APB,
//!   2 RC_FAST at 192/7 ticks, 3 XTAL; 0, the reset value, is undefined: nothing counts
//!   and the program is warned). The divider A + B/256 (CLK_DIV[17:8] and [7:0]) makes
//!   a count of A or A + 1 cycles, B of each 256 of A + 1, "evenly distributed": count
//!   k comes at ⌊k·(256·A + B)/256⌋ cycles (an assumption: the TRM gives no algorithm).
//!   The counter counts 0 to 2^DUTY_RES − 1 and overflows to 0. RST holds it at 0
//!   (set at reset); PAUSE holds its count. A timer starts counting from its count at
//!   the store that releases it, with the CONF it has then; after that a new divider
//!   or resolution waits for PARA_UP and then the next overflow. A of 0 counts nothing
//!   (warned), a resolution above 14 counts 14 bits (warned).
//! - **Channels** (§32.3.3): the output goes high when the counter equals Hpoint and
//!   low when it equals Lpoint = Hpoint + DUTY[18:4], both latched at each overflow;
//!   at Hpoint = Lpoint it stays low, and an Lpoint the counter never reaches leaves it
//!   high, so DUTY 0 is always low and 2^DUTY_RES from Hpoint 0 always high (the TRM
//!   is silent on both: the literal rule). DUTY[3:0] lengthens that many of every 16
//!   periods by a count, period p of 16 when ⌊(p + 1)·f/16⌋ − ⌊p·f/16⌋ = 1 (which ones
//!   is an assumption). Without SIG_OUT_EN the output is IDLE_LV, at once. The output
//!   is low until the first edge.
//! - **PARA_UP** latches HPOINT, DUTY, SIG_OUT_EN, TIMER_SEL, OVF_CNT_EN and, with
//!   DUTY_START, a fade, at the next overflow (§32.3.3; the TRM also says "at once" for
//!   the fade's fields, §32.3.4: the overflow is taken); while the channel's timer does
//!   not count, at once, and its start then begins a period as an overflow does
//!   (without the overflow's interrupt, count or fade step).
//! - **Fades** (§32.3.4): every DUTY_CYCLE overflows Lpoint moves by DUTY_SCALE, up
//!   with DUTY_INC, DUTY_NUM times; then DUTY_CHNG_END. The first step comes DUTY_CYCLE
//!   overflows after the latch; DUTY stays within its 19 bits; DUTY_NUM or DUTY_CYCLE 0
//!   is no fade, and DUTY_CHNG_END comes at the latch. DUTY_R reads the duty in use.
//!   DUTY_START clears itself at the latch.
//! - **Overflow counter**: with OVF_CNT_EN, the OVF_NUM + 1-th overflow sets OVF_CNT
//!   and the count starts again; OVF_CNT_RESET clears it.
//! - **Interrupts**: INT_RAW bits 0–3 the timers' overflows, 4–9 the fades' ends, 10–15
//!   the overflow counters; INT_ST = INT_RAW & INT_ENA drives source 23 (LEDC_INTR).
//! - A store to the LEDC that changes an output changes it at the store's tick.
//!   SYSTEM's LEDC clock enable and reset are not modeled.

use simf_mcu::Ticks;

pub(crate) const BASE: u32 = 0x6001_9000;
/// The interrupt matrix's source (LEDC_INTR).
pub(crate) const SOURCE: u32 = 23;
/// Channel n's GPIO-matrix output signal is `SIGNAL + n`.
pub(crate) const SIGNAL: usize = 45;
pub(crate) const CHANNELS: usize = 6;
const TIMERS: usize = 4;

// A channel's registers, from 0x14·n (Registers 32.1–32.6).
const CONF0: u32 = 0x00;
const HPOINT: u32 = 0x04;
const DUTY: u32 = 0x08;
const CONF1: u32 = 0x0C;

/// The end of the six channels' registers.
const CHANNEL_END: u32 = 0x14 * CHANNELS as u32;
// A timer's, from 0xA0 + 8·x (Registers 32.7, 32.8).
const TIMER_BASE: u32 = 0xA0;
const INT_RAW: u32 = 0xC0;
const INT_ST: u32 = 0xC4;
const INT_ENA: u32 = 0xC8;
const INT_CLR: u32 = 0xCC;
const CONF: u32 = 0xD0;
const DATE: u32 = 0xFC;

const SIG_OUT_EN: u32 = 1 << 2;
const IDLE_LV: u32 = 1 << 3;
const PARA_UP: u32 = 1 << 4;
const OVF_CNT_EN: u32 = 1 << 15;
const OVF_CNT_RESET: u32 = 1 << 16;
/// CONF0's bits that read back (PARA_UP and OVF_CNT_RESET are write-only pulses).
const CONF0_BITS: u32 = 0xFFEF;
const DUTY_START: u32 = 1 << 31;
const DUTY_INC: u32 = 1 << 30;
const DUTY_MAX: u32 = 0x7_FFFF;

const PAUSE: u32 = 1 << 22;
const RST: u32 = 1 << 23;
const TIMER_PARA_UP: u32 = 1 << 25;
/// TIMERx_CONF's bits that read back.
const TIMER_BITS: u32 = 0x00FF_FFFF;
/// The counter's width.
const MAX_RES: u32 = 14;

/// INT_RAW's groups.
const DUTY_CHNG_END: u32 = 4;
const OVF_CNT: u32 = 10;

/// A clock's ticks a cycle, `num / den`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Clock {
    num: u64,
    den: u64,
}

/// A timer counting: from `start`, count k comes ⌊⌊k·d/256⌋·num/den⌋ ticks in, and the
/// counter then reads (first + k) mod 2^res.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Run {
    start: Ticks,
    first: u64,
    d: u64,
    res: u32,
    clock: Clock,
    /// The count of the next overflow.
    overflow: u64,
}

impl Run {
    fn new(start: Ticks, first: u64, d: u64, res: u32, clock: Clock) -> Self {
        let p = 1 << res;
        let first = first % p;
        Run {
            start,
            first,
            d,
            res,
            clock,
            overflow: p - first,
        }
    }

    fn period(&self) -> u64 {
        1 << self.res
    }

    /// The tick of count `k`.
    fn tick(&self, k: u64) -> Ticks {
        self.start + k * self.d / 256 * self.clock.num / self.clock.den
    }

    /// The counts made by `t` (at or after the start).
    fn counts(&self, t: Ticks) -> u64 {
        let x = t.saturating_sub(self.start);
        let cycles = ((x + 1) * self.clock.den - 1) / self.clock.num;
        ((cycles + 1) * 256 - 1) / self.d
    }

    fn value(&self, t: Ticks) -> u64 {
        (self.first + self.counts(t)) % self.period()
    }
}

#[derive(Debug, Clone)]
struct Timer {
    conf: u32,
    run: Option<Run>,
    /// The count while it does not count.
    held: u64,
    /// PARA_UP waiting for the next overflow.
    update: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Fade {
    inc: bool,
    left: u32,
    cycle: u32,
    scale: u32,
    count: u32,
}

#[derive(Debug, Clone)]
struct Channel {
    conf0: u32,
    hpoint: u32,
    duty: u32,
    conf1: u32,
    // What the last latch took.
    on: bool,
    timer: usize,
    h: u64,
    current: u32,
    fade: Option<Fade>,
    count_overflows: bool,
    overflows: u32,
    /// PARA_UP waiting for the next overflow.
    update: bool,
    /// The PWM's level, and the period's index since the latch (for the dither).
    level: bool,
    period: u64,
    /// The level changes to come in this period, in order.
    edges: Vec<(Ticks, bool)>,
}

impl Channel {
    fn reset() -> Self {
        Channel {
            conf0: 0,
            hpoint: 0,
            duty: 0,
            conf1: DUTY_INC,
            on: false,
            timer: 0,
            h: 0,
            current: 0,
            fade: None,
            count_overflows: false,
            overflows: 0,
            update: false,
            level: false,
            period: 0,
            edges: Vec::new(),
        }
    }

    fn output(&self) -> bool {
        if self.on {
            self.level
        } else {
            self.conf0 & IDLE_LV != 0
        }
    }

    /// The level changes of the period whose count 0 is count `base` of `run`, those
    /// at or after count `from`.
    fn plan(&mut self, run: &Run, base: i64, from: u64) {
        self.edges.clear();
        if !self.on {
            return;
        }
        let p = run.period();
        let f = u64::from(self.current & 0xF);
        let k = self.period % 16;
        let dither = (k + 1) * f / 16 - k * f / 16;
        let h = self.h;
        let l = h + u64::from(self.current >> 4) + dither;
        let mut at = |count: u64, level: bool| {
            let k = base + count as i64;
            if count < p && k >= from as i64 {
                self.edges.push((run.tick(k as u64), level));
            }
        };
        if l == h {
            at(h, false);
        } else {
            at(h, true);
            at(l, false);
        }
    }
}

/// What a store did: warnings for the program.
#[derive(Debug, Default)]
pub(crate) struct Written {
    pub(crate) warnings: Vec<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct Ledc {
    conf: u32,
    raw: u32,
    ena: u32,
    timers: [Timer; TIMERS],
    channels: [Channel; CHANNELS],
    /// The outputs the pads were last shown, and the tick a store changed one.
    shown: [bool; CHANNELS],
    show_at: Option<Ticks>,
    apb: Ticks,
    /// The clocks stopped: the chip is in light sleep.
    stopped: bool,
}

impl Ledc {
    /// The LEDC after reset, with APB cycles of `apb` ticks.
    pub(crate) fn reset(apb: Ticks) -> Self {
        Ledc {
            conf: 0,
            raw: 0,
            ena: 0,
            timers: std::array::from_fn(|_| Timer {
                conf: RST,
                run: None,
                held: 0,
                update: false,
            }),
            channels: std::array::from_fn(|_| Channel::reset()),
            shown: [false; CHANNELS],
            show_at: None,
            apb,
            stopped: false,
        }
    }

    /// Channel `n`'s output signal.
    pub(crate) fn level(&self, n: usize) -> bool {
        self.shown[n]
    }

    pub(crate) fn int_st(&self) -> u32 {
        self.raw & self.ena
    }

    fn clock(&self) -> Option<Clock> {
        match self.conf & 3 {
            1 => Some(Clock {
                num: self.apb,
                den: 1,
            }),
            2 => Some(Clock { num: 192, den: 7 }),
            3 => Some(Clock { num: 12, den: 1 }),
            _ => None,
        }
    }

    pub(crate) fn read(&self, now: Ticks, offset: u32) -> Option<u32> {
        Some(match offset {
            o if o < CHANNEL_END => {
                let c = &self.channels[(o / 0x14) as usize];
                match o % 0x14 {
                    CONF0 => c.conf0,
                    HPOINT => c.hpoint,
                    DUTY => c.duty,
                    CONF1 => c.conf1,
                    _ => c.current, // DUTY_R
                }
            }
            o if (TIMER_BASE..INT_RAW).contains(&o) => {
                let t = &self.timers[((o - TIMER_BASE) / 8) as usize];
                if o % 8 == 0 {
                    t.conf
                } else {
                    t.run.map_or(t.held, |r| r.value(now)) as u32
                }
            }
            INT_RAW => self.raw,
            INT_ST => self.int_st(),
            INT_ENA => self.ena,
            INT_CLR => 0,
            CONF => self.conf,
            DATE => 0x1906_1700,
            _ => return None,
        })
    }

    pub(crate) fn write(&mut self, now: Ticks, offset: u32, value: u32) -> Written {
        let mut written = Written::default();
        match offset {
            o if o < CHANNEL_END => {
                let n = (o / 0x14) as usize;
                let c = &mut self.channels[n];
                match o % 0x14 {
                    CONF0 => {
                        c.conf0 = value & CONF0_BITS;
                        if value & OVF_CNT_RESET != 0 {
                            c.overflows = 0;
                        }
                        if value & PARA_UP != 0 {
                            if self.timers[c.timer].run.is_some() {
                                c.update = true;
                            } else {
                                self.latch(n);
                                self.replan(n, now);
                            }
                        }
                    }
                    HPOINT => c.hpoint = value & 0x3FFF,
                    DUTY => c.duty = value & DUTY_MAX,
                    CONF1 => c.conf1 = value,
                    _ => {}
                }
            }
            o if (TIMER_BASE..INT_RAW).contains(&o) && o % 8 == 0 => {
                let x = ((o - TIMER_BASE) / 8) as usize;
                self.timers[x].conf = value & TIMER_BITS;
                if value & TIMER_PARA_UP != 0 && self.timers[x].run.is_some() {
                    self.timers[x].update = true;
                }
                self.restart(x, now, &mut written);
            }
            INT_ENA => self.ena = value & 0xFFFF,
            INT_CLR => self.raw &= !value,
            CONF => {
                let old = self.conf & 3;
                self.conf = value & 0x8000_0003;
                if self.conf & 3 != old {
                    for x in 0..TIMERS {
                        self.restart(x, now, &mut written);
                    }
                }
            }
            _ => {}
        }
        if self.outputs() != self.shown && self.show_at.is_none() {
            self.show_at = Some(now);
        }
        written
    }

    /// The clocks stop at `now` (light sleep): every timer holds its count, as PAUSE
    /// makes it, and the outputs their levels; a pending timer update (PARA_UP) is taken
    /// at the wake-up. A warning if a timer counts RC_FAST_CLK.
    pub(crate) fn stop(&mut self, now: Ticks) -> Vec<String> {
        let mut written = Written::default();
        let rc_fast = self.conf & 3 == 2 && self.timers.iter().any(|t| t.run.is_some());
        self.stopped = true;
        for x in 0..TIMERS {
            self.restart(x, now, &mut written);
        }
        if rc_fast {
            written.warnings.push(
                "the chip went into light sleep with an LEDC timer counting RC_FAST_CLK: \
                 SimF stops it as it stops the other clocks (whether RC_FAST_CLK runs in \
                 light sleep depends on RTC_CNTL settings SimF does not model)"
                    .to_string(),
            );
        }
        written.warnings
    }

    /// The clocks run again from `now`: the timers go on from the counts they held.
    pub(crate) fn start(&mut self, now: Ticks) {
        let mut written = Written::default();
        self.stopped = false;
        for x in 0..TIMERS {
            self.restart(x, now, &mut written);
        }
    }

    /// The APB clock now has cycles of `apb` ticks: timers on it go on at the new rate
    /// from their counts.
    pub(crate) fn clock_applied(&mut self, apb: Ticks, now: Ticks) {
        if apb == self.apb {
            return;
        }
        self.apb = apb;
        if self.conf & 3 == 1 {
            let mut written = Written::default();
            for x in 0..TIMERS {
                if let Some(run) = self.timers[x].run {
                    self.timers[x].held = run.value(now);
                    self.timers[x].run = None;
                }
                self.restart(x, now, &mut written);
            }
        }
    }

    /// Whether timer `x` should count, from its CONF and the clock.
    fn counting(&self, x: usize, written: &mut Written) -> Option<(u64, u32, Clock)> {
        let conf = self.timers[x].conf;
        if conf & (RST | PAUSE) != 0 || self.stopped {
            return None;
        }
        let Some(clock) = self.clock() else {
            written.warnings.push(
                "the program released an LEDC timer while LEDC_CONF's APB_CLK_SEL is 0, \
                 which the TRM leaves undefined (Register 32.3): SimF counts nothing"
                    .to_string(),
            );
            return None;
        };
        let d = u64::from(conf >> 4 & 0x3_FFFF);
        if d < 256 {
            written.warnings.push(
                "the program released an LEDC timer whose divider's integer part A is 0 \
                 (CLK_DIV below 256): SimF counts nothing"
                    .to_string(),
            );
            return None;
        }
        let mut res = conf & 0xF;
        if res > MAX_RES {
            written.warnings.push(format!(
                "the program set an LEDC timer's DUTY_RES to {res}, more than its 14-bit \
                 counter: SimF counts 14 bits"
            ));
            res = MAX_RES;
        }
        Some((d, res, clock))
    }

    /// Timer `x` after a change of its CONF or of the clock at `now`: it stops, holding
    /// its count (0 with RST), or starts from it, or goes on.
    fn restart(&mut self, x: usize, now: Ticks, written: &mut Written) {
        let should = self.counting(x, written);
        let timer = &mut self.timers[x];
        match (timer.run, should) {
            (Some(run), None) => {
                timer.held = run.value(now);
                timer.run = None;
                timer.update = false;
            }
            (Some(run), Some((_, _, clock))) if clock != run.clock => {
                // The clock changed: on from the count, at the new rate.
                let (d, res) = (run.d, run.res);
                timer.run = Some(Run::new(now, run.value(now), d, res, clock));
            }
            (None, Some((d, res, clock))) => {
                timer.run = Some(Run::new(now, timer.held, d, res, clock));
            }
            _ => {}
        }
        if self.timers[x].conf & RST != 0 {
            self.timers[x].held = 0;
        }
        for n in 0..CHANNELS {
            if self.channels[n].timer == x {
                self.replan(n, now);
            }
        }
    }

    /// Channel `n` takes its registers.
    fn latch(&mut self, n: usize) {
        let c = &mut self.channels[n];
        c.update = false;
        c.on = c.conf0 & SIG_OUT_EN != 0;
        c.timer = (c.conf0 & 3) as usize;
        c.count_overflows = c.conf0 & OVF_CNT_EN != 0;
        c.h = u64::from(c.hpoint);
        c.current = c.duty;
        c.period = 0;
        if c.conf1 & DUTY_START != 0 {
            c.conf1 &= !DUTY_START;
            let num = c.conf1 >> 20 & 0x3FF;
            let cycle = c.conf1 >> 10 & 0x3FF;
            if num == 0 || cycle == 0 {
                c.fade = None;
                self.raw |= 1 << (DUTY_CHNG_END + n as u32);
            } else {
                c.fade = Some(Fade {
                    inc: c.conf1 & DUTY_INC != 0,
                    left: num,
                    cycle,
                    scale: c.conf1 & 0x3FF,
                    count: 0,
                });
            }
        }
    }

    /// Channel `n`'s edges from `now` in its timer's period.
    fn replan(&mut self, n: usize, now: Ticks) {
        let c = &mut self.channels[n];
        match self.timers[c.timer].run {
            Some(run) => {
                let counts = run.counts(now);
                let base = counts as i64 - run.value(now) as i64;
                c.plan(&run, base, counts);
            }
            None => c.edges.clear(),
        }
    }

    /// Every channel's output now.
    fn outputs(&self) -> [bool; CHANNELS] {
        std::array::from_fn(|n| self.channels[n].output())
    }

    pub(crate) fn next_event(&self) -> Option<Ticks> {
        let overflows = self
            .timers
            .iter()
            .filter_map(|t| t.run.map(|r| r.tick(r.overflow)));
        let edges = self
            .channels
            .iter()
            .filter_map(|c| c.edges.first().map(|e| e.0));
        overflows.chain(edges).chain(self.show_at).min()
    }

    /// Fires what is due at `at`: whether an output signal changed.
    pub(crate) fn fire(&mut self, at: Ticks) -> bool {
        for x in 0..TIMERS {
            if let Some(run) = self.timers[x].run
                && run.tick(run.overflow) == at
            {
                self.overflow(x, run, at);
            }
        }
        for c in &mut self.channels {
            while let Some(&(t, level)) = c.edges.first() {
                if t > at {
                    break;
                }
                c.level = level;
                c.edges.remove(0);
            }
        }
        self.show_at = None;
        let outputs = self.outputs();
        let changed = outputs != self.shown;
        self.shown = outputs;
        changed
    }

    /// Timer `x` overflows at `at`, at count `run.overflow`.
    fn overflow(&mut self, x: usize, run: Run, at: Ticks) {
        self.raw |= 1 << x;
        let timer = &mut self.timers[x];
        let mut run = run;
        if std::mem::take(&mut timer.update) {
            let conf = timer.conf;
            let d = u64::from(conf >> 4 & 0x3_FFFF).max(256);
            let res = (conf & 0xF).min(MAX_RES);
            run = Run::new(at, 0, d, res, run.clock);
        } else {
            run.overflow += run.period();
        }
        timer.run = Some(run);
        let base = run.counts(at);
        for n in 0..CHANNELS {
            if self.channels[n].timer != x {
                continue;
            }
            self.period_ends(n);
            if self.channels[n].update {
                self.latch(n);
            } else {
                self.channels[n].period += 1;
            }
            let c = &mut self.channels[n];
            if c.timer == x {
                c.plan(&run, base as i64, base);
            } else {
                c.edges.clear();
            }
        }
    }

    /// At an overflow of its timer: channel `n`'s overflow count and fade step.
    fn period_ends(&mut self, n: usize) {
        let c = &mut self.channels[n];
        if c.count_overflows {
            c.overflows += 1;
            if c.overflows > c.conf0 >> 5 & 0x3FF {
                c.overflows = 0;
                self.raw |= 1 << (OVF_CNT + n as u32);
            }
        }
        if let Some(f) = &mut c.fade {
            f.count += 1;
            if f.count >= f.cycle {
                f.count = 0;
                let step = f.scale << 4;
                c.current = if f.inc {
                    (c.current + step).min(DUTY_MAX)
                } else {
                    c.current.saturating_sub(step)
                };
                f.left -= 1;
                if f.left == 0 {
                    c.fade = None;
                    self.raw |= 1 << (DUTY_CHNG_END + n as u32);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_and_ticks_invert_each_other() {
        for (num, den, d) in [
            (12, 1, 512),
            (192, 7, 256),
            (24, 1, 640),
            (12, 1, 1023 * 256 + 255),
        ] {
            let run = Run::new(1000, 0, d, 4, Clock { num, den });
            for k in 0..200 {
                let t = run.tick(k);
                assert_eq!(run.counts(t), k, "count {k} at {t}");
                if t > 1000 && run.tick(k - 1) < t - 1 {
                    assert_eq!(run.counts(t - 1), k - 1, "before count {k}");
                }
            }
        }
    }
}
