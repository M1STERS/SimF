//! The RMT (TRM v5.9, chapter 30): eight channels that send, or time, a train of pulses
//! kept in the block's own memory, for addressable LEDs, infrared remotes and one-wire
//! sensors.
//!
//! A channel sends its memory's 16-bit entries, a level and how many of its clocks it
//! lasts, up to one that lasts none; or it writes the lengths of what it hears, until the
//! line has not changed for IDLE_THRES clocks. The carrier is counted in the undivided clock
//! (the manual says the channel's), runs on by itself, and is on the idle line too where
//! that is at the level it modulates: a real chip's, seen with Arduino's `rmtSetCarrier`.
//!
//! Not modeled: the memory through the DATA registers (without FIFO_MASK), the receiver's
//! filter and carrier, and MEM_OWNER.

use crate::chip::{TICK_HZ, Ticks};

pub(crate) const CHANNELS: usize = 8;
/// The matrix's signals: channel 0's input and output.
pub(crate) const IN: usize = 83;
pub(crate) const OUT: usize = 87;

/// A channel's block, in 32-bit words, and all eight.
const BLOCK: usize = 64;
const WORDS: usize = CHANNELS * BLOCK;

/// A channel's interrupts: TX_END, RX_END and ERR, three bits a channel; TX_THR_EVENT.
fn end(n: usize) -> u32 {
    1 << (3 * n)
}
fn heard(n: usize) -> u32 {
    2 << (3 * n)
}
fn error(n: usize) -> u32 {
    4 << (3 * n)
}
fn threshold(n: usize) -> u32 {
    1 << (24 + n)
}

#[derive(Debug, Clone, Copy, Default)]
struct Channel {
    conf0: u32,
    conf1: u32,
    /// When the carrier was turned on.
    modulates: Ticks,
    carrier: u32,
    limit: u32,
    /// The entry it sends: its level, since when and until when.
    sending: Option<(bool, Ticks, Ticks)>,
    /// The next entry to send, and to write, from the channel's first.
    read: usize,
    write: usize,
    /// How many entries it has sent since the last TX_THR_EVENT.
    counted: u32,
    /// Its input, and since when, if it changed since RX_EN.
    level: bool,
    since: Option<Ticks>,
}

#[derive(Debug, Clone)]
pub(crate) struct Rmt {
    channels: [Channel; CHANNELS],
    memory: Vec<u32>,
    raw: u32,
    enabled: u32,
    conf: u32,
}

impl Default for Rmt {
    fn default() -> Self {
        Rmt {
            channels: [Channel::default(); CHANNELS],
            memory: vec![0; WORDS],
            raw: 0,
            enabled: 0,
            conf: 0,
        }
    }
}

impl Channel {
    /// Its undivided clock's period: the APB clock's (REF_ALWAYS_ON) or REF_TICK's.
    fn source(&self) -> Ticks {
        TICK_HZ
            / if self.conf1 & 1 << 17 != 0 {
                80_000_000
            } else {
                1_000_000
            }
    }

    /// Its clock's period: DIV_CNT, where 0 is 256.
    fn clock(&self) -> Ticks {
        let divider = match self.conf0 & 0xff {
            0 => 256,
            n => n,
        };
        self.source() * Ticks::from(divider)
    }

    /// How many entries its memory has: MEM_SIZE blocks.
    fn entries(&self) -> usize {
        2 * BLOCK * ((self.conf0 >> 24 & 15) as usize).clamp(1, CHANNELS)
    }

    /// The level it sends, or its idle one (IDLE_OUT_EN and IDLE_OUT_LV; low without).
    fn level(&self) -> bool {
        self.sending
            .map_or(self.conf1 & 3 << 18 == 3 << 18, |(level, ..)| level)
    }

    /// The carrier's high time, its period and where in it `now` is, while it modulates the
    /// output: CARRIER_EN, and CARRIER_OUT_LV the level it is on.
    fn carrier(&self, now: Ticks) -> Option<(Ticks, Ticks, Ticks)> {
        let on = self.conf0 & 1 << 28 != 0 && self.level() == (self.conf0 & 1 << 29 != 0);
        let time = |cycles: u32| Ticks::from(cycles.max(1)) * self.source();
        let high = time(self.carrier >> 16);
        let period = high + time(self.carrier & 0xffff);
        on.then(|| (high, period, (now - self.modulates) % period))
    }

