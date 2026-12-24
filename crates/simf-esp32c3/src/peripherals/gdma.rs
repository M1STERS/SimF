//! The GDMA controller (TRM v1.4 chapter 2, `0x6003_F000`): three channels, each with a
//! transmit and a receive side, that move data between SRAM1 and SPI2, or from memory to
//! memory. Sources 44–46.
//!
//! - **Linked lists** (§2.4.2, §2.4.5): three-word descriptors. Each is checked when it is
//!   read: its owner bit with CHECK_OWNER, its buffer and its link inside `0x3FC8_0000` to
//!   `0x3FCD_FFFF`. One that fails sets DSCR_ERR and halts the side until its reset. The
//!   link registers hold an address's 20 low bits; the rest is `0x3FC0_0000`.
//! - **Written back**: a receive descriptor when it is full or its frame ends (owner
//!   cleared, the length received, suc_eof); a transmit one when its last byte is taken,
//!   with AUTO_WRBACK (owner cleared). LOOP_TEST keeps the owner bit.
//! - **Interrupts** (§2.5): IN_DONE, IN_SUC_EOF, OUT_DONE, OUT_EOF (by EOF_MODE),
//!   IN/OUT_DSCR_ERR, IN_DSCR_EMPTY, OUT_TOTAL_EOF. IN_ERR_EOF is UHCI0's; the FIFOs never
//!   overflow or underflow here: a side that has no room or no data makes the other wait.
//! - **RESTART** (§2.4.4) reads again the link of the last descriptor.
//! - **Arbitration** (§2.4.8): of the sides with something to do, the one of the highest
//!   priority; of equal ones, in turn. ARB_PRI_DIS makes all equal.
//! - **Memory to memory** (MEM_TRANS_EN): channel n's receive side takes what its transmit
//!   side reads; a transmit descriptor's suc_eof ends the frame.
//!
//! Assumptions, where the TRM is silent:
//!
//! - one access to memory at a time, of up to a word and none across a word's boundary, an
//!   APB_CLK cycle each, a descriptor's three words three; the TRM gives no speed. An
//!   access acts at its start;
//! - a FIFO of 32 bytes a side (the TRM gives a 6-bit count of bytes and no depth): so a
//!   transmit side has read up to 32 bytes that its peripheral has not taken;
//! - OUT_TOTAL_EOF comes at the end of the last descriptor whether it has suc_eof or not;
//! - a full receive descriptor is written back when the next byte or the frame's end
//!   comes, which tells whether it gets suc_eof;
//! - STOP acts at once, and START does nothing on a halted side;
//! - a receive side not started keeps what its peripheral gives it, up to its FIFO, and its
//!   list then begins with it;
//! - a buffer is checked whole, and a descriptor of length 0 needs none; a descriptor
//!   whose address is not a word's fails its check.
//!
//! Not modeled, warned of: the DMA of UHCI0, I2S, AES, SHA and the ADC (a started side
//! moves nothing), and the CPU's own accesses to the FIFOs (IN_POP, OUT_PUSH). The burst
//! modes are stored only.

use std::collections::VecDeque;

use simf_mcu::Ticks;
use simf_riscv::Width;

use crate::map;
use crate::memory::Paged;

pub(crate) const BASE: u32 = 0x6003_F000;
/// GDMA_CH0_INTR's source number (Table 8.3-1); channels 1 and 2 follow.
pub(crate) const SOURCE: u32 = 44;
pub(crate) const CHANNELS: usize = 3;
/// SPI2's number in PERI_SEL (Table 2.4-1).
pub(crate) const SPI2: u32 = 0;

/// Bytes in a side's FIFO.
const DEPTH: usize = 32;
/// The upper bits of a descriptor's address.
const RAM: u32 = 0x3FC0_0000;

