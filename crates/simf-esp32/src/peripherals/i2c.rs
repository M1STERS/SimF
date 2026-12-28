//! I2C0 and I2C1 as masters (TRM v5.9, chapter 21).
//!
//! - **The clock**: SCL is low for SCL_LOW_PERIOD + 1 APB cycles, and high for
//!   SCL_HIGH_PERIOD + 7, + 8, or + 6 + the filter's threshold (Table 21.3-1), counted from
//!   when the line is seen high: a slave, or a slow edge, makes the period longer.
//! - **The other times**, in APB cycles, as a real chip showed them (Arduino's `Wire` at 100
//!   and 400 kHz, its own pins read by its other core): SDA changes SDA_HOLD_TIME after SCL
//!   falls; a START's SCL falls SCL_START_HOLD_TIME after SDA; a STOP's SDA rises
//!   SCL_STOP_SETUP_TIME after SCL.
//! - **Commands** (§21.3.4): TRANS_START runs them from COMD0. An acknowledge that is not
//!   the one expected raises ACK_ERR, and the controller sends a STOP by itself, as the real
//!   chip did.
//!
//! Not modeled: the controllers as slaves, the FIFOs as memory (NONFIFO_EN), and
//! RXFIFO_ST's addresses.

use std::collections::VecDeque;

use crate::chip::{TICK_HZ, Ticks};

/// Ticks an APB cycle.
const APB: Ticks = TICK_HZ / 80_000_000;
const FIFO: usize = 32;

const TRANS_START: u32 = 1 << 5;
const MS_MODE: u32 = 1 << 4;

// The interrupts (Register 21.10).
const RXFIFO_FULL: u32 = 1;
const TXFIFO_EMPTY: u32 = 1 << 1;
const RXFIFO_OVF: u32 = 1 << 2;
const END_DETECT: u32 = 1 << 3;
const ARBITRATION_LOST: u32 = 1 << 5;
const BYTE_DONE: u32 = 1 << 6;
const TRANS_COMPLETE: u32 = 1 << 7;
const TIME_OUT: u32 = 1 << 8;
const STARTED: u32 = 1 << 9;
const ACK_ERR: u32 = 1 << 10;
const RX_REC_FULL: u32 = 1 << 11;
const TX_SEND_EMPTY: u32 = 1 << 12;

const DONE: u32 = 1 << 31;

/// What the next clock pulse is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pulse {
    Bit,
    Stop,
    Restart,
}

/// What it does next, at the time beside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Idle,
    /// A command's END: SCL low, for the next TRANS_START.
    Paused,
    /// SDA falls, with SCL high.
    Start,
    /// SCL falls after a START.
    Started,
    /// SDA takes the next pulse's level.
    Sda,
    /// SCL is let go.
    Release,
    /// SCL is let go, and not high yet.
    Rising,
    Sample,
    /// SCL falls.
    Fall,
    /// SDA rises: a STOP.
    Stop,
    /// The bus is free again.
    Free,
}

#[derive(Debug, Clone)]
pub(crate) struct I2c {
    regs: [u32; 64],
    raw: u32,
    tx: VecDeque<u8>,
    rx: VecDeque<u8>,
    step: Step,
    at: Ticks,
    pulse: Pulse,
    /// The command it runs, and how many of its bytes are left.
    command: usize,
    left: u32,
    /// The byte on the line, and which of its nine bits.
    byte: u8,
    bit: u32,
    /// Whether the last acknowledge was not the one expected.
    refused: bool,
    /// The last acknowledge's level (SR's ACK_REC).
    ack: bool,
    /// Whether it owns the bus.
    busy: bool,
    /// When SCL last fell, and last changed.
    fell: Ticks,
    changed: Ticks,
    /// Bytes sent and received since TRANS_START.
    sent: u32,
    got: u32,
    /// What it drives, and the lines.
    pub(crate) scl: bool,
    pub(crate) sda: bool,
    scl_in: bool,
    sda_in: bool,
    pub(crate) events: Vec<(Ticks, String)>,
    pub(crate) warnings: Vec<String>,
}

