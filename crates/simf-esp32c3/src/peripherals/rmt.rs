//! The remote control peripheral, RMT (TRM v1.4 chapter 33, `0x6001_6000`): two
//! transmitters (channels 0 and 1) and two receivers (2 and 3) around a RAM of four
//! blocks of 48 words, each word two codes of a level (bit 15) and a period (14:0) in
//! cycles of the channel's clock, the low code first. The transmitters drive the matrix
//! signals 51 and 52 (`rmt_sig_out0/1`), the receivers read the input signals of the
//! same numbers.
//!
//! - **Clock** (§33.3.3): SYS_CONF's SCLK_SEL picks APB_CLK (1), RC_FAST_CLK (2, 192/7
//!   ticks) or XTAL_CLK (3), while SCLK_ACTIVE; rmt_sclk is that divided by
//!   DIV_NUM + 1 + DIV_A/DIV_B, its edge k at ⌊k·divider⌋ source cycles (an assumption, as the
//!   LEDC's), and the fraction 0 while DIV_B is 0; each channel divides it by its
//!   DIV_CNT, 0 being 256. SYS_CONF acts at once.
//! - **CONF_UPDATE** (§33.3.6): a channel's configuration takes effect when it is
//!   written, but for the bits that act by themselves (TX_START, the resets, MEM_OWNER).
//!   WRAP_EN and MEM_SIZE wait for it too: §33.3.4.2 says so, though Table 33.3-1 does
//!   not list them.
//! - **Sending** (§33.3.4): from the start of the block at the store that sets TX_START
//!   (an assumption: the TRM gives no latency), each code read when it begins; at a
//!   period of 0, the end marker, TX_END, and the output goes to IDLE_OUT_LV
//!   (IDLE_OUT_EN) or to the marker's level. Past the block's last word it wraps
//!   (MEM_TX_WRAP_EN), or starts again (TX_CONTI_MODE), or ends with ERR and MEM_EMPTY.
//!   In continuous mode an end marker takes no time, counts a loop (TX_LOOP_CNT_EN;
//!   TX_LOOP at the LOOP_NUM-th, the count then going on) and starts again. TX_STOP ends
//!   it at once without TX_END; without IDLE_OUT_EN the output keeps its level.
//!   TX_THR comes at each TX_LIM words sent. TX_SIM holds the chosen channels' starts
//!   until the last one's.
//! - **Carrier** (§33.3.4.3): on the levels equal to CARRIER_OUT_LV, while sending
//!   (CARRIER_EFF_EN) or always, the output is high CARRIER_HIGH + 1 rmt_sclk cycles and
//!   low CARRIER_LOW + 1, starting high where the level starts (an assumption).
//! - **Receiving** (§33.3.5): RX_EN latched on a channel at rest starts it at its
//!   block's start; it waits for the first edge, from which its cycles are counted, and
//!   stores each level with the cycles it lasted (at least 1). A level that lasts more
//!   than IDLE_THRES cycles ends it: the level is stored with a period of 0, RX_END. A
//!   word is written when its two codes are known. A write past the block wraps
//!   (MEM_RX_WRAP_EN) or ends it with ERR and MEM_FULL; one while MEM_OWNER is the APB's
//!   ends it with ERR and MEM_OWNER_ERR. The CPU's reads of a block the receiver owns
//!   are served, as esp-hal does them. RX_THR comes at each RX_LIM words written.
//! - **Filter** (§33.3.5.3): an edge passes once the line has kept its new level for
//!   RX_FILTER_THRES rmt_sclk cycles, that much later.
//! - **RAM**: at 0x400 (FIFO_MASK 1) or a word at a time through CHnDATA (0). Direct
//!   accesses are served with FIFO_MASK 0 too, the writes warned of.
//! - **Interrupts**: INT_RAW & INT_ENA drives source 28 (RMT_INTR).
//! - In light sleep the clock stops, and the channels go on at the wake-up; the RAM
//!   keeps its words (MEM_FORCE_PU, which the chip needs for that, is not looked at).
//! - Not modeled: carrier removal (warned), SYSTEM's clock enable of the RMT. The
//!   STATE fields read 1 while the channel works, 0 at rest (the TRM lists no states).

use simf_mcu::Ticks;

use super::uart::Line;

pub(crate) const BASE: u32 = 0x6001_6000;
/// The interrupt matrix's source (RMT_INTR).
pub(crate) const SOURCE: u32 = 28;
/// Transmitter n's output signal and receiver n's input signal are `SIGNAL + n`.
pub(crate) const SIGNAL: usize = 51;
/// Transmitters, and receivers.
pub(crate) const PAIRS: usize = 2;