const MISC_CONF: u32 = 0x44;
const DATE: u32 = 0x48;
/// From one channel's registers to the next's, the first at [`IN_CONF0`].
const STRIDE: u32 = 0xC0;
const IN_CONF0: u32 = 0x70;
/// A side's registers, from its CONF0: the transmit side's are 0x60 further on.
const TO_OUT: u32 = 0x60;
const CONF0: u32 = 0x00;
const CONF1: u32 = 0x04;
const FIFO_STATUS: u32 = 0x08;
const POP_PUSH: u32 = 0x0C;
const LINK: u32 = 0x10;
const STATE: u32 = 0x14;
const EOF_DES: u32 = 0x18;
/// The receive side's IN_ERR_EOF_DES_ADDR, the transmit side's OUT_EOF_BFR_DES_ADDR.
const EOF_OTHER: u32 = 0x1C;
const DSCR: u32 = 0x20;
const DSCR_BF0: u32 = 0x24;
const DSCR_BF1: u32 = 0x28;
const PRI: u32 = 0x2C;
const PERI_SEL: u32 = 0x30;

// CONF0's bits. Both sides':
const RST: u32 = 1 << 0;
const LOOP_TEST: u32 = 1 << 1;
/// The receive side's.
const MEM_TRANS_EN: u32 = 1 << 4;
/// The transmit side's.
const AUTO_WRBACK: u32 = 1 << 2;
const EOF_MODE: u32 = 1 << 3;
/// CONF1's.
const CHECK_OWNER: u32 = 1 << 12;
/// MISC_CONF's.
const ARB_PRI_DIS: u32 = 1 << 2;

const IN_DONE: u32 = 1 << 0;
const IN_SUC_EOF: u32 = 1 << 1;
const OUT_DONE: u32 = 1 << 3;
const OUT_EOF: u32 = 1 << 4;
const IN_DSCR_ERR: u32 = 1 << 5;
const OUT_DSCR_ERR: u32 = 1 << 6;
const IN_DSCR_EMPTY: u32 = 1 << 7;
const OUT_TOTAL_EOF: u32 = 1 << 8;
const INTERRUPTS: u32 = 0x1FFF;

// A descriptor's first word.
const OWNER: u32 = 1 << 31;
const SUC_EOF: u32 = 1 << 30;

/// A descriptor, as read, and how far its buffer is.
#[derive(Debug, Clone, Copy)]
struct Descriptor {
    at: u32,
    dw0: u32,
    buffer: u32,
    next: u32,
    /// Its bytes: what a transmit one holds, the room in a receive one.
    size: u32,
    done: u32,
    /// All of it moved, and told of.
    ended: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    /// Not started, or stopped.
    Idle,
    /// The descriptor at this address is to be read.
    Fetch(u32),
    /// Its buffer is being read or written.
    Data,
    /// The last descriptor's link is to be read again.
    Reread,
    /// The list is over.
    Over,
    /// After a descriptor error, until the side's reset.
    Halted,
}

#[derive(Debug, Clone, Copy)]
enum Item {
    Byte(u8),
    /// A transmit descriptor's end, after its last byte; on a receive side, the frame's.
    End {
        at: u32,
        dw0: u32,
        last: bool,
    },
}

/// One side of a channel.
#[derive(Debug, Clone)]
struct Side {
    conf0: u32,
    conf1: u32,
    /// The link register's stored bits: the address, and AUTO_RET (receive).
    link: u32,
    pri: u32,
    peri: u32,
    state: State,
    descriptor: Option<Descriptor>,
    /// RESTART came while the list ran.
    restarted: bool,
    fifo: VecDeque<Item>,
    /// How many of the FIFO's items are bytes.
    bytes: usize,
    /// First words to write back.
    write_back: VecDeque<(u32, u32)>,
    eof_des: u32,
    eof_before: u32,
    /// The descriptor read before the one of now.
    before: u32,
}

impl Side {
    fn reset(sends: bool) -> Self {
        Side {
            conf0: if sends { EOF_MODE } else { 0 },
            conf1: 0,
            link: if sends { 0 } else { 1 << 20 },
            pri: 0,
            peri: 0x3F,
            state: State::Idle,
            descriptor: None,
            restarted: false,
            fifo: VecDeque::new(),
            bytes: 0,
            write_back: VecDeque::new(),
            eof_des: 0,
            eof_before: 0,
            before: 0,
        }
    }

