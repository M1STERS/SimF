//! A UART (TRM v5.9 chapter 19): its FIFOs, and its transmitter and receiver bit by bit on
//! their lines.
//!
//! The receiver starts at a falling edge and reads each bit at its middle, one sample a bit
//! (the hardware takes a majority of samples around it). Not modeled: flow control, RS485,
//! IrDA, the baud-rate detection and the wake-up. 1.5 stop bits are sent as 2.

use std::collections::VecDeque;

use simf_mcu::Framing;

use crate::chip::{TICK_HZ, Ticks};

const FIFO: usize = 128;

const RXFIFO_FULL: u32 = 1;
const TXFIFO_EMPTY: u32 = 1 << 1;
const PARITY_ERR: u32 = 1 << 2;
const FRM_ERR: u32 = 1 << 3;
const RXFIFO_OVF: u32 = 1 << 4;
const BRK_DET: u32 = 1 << 7;
const RXFIFO_TOUT: u32 = 1 << 8;
const TX_BRK_IDLE_DONE: u32 = 1 << 13;
const TX_DONE: u32 = 1 << 14;

#[derive(Debug, Clone)]
pub(crate) struct Uart {
    raw: u32,
    enabled: u32,
    clkdiv: u32,
    conf0: u32,
    conf1: u32,
    kept: [u32; 32],
    tx: VecDeque<u8>,
    /// The byte on its way, when its first bit started, and when its last ends.
    shifting: Option<(u8, Ticks, Ticks)>,
    rx: VecDeque<u8>,
    /// Where the receiver writes its next byte in its memory, 0 to 127.
    rx_at: u32,
    /// When the receiver's time-out comes, if nothing more arrives.
    timeout: Option<Ticks>,
    /// The bytes sent, each at its frame's start.
    pub(crate) sent: Vec<(Ticks, u8)>,
    /// The bytes received whole.
    pub(crate) received: Vec<(Ticks, u8)>,
    /// The frame being received: when its start bit began, how many bits have been read,
    /// and those bits.
    receiving: Option<(Ticks, u64, u32)>,
    /// The level of RXD.
    line: bool,
    /// The frames' shape the last byte was sent with.
    framing: Option<Framing>,
}

impl Default for Uart {
    fn default() -> Self {
        Uart {
            raw: 0,
            enabled: 0,
            // The reset value, and what the ROM sets on UART0: 115200 baud from 80 MHz.
            clkdiv: 694 | 7 << 20,
            conf0: 0x0800_001c,
            conf1: 0x0000_6060,
            kept: [0; 32],
            tx: VecDeque::new(),
            shifting: None,
            rx: VecDeque::new(),
            rx_at: 0,
            timeout: None,
            sent: Vec::new(),
            received: Vec::new(),
            receiving: None,
            line: true,
            framing: None,
        }
    }
}

impl Uart {
    /// Ticks of `bits` bits: the clock divided by CLKDIV + CLKDIV_FRAG / 16.
    pub(crate) fn bits(&self, bits: u64) -> Ticks {
        // TICK_REF_ALWAYS_ON: the APB clock, else the 1 MHz REF_TICK.
        let clock = if self.conf0 & 1 << 27 != 0 {
            TICK_HZ / 80_000_000
        } else {
            TICK_HZ / 1_000_000
        };
        (bits * clock * self.sixteenths()) / 16
    }

    /// CLKDIV and CLKDIV_FRAG, in sixteenths.
    fn sixteenths(&self) -> u64 {
        let whole = u64::from(self.clkdiv & 0xf_ffff) * 16;
        (whole + u64::from(self.clkdiv >> 20 & 15)).max(16)
    }

    fn data_bits(&self) -> u64 {
        5 + u64::from(self.conf0 >> 2 & 3)
    }

    /// The parity bit, if any: whether odd.
    fn parity(&self) -> Option<bool> {
        (self.conf0 & 2 != 0).then_some(self.conf0 & 1 != 0)
    }

    /// The frames' shape, if it changed since it was last asked for.
    pub(crate) fn new_framing(&mut self) -> Option<Framing> {
        let framing = Framing {
            baud: TICK_HZ as f64 * 16.0 / self.bits(16) as f64,
            data: self.data_bits() as u8,
            parity: self.parity(),
            half_stops: match self.conf0 >> 4 & 3 {
                3 => 4,
                2 => 3,
                _ => 2,
            },
        };
        (self.framing != Some(framing)).then(|| {
            self.framing = Some(framing);
            framing
        })
    }

    /// Bit `k` of the frame of `byte`: the start bit, the data, the parity, the stops.
    fn bit(&self, byte: u8, k: u64) -> bool {
        let data = self.data_bits();
        match k {
            0 => false,
            k if k <= data => byte >> (k - 1) & 1 != 0,
            k if k == data + 1 => match self.parity() {
                Some(odd) => ((byte & (0xff >> (8 - data))).count_ones() % 2 == 1) != odd,
                None => true,
            },
            _ => true,
        }
    }