impl Default for I2c {
    fn default() -> Self {
        let mut regs = [0; 64];
        // CTR: SDA_FORCE_OUT, SCL_FORCE_OUT.
        regs[1] = 3;
        I2c {
            regs,
            raw: 0,
            tx: VecDeque::new(),
            rx: VecDeque::new(),
            step: Step::Idle,
            at: 0,
            pulse: Pulse::Bit,
            command: 0,
            left: 0,
            byte: 0,
            bit: 0,
            refused: false,
            ack: false,
            busy: false,
            fell: 0,
            changed: 0,
            sent: 0,
            got: 0,
            scl: true,
            sda: true,
            scl_in: true,
            sda_in: true,
            events: Vec::new(),
            warnings: Vec::new(),
        }
    }
}

impl I2c {
    fn reg(&self, offset: usize) -> u32 {
        self.regs[offset / 4]
    }

    /// The time a register gives, in ticks: `mask` its field, `more` cycles added.
    fn time(&self, offset: usize, mask: u32, more: u32) -> Ticks {
        Ticks::from((self.reg(offset) & mask) + more) * APB
    }

    fn hold(&self) -> Ticks {
        self.time(0x30, 0x3ff, 0)
    }

    pub(crate) fn load(&mut self, offset: u32) -> u32 {
        match offset {
            // SR: the acknowledge, the time-out, the lost arbitration, the bus, the FIFOs.
            0x08 => {
                u32::from(self.ack)
                    | self.raw >> 8 << 2 & 1 << 2
                    | self.raw >> 5 << 3 & 1 << 3
                    | u32::from(self.busy) << 4
                    | (self.rx.len() as u32) << 8
                    | (self.tx.len() as u32) << 18
            }
            0x1c => self.rx.pop_front().unwrap_or(0).into(),
            0x20 => self.raw(),
            0x2c => self.raw() & self.reg(0x28),
            _ => self.regs.get(offset as usize / 4).copied().unwrap_or(0),
        }
    }

    pub(crate) fn store(&mut self, offset: u32, value: u32, now: Ticks) {
        let k = offset as usize / 4;
        if k >= self.regs.len() {
            return; // the FIFOs as memory
        }
        match offset {
            0x04 => {
                self.regs[k] = value & !TRANS_START;
                if value & TRANS_START != 0 {
                    self.start(now);
                }
            }
            0x10 => {
                self.regs[k] = value;
                if value & 0x7fff != 0 {
                    self.warn("as a slave (SLAVE_ADDR): it answers no address");
                }
            }
            0x18 => {
                self.regs[k] = value;
                if value & 1 << 12 != 0 {
                    self.rx.clear();
                }
                if value & 1 << 13 != 0 {
                    self.tx.clear();
                }
                if value & 1 << 10 != 0 {
                    self.warn("with its FIFOs as memory (NONFIFO_EN)");
                }
            }
            0x1c => {
                if self.tx.len() < FIFO {
                    self.tx.push_back(value as u8);
                }
            }
            0x24 => self.raw &= !value,
            0x08 | 0x20 | 0x2c => {}
            // A command written is one not done.
            _ => self.regs[k] = value,
        }
    }

    fn warn(&mut self, how: &str) {
        self.warnings.push(format!(
            "the program uses an I2C controller {how}, which SimF does not model"
        ));
    }

    /// The interrupts, those that follow the FIFOs' levels among them.
    fn raw(&self) -> u32 {
        let conf = self.reg(0x18);
        let mut raw = self.raw;
        if self.rx.len() as u32 > conf & 31 {
            raw |= RXFIFO_FULL;
        }
        if (self.tx.len() as u32) < conf >> 5 & 31 {
            raw |= TXFIFO_EMPTY;
        }
        raw
    }

    pub(crate) fn requests(&self) -> bool {
        self.raw() & self.reg(0x28) != 0
    }