    /// CONF0's RST: the state machine and the FIFO, not the registers.
    fn clear(&mut self) {
        self.state = State::Idle;
        self.descriptor = None;
        self.restarted = false;
        self.fifo.clear();
        self.bytes = 0;
        self.write_back.clear();
    }

    fn start(&mut self) {
        if self.state != State::Halted && self.conf0 & RST == 0 {
            self.state = State::Fetch(RAM | self.link & 0xF_FFFF);
            self.restarted = false;
        }
    }

    /// The warning for a side started for a peripheral whose DMA SimF does not model.
    fn unserved(&self) -> Option<String> {
        let name = match self.peri {
            2 => "UHCI0",
            3 => "I2S",
            6 => "AES",
            7 => "SHA",
            8 => "the ADC",
            _ => return None,
        };
        Some(format!(
            "the program started a GDMA channel for {name}, whose DMA SimF does not model: \
             no data moves"
        ))
    }

    fn restart(&mut self) {
        match self.state {
            State::Over => self.state = State::Reread,
            State::Idle | State::Halted => {}
            _ => self.restarted = true,
        }
    }

    fn stop(&mut self) {
        if self.state != State::Halted {
            self.state = State::Idle;
        }
    }

    fn push(&mut self, item: Item) {
        self.bytes += usize::from(matches!(item, Item::Byte(_)));
        self.fifo.push_back(item);
    }

    fn pop(&mut self) -> Option<Item> {
        let item = self.fifo.pop_front()?;
        self.bytes -= usize::from(matches!(item, Item::Byte(_)));
        Some(item)
    }

    /// How many bytes the next access to the buffer may move.
    fn chunk(&self) -> usize {
        self.descriptor.map_or(0, |d| {
            let to_boundary = 4 - (d.buffer.wrapping_add(d.done) & 3);
            to_boundary.min(d.size - d.done) as usize
        })
    }

    /// Where the list goes after the descriptor of now.
    fn follow(&mut self) {
        let next = self.descriptor.map_or(0, |d| d.next);
        self.state = if next != 0 {
            State::Fetch(next)
        } else if std::mem::take(&mut self.restarted) {
            State::Reread
        } else {
            State::Over
        };
    }

    fn sends_something(&self) -> bool {
        // (Empty descriptors take no room in the FIFO, but their ends do here.)
        let room = self.fifo.len() < 2 * DEPTH;
        !self.write_back.is_empty()
            || match self.state {
                State::Fetch(_) | State::Reread => room,
                State::Data => room && self.bytes + self.chunk() <= DEPTH,
                State::Idle | State::Over | State::Halted => false,
            }
    }

    fn receives_something(&self) -> bool {
        match self.state {
            State::Fetch(_) | State::Reread => true,
            State::Data => {
                // A whole word's part, or what there is before the frame's end; a full
                // descriptor's write-back waits for what comes next.
                let need = self.chunk().max(1);
                self.fifo.len() >= need
                    || self
                        .fifo
                        .iter()
                        .any(|item| matches!(item, Item::End { .. }))
            }
            State::Idle | State::Over | State::Halted => false,
        }
    }

    fn read(&self, offset: u32, sends: bool) -> u32 {
        let d = self.descriptor;
        let at = d.map_or(0, |d| d.at);
        match offset {
            CONF0 => self.conf0,
            CONF1 => self.conf1,
            FIFO_STATUS => {
                // (IN_FULL reads 1 from reset: Register 2.15.)
                let full = self.bytes >= DEPTH || !sends && self.state == State::Idle;
                0x0780_0000
                    | (self.bytes as u32) << 2
                    | u32::from(self.bytes == 0) << 1
                    | u32::from(full)
            }
            POP_PUSH => u32::from(!sends) << 11,
            LINK => {
                let idle = matches!(self.state, State::Idle | State::Over | State::Halted);
                self.link | u32::from(idle) << if sends { 23 } else { 24 }
            }
            // The next descriptor's address, the last one's own.
            STATE => d.map_or(0, |d| if d.next != 0 { d.next } else { d.at }) & 0x3_FFFF,
            EOF_DES => self.eof_des,
            EOF_OTHER => self.eof_before,
            DSCR => d.map_or(0, |d| d.next),
            DSCR_BF0 => at,
            DSCR_BF1 => self.before,
            PRI => self.pri,
            _ => self.peri,
        }
    }
}