    fn output(&self, now: Ticks) -> bool {
        self.carrier(now)
            .map_or(self.level(), |(high, _, within)| within < high)
    }

    fn next_event(&self, now: Ticks) -> Option<Ticks> {
        let sent = self.sending.map(|(.., until)| until);
        let carrier = self
            .carrier(now)
            .map(|(high, period, within)| now - within + if within < high { high } else { period });
        let idle = self.idle_at();
        [sent, carrier, idle].into_iter().flatten().min()
    }

    /// When the receiver takes the line for idle: IDLE_THRES clocks after its last edge.
    fn idle_at(&self) -> Option<Ticks> {
        let clocks = Ticks::from(self.conf0 >> 8 & 0xffff);
        self.since.map(|at| at + (clocks + 1) * self.clock())
    }
}

impl Rmt {
    pub(crate) fn load(&self, offset: u32) -> u32 {
        let k = offset as usize / 4;
        match offset {
            0x20..=0x5c => {
                let c = &self.channels[(k - 8) / 2];
                [c.conf0, c.conf1][(k - 8) % 2]
            }
            // STATUS: where the receiver writes, and the transmitter reads, in the block.
            0x60..=0x7c => {
                let n = k - 24;
                let c = &self.channels[n];
                (n * BLOCK + c.write / 2) as u32 | ((n * BLOCK + c.read / 2) as u32) << 12
            }
            0xa0 => self.raw,
            0xa4 => self.raw & self.enabled,
            0xa8 => self.enabled,
            0xb0..=0xcc => self.channels[k - 44].carrier,
            0xd0..=0xec => self.channels[k - 52].limit,
            0xf0 => self.conf,
            0x800..=0xfff => self.memory[k - 512],
            _ => 0,
        }
    }

    pub(crate) fn store(&mut self, offset: u32, value: u32, now: Ticks) {
        let k = offset as usize / 4;
        match offset {
            0x20..=0x5c => {
                let n = (k - 8) / 2;
                if k.is_multiple_of(2) {
                    let c = &mut self.channels[n];
                    if value & !c.conf0 & 1 << 28 != 0 {
                        c.modulates = now;
                    }
                    c.conf0 = value;
                } else {
                    self.configure(n, value, now);
                }
            }
            0xa8 => self.enabled = value,
            0xac => self.raw &= !value,
            0xb0..=0xcc => self.channels[k - 44].carrier = value,
            0xd0..=0xec => self.channels[k - 52].limit = value & 0x1ff,
            0xf0 => self.conf = value,
            0x800..=0xfff => self.memory[k - 512] = value,
            _ => {}
        }
    }

    /// CONF1: its bits that act, and the rest.
    fn configure(&mut self, n: usize, value: u32, now: Ticks) {
        let c = &mut self.channels[n];
        let was = std::mem::replace(&mut c.conf1, value & !1);
        if value & 1 << 3 != 0 {
            (c.read, c.counted) = (0, 0);
        }
        if value & 1 << 2 != 0 {
            c.write = 0;
        }
        if value & 2 == 0 || was & 2 == 0 {
            // RX_EN off, or on: it waits for an edge.
            c.since = None;
        }
        if value & 1 != 0 && c.sending.is_none() {
            self.send(n, now);
        }
    }

    /// Where entry `k` of channel `n` is: a word and its shift.
    fn place(n: usize, k: usize) -> (usize, usize) {
        ((n * BLOCK + k / 2) % WORDS, k % 2 * 16)
    }