const BLOCK: usize = 48;

/// Whether `words` reach the limit of a TX_LIM or RX_LIM register (§33.3.4.2 and
/// §33.3.5.2: larger than or equal to it; it may have been lowered); 0 is none.
fn threshold(words: u32, lim: u32) -> bool {
    let lim = lim & 0x1FF;
    lim != 0 && words >= lim
}
const WORDS: usize = 4 * BLOCK;

const DATA: u32 = 0x00;
const TX_CONF0: u32 = 0x10;
/// CH2CONF0, CH2CONF1, CH3CONF0, CH3CONF1.
const RX_CONF: u32 = 0x18;
const TX_STATUS: u32 = 0x28;
const RX_STATUS: u32 = 0x30;
const INT_RAW: u32 = 0x38;
const INT_ST: u32 = 0x3C;
const INT_ENA: u32 = 0x40;
const INT_CLR: u32 = 0x44;
const TX_DUTY: u32 = 0x48;
const RX_CARRIER: u32 = 0x50;
const TX_LIM: u32 = 0x58;
const RX_LIM: u32 = 0x60;
const SYS_CONF: u32 = 0x68;
const TX_SIM: u32 = 0x6C;
const REF_CNT_RST: u32 = 0x70;
const DATE: u32 = 0xCC;
const DATE_VALUE: u32 = 0x0200_6231;
const RAM: u32 = 0x400;
const RAM_END: u32 = RAM + 4 * WORDS as u32;

// CHnCONF0 (Register 33.3).
const TX_START: u32 = 1 << 0;
const MEM_RD_RST: u32 = 1 << 1;
const TX_APB_RST: u32 = 1 << 2;
const CONTI_MODE: u32 = 1 << 3;
const TX_WRAP: u32 = 1 << 4;
const IDLE_OUT_LV: u32 = 1 << 5;
const IDLE_OUT_EN: u32 = 1 << 6;
const TX_STOP: u32 = 1 << 7;
const CARRIER_EFF_EN: u32 = 1 << 20;
const CARRIER_EN: u32 = 1 << 21;
const CARRIER_OUT_LV: u32 = 1 << 22;
const TX_UPDATE: u32 = 1 << 24;
/// Its bits that read back.
const TX_CONF0_BITS: u32 = 0x0077_FFF8;

// CHmCONF0 and CHmCONF1 (Registers 33.4, 33.5).
const RX_CONF0_BITS: u32 = 0x33FF_FFFF;
const RX_CARRIER_EN: u32 = 1 << 28;
const RX_EN: u32 = 1 << 0;
const MEM_WR_RST: u32 = 1 << 1;
const RX_APB_RST: u32 = 1 << 2;
const MEM_OWNER: u32 = 1 << 3;
const FILTER_EN: u32 = 1 << 4;
const RX_WRAP: u32 = 1 << 13;
const RX_UPDATE: u32 = 1 << 15;
const RX_CONF1_BITS: u32 = 0x3FF9;

// CHn_TX_LIM (Register 33.16).
const LOOP_CNT_EN: u32 = 1 << 19;
const LOOP_COUNT_RESET: u32 = 1 << 20;
const TX_LIM_BITS: u32 = 0xF_FFFF;

// SYS_CONF (Register 33.6).
const FIFO_MASK: u32 = 1 << 0;
const SCLK_ACTIVE: u32 = 1 << 26;
const SYS_CONF_BITS: u32 = 0x87FF_FFFF;

// INT_RAW's bits for transmitter or receiver 0 (Register 33.10).
const TX_END_INT: u32 = 1 << 0;
const RX_END_INT: u32 = 1 << 2;
const TX_ERR_INT: u32 = 1 << 4;
const RX_ERR_INT: u32 = 1 << 6;
const TX_THR_INT: u32 = 1 << 8;
const RX_THR_INT: u32 = 1 << 10;
const TX_LOOP_INT: u32 = 1 << 12;
const INT_BITS: u32 = 0x3FFF;

/// rmt_sclk: a cycle of its source is `num / den` ticks, and its own is `n / b` of those.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Clock {
    num: u64,
    den: u64,
    n: u64,
    b: u64,
}

/// A count of rmt_sclk cycles: `from` at `start`, and on at `clock`'s rate, if it runs.
#[derive(Debug, Clone, Copy)]
struct Count {
    start: Ticks,
    from: u64,
    clock: Option<Clock>,
}

