//! UART0 and UART1 (TRM v1.4 chapter 26): the baud rate, frames on the pins both ways,
//! the FIFOs and the interrupts (sources 21 and 22, Table 8.3-1).
//!
//! - **The clock** (§26.4.1, Register 26.18): SCLK is UART_SCLK_SEL's source (1 APB_CLK,
//!   2 RC_FAST_CLK at 17.5 MHz, 3 XTAL_CLK at 40 MHz; 0 is taken as XTAL) divided by
//!   SCLK_DIV_NUM + 1 + A/B, where A is SCLK_DIV_A (bits 6–11) and B SCLK_DIV_B (bits
//!   0–5), as the PAC names them (the TRM swaps numerator and denominator between §26.4.1
//!   and Register 26.18: E1); B = 0 adds no fraction. The "+ 1" is how ESP-IDF and
//!   esp-hal read and write SCLK_DIV_NUM (`sclk_div - 1`), which fits Register 26.18's
//!   range of 1 to 256. A bit is CLKDIV + FRAG/16 SCLK cycles (§26.4.3.1): of every 16
//!   bits, FRAG take one cycle more. SimF spreads both fractions evenly (an assumption:
//!   the TRM does not say how they are spread): bit boundary `h` half-bits into a frame
//!   is ⌊h·(16·CLKDIV + FRAG)/32⌋ SCLK cycles in, and SCLK cycle `m` ends
//!   m·(NUM + 1) + ⌊m·A/B⌋ source cycles in. Each frame is timed from its own start.
//! - **Frames** (§26.4.4): a start bit (low), BIT_NUM + 5 data bits LSB first, a parity
//!   bit with PARITY_EN (PARITY 0 even, 1 odd), and STOP_BIT_NUM 1, 2, 3 = 1, 1.5, 2 stop
//!   bits (high); these encodings are the PAC's and esp-hal's (the TRM gives none). A
//!   frame keeps the settings it started with. The registers take effect as soon as they
//!   are written: UART_REG_UPDATE's synchronization is done at once and the bit reads 0
//!   (Register 26.33: "cleared by hardware after synchronization is done").
//! - **Sending**: a byte written to an empty transmitter starts its frame at the write;
//!   the next byte in the 128-byte TX FIFO starts at the previous frame's end. When the
//!   FIFO is empty at a frame's end, TX_DONE; then with TXD_BRK, TX_BRK_NUM bit times low
//!   and TX_BRK_DONE; then TX_IDLE_NUM bit times idle, the minimum interval before the
//!   next transfer, and TX_BRK_IDLE_DONE (§26.4.4; the interval only after a transfer is
//!   an assumption, as ESP-IDF's "bytes written to TX FIFO are always immediately
//!   transmitted" with it 0 suggests). A byte written to a full FIFO is lost and warned
//!   of. TXD_INV inverts the line. Each byte is an event at its start bit, and is what
//!   [`Serial`](super::Serial) takes.
//! - **Receiving**: a falling edge of the line (after RXD_INV) starts a frame; each bit
//!   is sampled at its middle, half-bits 1, 3, 5... from the edge (the TRM gives no
//!   sampling point: an assumption). A start bit high at its middle is a glitch
//!   (GLITCH_DET) and no frame. At the first stop bit's middle: a frame whose every bit,
//!   stop bit included, was 0 is a break (BRK_DET, nothing stored); else a bad parity bit
//!   gives PARITY_ERR and a low stop bit FRM_ERR, the byte stored unless ERR_WR_MASK
//!   (§26.4.4). Into a full 128-byte RX FIFO a byte is lost: RXFIFO_OVF. With RX_TOUT_EN,
//!   RXFIFO_TOUT comes RX_TOUT_THRHD bit times after a frame's stop bit ends if no frame
//!   starts before and the FIFO holds data. A read of UART_FIFO takes the oldest byte.
//! - **Interrupts**: INT_ST is INT_RAW gated by INT_ENA; INT_CLR clears. RXFIFO_FULL
//!   (at least RXFIFO_FULL_THRHD bytes) and TXFIFO_EMPTY (fewer than TXFIFO_EMPTY_THRHD)
//!   are set again at once while their condition holds. The TRM (§26.5, CONF1) says
//!   "more than" the threshold for RXFIFO_FULL; esp-hal 1.2.3's driver ("not cleared
//!   until the FIFO actually drops below the threshold") and its hardware test reading
//!   exactly 4 bytes at threshold 4 with no timeout, which would never end under "more
//!   than", have it at the threshold, and SimF follows them. A threshold of 0 (which
//!   esp-hal refuses) holds it set even with the FIFO empty.
//! - **Not modeled**, warned of when enabled: flow control (hardware and software),
//!   IrDA, RS485, the loopback test mode, autobaud and the RX glitch filter (RX_FILT).
//!   The FIFOs' memory addresses (MEM_TX/RX_STATUS read their reset values) are not
//!   modeled either. RTS and DTR drive nothing.
//! - **AT_CMD detection** (§26.4.5, Registers 26.28–26.31): AT_CMD_CHAR_DET is raised
//!   when at least CHAR_NUM AT_CMD_CHARs came in a row, the first at least PRE_IDLE_NUM
//!   bit times after the last other character, each next less than RX_GAP_TOUT bit times
//!   after the one before, and no character in the POST_IDLE_NUM bit times after the
//!   last. Where the TRM says nothing, SimF's rulings: an idle time runs from a stop bit's
//!   end to the next start bit; the interrupt comes when the POST_IDLE_NUM bit times have
//!   passed (only then are the four conditions known); the characters stay in the RX FIFO
//!   (the TRM does not take them out); a frame with a parity or frame error, and a break,
//!   count as other characters, and a start-bit glitch as none; the idle line since the
//!   receiver started (reset, or the end of a light sleep) counts as idle before the
//!   first character. A light sleep ends a run: the receiver starts afresh at the wake.