    /// Channel `n` takes its next entry at `at`.
    fn send(&mut self, n: usize, at: Ticks) {
        // (A memory of nothing but ends sent over and over would never let time pass.)
        for _ in 0..2 {
            let wraps = self.conf & 2 != 0;
            let c = &mut self.channels[n];
            if c.read >= c.entries() {
                if !wraps {
                    self.raw |= error(n) | end(n);
                    c.sending = None;
                    return;
                }
                c.read = 0;
            }
            let (word, shift) = Self::place(n, c.read);
            let entry = self.memory[word] >> shift;
            let length = Ticks::from(entry & 0x7fff);
            if length > 0 {
                c.read += 1;
                c.counted += 1;
                let until = at + length * c.clock();
                c.sending = Some((entry >> 15 & 1 != 0, at, until));
                // TX_LIM counts words.
                if c.limit > 0 && c.counted == 2 * c.limit {
                    c.counted = 0;
                    self.raw |= threshold(n);
                }
                return;
            }
            c.sending = None;
            self.raw |= end(n);
            // TX_CONTI_MODE: again from the first.
            if c.conf1 & 1 << 6 == 0 {
                return;
            }
            c.read = 0;
        }
    }

    /// Whether channel `n`'s input at `level` is a change.
    pub(crate) fn hears(&self, n: usize, level: bool) -> bool {
        self.channels[n].level != level
    }

    /// Channel `n`'s input is at `level` from now on.
    pub(crate) fn line(&mut self, n: usize, level: bool, now: Ticks) {
        let c = &mut self.channels[n];
        if c.level == level {
            return;
        }
        let was = std::mem::replace(&mut c.level, level);
        if c.conf1 & 2 == 0 {
            return;
        }
        if let Some(from) = c.since.replace(now) {
            let clocks = (now - from + c.clock() / 2) / c.clock();
            self.note(n, was, clocks.clamp(1, 0x7fff) as u32);
        }
    }

    /// Writes an entry of what channel `n` hears.
    fn note(&mut self, n: usize, level: bool, clocks: u32) {
        let c = &mut self.channels[n];
        if c.write >= c.entries() {
            self.raw |= error(n);
            return;
        }
        let (word, shift) = Self::place(n, c.write);
        let entry = u32::from(level) << 15 | clocks;
        self.memory[word] = self.memory[word] & !(0xffff << shift) | entry << shift;
        c.write += 1;
    }

    pub(crate) fn output(&self, n: usize, now: Ticks) -> bool {
        self.channels[n].output(now)
    }

    pub(crate) fn next_event(&self, now: Ticks) -> Option<Ticks> {
        let each = self.channels.iter().filter_map(|c| c.next_event(now));
        each.min()
    }

    pub(crate) fn advance(&mut self, now: Ticks) {
        for n in 0..CHANNELS {
            while let Some((_, _, until)) = self.channels[n].sending
                && until <= now
            {
                self.send(n, until);
            }
            if self.channels[n].idle_at().is_some_and(|at| at <= now) {
                let level = self.channels[n].level;
                self.channels[n].since = None;
                self.note(n, level, 0);
                self.raw |= heard(n);
                // It is idle until RX_EN is set again.
                self.channels[n].conf1 &= !2;
            }
        }
    }

    pub(crate) fn requests(&self) -> bool {
        self.raw & self.enabled != 0
    }
}