impl Count {
    /// The tick of cycle `k`, not before `start`; none while the clock is stopped.
    fn tick(&self, k: u64) -> Option<Ticks> {
        let c = self.clock?;
        let k = k.saturating_sub(self.from);
        Some(self.start + k * c.n / c.b * c.num / c.den)
    }

    /// The cycles counted by `t`.
    fn at(&self, t: Ticks) -> u64 {
        let Some(c) = self.clock else {
            return self.from;
        };
        let x = t.saturating_sub(self.start);
        let cycles = ((x + 1) * c.den - 1) / c.num;
        self.from + ((cycles + 1) * c.b - 1) / c.n
    }

    /// Goes on from its count at `now` at another rate.
    fn change(&mut self, now: Ticks, clock: Option<Clock>) {
        *self = Count {
            start: now,
            from: self.at(now),
            clock,
        };
    }
}

/// The carrier on a level: its part now, and the cycle that ends it.
#[derive(Debug, Clone, Copy)]
struct Wave {
    high: bool,
    end: u64,
}

/// What CONF_UPDATE gave a transmitter.
#[derive(Debug, Clone, Copy)]
struct TxConf {
    conf0: u32,
    duty: u32,
    lim: u32,
}

#[derive(Debug, Clone)]
struct Tx {
    /// The registers, and what is in effect.
    regs: TxConf,
    used: TxConf,
    count: Count,
    sending: bool,
    /// Started, waiting for the other channels of TX_SIM.
    held: bool,
    /// The code's level, or the idle one.
    level: bool,
    /// The cycle the code ends at.
    end: u64,
    /// The next code to read, in codes from the block's start.
    next: usize,
    /// Words sent since the last threshold.
    sent: u32,
    loops: u32,
    wave: Option<Wave>,
    /// The FIFO's addresses in the block.
    fifo_write: usize,
    fifo_read: usize,
    empty: bool,
    write_error: bool,
    read_error: bool,
}

/// What CONF_UPDATE gave a receiver.
#[derive(Debug, Clone, Copy)]
struct RxConf {
    conf0: u32,
    conf1: u32,
    lim: u32,
}

#[derive(Debug, Clone)]
struct Rx {
    regs: RxConf,
    used: RxConf,
    carrier: u32,
    count: Count,
    active: bool,
    /// clk_div in rmt_sclk cycles, from this reception's start.
    div: u64,
    /// The line has not been looked at since the start.
    fresh: bool,
    /// The line is to be looked at then.
    look: Option<Ticks>,
    /// The line's changes up to then are known.
    seen: Ticks,
    /// The line, and what the filter lets through.
    raw: bool,
    level: bool,
    /// When the filter lets the line's new level through.
    passes: Option<Ticks>,
    /// The cycle of the first edge, and the clk_div cycles from it to the last.
    first: Option<u64>,
    last: u64,
    /// A word's first code, waiting for its second.
    half: Option<u16>,
    /// The next word to write, from the block's start.
    write: usize,
    received: u32,
    fifo_read: usize,
    full: bool,
    owner_error: bool,
    read_error: bool,
}

fn divider(field: u32) -> u64 {
    match field & 0xFF {
        0 => 256,
        n => u64::from(n),
    }
}

/// The words of channel `ch`'s memory, MEM_SIZE `blocks` from its own.
fn memory(ch: usize, blocks: u32) -> usize {
    (blocks as usize).min(4 - ch) * BLOCK
}

impl Tx {
    fn reset(clock: Option<Clock>) -> Self {
        let regs = TxConf {
            conf0: 0x0071_0200,
            duty: 0x0040_0040,
            lim: 0x80,
        };
        Tx {
            regs,
            used: regs,
            count: Count {
                start: 0,
                from: 0,
                clock,
            },
            sending: false,
            held: false,
            level: false,
            end: 0,
            next: 0,
            sent: 0,
            loops: 0,
            wave: None,
            fifo_write: 0,
            fifo_read: 0,
            empty: false,
            write_error: false,
            read_error: false,
        }
    }

    fn used(&self, bit: u32) -> bool {
        self.used.conf0 & bit != 0
    }

    fn size(&self, ch: usize) -> usize {
        memory(ch, self.used.conf0 >> 16 & 7)
    }

    fn output(&self) -> bool {
        self.wave.map_or(self.level, |w| w.high)
    }

    /// The transmitter rests, at IDLE_OUT_LV or at `level`.
    fn rest(&mut self, level: bool) {
        self.sending = false;
        self.held = false;
        self.level = if self.used(IDLE_OUT_EN) {
            self.used(IDLE_OUT_LV)
        } else {
            level
        };
    }