use std::collections::VecDeque;

use simf_mcu::{Framing, Ticks};

use crate::chip::TICK_HZ;

/// UART0's and UART1's bases (Table 3.3-3).
pub(crate) const BASE: [u32; 2] = [0x6000_0000, 0x6001_0000];
/// Their interrupt sources (Table 8.3-1).
pub(crate) const SOURCE: [u32; 2] = [21, 22];
/// Their TXD output signals and RXD input signals in the GPIO matrix (Table 5.11-1).
pub(crate) const SIGNAL: [usize; 2] = [6, 9];

const FIFO: u32 = 0x00;
const INT_RAW: u32 = 0x04;
const INT_ST: u32 = 0x08;
const INT_ENA: u32 = 0x0C;
const INT_CLR: u32 = 0x10;
const CLKDIV: u32 = 0x14;
const RX_FILT: u32 = 0x18;
const STATUS: u32 = 0x1C;
const CONF0: u32 = 0x20;
const CONF1: u32 = 0x24;
const LOWPULSE: u32 = 0x28;
const HIGHPULSE: u32 = 0x2C;
const RXD_CNT: u32 = 0x30;
const FLOW_CONF: u32 = 0x34;
const SLEEP_CONF: u32 = 0x38;
const TXBRK_CONF: u32 = 0x44;
const IDLE_CONF: u32 = 0x48;
const RS485_CONF: u32 = 0x4C;
const MEM_CONF: u32 = 0x60;
const MEM_TX_STATUS: u32 = 0x64;
const MEM_RX_STATUS: u32 = 0x68;
const FSM_STATUS: u32 = 0x6C;
const POSPULSE: u32 = 0x70;
const NEGPULSE: u32 = 0x74;
const CLK_CONF: u32 = 0x78;
const ID: u32 = 0x80;
/// The registers' words, 0x00 to 0x80.
const WORDS: usize = 33;

/// The registers' reset values, by word (the PAC's, which agree with the TRM's register
/// pages; DATE is Register 26.32's).
const RESET: [u32; WORDS] = {
    let mut r = [0u32; WORDS];
    r[(INT_RAW / 4) as usize] = TXFIFO_EMPTY;
    r[(CLKDIV / 4) as usize] = 0x2B6;
    r[(RX_FILT / 4) as usize] = 0x8;
    r[(CONF0 / 4) as usize] = 0x1000_001C;
    r[(CONF1 / 4) as usize] = 0xC060;
    r[(LOWPULSE / 4) as usize] = 0xFFF;
    r[(HIGHPULSE / 4) as usize] = 0xFFF;
    r[0x38 / 4] = 0xF0; // SLEEP_CONF
    r[0x3C / 4] = 0x26E0; // SWFC_CONF0
    r[0x40 / 4] = 0x2200; // SWFC_CONF1
    r[(TXBRK_CONF / 4) as usize] = 0xA;
    r[(IDLE_CONF / 4) as usize] = 0x0004_0100;
    r[0x50 / 4] = 0x901; // AT_CMD_PRECNT
    r[0x54 / 4] = 0x901; // AT_CMD_POSTCNT
    r[0x58 / 4] = 0xB; // AT_CMD_GAPTOUT
    r[0x5C / 4] = 0x32B; // AT_CMD_CHAR
    r[(MEM_CONF / 4) as usize] = 0x000A_0012;
    r[(POSPULSE / 4) as usize] = 0xFFF;
    r[(NEGPULSE / 4) as usize] = 0xFFF;
    r[(CLK_CONF / 4) as usize] = 0x0370_1000;
    r[0x7C / 4] = 0x0200_8270; // DATE
    r[(ID / 4) as usize] = 0x4000_0500;
    r
};

// INT_RAW's bits (§26.4.11).
const RXFIFO_FULL: u32 = 1 << 0;
const TXFIFO_EMPTY: u32 = 1 << 1;
const PARITY_ERR: u32 = 1 << 2;
const FRM_ERR: u32 = 1 << 3;
const RXFIFO_OVF: u32 = 1 << 4;
const BRK_DET: u32 = 1 << 7;
const RXFIFO_TOUT: u32 = 1 << 8;
const GLITCH_DET: u32 = 1 << 11;
const TX_BRK_DONE: u32 = 1 << 12;
const TX_BRK_IDLE_DONE: u32 = 1 << 13;
const TX_DONE: u32 = 1 << 14;
const AT_CMD_CHAR_DET: u32 = 1 << 18;
const WAKEUP: u32 = 1 << 19;
/// The bits INT_RAW has (Register 26.2: 0–19).
const INT_BITS: u32 = 0xF_FFFF;

// CONF0's bits.
const PARITY_ODD: u32 = 1 << 0;
const PARITY_EN: u32 = 1 << 1;
const TXD_BRK: u32 = 1 << 8;
const LOOPBACK: u32 = 1 << 14;
const TX_FLOW_EN: u32 = 1 << 15;
const IRDA_EN: u32 = 1 << 16;
const RXFIFO_RST: u32 = 1 << 17;
const TXFIFO_RST: u32 = 1 << 18;
const RXD_INV: u32 = 1 << 19;
const TXD_INV: u32 = 1 << 22;
const ERR_WR_MASK: u32 = 1 << 26;
const AUTOBAUD_EN: u32 = 1 << 27;

// CONF1's bits.
const RX_FLOW_EN: u32 = 1 << 20;
const RX_TOUT_EN: u32 = 1 << 21;