    /// TRANS_START.
    fn start(&mut self, now: Ticks) {
        if self.reg(0x04) & MS_MODE == 0 {
            return self.warn("as a slave: it sends nothing");
        }
        match self.step {
            Step::Idle | Step::Free => {
                (self.sent, self.got) = (0, 0);
                let from = if self.step == Step::Free {
                    self.at.max(now)
                } else {
                    now
                };
                self.command = 0;
                self.next_command(from);
            }
            Step::Paused => {
                (self.sent, self.got) = (0, 0);
                self.command = 0;
                self.fell = now;
                self.next_command(now);
            }
            // (Running, it goes on: ESP-IDF's driver asks for a STOP after each refused
            // byte, when the controller is already sending its own.)
            _ => {}
        }
    }

    /// The command it runs: its op_code and the rest.
    fn now_running(&self) -> u32 {
        self.regs.get(0x58 / 4 + self.command).copied().unwrap_or(0)
    }

    fn done(&mut self) {
        self.regs[0x58 / 4 + self.command] |= DONE;
        self.command += 1;
    }

    /// The next pulse of SCL, `pulse`, its SDA changing after the hold time.
    fn clock(&mut self, pulse: Pulse) {
        self.pulse = pulse;
        self.step = Step::Sda;
        self.at = self.fell + self.hold();
    }

    fn next_command(&mut self, now: Ticks) {
        self.step = Step::Idle;
        // COMD0 to COMD15.
        while self.command < 16 {
            let c = self.now_running();
            match c >> 11 & 7 {
                0 if self.busy => return self.clock(Pulse::Restart),
                0 => {
                    self.step = Step::Start;
                    self.at = now + self.time(0x44, 0x3ff, 0);
                    return;
                }
                1 | 2 if c & 0xff == 0 => self.done(),
                1 | 2 if self.busy => {
                    self.left = c & 0xff;
                    self.next_byte();
                    return self.clock(Pulse::Bit);
                }
                3 if self.busy => return self.clock(Pulse::Stop),
                4 => {
                    self.done();
                    self.raw |= END_DETECT;
                    self.step = if self.busy { Step::Paused } else { Step::Idle };
                    return;
                }
                // A STOP on a free bus: ESP-IDF's driver asks for it, and waits for its end.
                3 => {
                    self.done();
                    self.raw |= TRANS_COMPLETE;
                    return;
                }
                1 | 2 => return self.warn("with a WRITE or READ before any RSTART"),
                op => return self.warn(&format!("with the command op_code {op}")),
            }
        }
        self.warn("past its last command, with no STOP or END");
    }

    fn reading(&self) -> bool {
        self.now_running() >> 11 & 7 == 2
    }

    fn next_byte(&mut self) {
        self.bit = 0;
        self.byte = 0;
        if !self.reading() {
            // (An empty FIFO sends ones: an assumption, the manual does not say.)
            self.byte = self.tx.pop_front().unwrap_or(0xff);
        }
    }

    /// Which bit of the byte is the line's `self.bit`-th.
    fn place(&self, lsb_first: u32) -> u32 {
        if self.reg(0x04) & lsb_first != 0 {
            self.bit
        } else {
            7 - self.bit
        }
    }

    /// What it puts on SDA for the bit to come.
    fn level(&self) -> bool {
        match (self.reading(), self.bit) {
            (false, 8) => true,
            (false, _) => self.byte >> self.place(1 << 6) & 1 != 0,
            // ack_value.
            (true, 8) => self.now_running() >> 10 & 1 != 0,
            (true, _) => true,
        }
    }

    /// Whether the lines at these levels are a change.
    pub(crate) fn hears(&self, scl: bool, sda: bool) -> bool {
        (scl, sda) != (self.scl_in, self.sda_in)
    }

    /// The lines are at these levels from now on.
    pub(crate) fn lines(&mut self, scl: bool, sda: bool, now: Ticks) {
        self.sda_in = sda;
        if scl != self.scl_in {
            self.scl_in = scl;
            self.changed = now;
            if scl && self.step == Step::Rising {
                self.high(now);
            }
        }
    }

    /// SCL is high from `now` on.
    fn high(&mut self, now: Ticks) {
        match self.pulse {
            Pulse::Bit => {
                self.step = Step::Sample;
                self.at = now + self.time(0x34, 0x3ff, 0).min(self.high_time());
            }
            Pulse::Stop => {
                self.step = Step::Stop;
                self.at = now + self.time(0x4c, 0x3ff, 0);
            }
            Pulse::Restart => {
                self.step = Step::Start;
                self.at = now + self.time(0x44, 0x3ff, 0);
            }
        }
    }