    /// The level of TXD at `now`.
    pub(crate) fn txd(&self, now: Ticks) -> bool {
        let level = match self.shifting {
            Some((byte, start, _)) => {
                let k = (0..self.frame())
                    .rfind(|&k| start + self.bits(k) <= now)
                    .unwrap_or(0);
                self.bit(byte, k)
            }
            None => self.conf0 & 1 << 8 == 0,
        };
        level != (self.conf0 & 1 << 22 != 0)
    }

    /// Whether RXD at `level` is a change.
    pub(crate) fn hears(&self, level: bool) -> bool {
        self.line != (level != (self.conf0 & 1 << 19 != 0))
    }

    /// RXD is at `level` from now on.
    pub(crate) fn rxd(&mut self, level: bool, now: Ticks) {
        let level = level != (self.conf0 & 1 << 19 != 0);
        if self.line && !level && self.receiving.is_none() {
            self.receiving = Some((now, 0, 0));
        }
        self.line = level;
    }

    /// When the receiver reads the next bit of its frame.
    fn next_sample(&self) -> Option<Ticks> {
        let (start, k, _) = self.receiving?;
        Some(start + self.bits(2 * k + 1) / 2)
    }

    /// Reads a bit of the frame at `at`.
    fn sample(&mut self, at: Ticks) {
        let Some((start, k, bits)) = self.receiving else {
            return;
        };
        if k == 0 && self.line {
            // Shorter than half a bit: no start.
            self.receiving = None;
            return;
        }
        let bits = bits | u32::from(self.line) << k;
        let last = self.data_bits() + u64::from(self.parity().is_some()) + 1;
        if k < last {
            self.receiving = Some((start, k + 1, bits));
            return;
        }
        self.receiving = None;
        let byte = (bits >> 1) as u8 & 0xff >> (8 - self.data_bits());
        if self.parity().is_some() {
            let sent = bits >> (last - 1) & 1 != 0;
            if sent != self.bit(byte, last - 1) {
                self.raw |= PARITY_ERR;
            }
        }
        if !self.line {
            self.raw |= FRM_ERR;
            if bits == 0 {
                self.raw |= BRK_DET;
            }
        }
        self.received.push((at, byte));
        if self.rx.len() < FIFO {
            self.rx.push_back(byte);
            self.rx_at = (self.rx_at + 1) % FIFO as u32;
        } else {
            self.raw |= RXFIFO_OVF;
        }
        // RX_TOUT_EN: after RX_TOUT_THRHD times 8 bits with nothing. Its counter divides the
        // APB clock even where the bits are of REF_TICK, which the manual does not say: with
        // CLKDIV 8.625 and 80 in it, a board took 68 to 76 us (8.625 * 80 * 8 / 80 MHz is
        // 69), and at 460800 baud from the APB clock 1377 to 1391 (1389).
        if self.conf1 >> 31 != 0 {
            let bits = u64::from(self.conf1 >> 24 & 0x7f) * 8;
            self.timeout = Some(at + bits * self.sixteenths() * (TICK_HZ / 80_000_000) / 16);
        }
    }

    /// The bits of a frame: a start bit, 5 to 8 of data, a parity bit if any, the stop's.
    fn frame(&self) -> u64 {
        let data = 5 + u64::from(self.conf0 >> 2 & 3);
        let parity = u64::from(self.conf0 >> 1 & 1);
        let stop = match self.conf0 >> 4 & 3 {
            3 | 2 => 2,
            _ => 1,
        };
        1 + data + parity + stop
    }

    pub(crate) fn load(&mut self, offset: u32, now: Ticks) -> u32 {
        self.advance(now);
        match offset {
            0x00 => {
                let byte = self.rx.pop_front().unwrap_or(0);
                byte.into()
            }
            0x04 => self.raw(),
            0x08 => self.raw() & self.enabled,
            0x0c => self.enabled,
            0x14 => self.clkdiv,
            0x1c => {
                // STATUS: the FIFOs' counts, the transmitter's state, the idle lines high.
                let state = u32::from(self.shifting.is_some());
                let sending = (self.tx.len() as u32).min(FIFO as u32);
                self.rx.len() as u32 | sending << 16 | state << 24 | 0xe000_e000
            }
            0x20 => self.conf0,
            0x24 => self.conf1,
            // MEM_RX_STATUS: the read address at bit 2, the write one at bit 13; equal when
            // empty or full. ESP-IDF counts the bytes by them (uart_ll_get_rxfifo_len).
            // (From 0 for every UART: the manual does not give where its memory begins.)
            0x60 => {
                let read = (self.rx_at + FIFO as u32 - self.rx.len() as u32) % FIFO as u32;
                read << 2 | self.rx_at << 13
            }
            // MEM_CNT_STATUS: the counts' high bits.
            0x64 => 0,
            0x78 => 0x1512_2500,
            0x7c => 0x500,
            _ => self.kept[(offset as usize / 4) & 31],
        }
    }