/// RX_FILT's RX_FILT_EN.
const RX_FILT_EN: u32 = 1 << 8;
/// FLOW_CONF's SW_FLOW_CON_EN.
const SW_FLOW_CON_EN: u32 = 1 << 0;
/// RS485_CONF's RS485_EN.
const RS485_EN: u32 = 1 << 0;
/// ID's REG_UPDATE.
const REG_UPDATE: u32 = 1 << 31;

// The AT_CMD registers (Registers 26.28–26.31).
const AT_CMD_PRECNT: u32 = 0x50;
const AT_CMD_POSTCNT: u32 = 0x54;
const AT_CMD_GAPTOUT: u32 = 0x58;
const AT_CMD_CHAR: u32 = 0x5C;

/// The AT_CMD detector's state (§26.4.5).
#[derive(Debug, Clone, PartialEq, Eq)]
struct AtCmd {
    /// When the last character that is not part of the run ended (the receiver's start
    /// before any).
    quiet_since: Ticks,
    /// The run of AT_CMD_CHARs: how many, whether its start and gaps met the TRM's
    /// conditions so far, and when its last one ended.
    run: Option<(u32, bool, Ticks)>,
    /// When AT_CMD_CHAR_DET comes, if no frame starts before.
    due: Option<Ticks>,
}

impl AtCmd {
    fn new(now: Ticks) -> Self {
        AtCmd {
            quiet_since: now,
            run: None,
            due: None,
        }
    }
}

/// The FIFOs' depth (§26.4.2: 128 bytes each way by default).
const DEPTH: usize = 128;

/// A line a receiver reads: its level over time, from what the circuit has given.
pub(crate) trait Line {
    /// The level at `t`.
    fn level(&self, t: Ticks) -> bool;
    /// The first tick after `t` at which the level may change, if one is known.
    fn next_change(&self, t: Ticks) -> Option<Ticks>;
}

/// A frame's timing: from its start to each half-bit boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Timing {
    /// The source's ticks a cycle, as a fraction.
    src_num: u64,
    src_den: u64,
    /// SCLK_DIV_NUM + 1, and A / B.
    num: u64,
    a: u64,
    b: u64,
    /// 16 · CLKDIV + FRAG: a bit in sixteenths of an SCLK cycle.
    d: u64,
}

impl Timing {
    /// Ticks from a frame's start to half-bit `h`.
    fn at(&self, h: u64) -> Ticks {
        let sclk = h * self.d / 32;
        let fraction = (sclk * self.a).checked_div(self.b).unwrap_or(0);
        (sclk * self.num + fraction) * self.src_num / self.src_den
    }
}

/// A frame's shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Format {
    data: u32,
    /// The parity bit, if any: `Some(true)` odd.
    parity: Option<bool>,
    /// The stop bits in half-bits: 2, 3 or 4.
    stop: u64,
}

impl Format {
    /// Bits before the stop bits: the start bit, the data and the parity.
    fn before_stop(&self) -> u64 {
        1 + u64::from(self.data) + u64::from(self.parity.is_some())
    }
}

/// What the transmitter does.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Tx {
    /// Nothing; the next byte starts at once.
    Idle,
    /// The next byte's frame starts at the tick given.
    Starting(Ticks),
    /// A frame: its level changes to come, and its end.
    Frame {
        edges: VecDeque<(Ticks, bool)>,
        end: Ticks,
    },
    /// A break, low until its end.
    Break(Ticks, Timing),
    /// The idle interval after a transfer, until its end.
    Gap(Ticks),
}

/// What the receiver does.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Rx {
    /// Waiting for a start bit: a falling edge after `cursor`. A timeout comes at
    /// `timeout`, if set.
    Idle {
        cursor: Ticks,
        timeout: Option<Ticks>,
    },
    /// A frame from `start`: the bits sampled so far, LSB first, and their number.
    Frame {
        start: Ticks,
        timing: Timing,
        format: Format,
        bits: u32,
        sampled: u32,
    },
}

#[derive(Debug, Clone)]
pub(crate) struct Uart {
    n: usize,
    /// The registers as written (FIFO, INT_ST, INT_CLR, STATUS and FSM_STATUS are
    /// computed).
    regs: [u32; WORDS],
    /// INT_RAW's bits set by events, before the FIFO levels' conditions.
    raw: u32,
    tx_fifo: VecDeque<u8>,
    rx_fifo: VecDeque<u8>,
    tx: Tx,
    /// The TX line's level, before TXD_INV.
    txd: bool,
    rx: Rx,
    /// Ticks an APB_CLK cycle.
    apb: Ticks,
    /// In light sleep: the receiver's rising edges counted since the sleep began, and
    /// the tick counted up to.
    asleep: Option<(u32, Ticks)>,
    /// What was left of a pending RX timeout when the chip went to sleep.
    slept_timeout: Option<Ticks>,
    at_cmd: AtCmd,
    /// How the last frame was sent.
    announced: Option<(Timing, Format)>,
}

/// What a write asks of the peripherals around the UART.
#[derive(Debug, Default)]
pub(crate) struct Written {
    pub(crate) warnings: Vec<String>,
    /// TXD's level on the pin changed (TXD_INV).
    pub(crate) pins: bool,
}

/// What [`Uart::fire`] did.
#[derive(Debug, Default)]
pub(crate) struct Fired {
    /// TXD's level changed.
    pub(crate) output: bool,
    /// The bytes that started out, and those received.
    pub(crate) sent: Vec<u8>,
    /// How they are sent, if the last ones were not sent so.
    pub(crate) framing: Option<Framing>,
    pub(crate) received: Vec<u8>,
}