impl super::unit::Timed for Rmt {
    fn due(&self, now: Ticks) -> Option<Ticks> {
        self.next_event(now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const US: Ticks = TICK_HZ / 1_000_000;

    /// Two entries and the end, from channel 2 with a 10 MHz clock: high for 0.4 us, low for
    /// 0.8; then what channel 3 hears of it.
    #[test]
    fn a_channel_sends_its_memory_and_another_times_it() {
        let mut r = Rmt::default();
        r.store(0xa8, end(2) | heard(3), 0);
        r.store(0xf0, 1, 0);
        // DIV_CNT 8, one block; IDLE_THRES 20 for the receiver.
        r.store(0x30, 8 | 1 << 24, 0);
        r.store(0x38, 8 | 20 << 8 | 1 << 24, 0);
        r.store(0x3c, 1 << 17 | 1 << 2, 0);
        r.store(0x3c, 1 << 17 | 2, 0);
        r.store(0x800 + 2 * 256, 1 << 15 | 4 | 8 << 16, 0);
        r.store(0x804 + 2 * 256, 1 << 15 | 6, 0);
        r.store(0x34, 1 << 17 | 1 << 3, 0);
        r.store(0x34, 1 << 17 | 1, 0);
        let (mut now, mut edges, mut last) = (0, Vec::new(), false);
        loop {
            let level = r.output(2, now);
            r.line(3, level, now);
            if level != last {
                edges.push(now * 10 / US);
                last = level;
            }
            let Some(next) = r.next_event(now) else {
                break;
            };
            now = next;
            r.advance(now);
        }
        assert_eq!(edges, [0, 4, 12, 18]);
        assert!(r.requests());
        assert_eq!(r.load(0xa0), end(2) | heard(3));
        // High for 4 clocks, low for 8, high for 6, and the end.
        assert_eq!(r.load(0x800 + 3 * 256), 1 << 15 | 4 | 8 << 16);
        assert_eq!(r.load(0x804 + 3 * 256), 1 << 15 | 6);
        assert_eq!(now, 18 * US / 10 + 21 * US / 10);
    }

    /// 38 kHz on the low level, as Arduino's `rmtSetCarrier(pin, true, true, 38000, 0.33)`
    /// has it: a real chip's pin was high for 8.7 us and low for 17.6, before the train too.
    #[test]
    fn the_carrier_modulates_one_level_and_the_idle_line() {
        let mut r = Rmt::default();
        r.store(0x24, 1 << 17, 0);
        r.store(0xb0, 694 << 16 | 1411, 0);
        r.store(0x20, 80 | 1 << 24 | 1 << 28, 0);
        // A high entry of 100 us, unmodulated.
        r.store(0x800, 1 << 15 | 100, 0);
        let mut now = 0;
        let mut edges = Vec::new();
        let mut last = r.output(0, 0);
        assert!(last);
        while let Some(next) = r.next_event(now).filter(|&t| t < 200 * US) {
            if now < 50 * US && next >= 50 * US {
                now = 50 * US;
                r.store(0x24, 1 << 17 | 1, now);
            } else {
                now = next;
                r.advance(now);
            }
            if r.output(0, now) != last {
                last = !last;
                edges.push(now * 10 / US);
            }
        }
        // 8.675 and 26.3125 us, the train from 50 to 150 with the carrier high at its start,
        // and the carrier where it would be: 150 is 5 periods and 18.4 us, low.
        assert_eq!(edges, [86, 263, 349, 500, 1500, 1578, 1665, 1841, 1928]);
    }

    /// A train longer than the memory, as Espressif's driver sends it: MEM_TX_WRAP_EN goes on
    /// from the block's start, and TX_THR_EVENT asks for half a block each 32 words (TX_LIM).
    #[test]
    fn a_long_train_goes_round_the_memory() {
        let mut r = Rmt::default();
        r.store(0xf0, 3, 0);
        r.store(0xd0, 32, 0);
        r.store(0x20, 80 | 1 << 24, 0);
        // 100 words, high for k + 1 us and low for one, then the end.
        let word = |k: u32| {
            if k < 100 {
                1 << 15 | (k + 1) | 1 << 16
            } else {
                0
            }
        };
        for k in 0..64 {
            r.store(0x800 + 4 * k, word(k), 0);
        }
        r.store(0x24, 1 << 17 | 1 << 3, 0);
        r.store(0x24, 1 << 17 | 1, 0);
        let (mut now, mut filled, mut rose, mut highs) = (0, 64, 0, Vec::new());
        let mut last = r.output(0, 0);
        while let Some(at) = r.next_event(now) {
            now = at;
            r.advance(now);
            if r.output(0, now) != last {
                last = !last;
                if last {
                    rose = now;
                } else {
                    highs.push((now - rose) / US);
                }
            }
            if r.load(0xa0) & threshold(0) != 0 {
                r.store(0xac, threshold(0), now);
                for k in filled..filled + 32 {
                    r.store(0x800 + 4 * (k % 64), word(k), now);
                }
                filled += 32;
            }
        }
        assert_eq!(highs, (1..=100).collect::<Vec<Ticks>>());
        // 100 words are three halves of a block and a part.
        assert_eq!(filled, 64 + 3 * 32);
        assert_eq!(r.load(0xa0), end(0));
    }
}