    /// How long SCL is high (Table 21.3-1).
    fn high_time(&self) -> Ticks {
        let filter = self.reg(0x50);
        let more = match (filter >> 3 & 1, filter & 7) {
            (0, _) => 7,
            (_, 0..=2) => 8,
            (_, threshold) => 6 + threshold,
        };
        self.time(0x38, 0x3fff, more)
    }

    fn let_go(&mut self) {
        (self.scl, self.sda, self.busy) = (true, true, false);
        self.step = Step::Idle;
    }

    pub(crate) fn next_event(&self) -> Option<Ticks> {
        match self.step {
            Step::Idle | Step::Paused => None,
            Step::Rising => self.time_out(),
            _ => Some(self.at),
        }
    }

    /// When SCL has been low for too long (TIME_OUT_REG), unless that was told already.
    fn time_out(&self) -> Option<Ticks> {
        let limit = self.time(0x0c, 0xf_ffff, 0);
        (limit > 0 && self.raw & TIME_OUT == 0).then_some(self.changed + limit)
    }

    pub(crate) fn advance(&mut self, now: Ticks) {
        while let Some(at) = self.next_event().filter(|&t| t <= now) {
            self.fire(at);
        }
    }

    fn fire(&mut self, at: Ticks) {
        match self.step {
            Step::Idle | Step::Paused => {}
            Step::Rising => self.raw |= TIME_OUT,
            Step::Start => {
                self.sda = false;
                self.busy = true;
                self.raw |= STARTED;
                self.step = Step::Started;
                self.at = at + self.time(0x40, 0x3ff, 0);
            }
            Step::Started => {
                self.scl = false;
                self.fell = at;
                self.done();
                self.next_command(at);
            }
            Step::Sda => {
                self.sda = match self.pulse {
                    Pulse::Bit => self.level(),
                    Pulse::Stop => false,
                    Pulse::Restart => true,
                };
                self.step = Step::Release;
                self.at = at.max(self.fell + self.time(0, 0x3fff, 1));
            }
            Step::Release => {
                self.scl = true;
                self.step = Step::Rising;
                if self.scl_in {
                    // Nothing pulls it down, not even this controller: its pin is not
                    // wired to it.
                    self.high(at);
                }
            }
            Step::Sample => self.sample(at),
            Step::Fall => {
                self.scl = false;
                self.fell = at;
                if self.bit < 8 {
                    self.bit += 1;
                    self.clock(Pulse::Bit);
                } else {
                    self.byte_done(at);
                }
            }
            Step::Stop => {
                self.sda = true;
                self.busy = false;
                self.raw |= TRANS_COMPLETE;
                if !std::mem::take(&mut self.refused) {
                    self.done();
                }
                self.step = Step::Free;
                self.at = at + self.time(0x48, 0x3fff, 0);
            }
            Step::Free => self.step = Step::Idle,
        }
    }

    fn sample(&mut self, at: Ticks) {
        let level = self.sda_in;
        // (`self.at` was SCL's rise and the sample's time; the fall counts from the rise.)
        let early = self.time(0x34, 0x3ff, 0).min(self.high_time());
        self.step = Step::Fall;
        self.at = at - early + self.high_time();
        match (self.reading(), self.bit) {
            (true, 0..=7) => self.byte |= u8::from(level) << self.place(1 << 7),
            (true, _) => {}
            (false, 8) => {
                self.ack = level;
                let c = self.now_running();
                self.refused = c >> 8 & 1 != 0 && u32::from(level) != c >> 9 & 1;
            }
            (false, _) => {
                if self.level() && !level {
                    self.raw |= ARBITRATION_LOST;
                    self.events.push((at, "lost the arbitration".to_string()));
                    self.let_go();
                }
            }
        }
    }