impl Uart {
    /// UART `n` after reset at `now`, with APB_CLK cycles of `apb` ticks.
    pub(crate) fn reset(n: usize, apb: Ticks, now: Ticks) -> Self {
        let mut regs = RESET;
        if n == 1 {
            // UART1's RX FIFO lies at 0x180 in the shared memory (MEM_RX_STATUS).
            regs[(MEM_RX_STATUS / 4) as usize] = 0x000C_0180;
        } else {
            regs[(MEM_RX_STATUS / 4) as usize] = 0x0008_0100;
        }
        Uart {
            n,
            regs,
            raw: TXFIFO_EMPTY,
            tx_fifo: VecDeque::new(),
            rx_fifo: VecDeque::new(),
            tx: Tx::Idle,
            txd: true,
            rx: Rx::Idle {
                cursor: now,
                timeout: None,
            },
            apb,
            asleep: None,
            slept_timeout: None,
            at_cmd: AtCmd::new(now),
            announced: None,
        }
    }

    /// The chip goes into light sleep at `now`: the receiver stops (a frame being
    /// received is lost) and counts the line's rising edges from there (§26.4.8). A
    /// pending RX timeout holds what it has left, as its clock stops.
    pub(crate) fn sleep(&mut self, now: Ticks) {
        self.asleep = Some((0, now));
        self.slept_timeout = match self.rx {
            Rx::Idle {
                timeout: Some(t), ..
            } => Some(t.saturating_sub(now)),
            _ => None,
        };
    }

    /// Whether the rising edges counted in this sleep reach ACTIVE_THRESHOLD + 3, which
    /// wakes the chip (§26.4.8, "equal to or greater than").
    pub(crate) fn wakes(&self) -> bool {
        let threshold = self.reg(SLEEP_CONF) & 0x3FF;
        self.asleep.is_some_and(|(edges, _)| edges >= threshold + 3)
    }

    /// The chip woke at `at`: the receiver looks for a start bit from there, what came
    /// during the sleep lost; a held RX timeout comes what it had left after `at`.
    pub(crate) fn woke(&mut self, at: Ticks) {
        if self.asleep.take().is_some() {
            self.rx = Rx::Idle {
                cursor: at,
                timeout: self.slept_timeout.take().map(|left| at + left),
            };
            self.at_cmd = AtCmd::new(at);
        }
    }

    /// Whether a frame (or a break) is being sent or waits in the TX FIFO: not in the
    /// TX_IDLE_NUM gap after the last, when the line is idle (esp-hal's
    /// `suspend_for_sleep` waits for no more).
    pub(crate) fn sending(&self) -> bool {
        !matches!(self.tx, Tx::Idle | Tx::Gap(_)) || !self.tx_fifo.is_empty()
    }

    /// The first rising edge of the line after `cursor`, as the receiver sees it.
    fn next_rise(&self, line: &dyn Line, cursor: Ticks) -> Option<Ticks> {
        let mut t = cursor;
        loop {
            t = line.next_change(t)?;
            if self.rxd(line, t) && !self.rxd(line, t - 1) {
                return Some(t);
            }
        }
    }

    /// UART0 as Espressif's ROM and bootloader leave it: 115 200
    /// baud from the undivided crystal (CLKDIV 347 + 3/16), ERR_WR_MASK set.
    pub(crate) fn boot(&mut self) {
        self.regs[(CLKDIV / 4) as usize] = 0x0030_015B;
        self.regs[(CONF0 / 4) as usize] |= ERR_WR_MASK;
        self.regs[(CLK_CONF / 4) as usize] &= !(0xFF << 12);
    }

    fn reg(&self, offset: u32) -> u32 {
        self.regs[(offset / 4) as usize]
    }

    /// APB_CLK's new rate, for the frames that start from now.
    pub(crate) fn clock_applied(&mut self, apb: Ticks) {
        self.apb = apb;
    }

    /// The level TXD drives: idle high, inverted by TXD_INV.
    pub(crate) fn txd(&self) -> bool {
        self.txd ^ (self.reg(CONF0) & TXD_INV != 0)
    }

    /// The level the receiver sees on `line` at `t`, after RXD_INV.
    fn rxd(&self, line: &dyn Line, t: Ticks) -> bool {
        line.level(t) ^ (self.reg(CONF0) & RXD_INV != 0)
    }

    /// INT_RAW: the events' bits and the FIFO levels' conditions.
    fn int_raw(&self) -> u32 {
        self.raw | self.levels()
    }

    /// RXFIFO_FULL and TXFIFO_EMPTY while their conditions hold.
    fn levels(&self) -> u32 {
        let conf1 = self.reg(CONF1);
        let full = self.rx_fifo.len() >= (conf1 & 0x1FF) as usize;
        let empty = self.tx_fifo.len() < (conf1 >> 9 & 0x1FF) as usize;
        (u32::from(full) * RXFIFO_FULL) | (u32::from(empty) * TXFIFO_EMPTY)
    }

    /// INT_ST: what drives the interrupt source.
    pub(crate) fn int_st(&self) -> u32 {
        self.int_raw() & self.reg(INT_ENA)
    }

    /// The bytes waiting in the TX FIFO, oldest first.
    pub(crate) fn pending(&self) -> Vec<u8> {
        self.tx_fifo.iter().copied().collect()
    }

    /// When the TX FIFO next has room, from `now`: now if it has; else the next frame's
    /// start, which takes a byte from it.
    pub(crate) fn room(&self, now: Ticks) -> Ticks {
        if self.tx_fifo.len() < DEPTH {
            return now;
        }
        match &self.tx {
            Tx::Starting(t) | Tx::Gap(t) => *t,
            Tx::Frame { end, .. } => *end,
            Tx::Break(end, timing) => *end + self.idle_ticks(timing),
            Tx::Idle => now,
        }
    }