#[derive(Debug, Clone)]
struct Channel {
    tx: Side,
    rx: Side,
    raw: u32,
    ena: u32,
}

#[derive(Debug, Clone)]
pub(crate) struct Gdma {
    channels: [Channel; CHANNELS],
    misc: u32,
    /// The next access to memory, and when the one before it ends.
    due: Option<Ticks>,
    free_at: Ticks,
    /// The side served last: 2n, channel n's transmit side; 2n + 1, its receive side.
    last: usize,
    /// Ticks an APB_CLK cycle.
    apb: u64,
}

impl Gdma {
    pub(crate) fn reset(apb: u64) -> Self {
        Gdma {
            channels: std::array::from_fn(|_| Channel {
                tx: Side::reset(true),
                rx: Side::reset(false),
                raw: 0,
                ena: 0,
            }),
            misc: 0,
            due: None,
            free_at: 0,
            last: 2 * CHANNELS - 1,
            apb,
        }
    }

    /// APB_CLK's new cycle, from the next access on.
    pub(crate) fn clock_applied(&mut self, apb: u64) {
        self.apb = apb;
    }

    pub(crate) fn int_st(&self, n: usize) -> u32 {
        self.channels[n].raw & self.channels[n].ena
    }

    /// Whether it has an access to memory to do.
    pub(crate) fn busy(&self) -> bool {
        self.due.is_some()
    }

    /// Channel, side (true: transmit) and offset from its CONF0.
    fn side(offset: u32) -> Option<(usize, bool, u32)> {
        let from = offset.checked_sub(IN_CONF0)?;
        let (n, o) = ((from / STRIDE) as usize, from % STRIDE);
        let sends = o >= TO_OUT;
        let o = if sends { o - TO_OUT } else { o };
        (n < CHANNELS && o <= PERI_SEL).then_some((n, sends, o))
    }

    pub(crate) fn read(&self, offset: u32) -> Option<u32> {
        if offset < 0x10 * CHANNELS as u32 {
            let c = &self.channels[(offset / 0x10) as usize];
            return Some(match offset % 0x10 {
                0x00 => c.raw,
                0x04 => c.raw & c.ena,
                0x08 => c.ena,
                _ => 0,
            });
        }
        match offset {
            MISC_CONF => Some(self.misc),
            DATE => Some(0x0200_8250),
            _ => {
                let (n, sends, o) = Self::side(offset)?;
                let c = &self.channels[n];
                Some(if sends { &c.tx } else { &c.rx }.read(o, sends))
            }
        }
    }

    /// A store at `now`: the warnings it gives.
    pub(crate) fn write(&mut self, now: Ticks, offset: u32, value: u32) -> Vec<String> {
        let mut warnings = Vec::new();
        if offset < 0x10 * CHANNELS as u32 {
            let c = &mut self.channels[(offset / 0x10) as usize];
            match offset % 0x10 {
                0x08 => c.ena = value & INTERRUPTS,
                0x00 | 0x0C => c.raw &= !value,
                _ => {}
            }
            return warnings;
        }
        if offset == MISC_CONF {
            self.misc = value & 0xD;
        }
        let Some((n, sends, o)) = Self::side(offset) else {
            return warnings;
        };
        let copies = self.copies(n);
        let c = &mut self.channels[n];
        let side = if sends { &mut c.tx } else { &mut c.rx };
        match o {
            CONF0 => {
                side.conf0 = value & if sends { 0x3F } else { 0x1F };
                if value & RST != 0 {
                    side.clear();
                }
            }
            CONF1 => side.conf1 = value & CHECK_OWNER,
            POP_PUSH => {
                if value & if sends { 1 << 9 } else { 1 << 12 } != 0 {
                    warnings.push(
                        "the program used the GDMA's OUT_PUSH or IN_POP, the CPU's access \
                         to its FIFOs, which SimF does not model: nothing moves"
                            .to_string(),
                    );
                }
            }
            LINK => {
                // STOP, START and RESTART, in this order in both registers.
                let first = if sends { 20 } else { 21 };
                side.link = value & if sends { 0xF_FFFF } else { 0x1F_FFFF };
                if value >> first & 1 != 0 {
                    side.stop();
                }
                if value >> (first + 1) & 1 != 0 {
                    side.start();
                    warnings.extend(side.unserved().filter(|_| !copies));
                }
                if value >> (first + 2) & 1 != 0 {
                    side.restart();
                }
            }
            PRI => side.pri = value & 0xF,
            PERI_SEL => {
                side.peri = value & 0x3F;
                if side.state != State::Idle {
                    warnings.extend(side.unserved().filter(|_| !copies));
                }
            }
            _ => {} // read only
        }
        self.pump(n);
        self.schedule(now);
        warnings
    }