    pub(crate) fn store(&mut self, offset: u32, value: u32, now: Ticks) {
        self.advance(now);
        match offset {
            0x00 => self.push(value as u8, now),
            0x0c => self.enabled = value & 0x7_ffff,
            0x10 => self.raw &= !value,
            0x14 => self.clkdiv = value & 0x00ff_ffff,
            0x20 => {
                self.conf0 = value;
                if value & 1 << 17 != 0 {
                    self.rx.clear();
                }
                if value & 1 << 18 != 0 {
                    self.tx.clear();
                }
            }
            0x24 => self.conf1 = value,
            _ => self.kept[(offset as usize / 4) & 31] = value,
        }
    }

    /// A byte into the transmitter's FIFO; one into a full FIFO is lost.
    pub(crate) fn push(&mut self, byte: u8, now: Ticks) {
        if self.tx.len() < FIFO {
            self.print(byte, now);
        }
    }

    /// A byte the ROM prints: it waits for room itself.
    pub(crate) fn print(&mut self, byte: u8, now: Ticks) {
        if self.shifting.is_none() {
            self.start(byte, now);
        } else {
            self.tx.push_back(byte);
        }
    }

    fn start(&mut self, byte: u8, at: Ticks) {
        self.sent.push((at, byte));
        self.shifting = Some((byte, at, at + self.bits(self.frame())));
    }

    /// When all it has now is sent.
    pub(crate) fn idle_at(&self, now: Ticks) -> Ticks {
        let left = self.tx.len() as u64;
        self.shifting
            .map_or(now, |(_, _, end)| end + left * self.bits(self.frame()))
    }

    /// When all it has now fits in its transmitter's FIFO.
    pub(crate) fn room_at(&self, now: Ticks) -> Ticks {
        let over = self.tx.len().saturating_sub(FIFO) as u64;
        match self.shifting {
            Some((_, _, end)) if over > 0 => end + (over - 1) * self.bits(self.frame()),
            _ => now,
        }
    }

    fn raw(&self) -> u32 {
        // TXFIFO_EMPTY and RXFIFO_FULL follow the FIFOs' levels.
        let mut raw = self.raw;
        if (self.tx.len() as u32) < self.conf1 >> 8 & 0x7f {
            raw |= TXFIFO_EMPTY;
        }
        if self.rx.len() as u32 >= (self.conf1 & 0x7f).max(1) {
            raw |= RXFIFO_FULL;
        }
        raw
    }

    pub(crate) fn requests(&self, _now: Ticks) -> bool {
        self.raw() & self.enabled != 0
    }

    pub(crate) fn next_event(&self, now: Ticks) -> Option<Ticks> {
        // The next change of TXD, or the frame's end.
        let sent = self.shifting.map(|(byte, start, end)| {
            (1..self.frame())
                .filter(|&k| self.bit(byte, k) != self.bit(byte, k - 1))
                .map(|k| start + self.bits(k))
                .find(|&t| t > now)
                .map_or(end, |t| t.min(end))
        });
        [sent, self.next_sample(), self.timeout]
            .into_iter()
            .flatten()
            .min()
    }

    pub(crate) fn advance(&mut self, now: Ticks) {
        while let Some((_, _, end)) = self.shifting.filter(|&(_, _, end)| end <= now) {
            self.shifting = None;
            match self.tx.pop_front() {
                Some(next) => self.start(next, end),
                None => self.raw |= TX_DONE | TX_BRK_IDLE_DONE,
            }
        }
        while let Some(at) = self.next_sample().filter(|&t| t <= now) {
            self.sample(at);
        }
        if self.timeout.is_some_and(|t| t <= now) {
            self.timeout = None;
            if !self.rx.is_empty() {
                self.raw |= RXFIFO_TOUT;
            }
        }
    }
}

impl super::unit::Timed for Uart {
    fn due(&self, now: Ticks) -> Option<Ticks> {
        self.next_event(now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// MEM_RX_STATUS: the read address at bit 2, the write one at bit 13,
    /// going round the FIFO's 128 bytes. ESP-IDF counts what has come by their difference.
    #[test]
    fn the_receiver_s_addresses_go_round() {
        let mut u = Uart::default();
        let mut now = 0;
        let mut receive = |u: &mut Uart, byte| {
            u.push(byte, now);
            while let Some(at) = u.next_event(now) {
                u.rxd(u.txd(now), now);
                now = at;
                u.advance(now);
            }
            now
        };
        receive(&mut u, 10);
        receive(&mut u, 11);
        let at = receive(&mut u, 12);
        assert_eq!(u.load(0x60, at), 3 << 13);
        assert_eq!(u.load(0x00, at), 10);
        assert_eq!(u.load(0x60, at), 1 << 2 | 3 << 13);
        for byte in 13..139 {
            let at = receive(&mut u, byte);
            assert_eq!(u.load(0x00, at), u32::from(byte) - 2);
        }
        let at = receive(&mut u, 139);
        // 130 received and 127 read.
        assert_eq!(u.load(0x60, at), 127 << 2 | 2 << 13);
    }
}