    /// When the transmitter has sent everything given by `now`: the FIFO empty and the
    /// last frame or break ended.
    pub(crate) fn sent_by(&self, now: Ticks) -> Ticks {
        let mut t = match &self.tx {
            Tx::Idle | Tx::Gap(_) => now,
            Tx::Starting(t) => *t,
            Tx::Frame { end, .. } => *end,
            Tx::Break(end, _) => *end,
        };
        if !self.tx_fifo.is_empty() {
            // The bytes waiting, each a frame at the present settings.
            let (timing, format) = (self.timing(), self.format());
            if let Tx::Gap(end) = self.tx {
                t = t.max(end);
            }
            let frame = timing.at(2 * format.before_stop() + format.stop);
            t += frame * self.tx_fifo.len() as u64;
        }
        t.max(now)
    }

    /// The timing a frame starting now would have.
    fn timing(&self) -> Timing {
        let clk = self.reg(CLK_CONF);
        let (src_num, src_den) = match clk >> 20 & 3 {
            1 => (self.apb, 1),
            2 => (192, 7),
            _ => (12, 1),
        };
        let clkdiv = self.reg(CLKDIV);
        let d = u64::from(clkdiv & 0xFFF) * 16 + u64::from(clkdiv >> 20 & 0xF);
        Timing {
            src_num,
            src_den,
            num: u64::from(clk >> 12 & 0xFF) + 1,
            a: u64::from(clk >> 6 & 0x3F),
            b: u64::from(clk & 0x3F),
            d: d.max(16),
        }
    }

    /// The shape a frame starting now would have.
    fn format(&self) -> Format {
        let conf0 = self.reg(CONF0);
        Format {
            data: (conf0 >> 2 & 3) + 5,
            parity: (conf0 & PARITY_EN != 0).then_some(conf0 & PARITY_ODD != 0),
            stop: match conf0 >> 4 & 3 {
                2 => 3,
                3 => 4,
                _ => 2,
            },
        }
    }

    /// TX_IDLE_NUM bit times at `timing`.
    fn idle_ticks(&self, timing: &Timing) -> Ticks {
        timing.at(2 * u64::from(self.reg(IDLE_CONF) >> 10 & 0x3FF))
    }

    /// A register's value, without side effects (FIFO shows the oldest byte), with the
    /// RX line `line` for STATUS at `now`.
    pub(crate) fn read(&self, now: Ticks, offset: u32, line: &dyn Line) -> Option<u32> {
        if offset & 3 != 0 || offset > ID {
            return None;
        }
        Some(match offset {
            FIFO => u32::from(self.rx_fifo.front().copied().unwrap_or(0)),
            INT_RAW => self.int_raw(),
            INT_ST => self.int_st(),
            INT_CLR => 0,
            STATUS => {
                let rx = self.rx_fifo.len() as u32;
                let tx = self.tx_fifo.len() as u32;
                // TXD, RTSN and DTRN; RXD and CTSN (DSRN reads 0, as its reset).
                u32::from(self.txd()) << 31
                    | 3 << 29
                    | tx << 16
                    | u32::from(self.rxd(line, now)) << 15
                    | 1 << 14
                    | rx
            }
            FSM_STATUS => {
                // Not 0 while busy; the TRM gives no encoding of the states.
                let rx = u32::from(matches!(self.rx, Rx::Frame { .. }));
                let tx = u32::from(matches!(self.tx, Tx::Frame { .. } | Tx::Break(..)));
                tx << 4 | rx
            }
            o => self.reg(o),
        })
    }

    /// Takes the oldest byte of the RX FIFO, as a read of UART_FIFO does.
    pub(crate) fn pop(&mut self) {
        self.rx_fifo.pop_front();
    }

    /// A store at `now` of `value` (merged with what the register held), `byte` the
    /// store's byte at offset 0 if it had one.
    pub(crate) fn write(
        &mut self,
        now: Ticks,
        offset: u32,
        value: u32,
        byte: Option<u8>,
    ) -> Written {
        // What its line did before a store that may change how it is read is no start bit.
        self.settle(now);
        let mut written = Written::default();
        let name = ["UART0", "UART1"][self.n];
        let k = (offset / 4) as usize;
        let old = self.regs[k];
        match offset {
            FIFO => {
                if let Some(byte) = byte {
                    if self.tx_fifo.len() >= DEPTH {
                        written.warnings.push(format!(
                            "the program wrote {name}'s FIFO while its 128-byte TX FIFO was \
                             full: the byte is lost (wait for STATUS.TXFIFO_CNT to fall)"
                        ));
                    } else {
                        self.tx_fifo.push_back(byte);
                        if self.tx == Tx::Idle {
                            self.tx = Tx::Starting(now);
                        }
                    }
                }
            }
            INT_RAW | INT_ST | STATUS | FSM_STATUS | MEM_TX_STATUS | MEM_RX_STATUS | LOWPULSE
            | HIGHPULSE | RXD_CNT | POSPULSE | NEGPULSE => {} // read only
            INT_CLR => self.raw &= !value,
            INT_ENA => self.regs[k] = value & INT_BITS,
            ID => self.regs[k] = value & !REG_UPDATE,
            _ => self.regs[k] = value,
        }
        let new = self.regs[k];
        let set = |bits: u32| new & bits != 0 && old & bits == 0;
        let mut warn = |what: &str, register: &str| {
            written.warnings.push(format!(
                "the program enabled {name}'s {what} ({register}), which SimF does not model: \
                 it has no effect"
            ));
        };
        match offset {
            CONF0 => {
                if new & RXFIFO_RST != 0 {
                    self.rx_fifo.clear();
                }
                if new & TXFIFO_RST != 0 {
                    self.tx_fifo.clear();
                }
                written.pins = (old ^ new) & TXD_INV != 0;
                if set(TX_FLOW_EN) {
                    warn("hardware flow control", "CONF0 TX_FLOW_EN");
                }
                if set(IRDA_EN) {
                    warn("IrDA mode", "CONF0 IRDA_EN");
                }
                if set(LOOPBACK) {
                    warn("loopback test mode", "CONF0 LOOPBACK");
                }
                if set(AUTOBAUD_EN) {
                    warn("baud rate detection", "CONF0 AUTOBAUD_EN");
                }
            }
            CONF1 if set(RX_FLOW_EN) => warn("hardware flow control", "CONF1 RX_FLOW_EN"),
            FLOW_CONF if set(SW_FLOW_CON_EN) => {
                warn("software flow control", "FLOW_CONF SW_FLOW_CON_EN");
            }
            RS485_CONF if set(RS485_EN) => warn("RS485 mode", "RS485_CONF RS485_EN"),
            RX_FILT if set(RX_FILT_EN) => warn("RX glitch filter", "RX_FILT RX_FILT_EN"),
            _ => {}
        }
        // A frame that was waiting for a byte the FIFO reset took has nothing to send.
        if self.tx_fifo.is_empty() && matches!(self.tx, Tx::Starting(_)) {
            self.tx = Tx::Idle;
        }
        // The FIFO levels' bits are kept once raised, until cleared.
        self.raw |= self.levels();
        let _ = now;
        written
    }