    fn byte_done(&mut self, at: Ticks) {
        self.raw |= BYTE_DONE;
        let conf = self.reg(0x18);
        let answer = |high: bool| if high { "NACK" } else { "ACK" };
        if self.reading() {
            let sent = answer(self.now_running() >> 10 & 1 != 0);
            self.events
                .push((at, format!("read 0x{:02x}, sent {sent}", self.byte)));
            if self.rx.len() < FIFO {
                self.rx.push_back(self.byte);
            } else {
                self.raw |= RXFIFO_OVF;
            }
            self.got += 1;
            if self.got == conf >> 14 & 63 {
                self.raw |= RX_REC_FULL;
            }
        } else {
            let got = answer(self.ack);
            self.events
                .push((at, format!("wrote 0x{:02x}, got {got}", self.byte)));
            self.sent += 1;
            if self.sent == conf >> 20 & 63 {
                self.raw |= TX_SEND_EMPTY;
            }
        }
        if self.refused {
            self.raw |= ACK_ERR;
            return self.clock(Pulse::Stop);
        }
        self.left -= 1;
        if self.left > 0 {
            self.next_byte();
            self.clock(Pulse::Bit);
        } else {
            self.done();
            self.next_command(at);
        }
    }
}

impl super::unit::Timed for I2c {
    fn due(&self, _now: Ticks) -> Option<Ticks> {
        self.next_event()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A write to an address that nobody answers: the edges a real ESP32 made with
    /// Arduino's `Wire` at 100 kHz, its pins read by its other core, from SDA's fall on.
    #[test]
    fn a_refused_address_makes_a_real_chip_s_edges() {
        let mut c = I2c::default();
        // What ESP-IDF sets for 100 kHz: half a period is 400 cycles of 80 MHz.
        for (offset, value) in [
            (0x00, 399),
            (0x04, 0x13),
            (0x30, 200),
            (0x34, 200),
            (0x38, 387),
            (0x40, 400),
            (0x44, 400),
            (0x48, 400),
            (0x4c, 400),
            (0x50, 0xf),
            (0x1c, 0x3c << 1),
            (0x1c, 0xa5),
            (0x58, 0),
            (0x5c, 1 << 11 | 1 << 8 | 2),
            (0x60, 3 << 11),
            (0x04, 0x33),
        ] {
            c.store(offset, value, 0);
        }
        let (mut edges, mut last) = (Vec::new(), (true, true));
        while let Some(at) = c.next_event().filter(|&t| t < TICK_HZ / 1000) {
            c.advance(at);
            // Both lines pulled up, with nothing else on them.
            c.lines(c.scl, c.sda, at);
            if (c.scl, c.sda) != last {
                last = (c.scl, c.sda);
                edges.push((at * 1_000_000 / TICK_HZ, u8::from(last.0), u8::from(last.1)));
            }
        }
        // In microseconds; the board's, whose 45 kOhm pull-ups added about 0.25 to each
        // rise, were 0, 4.99, 10.25, 15.15, 17.91 (SDA's first 1), 20.35... 99.26 (SDA's
        // last fall), 102.0 (SCL let go) and 107.3 (SDA let go).
        let from = edges[0].0;
        let first: Vec<_> = edges[..6].iter().map(|e| (e.0 - from, e.1, e.2)).collect();
        assert_eq!(
            first,
            [
                (0, 1, 0),
                (5, 0, 0),
                (10, 1, 0),
                (15, 0, 0),
                (17, 0, 1),
                (20, 1, 1)
            ]
        );
        let last: Vec<_> = edges[edges.len() - 3..]
            .iter()
            .map(|e| (e.0 - from, e.1, e.2))
            .collect();
        assert_eq!(edges.len(), 26);
        assert_eq!(last, [(97, 0, 0), (100, 1, 0), (105, 1, 1)]);
        assert_eq!(c.events[0].1, "wrote 0x78, got NACK");
        // The byte after the address was not sent; ACK_ERR and TRANS_COMPLETE are up.
        assert_eq!(c.events.len(), 1);
        assert_eq!(
            c.load(0x20) & (ACK_ERR | TRANS_COMPLETE),
            ACK_ERR | TRANS_COMPLETE
        );
        assert_eq!(c.load(0x08) & 0x11, 1, "a free bus, not acknowledged");
    }
}