    /// Whether channel `n` goes from memory to memory.
    fn copies(&self, n: usize) -> bool {
        self.channels[n].rx.conf0 & MEM_TRANS_EN != 0
    }

    /// The channel whose transmit (or receive) side is `peripheral`'s, the first if several
    /// are.
    fn channel(&self, peripheral: u32, sends: bool) -> Option<usize> {
        (0..CHANNELS).find(|&n| {
            let c = &self.channels[n];
            let side = if sends { &c.tx } else { &c.rx };
            side.peri == peripheral && !self.copies(n)
        })
    }

    /// Whether a channel sends to `peripheral`, or receives from it.
    pub(crate) fn serves(&self, peripheral: u32, sends: bool) -> bool {
        self.channel(peripheral, sends).is_some()
    }

    /// The next byte for `peripheral`, taken at `now`, if there is one.
    pub(crate) fn take(&mut self, peripheral: u32, now: Ticks) -> Option<u8> {
        let n = self.channel(peripheral, true)?;
        let Some(Item::Byte(byte)) = self.channels[n].tx.pop() else {
            return None; // (an end is never first: `pump` takes it)
        };
        self.pump(n);
        self.schedule(now);
        Some(byte)
    }

    /// A byte from `peripheral` at `now`: whether it was taken.
    pub(crate) fn give(&mut self, peripheral: u32, byte: u8, now: Ticks) -> bool {
        let Some(n) = self.channel(peripheral, false) else {
            return false;
        };
        let c = &mut self.channels[n];
        if c.rx.state == State::Over {
            c.raw |= IN_DSCR_EMPTY;
            return false;
        }
        if c.rx.bytes >= DEPTH {
            return false;
        }
        c.rx.push(Item::Byte(byte));
        self.schedule(now);
        true
    }

    /// The end of `peripheral`'s frame at `now`: whether the list had room for all of it.
    pub(crate) fn end(&mut self, peripheral: u32, now: Ticks) -> bool {
        let Some(n) = self.channel(peripheral, false) else {
            return false;
        };
        let rx = &mut self.channels[n].rx;
        if rx.state == State::Over || rx.fifo.len() >= 2 * DEPTH {
            return false;
        }
        rx.push(Item::End {
            at: 0,
            dw0: 0,
            last: false,
        });
        self.schedule(now);
        true
    }

    /// What needs no memory in channel `n`: the transmit descriptors' ends reached, and
    /// from memory to memory the bytes from one FIFO to the other.
    fn pump(&mut self, n: usize) {
        let copies = self.copies(n);
        let c = &mut self.channels[n];
        loop {
            match c.tx.fifo.front() {
                Some(&Item::Byte(_)) if copies => {
                    if c.rx.state == State::Over {
                        c.raw |= IN_DSCR_EMPTY;
                        return;
                    }
                    if c.rx.bytes >= DEPTH {
                        return;
                    }
                }
                Some(Item::End { .. }) if copies && c.rx.fifo.len() >= 2 * DEPTH => return,
                Some(&Item::End { at, dw0, last }) => {
                    c.raw |= OUT_DONE;
                    if dw0 & SUC_EOF != 0 && c.tx.conf0 & EOF_MODE != 0 {
                        c.raw |= OUT_EOF;
                        c.tx.eof_des = at;
                    }
                    if last {
                        c.raw |= OUT_TOTAL_EOF;
                    }
                    if c.tx.conf0 & AUTO_WRBACK != 0 && c.tx.conf0 & LOOP_TEST == 0 {
                        c.tx.write_back.push_back((at, dw0 & !OWNER));
                    }
                    if !copies || dw0 & SUC_EOF == 0 || c.rx.state == State::Over {
                        c.tx.pop();
                        continue;
                    }
                }
                _ => return,
            }
            if let Some(item) = c.tx.pop() {
                c.rx.push(item);
            }
        }
    }