    /// The carrier after the level or the configuration changed at cycle `k`.
    fn carry(&mut self, k: u64) {
        let on = self.used(CARRIER_EN)
            && self.level == self.used(CARRIER_OUT_LV)
            && (self.sending || !self.used(CARRIER_EFF_EN));
        if !on {
            self.wave = None;
        } else if self.wave.is_none() {
            self.wave = Some(Wave {
                high: true,
                end: k + u64::from(self.used.duty >> 16) + 1,
            });
        }
    }

    /// The next code begins at cycle `k`: INT_RAW's bits it raises, and whether the
    /// channel would send nothing for ever.
    fn begin(&mut self, ch: usize, ram: &[u32; WORDS], k: u64) -> (u32, bool) {
        let size = 2 * self.size(ch);
        let mut raised = 0;
        let mut again = false;
        loop {
            if self.next >= size {
                if size == 0 || !self.used(TX_WRAP | CONTI_MODE) {
                    self.empty = true;
                    let level = self.level;
                    self.rest(level);
                    raised |= TX_ERR_INT;
                    break;
                }
                self.next = 0;
            }
            let code = ram[ch * BLOCK + self.next / 2] >> (16 * (self.next % 2)) & 0xFFFF;
            let (level, period) = (code >> 15 != 0, u64::from(code & 0x7FFF));
            if period != 0 {
                self.level = level;
                self.end = k + period * divider(self.used.conf0 >> 8);
                break;
            }
            if !self.used(CONTI_MODE) || again && self.next == 0 {
                self.rest(level);
                raised |= TX_END_INT;
                self.carry(k);
                return (raised, again);
            }
            if self.used.lim & LOOP_CNT_EN != 0 {
                self.loops = (self.loops + 1) & 0x3FF;
                if self.loops == self.used.lim >> 9 & 0x3FF {
                    raised |= TX_LOOP_INT;
                }
            }
            self.next = 0;
            again = true;
        }
        self.carry(k);
        (raised, false)
    }

    /// The code being sent has ended: INT_RAW's bits that raises.
    fn finish(&mut self) -> u32 {
        self.next += 1;
        if self.next.is_multiple_of(2) {
            self.sent += 1;
            if threshold(self.sent, self.used.lim) {
                self.sent = 0;
                return TX_THR_INT;
            }
        }
        0
    }

    fn next_event(&self) -> Option<Ticks> {
        let code = self.sending.then_some(self.end);
        let wave = self.wave.map(|w| w.end);
        self.count.tick(code.into_iter().chain(wave).min()?)
    }

    fn status(&self, ch: usize) -> u32 {
        let base = (ch * BLOCK) as u32;
        (base + self.next as u32 / 2)
            | u32::from(self.sending) << 9
            | (base + self.fifo_write as u32) << 12
            | u32::from(self.read_error) << 21
            | u32::from(self.empty) << 22
            | u32::from(self.write_error) << 23
            | (base + self.fifo_read as u32) << 24
    }
}

impl Rx {
    fn reset(clock: Option<Clock>) -> Self {
        let regs = RxConf {
            conf0: 0x30FF_FF02,
            conf1: 0x1E8,
            lim: 0x80,
        };
        Rx {
            regs,
            used: regs,
            carrier: 0,
            count: Count {
                start: 0,
                from: 0,
                clock,
            },
            active: false,
            div: 1,
            fresh: false,
            look: None,
            seen: 0,
            raw: false,
            level: false,
            passes: None,
            first: None,
            last: 0,
            half: None,
            write: 0,
            received: 0,
            fifo_read: 0,
            full: false,
            owner_error: false,
            read_error: false,
        }
    }

    /// Channel `ch` starts at `now`.
    fn start(&mut self, now: Ticks) {
        self.count.change(now, self.count.clock);
        self.active = true;
        self.div = divider(self.used.conf0);
        self.fresh = true;
        self.look_at(now);
        self.passes = None;
        self.first = None;
        self.last = 0;
        self.half = None;
        self.write = 0;
        self.received = 0;
        self.full = false;
        self.owner_error = false;
    }

    /// The line is looked at anew at `now`: what it did before does not count.
    fn look_at(&mut self, now: Ticks) {
        self.look = Some(now);
        self.seen = now;
    }

    /// The tick the level has lasted more than IDLE_THRES at.
    fn idle(&self) -> Option<Ticks> {
        let cycles = self.last + u64::from(self.used.conf0 >> 8 & 0x7FFF) + 1;
        self.count.tick(self.first? + cycles * self.div)
    }