    /// The next tick at which the UART acts, with `line` its RX line.
    pub(crate) fn next_event(&self, line: &dyn Line) -> Option<Ticks> {
        let tx = match &self.tx {
            Tx::Idle => None,
            Tx::Starting(t) | Tx::Gap(t) | Tx::Break(t, _) => Some(*t),
            Tx::Frame { edges, end } => Some(edges.front().map_or(*end, |e| e.0.min(*end))),
        };
        let rx = match (&self.rx, self.asleep) {
            (_, Some((_, cursor))) => self.next_rise(line, cursor),
            (Rx::Idle { cursor, timeout }, None) => {
                [self.next_start(line, *cursor), *timeout, self.at_cmd.due]
                    .into_iter()
                    .flatten()
                    .min()
            }
            (
                Rx::Frame {
                    start,
                    timing,
                    sampled,
                    ..
                },
                None,
            ) => Some(start + timing.at(2 * u64::from(*sampled) + 1)),
        };
        match (tx, rx) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// The first falling edge of the line after `cursor`, as the receiver sees it.
    fn next_start(&self, line: &dyn Line, cursor: Ticks) -> Option<Ticks> {
        let mut t = cursor;
        loop {
            t = line.next_change(t)?;
            if !self.rxd(line, t) && self.rxd(line, t - 1) {
                return Some(t);
            }
        }
    }

    /// Does what is due at `at`, with `line` the RX line.
    pub(crate) fn fire(&mut self, at: Ticks, line: &dyn Line) -> Fired {
        let mut fired = Fired::default();
        self.fire_tx(at, &mut fired);
        if let Some((edges, cursor)) = self.asleep {
            if self.next_rise(line, cursor) == Some(at) {
                self.asleep = Some((edges + 1, at));
                if self.wakes() {
                    self.raw |= WAKEUP;
                }
            }
        } else {
            self.fire_rx(at, line, &mut fired);
        }
        self.raw |= self.levels();
        fired
    }

    fn fire_tx(&mut self, at: Ticks, fired: &mut Fired) {
        loop {
            match &mut self.tx {
                Tx::Starting(t) if *t == at => self.start_frame(at, fired),
                Tx::Frame { edges, end } => {
                    if let Some(&(t, level)) = edges.front()
                        && t == at
                    {
                        edges.pop_front();
                        fired.output |= self.txd != level;
                        self.txd = level;
                    } else if *end == at {
                        self.frame_ended(at, fired);
                    } else {
                        return;
                    }
                }
                Tx::Break(end, timing) if *end == at => {
                    let timing = *timing;
                    fired.output |= !self.txd;
                    self.txd = true;
                    self.raw |= TX_BRK_DONE;
                    self.tx = Tx::Gap(at + self.idle_ticks(&timing));
                }
                Tx::Gap(end) if *end == at => {
                    self.raw |= TX_BRK_IDLE_DONE;
                    self.tx = if self.tx_fifo.is_empty() {
                        Tx::Idle
                    } else {
                        Tx::Starting(at)
                    };
                }
                _ => return,
            }
        }
    }

    /// Starts the next byte's frame at `at`.
    fn start_frame(&mut self, at: Ticks, fired: &mut Fired) {
        let Some(byte) = self.tx_fifo.pop_front() else {
            self.tx = Tx::Idle;
            return;
        };
        let (timing, format) = (self.timing(), self.format());
        let mut bits = vec![false];
        bits.extend((0..format.data).map(|k| byte >> k & 1 != 0));
        if let Some(odd) = format.parity {
            let ones = (0..format.data).filter(|k| byte >> k & 1 != 0).count();
            bits.push((ones % 2 == 1) != odd);
        }
        bits.push(true);
        let mut edges = VecDeque::new();
        let mut level = self.txd;
        for (k, &b) in bits.iter().enumerate() {
            if b != level {
                edges.push_back((at + timing.at(2 * k as u64), b));
                level = b;
            }
        }
        let end = at + timing.at(2 * format.before_stop() + format.stop);
        self.tx = Tx::Frame { edges, end };
        fired.sent.push(byte);
        if self.announced != Some((timing, format)) {
            self.announced = Some((timing, format));
            // Over many bits, as a bit's ticks are whole numbers.
            const BITS: u64 = 1 << 10;
            let seconds = timing.at(2 * BITS) as f64 / TICK_HZ as f64;
            fired.framing = Some(Framing {
                baud: BITS as f64 / seconds,
                data: format.data as u8,
                parity: format.parity,
                half_stops: format.stop as u8,
            });
        }
    }

    /// A frame ended at `at`: the next one, or the end of the transfer.
    fn frame_ended(&mut self, at: Ticks, fired: &mut Fired) {
        if !self.tx_fifo.is_empty() {
            self.tx = Tx::Starting(at);
            return;
        }
        self.raw |= TX_DONE;
        let timing = self.timing();
        if self.reg(CONF0) & TXD_BRK != 0 {
            fired.output |= self.txd;
            self.txd = false;
            let bits = u64::from(self.reg(TXBRK_CONF) & 0xFF);
            self.tx = Tx::Break(at + timing.at(2 * bits), timing);
        } else {
            self.tx = Tx::Gap(at + self.idle_ticks(&timing));
        }
    }

    fn fire_rx(&mut self, at: Ticks, line: &dyn Line, fired: &mut Fired) {
        match self.rx {
            Rx::Idle { cursor, timeout } => {
                if timeout == Some(at) {
                    if self.reg(CONF1) & RX_TOUT_EN != 0 && !self.rx_fifo.is_empty() {
                        self.raw |= RXFIFO_TOUT;
                    }
                    self.rx = Rx::Idle {
                        cursor,
                        timeout: None,
                    };
                }
                if self.at_cmd.due == Some(at) {
                    // POST_IDLE_NUM bit times passed with no frame: detected.
                    self.at_cmd_detected();
                }
                if self.next_start(line, cursor) == Some(at) {
                    // A frame before the idle time after a run is over: its end decides
                    // (`at_cmd_frame`); a glitch is no frame.
                    self.rx = Rx::Frame {
                        start: at,
                        timing: self.timing(),
                        format: self.format(),
                        bits: 0,
                        sampled: 0,
                    };
                }
            }
            Rx::Frame {
                start,
                timing,
                format,
                bits,
                sampled,
            } => {
                if start + timing.at(2 * u64::from(sampled) + 1) != at {
                    return;
                }
                let high = self.rxd(line, at);
                if sampled == 0 && high {
                    // High again at the start bit's middle: a glitch, no character. An
                    // AT_CMD detection due meanwhile is still due: the receiver, idle
                    // again, comes to it at once.
                    self.raw |= GLITCH_DET;
                    self.rx = Rx::Idle {
                        cursor: at,
                        timeout: None,
                    };
                    return;
                }
                let bits = bits | u32::from(high) << sampled;
                let sampled = sampled + 1;
                if u64::from(sampled) <= format.before_stop() {
                    self.rx = Rx::Frame {
                        start,
                        timing,
                        format,
                        bits,
                        sampled,
                    };
                    return;
                }
                self.frame_received(at, start, timing, format, bits, fired);
            }
        }
    }

    /// A frame's stop bit sampled at `at`: `bits` the frame's bits, start bit first.
    fn frame_received(
        &mut self,
        at: Ticks,
        start: Ticks,
        timing: Timing,
        format: Format,
        bits: u32,
        fired: &mut Fired,
    ) {
        let stop_bit = format.before_stop() as u32;
        let timeout = start
            + timing
                .at(2 * format.before_stop() + 2 + 2 * u64::from(self.reg(MEM_CONF) >> 16 & 0x3FF));
        self.rx = Rx::Idle {
            cursor: at,
            timeout: Some(timeout),
        };
        let end = start + timing.at(2 * format.before_stop() + format.stop);
        if bits == 0 {
            self.raw |= BRK_DET;
            self.at_cmd_frame(start, end, &timing, None);
            return;
        }
        let byte = (bits >> 1 & ((1 << format.data) - 1)) as u8;
        let mut error = false;
        if let Some(odd) = format.parity {
            let ones = byte.count_ones() + (bits >> (1 + format.data) & 1);
            if (ones % 2 == 1) != odd {
                self.raw |= PARITY_ERR;
                error = true;
            }
        }
        if bits >> stop_bit & 1 == 0 {
            self.raw |= FRM_ERR;
            error = true;
        }
        self.at_cmd_frame(start, end, &timing, (!error).then_some(byte));
        if error && self.reg(CONF0) & ERR_WR_MASK != 0 {
            return;
        }
        if self.rx_fifo.len() >= DEPTH {
            self.raw |= RXFIFO_OVF;
            return;
        }
        self.rx_fifo.push_back(byte);
        fired.received.push(byte);
    }

    /// POST_IDLE_NUM bit times passed after a run with no character: AT_CMD_CHAR_DET.
    fn at_cmd_detected(&mut self) {
        self.raw |= AT_CMD_CHAR_DET;
        if let Some((_, _, last)) = self.at_cmd.run.take() {
            self.at_cmd.quiet_since = last;
        }
        self.at_cmd.due = None;
    }

    /// The AT_CMD detector sees a frame from `start` to `end` (its stop bit's end): `byte`,
    /// or `None` for a break or a frame with an error.
    fn at_cmd_frame(&mut self, start: Ticks, end: Ticks, timing: &Timing, byte: Option<u8>) {
        let word = self.reg(AT_CMD_CHAR);
        let [pre, post, gap] = [AT_CMD_PRECNT, AT_CMD_POSTCNT, AT_CMD_GAPTOUT]
            .map(|register| timing.at(2 * u64::from(self.reg(register) & 0xFFFF)));
        if byte != Some((word & 0xFF) as u8) {
            self.at_cmd.run = None;
            self.at_cmd.quiet_since = end;
            self.at_cmd.due = None;
            return;
        }
        let (count, ok) = match self.at_cmd.run {
            None => (1, start.saturating_sub(self.at_cmd.quiet_since) >= pre),
            Some((count, ok, last)) => (count + 1, ok && start.saturating_sub(last) < gap),
        };
        self.at_cmd.run = Some((count, ok, end));
        self.at_cmd.due = (ok && count >= word >> 8 & 0xFF).then_some(end + post);
    }

    /// Everything due by `now` has run, and nothing before it is looked at again: the
    /// receiver, idle, looks for its start bit from there. One that falls on that very tick,
    /// given after it, still counts (the scheduler gives it when it stopped the chip there),
    /// unless the receiver was still reading a frame or a glitch at that tick.
    pub(crate) fn settle(&mut self, now: Ticks) {
        if let Rx::Idle { cursor, .. } = &mut self.rx {
            *cursor = (*cursor).max(now.saturating_sub(1));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A line of level changes.
    struct Changes(Vec<(Ticks, bool)>);

    impl Line for Changes {
        fn level(&self, t: Ticks) -> bool {
            self.0.iter().rev().find(|c| c.0 <= t).is_none_or(|c| c.1)
        }
        fn next_change(&self, t: Ticks) -> Option<Ticks> {
            self.0.iter().map(|c| c.0).find(|&c| c > t)
        }
    }

    const IDLE: Changes = Changes(Vec::new());

    /// Runs `uart`'s events up to `until` on `line`: the TX level changes.
    fn run(uart: &mut Uart, line: &Changes, until: Ticks) -> Vec<(Ticks, bool)> {
        let mut out = Vec::new();
        while let Some(t) = uart.next_event(line).filter(|&t| t <= until) {
            if uart.fire(t, line).output {
                out.push((t, uart.txd()));
            }
        }
        out
    }

    #[test]
    fn the_timing_spreads_both_fractions() {
        // XTAL, NUM 0, A 1, B 3; CLKDIV 10 + 5/16: half-bit 2k is ⌊k·165/16⌋ SCLK cycles,
        // each 1 + 1/3 crystal cycles.
        let timing = Timing {
            src_num: 12,
            src_den: 1,
            num: 1,
            a: 1,
            b: 3,
            d: 165,
        };
        let sclk = |k: u64| k * 165 / 16;
        for k in 0..20 {
            let m = sclk(k);
            assert_eq!(timing.at(2 * k), 12 * (m + m / 3));
        }
    }

    #[test]
    fn tx_done_then_the_gap_then_tx_brk_idle_done() {
        let mut uart = Uart::reset(0, 6, 0);
        uart.write(0, CLK_CONF, 0x0370_0000, None);
        uart.write(0, CLKDIV, 10, None);
        uart.write(0, IDLE_CONF, 3 << 10, None);
        uart.write(100, FIFO, 0, Some(0xF0));
        run(&mut uart, &IDLE, 100 + 1199);
        assert_eq!(uart.int_raw() & (TX_DONE | TX_BRK_IDLE_DONE), 0);
        run(&mut uart, &IDLE, 100 + 1200);
        assert_eq!(uart.int_raw() & (TX_DONE | TX_BRK_IDLE_DONE), TX_DONE);
        run(&mut uart, &IDLE, 100 + 1200 + 359);
        assert_eq!(uart.int_raw() & TX_BRK_IDLE_DONE, 0);
        run(&mut uart, &IDLE, 100 + 1200 + 360);
        assert_eq!(uart.int_raw() & TX_BRK_IDLE_DONE, TX_BRK_IDLE_DONE);
        assert_eq!(uart.tx, Tx::Idle);
    }

    #[test]
    fn the_receiver_samples_each_bit_at_its_middle() {
        // A bit of 120 ticks; a 1 that lasts from 61 to 179 ticks into bit 1 is read,
        // one that ends at 179 + 1... is the same: what matters is the level at 180.
        let mut uart = Uart::reset(0, 6, 0);
        uart.write(0, CLK_CONF, 0x0370_0000, None);
        uart.write(0, CLKDIV, 10, None);
        // Start at 1000; data bit 0 high only around its middle (1180), the rest low but
        // the stop bit.
        let line = Changes(vec![
            (1000, false),
            (1179, true),
            (1181, false),
            (1000 + 9 * 120, true),
        ]);
        run(&mut uart, &line, 3000);
        assert_eq!(uart.rx_fifo, [0x01]);
        // The same with the pulse just after the middle: 0x00 (and not a break: the stop
        // bit is high).
        let mut uart2 = Uart::reset(0, 6, 0);
        uart2.write(0, CLK_CONF, 0x0370_0000, None);
        uart2.write(0, CLKDIV, 10, None);
        let line = Changes(vec![
            (1000, false),
            (1181, true),
            (1183, false),
            (1000 + 9 * 120, true),
        ]);
        run(&mut uart2, &line, 3000);
        assert_eq!(uart2.rx_fifo, [0x00]);
    }

    #[test]
    fn room_and_sent_by_count_the_frames_left() {
        let mut uart = Uart::reset(0, 6, 0);
        uart.write(0, CLK_CONF, 0x0370_0000, None);
        uart.write(0, CLKDIV, 10, None);
        for b in 0..3 {
            uart.write(0, FIFO, 0, Some(b));
        }
        run(&mut uart, &IDLE, 0);
        // One frame out (ends at 1200), two waiting.
        assert_eq!(uart.room(0), 0);
        assert_eq!(uart.sent_by(0), 3600);
        for b in 0..DEPTH as u8 {
            uart.write(0, FIFO, 0, Some(b));
        }
        assert_eq!(uart.tx_fifo.len(), DEPTH);
        assert_eq!(uart.room(5), 1200);
    }
}