    fn something(&self, k: usize) -> bool {
        let c = &self.channels[k / 2];
        if k.is_multiple_of(2) {
            c.tx.sends_something()
        } else {
            c.rx.receives_something()
        }
    }

    /// Finds when the next access is, after something changed at `now`.
    fn schedule(&mut self, now: Ticks) {
        self.due = (0..2 * CHANNELS)
            .any(|k| self.something(k))
            .then(|| self.due.unwrap_or(now.max(self.free_at)));
    }

    pub(crate) fn next_event(&self) -> Option<Ticks> {
        self.due
    }

    /// Does the accesses to `sram` due by `at`.
    pub(crate) fn fire(&mut self, at: Ticks, sram: &mut Paged) {
        while let Some(t) = self.due.filter(|&t| t <= at) {
            // The highest priority; of equal ones the first after the last served.
            let sides = 2 * CHANNELS;
            let chosen = (1..=sides)
                .map(|i| (self.last + i) % sides)
                .filter(|&k| self.something(k))
                .reduce(|a, b| {
                    if self.priority(b) > self.priority(a) {
                        b
                    } else {
                        a
                    }
                });
            let Some(k) = chosen else {
                self.due = None;
                return;
            };
            self.last = k;
            let cycles = if k.is_multiple_of(2) {
                self.send(k / 2, sram)
            } else {
                self.receive(k / 2, sram)
            };
            self.free_at = t + cycles * self.apb;
            self.due = None;
            self.pump(k / 2);
            self.schedule(t);
        }
    }

    fn priority(&self, k: usize) -> u32 {
        let c = &self.channels[k / 2];
        match (self.misc & ARB_PRI_DIS, k % 2) {
            (0, 0) => c.tx.pri,
            (0, _) => c.rx.pri,
            _ => 0,
        }
    }

    /// One access of channel `n`'s transmit side: the APB_CLK cycles it takes.
    fn send(&mut self, n: usize, sram: &mut Paged) -> u64 {
        let c = &mut self.channels[n];
        if let Some((at, dw0)) = c.tx.write_back.pop_front() {
            store(sram, at, dw0);
            return 1;
        }
        let cycles = match c.tx.state {
            State::Fetch(at) => {
                if !fetch(&mut c.tx, at, true, sram) {
                    c.raw |= OUT_DSCR_ERR;
                }
                3
            }
            State::Reread => {
                if !reread(&mut c.tx, sram) {
                    c.raw |= OUT_DSCR_ERR;
                }
                1
            }
            _ => {
                let chunk = c.tx.chunk() as u32;
                if let Some(mut d) = c.tx.descriptor {
                    for i in 0..chunk {
                        let from = d.buffer + d.done + i - map::SRAM1_DBUS.start;
                        c.tx.push(Item::Byte(sram.byte(from)));
                    }
                    d.done += chunk;
                    c.tx.descriptor = Some(d);
                }
                1
            }
        };
        // All of it read: its end follows its last byte.
        if c.tx.state == State::Data
            && let Some(mut d) = c.tx.descriptor
            && d.done == d.size
        {
            if d.next == 0 && c.tx.restarted {
                c.tx.restarted = false;
                c.tx.state = State::Reread;
                return cycles;
            }
            d.ended = true;
            c.tx.descriptor = Some(d);
            if d.dw0 & SUC_EOF != 0 {
                c.tx.eof_before = c.tx.before;
                if c.tx.conf0 & EOF_MODE == 0 {
                    c.raw |= OUT_EOF;
                    c.tx.eof_des = d.at;
                }
            }
            c.tx.push(Item::End {
                at: d.at,
                dw0: d.dw0,
                last: d.next == 0,
            });
            c.tx.follow();
        }
        cycles
    }