    /// The filter's length in ticks, 0 when it is off.
    fn filter(&self) -> Ticks {
        let Some(c) = self.count.clock else { return 0 };
        if self.used.conf1 & FILTER_EN == 0 {
            return 0;
        }
        let cycles = u64::from(self.used.conf1 >> 5 & 0xFF);
        (cycles * c.n * c.num).div_ceil(c.b * c.den)
    }

    fn next_event(&self, line: &impl Line) -> Option<Ticks> {
        if !self.active || self.count.clock.is_none() {
            return None;
        }
        // An edge on the very tick of the last look, given after it, still counts.
        let missed = self.look.is_none() && line.level(self.seen) != self.raw;
        [
            self.look.or(missed.then_some(self.seen)),
            line.next_change(self.seen),
            self.passes,
            self.idle(),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    /// What is due at `at`: INT_RAW's bits it raises.
    fn fire(&mut self, ch: usize, ram: &mut [u32; WORDS], at: Ticks, line: &impl Line) -> u32 {
        if !self.active || self.count.clock.is_none() {
            return 0;
        }
        let mut raised = 0;
        if self.idle().is_some_and(|t| t <= at) {
            raised |= self.store(ch, ram, 0);
            if let Some(low) = self.half.take()
                && self.active
            {
                raised |= self.store_word(ch, ram, u32::from(low));
            }
            if self.active {
                self.active = false;
                raised |= RX_END_INT;
            }
            return raised;
        }
        let now = line.level(at);
        if std::mem::take(&mut self.fresh) {
            (self.raw, self.level) = (now, now);
        }
        if self.passes.is_some_and(|t| t <= at) {
            self.passes = None;
            raised |= self.edge(ch, ram, at);
        }
        if now != self.raw {
            self.raw = now;
            self.passes = None;
            if now != self.level {
                match self.filter() {
                    0 => raised |= self.edge(ch, ram, at),
                    width => self.passes = Some(at + width),
                }
            }
        }
        self.seen = at;
        self.look = None;
        raised
    }

    /// The filtered line changes at `at`.
    fn edge(&mut self, ch: usize, ram: &mut [u32; WORDS], at: Ticks) -> u32 {
        let k = self.count.at(at);
        let mut raised = 0;
        match self.first {
            None => self.first = Some(k),
            Some(first) => {
                let period = ((k - first) / self.div).saturating_sub(self.last).max(1);
                self.last += period;
                raised = self.store(ch, ram, period as u16);
            }
        }
        self.level = !self.level;
        raised
    }

    /// Stores the level that ended, with its period.
    fn store(&mut self, ch: usize, ram: &mut [u32; WORDS], period: u16) -> u32 {
        let code = u16::from(self.level) << 15 | period;
        match self.half.take() {
            None => {
                self.half = Some(code);
                0
            }
            Some(low) => self.store_word(ch, ram, u32::from(code) << 16 | u32::from(low)),
        }
    }

    fn store_word(&mut self, ch: usize, ram: &mut [u32; WORDS], word: u32) -> u32 {
        let size = memory(ch, self.used.conf0 >> 23 & 7);
        let wrap = self.used.conf1 & RX_WRAP != 0;
        self.owner_error = self.regs.conf1 & MEM_OWNER == 0;
        self.full = self.write >= size;
        if self.owner_error || self.full {
            self.active = false;
            return RX_ERR_INT;
        }
        ram[ch * BLOCK + self.write] = word;
        self.write += 1;
        if wrap && self.write == size {
            self.write = 0;
        }
        self.received += 1;
        if threshold(self.received, self.used.lim) {
            self.received = 0;
            return RX_THR_INT;
        }
        0
    }

    fn status(&self, ch: usize) -> u32 {
        let base = (ch * BLOCK) as u32;
        (base + self.write as u32)
            | (base + self.fifo_read as u32) << 12
            | u32::from(self.active) << 22
            | u32::from(self.owner_error) << 25
            | u32::from(self.full) << 26
            | u32::from(self.read_error) << 27
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Rmt {
    ram: [u32; WORDS],
    sys_conf: u32,
    tx_sim: u32,
    /// TX_SIM_EN as last latched.
    simultaneous: bool,
    raw: u32,
    ena: u32,
    tx: [Tx; PAIRS],
    rx: [Rx; PAIRS],
    /// The outputs the pads were last shown, and the tick a store changed one.
    shown: [bool; PAIRS],
    show_at: Option<Ticks>,
    apb: Ticks,
    /// The clocks stopped: the chip is in light sleep.
    stopped: bool,
}

impl Rmt {
    /// The RMT after reset, with APB cycles of `apb` ticks.
    pub(crate) fn reset(apb: Ticks) -> Self {
        let mut rmt = Rmt {
            ram: [0; WORDS],
            sys_conf: 0x0500_0010,
            tx_sim: 0,
            simultaneous: false,
            raw: 0,
            ena: 0,
            tx: std::array::from_fn(|_| Tx::reset(None)),
            rx: std::array::from_fn(|_| Rx::reset(None)),
            shown: [false; PAIRS],
            show_at: None,
            apb,
            stopped: false,
        };
        rmt.clock_changed(0);
        rmt
    }

    /// SYSTEM's RMT_RST at `now`: the registers and the channels as after reset; the RAM
    /// keeps its words.
    pub(crate) fn system_reset(&mut self, now: Ticks) {
        let mut fresh = Rmt::reset(self.apb);
        fresh.ram = self.ram;
        fresh.shown = self.shown;
        *self = fresh;
        self.show(now);
    }

    /// Transmitter `n`'s output signal.
    pub(crate) fn level(&self, n: usize) -> bool {
        self.shown[n]
    }

    pub(crate) fn int_st(&self) -> u32 {
        self.raw & self.ena
    }

    fn clock(&self) -> Option<Clock> {
        let (num, den) = match self.sys_conf >> 24 & 3 {
            1 => (self.apb, 1),
            2 => (192, 7),
            3 => (12, 1),
            _ => return None,
        };
        let field = |shift: u32, mask: u32| u64::from(self.sys_conf >> shift & mask);
        let (a, b) = match (field(12, 0x3F), field(18, 0x3F)) {
            (_, 0) => (0, 1),
            fraction => fraction,
        };
        (self.sys_conf & SCLK_ACTIVE != 0 && !self.stopped).then_some(Clock {
            num,
            den,
            n: (field(4, 0xFF) + 1) * b + a,
            b,
        })
    }

    /// rmt_sclk may have changed at `now`: the channels go on from their counts.
    fn clock_changed(&mut self, now: Ticks) {
        let clock = self.clock();
        for tx in &mut self.tx {
            tx.count.change(now, clock);
        }
        for rx in &mut self.rx {
            rx.count.change(now, clock);
            if rx.active {
                // A filter at work starts again; the line may have changed meanwhile.
                rx.look_at(now);
                if rx.passes.take().is_some() {
                    rx.raw = rx.level;
                }
            }
        }
    }

    /// A store at `now` may give the receivers another line, or their pad's signal another
    /// delay: they look at it from there.
    pub(crate) fn routed(&mut self, now: Ticks) {
        for rx in self.rx.iter_mut().filter(|rx| rx.active) {
            rx.look_at(now);
        }
    }

    /// The APB clock now has cycles of `apb` ticks.
    pub(crate) fn clock_applied(&mut self, apb: Ticks, now: Ticks) {
        if apb != self.apb {
            self.apb = apb;
            if self.sys_conf >> 24 & 3 == 1 {
                self.clock_changed(now);
            } else {
                // The pads' filters and synchronizers run on it.
                self.routed(now);
            }
        }
    }

    /// The clocks stop at `now` (light sleep).
    pub(crate) fn stop(&mut self, now: Ticks) {
        self.stopped = true;
        self.clock_changed(now);
    }

    /// The clocks run again from `now`.
    pub(crate) fn start(&mut self, now: Ticks) {
        self.stopped = false;
        self.clock_changed(now);
    }

    pub(crate) fn read(&self, offset: u32) -> Option<u32> {
        let at = (offset & 0xF) as usize / 4;
        Some(match offset {
            DATA..TX_CONF0 => self.fifo_word(at).map_or(0, |w| self.ram[w]),
            TX_CONF0..RX_CONF => self.tx[at].regs.conf0,
            RX_CONF..TX_STATUS => {
                let k = ((offset - RX_CONF) / 4) as usize;
                let regs = &self.rx[k / 2].regs;
                [regs.conf0, regs.conf1][k % 2]
            }
            TX_STATUS..RX_STATUS => self.tx[at - 2].status(at - 2),
            RX_STATUS..INT_RAW => self.rx[at].status(PAIRS + at),
            INT_RAW => self.raw,
            INT_ST => self.int_st(),
            INT_ENA => self.ena,
            INT_CLR => 0,
            TX_DUTY..RX_CARRIER => self.tx[at - 2].regs.duty,
            RX_CARRIER..TX_LIM => self.rx[at].carrier,
            TX_LIM..RX_LIM => self.tx[at - 2].regs.lim,
            RX_LIM..SYS_CONF => self.rx[at].regs.lim,
            SYS_CONF => self.sys_conf,
            TX_SIM => self.tx_sim,
            REF_CNT_RST => 0,
            DATE => DATE_VALUE,
            RAM..RAM_END => self.ram[((offset - RAM) / 4) as usize],
            _ => return None,
        })
    }

    /// The RAM's word CHnDATA reads for channel `ch`, if inside its memory.
    fn fifo_word(&self, ch: usize) -> Option<usize> {
        let (at, blocks) = match ch {
            0 | 1 => (self.tx[ch].fifo_read, self.tx[ch].regs.conf0 >> 16),
            _ => {
                let rx = &self.rx[ch - PAIRS];
                (rx.fifo_read, rx.regs.conf0 >> 23)
            }
        };
        (at < memory(ch, blocks & 7)).then_some(ch * BLOCK + at)
    }

    /// The program read CHnDATA of the register at `offset`: the FIFO goes on a word.
    pub(crate) fn pop(&mut self, offset: u32) {
        let ch = (offset / 4) as usize;
        let inside = self.fifo_word(ch).is_some();
        let (at, error) = match ch {
            0 | 1 => (&mut self.tx[ch].fifo_read, &mut self.tx[ch].read_error),
            _ => {
                let rx = &mut self.rx[ch - PAIRS];
                (&mut rx.fifo_read, &mut rx.read_error)
            }
        };
        if inside {
            *at += 1;
        } else {
            *error = true;
        }
    }

    /// A store; the warnings to give.
    pub(crate) fn write(&mut self, now: Ticks, offset: u32, value: u32) -> Vec<String> {
        let at = (offset & 0xF) as usize / 4;
        let mut warnings = Vec::new();
        match offset {
            DATA..RX_CONF if offset < 0x8 => {
                let tx = &mut self.tx[at];
                if tx.fifo_write < memory(at, tx.regs.conf0 >> 16 & 7) {
                    self.ram[at * BLOCK + tx.fifo_write] = value;
                    tx.fifo_write += 1;
                } else {
                    tx.write_error = true;
                }
            }
            TX_CONF0..RX_CONF => self.write_tx(at, now, value, &mut warnings),
            RX_CONF..TX_STATUS => {
                let k = ((offset - RX_CONF) / 4) as usize;
                if k.is_multiple_of(2) {
                    self.rx[k / 2].regs.conf0 = value & RX_CONF0_BITS;
                } else {
                    self.write_rx(k / 2, now, value, &mut warnings);
                }
            }
            INT_RAW | INT_CLR => self.raw &= !value,
            INT_ENA => self.ena = value & INT_BITS,
            TX_DUTY..RX_CARRIER => self.tx[at - 2].regs.duty = value,
            RX_CARRIER..TX_LIM => self.rx[at].carrier = value,
            TX_LIM..RX_LIM => {
                let tx = &mut self.tx[at - 2];
                tx.regs.lim = value & TX_LIM_BITS;
                if value & LOOP_COUNT_RESET != 0 {
                    tx.loops = 0;
                }
            }
            RX_LIM..SYS_CONF => self.rx[at].regs.lim = value & 0x1FF,
            SYS_CONF => {
                self.sys_conf = value & SYS_CONF_BITS;
                if self.clock() != self.tx[0].count.clock {
                    self.clock_changed(now);
                }
            }
            TX_SIM => self.tx_sim = value & 7,
            RAM..RAM_END => {
                self.ram[((offset - RAM) / 4) as usize] = value;
                if self.sys_conf & FIFO_MASK == 0 {
                    warnings.push(
                        "the program wrote the RMT's RAM directly while RMT_APB_FIFO_MASK \
                         is 0, its FIFO mode (Register 33.6): SimF writes it, the chip may \
                         not"
                        .to_string(),
                    );
                }
            }
            // REF_CNT_RST: a channel's divider starts anew with each start here.
            _ => {}
        }
        self.show(now);
        warnings
    }

    /// A store to CHnCONF0.
    fn write_tx(&mut self, n: usize, now: Ticks, value: u32, warnings: &mut Vec<String>) {
        let tx = &mut self.tx[n];
        tx.regs.conf0 = value & TX_CONF0_BITS;
        if value & TX_APB_RST != 0 {
            (tx.fifo_write, tx.fifo_read) = (0, 0);
            (tx.write_error, tx.read_error) = (false, false);
        }
        if value & MEM_RD_RST != 0 && !tx.sending {
            tx.next = 0;
        }
        if value & TX_UPDATE != 0 {
            tx.used = tx.regs;
            tx.regs.conf0 &= !TX_STOP;
            if tx.used(TX_STOP) || !(tx.sending || tx.held) {
                let level = tx.level;
                tx.rest(level);
            }
            let k = tx.count.at(now);
            tx.carry(k);
            self.simultaneous = self.tx_sim & 4 != 0;
        }
        if value & TX_START == 0 {
            return;
        }
        self.tx[n].held = true;
        if self.tx[n].count.clock.is_none() {
            warnings.push(
                "the program started an RMT channel while rmt_sclk does not run (SYS_CONF's \
                 SCLK_ACTIVE 0, or SCLK_SEL 0, which selects none): it waits for it"
                    .to_string(),
            );
        }
        let group = if self.simultaneous && self.tx_sim >> n & 1 != 0 {
            self.tx_sim & 3
        } else {
            1 << n
        };
        if (0..PAIRS).any(|m| group >> m & 1 != 0 && !self.tx[m].held) {
            return;
        }
        for m in (0..PAIRS).filter(|m| group >> m & 1 != 0) {
            let clock = self.tx[m].count.clock;
            let tx = &mut self.tx[m];
            tx.count.change(now, clock);
            tx.held = false;
            tx.sending = true;
            tx.empty = false;
            tx.wave = None;
            (tx.next, tx.sent) = (0, 0);
            let k = tx.count.from;
            if self.begin(m, k) {
                warnings.push(
                    "the program started an RMT channel in continuous mode with an end \
                     marker as its first code: SimF ends it"
                        .to_string(),
                );
            }
        }
    }

    /// Transmitter `n`'s next code begins at cycle `k`: true if it would send nothing
    /// for ever.
    fn begin(&mut self, n: usize, k: u64) -> bool {
        let (raised, empty) = self.tx[n].begin(n, &self.ram, k);
        self.raw |= raised << n;
        empty
    }

    /// A store to CHmCONF1.
    fn write_rx(&mut self, n: usize, now: Ticks, value: u32, warnings: &mut Vec<String>) {
        let rx = &mut self.rx[n];
        rx.regs.conf1 = value & RX_CONF1_BITS;
        if value & RX_APB_RST != 0 {
            (rx.fifo_read, rx.read_error) = (0, false);
        }
        if value & MEM_WR_RST != 0 {
            rx.write = 0;
        }
        if value & RX_UPDATE == 0 {
            return;
        }
        rx.used = rx.regs;
        if value & RX_EN == 0 {
            rx.active = false;
        } else if !rx.active {
            rx.start(now);
            if rx.used.conf0 & RX_CARRIER_EN != 0 && rx.carrier != 0 {
                warnings.push(format!(
                    "the program enabled the removal of a carrier on RMT channel {}, which \
                     SimF does not model: the carrier's own pulses are received",
                    PAIRS + n
                ));
            }
        }
    }

    fn outputs(&self) -> [bool; PAIRS] {
        std::array::from_fn(|n| self.tx[n].output())
    }

    /// The pads are to be shown a store's change at `now`.
    fn show(&mut self, now: Ticks) {
        if self.outputs() != self.shown && self.show_at.is_none() {
            self.show_at = Some(now);
        }
    }

    pub(crate) fn next_event(&self, lines: &[impl Line; PAIRS]) -> Option<Ticks> {
        let tx = self.tx.iter().filter_map(Tx::next_event);
        let rx = (self.rx.iter().zip(lines)).filter_map(|(rx, line)| rx.next_event(line));
        tx.chain(rx).chain(self.show_at).min()
    }

    /// Fires what is due at `at`: whether an output signal changed.
    pub(crate) fn fire(&mut self, at: Ticks, lines: &[impl Line; PAIRS]) -> bool {
        for (n, line) in lines.iter().enumerate() {
            while self.tx[n].next_event().is_some_and(|t| t <= at) {
                let tx = &mut self.tx[n];
                let ends = tx.sending.then_some(tx.end);
                match &mut tx.wave {
                    // The carrier's edge, unless the code ends there.
                    Some(w) if ends.is_none_or(|end| w.end < end) => {
                        w.high = !w.high;
                        let part = if w.high {
                            tx.used.duty >> 16
                        } else {
                            tx.used.duty & 0xFFFF
                        };
                        w.end += u64::from(part) + 1;
                    }
                    _ => {
                        let k = tx.end;
                        self.raw |= tx.finish() << n;
                        self.begin(n, k);
                    }
                }
            }
            let raised = self.rx[n].fire(PAIRS + n, &mut self.ram, at, line);
            self.raw |= raised << n;
        }
        self.show_at = None;
        let outputs = self.outputs();
        let changed = outputs != self.shown;
        self.shown = outputs;
        changed
    }
}