    /// One access of channel `n`'s receive side: the APB_CLK cycles it takes.
    fn receive(&mut self, n: usize, sram: &mut Paged) -> u64 {
        let c = &mut self.channels[n];
        let cycles = match c.rx.state {
            State::Fetch(at) => {
                if !fetch(&mut c.rx, at, false, sram) {
                    c.raw |= IN_DSCR_ERR;
                }
                3
            }
            State::Reread => {
                if !reread(&mut c.rx, sram) {
                    c.raw |= IN_DSCR_ERR;
                }
                1
            }
            _ => {
                let Some(mut d) = c.rx.descriptor else {
                    return 1;
                };
                let ends = matches!(c.rx.fifo.front(), Some(Item::End { .. }));
                if ends || d.done == d.size {
                    let mut dw0 = d.dw0 & 0xFFF | d.done << 12;
                    if c.rx.conf0 & LOOP_TEST != 0 {
                        dw0 |= d.dw0 & OWNER;
                    }
                    c.raw |= IN_DONE;
                    if ends {
                        c.rx.pop();
                        dw0 |= SUC_EOF;
                        c.raw |= IN_SUC_EOF;
                        c.rx.eof_des = d.at;
                    }
                    store(sram, d.at, dw0);
                    d.ended = true;
                    c.rx.descriptor = Some(d);
                    c.rx.follow();
                } else {
                    for _ in 0..c.rx.chunk() {
                        let Some(&Item::Byte(byte)) = c.rx.fifo.front() else {
                            break;
                        };
                        c.rx.pop();
                        sram.set_byte(d.buffer + d.done - map::SRAM1_DBUS.start, byte);
                        d.done += 1;
                    }
                    c.rx.descriptor = Some(d);
                }
                1
            }
        };
        if c.rx.state == State::Over && c.rx.bytes > 0 {
            c.raw |= IN_DSCR_EMPTY;
        }
        cycles
    }
}

/// Whether the `n` bytes at `at` are all in the RAM the GDMA reaches.
fn in_ram(at: u32, n: u32) -> bool {
    map::SRAM1_DBUS
        .offset(at)
        .is_some_and(|o| o + n <= map::SRAM1_DBUS.len())
}

/// Whether a descriptor can be at `at`.
fn holds_descriptor(at: u32) -> bool {
    at & 3 == 0 && in_ram(at, 12)
}

fn load(sram: &Paged, at: u32) -> u32 {
    (0..4).fold(0, |w, i| {
        w | u32::from(sram.byte(at + i - map::SRAM1_DBUS.start)) << (8 * i)
    })
}

/// A descriptor's word, inside RAM as its fetch checked.
fn store(sram: &mut Paged, at: u32, value: u32) {
    sram.store(at - map::SRAM1_DBUS.start, Width::Word, value);
}

/// Reads the descriptor at `at` and checks it: false if it halts the side.
fn fetch(side: &mut Side, at: u32, sends: bool, sram: &Paged) -> bool {
    side.state = State::Halted;
    if !holds_descriptor(at) {
        return false;
    }
    let dw0 = load(sram, at);
    let size = if sends { dw0 >> 12 } else { dw0 } & 0xFFF;
    let d = Descriptor {
        at,
        dw0,
        buffer: load(sram, at + 4),
        next: load(sram, at + 8),
        size,
        done: 0,
        ended: false,
    };
    side.before = side.descriptor.map_or(0, |d| d.at);
    side.descriptor = Some(d);
    let owned = side.conf1 & CHECK_OWNER == 0 || dw0 & OWNER != 0;
    if !owned || size != 0 && !in_ram(d.buffer, size) || d.next != 0 && !holds_descriptor(d.next) {
        return false;
    }
    side.state = State::Data;
    true
}

/// Reads the last descriptor's link again, after a RESTART: false if it halts the side.
fn reread(side: &mut Side, sram: &Paged) -> bool {
    let Some(mut d) = side.descriptor else {
        side.state = State::Idle;
        return true;
    };
    d.next = load(sram, d.at + 8);
    side.descriptor = Some(d);
    if d.next != 0 && !holds_descriptor(d.next) {
        side.state = State::Halted;
        return false;
    }
    if d.ended {
        side.follow();
    } else {
        side.state = State::Data;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    const APB: u64 = 6;

    /// Memory with, for each channel, a list to send 64 bytes and one to receive them.
    fn memory() -> Paged {
        let mut sram = Paged::new(map::SRAM1_DBUS.len() as usize);
        for n in 0..CHANNELS as u32 {
            let at = 0x1000 * n;
            let base = map::SRAM1_DBUS.start + at;
            let words = [
                OWNER | SUC_EOF | 64 << 12 | 64,
                base + 0x100,
                0,
                OWNER | 64,
                base + 0x200,
                0,
            ];
            for (k, w) in words.into_iter().enumerate() {
                sram.store(at + 4 * k as u32, Width::Word, w);
            }
            for k in 0..64 {
                sram.set_byte(at + 0x100 + k, k as u8 + 1);
            }
        }
        sram
    }

    /// Copies started at 0 on `channels` with their priorities (transmit, receive): when
    /// each had its IN_SUC_EOF.
    fn run(channels: &[(u32, u32, u32)], misc: u32) -> Vec<Ticks> {
        let mut sram = memory();
        let mut gdma = Gdma::reset(APB);
        gdma.write(0, MISC_CONF, misc);
        for &(n, tx, rx) in channels {
            let base = IN_CONF0 + STRIDE * n;
            gdma.write(0, base + CONF0, MEM_TRANS_EN);
            gdma.write(0, base + PRI, rx);
            gdma.write(0, base + TO_OUT + PRI, tx);
        }
        for &(n, ..) in channels {
            let base = IN_CONF0 + STRIDE * n;
            let list = 0x8_0000 + 0x1000 * n;
            gdma.write(0, base + TO_OUT + LINK, 1 << 21 | list);
            gdma.write(0, base + LINK, 1 << 22 | (list + 12));
        }
        let mut done = vec![0; channels.len()];
        while let Some(t) = gdma.next_event() {
            gdma.fire(t, &mut sram);
            for (k, &(n, ..)) in channels.iter().enumerate() {
                if done[k] == 0 && gdma.channels[n as usize].raw & IN_SUC_EOF != 0 {
                    done[k] = t;
                }
            }
        }
        for &(n, ..) in channels {
            for k in 0..64 {
                assert_eq!(sram.byte(0x1000 * n + 0x200 + k), k as u8 + 1);
            }
        }
        done
    }

    /// Two descriptors read (3 cycles each), 16 words read and written, one write-back,
    /// which acts at its start.
    const ALONE: Ticks = (3 + 3 + 2 * 16) * APB;

    #[test]
    fn frames_with_no_list_for_them_do_not_pile_up() {
        let mut gdma = Gdma::reset(APB);
        gdma.write(0, IN_CONF0 + PERI_SEL, SPI2);
        for t in 0..1000 {
            gdma.end(SPI2, t);
        }
        assert!(gdma.channels[0].rx.fifo.len() <= 2 * DEPTH);
        assert!(!gdma.end(SPI2, 1000), "told of as lost");
    }

    #[test]
    fn a_copy_takes_a_cycle_an_access() {
        assert_eq!(run(&[(0, 0, 0)], 0), [ALONE]);
        assert_eq!(run(&[(2, 5, 9)], 0), [ALONE]);
    }

    #[test]
    fn the_highest_priority_goes_first_and_equal_ones_in_turn() {
        // Channel 1 as if alone, then channel 0.
        assert_eq!(run(&[(0, 0, 0), (1, 9, 9)], 0), [2 * ALONE + APB, ALONE]);
        assert_eq!(run(&[(0, 3, 3), (1, 2, 2)], 0), [ALONE, 2 * ALONE + APB]);
        // In turn, with the same priority or with the priorities off, both end together.
        for (priorities, misc) in [((4, 4), 0), ((0, 9), ARB_PRI_DIS)] {
            let (a, b) = priorities;
            let done = run(&[(0, a, a), (1, b, b)], misc);
            assert_eq!(done, [2 * ALONE, 2 * ALONE + APB], "{priorities:?}");
        }
    }
}
