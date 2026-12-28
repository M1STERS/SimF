//! USART0 (DS40002061B §20): its baud rate counter, its transmitter and its registers.
//!
//! Its time is the CPU clock's edges (the counter "running at system clock (fosc)",
//! §20.3.1). The rulings (the 7f plan, where the datasheet is silent):
//! - The baud rate counter runs from the program's start, and restarts at the end of a
//!   UBRR0L write ("Writing UBRRnL will trigger an immediate update of the baud rate
//!   prescaler"): it ticks every UBRR0 + 1 cycles after its last restart, the first a
//!   whole period after it. UBRR0H is read when the counter next reloads (after its
//!   next tick); a UBRR0H write alone does not restart it.
//! - The transmitter's clock (txclk) is every 16th tick of the counter, every 8th with
//!   U2X0 (Figure 20-2's /2, /4, /2 chain), counted from the same restart.
//! - A frame's start bit begins at the first transmitter clock after the UDR0 write's
//!   end, 0 to 1 bit later; UDRE0 clears at the write's end and sets as the frame
//!   starts (the byte moves to the shift register); each bit lasts one transmitter
//!   clock; TXC0 sets at the end of the last stop bit, unless a byte waits, which
//!   follows with no gap. TXB80 is taken as the byte moves to the shift register.
//! - The ATmega2560's datasheet is as silent, but a board was measured (an Arduino Mega
//!   2560, asynchronous frames at UBRR0 = 3 and 16 with U2X0 and 8 without, written at 48
//!   moments of the counter): there an idle transmitter starts the frame at the next tick
//!   of the counter, and its bits are counted from that tick.
//! - Each bit is sent with the frame format of that moment: a change during a frame
//!   (warned of) acts at once, as the datasheet says it corrupts the frame.
//! - The receiver samples RXD at every tick of the counter (16 samples a bit, 8 with
//!   U2X0), each the level latched at the falling edge before the tick, as PINx reads.
//!   Sample 1 is the first sample that reads low after one that read high (Figure
//!   20-5); a bit is the majority of its samples 8, 9, 10 (4, 5, 6); a start bit whose
//!   majority is high is noise. After a bit decided so, the line counts as the
//!   majority's level: a frame may start at the next sample (point A, Figure 20-7),
//!   and a low line after a frame error waits for a high sample first. After noise,
//!   the line counts as its last sample's level (the receiver looks for "the next high
//!   to low-transition", §20.8.1).
//! - A frame is complete at its first stop bit's majority: it moves to the two-frame
//!   FIFO with its RXB80, FE0, UPE0, and RXC0 sets. A third frame waits in the shift
//!   register; a fourth start bit, once its majority is low, loses it, and the next
//!   frame moved to the FIFO carries DOR0 (§20.7.4). With MPCM0, a frame whose type bit
//!   (the ninth bit, or the first stop bit) is 0 touches nothing (§20.9).
//! - Reading UDR0 takes the FIFO's first frame and moves a waiting one in; read empty,
//!   it gives the last byte again and changes nothing. RXEN0 = 0 loses the frame on its
//!   way and flushes the FIFO at once (§20.7.6).
//! - Synchronous (UMSEL0 = 01), DDRD4 tells the master (1) from the slave. The master's
//!   transmitter clock is every second tick of the counter (Figure 20-2's /2): frames
//!   start as asynchronous ones do, and XCK runs only while a frame is sent, idle at
//!   UCPOL0's level, leaving it on each bit's change edge and coming back a tick later,
//!   where RXD is sampled (Table 20-12). A slave reads XCK through the synchronizer:
//!   an edge acts a cycle after the first sample that sees it (§20.3.3's "two CPU
//!   clock period delay"); an XCK period of four CPU cycles or less is an error. The
//!   synchronous receiver takes a 0 sampled while idle as a start bit.
//! - Master SPI mode (UMSEL0 = 11, §21): a byte written while the shift register is
//!   empty moves into it at once (UDRE0 stays set; with UCPHA0 = 0 its first bit is on
//!   TXD then), and XCK's 16 edges follow at the counter's ticks from the next one,
//!   idle at UCPOL0's level (Table 21-2). RXC0 sets at the last sampling edge and TXC0
//!   at the 16th edge, where a waiting byte follows with no gap or TXD goes back high.
//!   DDRD4 = 0 is warned of; the transfer runs, with no clock on the pin.

use std::collections::VecDeque;

use simf_mcu::Framing;

use crate::port::{Override, Pin, PortId, Ticks};
use crate::serial::{Fault, Inputs, SerialReport, SerialWarning, sooner};

// Data addresses (Register Summary, p. 621).
// USART0's; the others have theirs in the same order from another base ([`Unit::base`]).
pub(crate) const UCSR0A: u16 = 0xc0;
pub(crate) const UCSR0B: u16 = 0xc1;
pub(crate) const UCSR0C: u16 = 0xc2;
pub(crate) const UBRR0L: u16 = 0xc4;
pub(crate) const UBRR0H: u16 = 0xc5;
pub(crate) const UDR0: u16 = 0xc6;

// UCSR0A (§20.11.2).
const RXC0: u8 = 0x80;
const TXC0: u8 = 0x40;
const UDRE0: u8 = 0x20;
const FE0: u8 = 0x10;
const DOR0: u8 = 0x08;
const UPE0: u8 = 0x04;
const U2X0: u8 = 0x02;
const MPCM0: u8 = 0x01;
// UCSR0B (§20.11.3).
const RXCIE0: u8 = 0x80;
const TXCIE0: u8 = 0x40;
const UDRIE0: u8 = 0x20;
const RXEN0: u8 = 0x10;
const TXEN0: u8 = 0x08;
const UCSZ02: u8 = 0x04;
const RXB80: u8 = 0x02;
const TXB80: u8 = 0x01;
// UCSR0C (§20.11.4).
const UMSEL0: u8 = 0xc0;
const UPM0: u8 = 0x30;
const USBS0: u8 = 0x08;
const UCSZ0: u8 = 0x06;
const UCPOL0: u8 = 0x01;
// UCSR0C in Master SPI mode (§21.8.4): UDORD0 and UCPHA0 take UCSZ01:0's places.
const UDORD0: u8 = 0x04;
const UCPHA0: u8 = 0x02;

/// What USART0 is (Table 20-8; DDRD4 tells a synchronous master from a slave, §20.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Async,
    SyncMaster,
    SyncSlave,
    Mspim,
}

/// What is fixed about a USART: where it is, and its names.
#[derive(Debug)]
pub(crate) struct Unit {
    /// USARTn, as events and warnings name it.
    pub(crate) name: &'static str,
    /// The data address of UCSRnA; the others follow as USART0's follow UCSR0A.
    pub(crate) base: u16,
    /// UCSRnA, UCSRnB, UCSRnC, UBRRnL, UBRRnH and UDRn.
    pub(crate) registers: [&'static str; 6],
    pub(crate) rxd: Pin,
    pub(crate) txd: Pin,
    pub(crate) xck: Pin,
    /// The vectors of receive complete, data register empty and transmit complete.
    pub(crate) vectors: [usize; 3],
    /// Its bit in PRR (PRR0), or 8 places to the left in PRR1.
    pub(crate) power: u16,
    /// Whether a frame written while the transmitter is idle starts at the counter's next
    /// tick, which restarts the transmitter's divider; else at the divider's next clock.
    pub(crate) starts_at_a_tick: bool,
}

impl Unit {
    /// Whether `address` is one of its registers.
    #[inline]
    pub(crate) fn owns(&self, address: u16) -> bool {
        matches!(address.wrapping_sub(self.base), 0..=2 | 4..=6)
    }

    /// Whether data address `address` is its UDRn, whose reading takes a byte.
    #[inline]
    pub(crate) fn is_data(&self, address: u16) -> bool {
        address == self.base + (UDR0 - UCSR0A)
    }

    /// The register at `address`, by name.
    #[inline]
    pub(crate) fn register(&self, address: u16) -> &'static str {
        match address - self.base {
            k @ 0..=2 => self.registers[k as usize],
            k => self.registers[k as usize - 1],
        }
    }
}

/// The ATmega328P's (Tables 12-6 and 14-9).
pub(crate) const USART0: Unit = Unit {
    name: "USART0",
    base: UCSR0A,
    registers: ["UCSR0A", "UCSR0B", "UCSR0C", "UBRR0L", "UBRR0H", "UDR0"],
    rxd: Pin::d(0),
    txd: Pin::d(1),
    xck: Pin::d(4),
    vectors: [18, 19, 20],
    power: 0x02,
    starts_at_a_tick: false,
};

// The ATmega2560's (DS40002211A Table 14-1, and §13.3's alternate functions of ports D, E,
// H and J).
pub(crate) const MEGA_USART0: Unit = Unit {
    rxd: Pin::new(PortId::E, 0),
    txd: Pin::new(PortId::E, 1),
    xck: Pin::new(PortId::E, 2),
    vectors: [25, 26, 27],
    starts_at_a_tick: true,
    ..USART0
};
pub(crate) const MEGA_USART1: Unit = Unit {
    name: "USART1",
    base: 0xc8,
    registers: ["UCSR1A", "UCSR1B", "UCSR1C", "UBRR1L", "UBRR1H", "UDR1"],
    rxd: Pin::d(2),
    txd: Pin::d(3),
    xck: Pin::d(5),
    vectors: [36, 37, 38],
    power: 0x01 << 8,
    starts_at_a_tick: true,
};
pub(crate) const MEGA_USART2: Unit = Unit {
    name: "USART2",
    base: 0xd0,
    registers: ["UCSR2A", "UCSR2B", "UCSR2C", "UBRR2L", "UBRR2H", "UDR2"],
    rxd: Pin::new(PortId::H, 0),
    txd: Pin::new(PortId::H, 1),
    xck: Pin::new(PortId::H, 2),
    vectors: [51, 52, 53],
    power: 0x02 << 8,
    starts_at_a_tick: true,
};
pub(crate) const MEGA_USART3: Unit = Unit {
    name: "USART3",
    base: 0x130,
    registers: ["UCSR3A", "UCSR3B", "UCSR3C", "UBRR3L", "UBRR3H", "UDR3"],
    rxd: Pin::new(PortId::J, 0),
    txd: Pin::new(PortId::J, 1),
    xck: Pin::new(PortId::J, 2),
    vectors: [54, 55, 56],
    power: 0x04 << 8,
    starts_at_a_tick: true,
};

/// The baud rate counter (§20.3.1): its ticks are at `base + k·period`, k ≥ 1, and
/// `count` ticks have been counted (since the dividers' last restart) at `base`. After
/// a reload with a new UBRR0, `base` is where a tick would have been one new period
/// before the first new one: it may lie before the program's start.
#[derive(Debug, Clone, Copy)]
pub(crate) struct BaudCounter {
    base: i64,
    period: u64,
    count: u64,
}

impl BaudCounter {
    /// Restarted at edge `at` with `ubrr`: the dividers too.
    #[inline]
    pub(crate) fn restart(at: u64, ubrr: u16) -> Self {
        Self {
            base: at as i64,
            period: u64::from(ubrr) + 1,
            count: 0,
        }
    }

    /// The ticks counted up to edge `e`, `e`'s own included.
    #[inline]
    pub(crate) fn count_until(&self, e: u64) -> u64 {
        let after = e as i64 - self.base;
        if after <= 0 {
            self.count
        } else {
            self.count + after as u64 / self.period
        }
    }

    /// The edge of the tick that makes the count `c` (more than at `base`).
    #[inline]
    pub(crate) fn edge_of(&self, c: u64) -> u64 {
        (self.base + ((c - self.count) * self.period) as i64) as u64
    }

    /// The first tick after edge `e` whose count is a multiple of `d`: a clock of the
    /// divider by `d`.
    #[inline]
    pub(crate) fn next_divided_after(&self, e: u64, d: u64) -> u64 {
        self.edge_of((self.count_until(e) / d + 1) * d)
    }

    /// The counter reloads `ubrr` after its first tick after edge `e`: from then on it
    /// ticks every `ubrr + 1` cycles.
    #[inline]
    pub(crate) fn reload_after(&mut self, e: u64, ubrr: u16) {
        let c = self.count_until(e) + 1;
        let first = self.edge_of(c);
        self.period = u64::from(ubrr) + 1;
        self.base = first as i64 - self.period as i64;
        self.count = c - 1;
    }
}

/// The frame the transmitter is sending: its data (the ninth bit included) and the
/// index of the bit on the line (0: the start bit); in Master SPI mode, the number of
/// XCK edges of the byte so far (0 to 16).
#[derive(Debug, Clone, Copy)]
struct Shift {
    data: u16,
    bit: u32,
}

/// The transmitter (§20.6).
#[derive(Debug, Clone, Copy, Default)]
struct Transmitter {
    /// The byte written to UDR0, waiting for the shift register.
    buffer: Option<u8>,
    shift: Option<Shift>,
    txc: bool,
    /// The counter's tick from which the frame's bits are counted.
    phase: u64,
    /// Whether it drives TXD, and at which level.
    driving: bool,
    level: bool,
    /// In Master SPI mode, the bit set up on TXD.
    spi_level: bool,
}

/// XCK (PD4, Table 14-10): the level USART0 drives it to as a synchronous master or in
/// Master SPI mode; as a synchronous slave, its edges as the synchronizer and the edge
/// detector give them.
#[derive(Debug, Clone, Copy, Default)]
struct Xck {
    /// Whether USART0 overrides PD4's level (UMSEL0 ≠ 00), and the level.
    driving: bool,
    level: bool,
    /// The slave's: the level last seen, read up to latch tick `seen`; the CPU clock
    /// edge that first saw the last edge each way (index: the level it went to); a
    /// seen edge still to act, at its CPU clock edge, with the level it went to.
    heard: bool,
    seen: Ticks,
    last: [Option<u64>; 2],
    pending: Option<(u64, bool)>,
    /// The CPU clock edge where the next change of XCK will be seen, if known.
    due: Option<u64>,
}

/// A frame the receiver took: its data (the ninth bit included), its size, and the
/// flags that go with it through the FIFO (§20.7.4).
#[derive(Debug, Clone, Copy)]
struct Received {
    data: u16,
    bits: u32,
    fe: bool,
    upe: bool,
    dor: bool,
}

/// Where the receiver is.
#[derive(Debug, Clone, Copy)]
enum Rx {
    /// RXEN0 = 0.
    Off,
    /// Waiting for a start bit: the line's level as last read (a sample's, or the
    /// majority of the last bit), up to latch tick `seen`.
    Idle { high: bool, seen: Ticks },
    /// In a frame whose sample 1 was the counter's tick `first` (sample s of bit k is
    /// tick `first + S·k + s − 1`, S samples a bit): `bit` is the bit being read, of
    /// whose three middle samples `read` are read, `highs` of them high; `data` the data
    /// bits decided, `parity` the parity bit.
    Frame {
        first: i64,
        bit: u32,
        read: u8,
        highs: u8,
        data: u16,
        parity: bool,
    },
    /// Synchronous, at XCK's sampling edges: `bit` is the bit read next (0: waiting for
    /// a start bit), `data` and `parity` as for an asynchronous frame.
    Sync { bit: u32, data: u16, parity: bool },
    /// Master SPI mode: the bits of the byte read so far.
    Spi { data: u8 },
}

/// The receiver (§20.7, §20.8).
#[derive(Debug, Clone)]
struct Receiver {
    state: Rx,
    fifo: VecDeque<Received>,
    /// A complete frame waiting for a place in the FIFO, in the shift register.
    waiting: Option<Received>,
    /// A frame was lost: the next frame moved to the FIFO carries DOR0.
    overrun: bool,
    /// The last byte read from UDR0: what UDR0 reads while the FIFO is empty.
    last: u8,
    /// Idle, the edge of the first sample that reads RXD's next known change, if one is
    /// known: a start bit given last of all is found there, not only at a later change.
    idle_due: Option<u64>,
}

impl Default for Receiver {
    fn default() -> Self {
        Self {
            state: Rx::Off,
            fifo: VecDeque::with_capacity(2),
            waiting: None,
            overrun: false,
            last: 0,
            idle_due: None,
        }
    }
}

/// USART0.
#[derive(Debug, Clone)]
pub(crate) struct Usart {
    unit: &'static Unit,
    /// UCSR0A's U2X0 and MPCM0; UCSR0B but RXB80; UCSR0C; UBRR0 (12 bits).
    a: u8,
    b: u8,
    c: u8,
    ubrr: u16,
    counter: BaudCounter,
    tx: Transmitter,
    rx: Receiver,
    xck: Xck,
    /// DDRD4, as the core last told it: whether XCK is an output (a synchronous master).
    xck_output: bool,
    /// The edge it has been brought up to.
    done: u64,
}

impl Usart {
    /// As a reset leaves it.
    pub(crate) fn new(unit: &'static Unit) -> Self {
        Self {
            unit,
            a: 0,
            b: 0,
            // Asynchronous, no parity, one stop bit, 8 bits (§20.11.4).
            c: 0x06,
            ubrr: 0,
            counter: BaudCounter::restart(0, 0),
            tx: Transmitter::default(),
            rx: Receiver::default(),
            xck: Xck::default(),
            xck_output: false,
            done: 0,
        }
    }
}

/// A frame's data as an event shows it: in hex, and for 7- and 8-bit frames the
/// character if it is printable ASCII or a common escape.
pub(crate) fn data_text(data: u16, bits: u32) -> String {
    if bits == 9 {
        return format!("0x{data:03x}");
    }
    let hex = format!("0x{data:02x}");
    let shown = match data as u8 {
        _ if bits < 7 => None,
        b'\n' => Some("\\n".to_string()),
        b'\r' => Some("\\r".to_string()),
        b'\t' => Some("\\t".to_string()),
        b'\'' => Some("\\'".to_string()),
        b'\\' => Some("\\\\".to_string()),
        c @ 0x20..=0x7e => Some((c as char).to_string()),
        _ => None,
    };
    match shown {
        Some(c) => format!("{hex} '{c}'"),
        None => hex,
    }
}

/// What a "USART0 sent" event says: who sent it (the words before " USART0", such as
/// `X1:chip` in a netlist's events; empty when nothing comes before) and the frame's
/// data. `None` for any other event. The one reader of the texts `data_text` writes,
/// kept beside it so that the two cannot drift apart.
pub fn usart_sent(words: &str) -> Option<(&str, u16)> {
    usart_event(words, "USART0 sent 0x")
}

/// As [`usart_sent`] for the USART named `unit`, such as `USART1`.
pub fn usart_sent_by<'a>(words: &'a str, unit: &str) -> Option<(&'a str, u16)> {
    usart_event(words, &format!("{unit} sent 0x"))
}

/// As [`usart_received`] for the USART named `unit`, such as `USART1`.
pub fn usart_received_by<'a>(words: &'a str, unit: &str) -> Option<(&'a str, u16)> {
    usart_event(words, &format!("{unit} received 0x"))
}

/// What a "USART0 received" event says: who received it and the frame's data, as
/// [`usart_sent`] reads a sent one (a frame's error notes after the data are ignored).
/// `None` for any other event.
pub fn usart_received(words: &str) -> Option<(&str, u16)> {
    usart_event(words, "USART0 received 0x")
}

/// Who and the data of an event whose words are `what` then the data's hex digits.
fn usart_event<'a>(words: &'a str, what: &str) -> Option<(&'a str, u16)> {
    let (who, after) = match words.split_once(&format!(" {what}")) {
        Some(found) => found,
        None => ("", words.strip_prefix(what)?),
    };
    let digits = after.split(|c: char| !c.is_ascii_hexdigit()).next()?;
    if !(2..=3).contains(&digits.len()) {
        return None;
    }
    let data = u16::from_str_radix(digits, 16).ok()?;
    Some((who, data))
}

impl Usart {
    /// The data bits of a frame: 5 to 9 (Table 20-11; the reserved sizes are refused
    /// when written).
    fn data_bits(&self) -> u32 {
        match (self.b & UCSZ02) | (self.c & UCSZ0) >> 1 {
            0 => 5,
            1 => 6,
            2 => 7,
            3 => 8,
            _ => 9,
        }
    }

    /// The parity: `Some(odd)` (Table 20-9).
    fn parity(&self) -> Option<bool> {
        match (self.c & UPM0) >> 4 {
            2 => Some(false),
            3 => Some(true),
            _ => None,
        }
    }

    /// The bits of a frame: start, data, parity, stop.
    fn frame_bits(&self) -> u32 {
        let stops = if self.c & USBS0 != 0 { 2 } else { 1 };
        1 + self.data_bits() + u32::from(self.parity().is_some()) + stops
    }

    /// The frames it sends, their rate in bits a CPU clock cycle.
    fn framing(&self) -> Framing {
        let cycles = (u64::from(self.ubrr) + 1) * self.tx_division();
        Framing {
            baud: 1.0 / cycles as f64,
            data: self.data_bits() as u8,
            parity: self.parity(),
            half_stops: if self.c & USBS0 != 0 { 4 } else { 2 },
        }
    }

    /// The level of bit `bit` of a frame of `data` (Figure 20-4), with the format of
    /// now.
    fn bit_level(&self, data: u16, bit: u32) -> bool {
        let n = self.data_bits();
        if bit == 0 {
            false
        } else if bit <= n {
            data >> (bit - 1) & 1 != 0
        } else if bit == n + 1
            && let Some(odd) = self.parity()
        {
            // "an exclusive-or of all the data bits", inverted for odd (§20.4.1).
            let ones = (data & ((1 << n) - 1)).count_ones();
            (ones % 2 == 1) ^ odd
        } else {
            true
        }
    }

    /// The transmitter's clock divides the counter's ticks by this.
    fn tx_division(&self) -> u64 {
        if self.a & U2X0 != 0 { 8 } else { 16 }
    }

    /// What it is now.
    fn mode(&self) -> Mode {
        match self.c & UMSEL0 {
            0x00 => Mode::Async,
            0x40 if self.xck_output => Mode::SyncMaster,
            0x40 => Mode::SyncSlave,
            _ => Mode::Mspim,
        }
    }

    /// Whether a frame is on its way, sent or received (a setting changed now would
    /// corrupt it).
    fn in_frame(&self) -> bool {
        self.tx.shift.is_some()
            || matches!(self.rx.state, Rx::Frame { .. })
            || matches!(self.rx.state, Rx::Sync { bit, .. } if bit > 0)
    }

    /// Whether it has work under way: a frame on its way, or a byte waiting to be sent.
    #[inline]
    pub(crate) fn busy(&self) -> bool {
        self.in_frame() || self.tx.buffer.is_some()
    }

    /// The pins of port D it reads now, as a mask: RXD while the receiver is on, and XCK
    /// as a synchronous slave.
    #[inline]
    pub(crate) fn input_pins(&self) -> u8 {
        let rxd = if matches!(self.rx.state, Rx::Off) {
            0
        } else {
            1 << self.unit.rxd.bit
        };
        let xck = if self.mode() == Mode::SyncSlave {
            1 << self.unit.xck.bit
        } else {
            0
        };
        rxd | xck
    }

    /// DDRD4, the last the core told it.
    #[inline]
    pub(crate) fn xck_output(&self) -> bool {
        self.xck_output
    }

    /// PRR lets it go at edge `edge`, after it stood still for `stopped` edges
    /// (PRUSART0): its counter and the frames on their way resume where they were; what
    /// RXD and XCK did meanwhile is lost (they are read from the latch before `edge`).
    pub(crate) fn thaw(&mut self, stopped: u64, edge: u64, inputs: &impl Inputs) {
        self.counter.base += stopped as i64;
        self.done = edge;
        if let Rx::Idle { high, .. } = self.rx.state {
            self.rx.state = Rx::Idle {
                high,
                seen: inputs.latch(edge),
            };
        }
        let xck = &mut self.xck;
        xck.seen = inputs.latch(edge);
        xck.heard = inputs.level(self.unit.xck, xck.seen);
        xck.pending = xck.pending.map(|(e, level)| (e + stopped, level));
        xck.last = xck.last.map(|e| e.map(|e| e + stopped));
    }

    /// The transmitter's next clock, while it has something to send: asynchronous, every
    /// 16th (8th) tick of the counter; a synchronous master, every second tick for a
    /// frame's start and every tick during it (XCK's edges); in Master SPI mode, every
    /// tick. A synchronous slave's clock is XCK's.
    fn tx_next(&self) -> Option<u64> {
        let shifting = self.tx.shift.is_some();
        let division = match self.mode() {
            Mode::Async => self.tx_division(),
            Mode::SyncMaster if !shifting => 2,
            Mode::SyncMaster | Mode::Mspim => 1,
            Mode::SyncSlave => return None,
        };
        let busy = shifting || self.tx.buffer.is_some();
        if self.unit.starts_at_a_tick && self.mode() == Mode::Async {
            return busy.then(|| {
                let next = self.counter.count_until(self.done) + 1;
                let count = if shifting {
                    // The next whole number of bits after the frame's first tick.
                    let ticks = next.wrapping_sub(self.tx.phase);
                    self.tx
                        .phase
                        .wrapping_add(ticks.div_ceil(division) * division)
                } else {
                    next
                };
                self.counter.edge_of(count.max(next))
            });
        }
        busy.then(|| self.counter.next_divided_after(self.done, division))
    }

    /// The CPU clock edge of its next event, if one is coming: the transmitter's next
    /// clock, the receiver's next decision of a bit, or the next XCK edge a slave saw.
    /// (A start bit is found as RXD is read, and a slave's XCK edges as XCK is, which the
    /// core sees to when the pins change.)
    pub(crate) fn next_event(&self) -> Option<u64> {
        if matches!(self.rx.state, Rx::Off) && self.tx.shift.is_none() && self.tx.buffer.is_none() {
            // Most are off, or on their way only as a slave of another's clock.
            if self.mode() != Mode::SyncSlave {
                return None;
            }
        }
        let rx = match self.rx.state {
            Rx::Frame { first, bit, .. } => {
                let (samples, last) = self.rx_samples();
                Some(self.edge_of_count(first + samples * i64::from(bit) + last))
            }
            Rx::Idle { .. } => self.rx.idle_due,
            _ => None,
        };
        let (xck, seen) = if self.mode() == Mode::SyncSlave {
            (self.xck.pending.map(|(e, _)| e), self.xck.due)
        } else {
            (None, None)
        };
        sooner(sooner(self.tx_next(), rx), sooner(xck, seen))
    }

    /// Brings it up to edge `edge`: the transmitter's clocks, and every sample of RXD
    /// (and as a slave XCK) up to it, in time order.
    pub(crate) fn catch_up(&mut self, edge: u64, inputs: &impl Inputs, out: &mut SerialReport) {
        match self.mode() {
            Mode::Async => {
                while let Some(e) = self.tx_next()
                    && e <= edge
                {
                    self.receive(e, inputs, out);
                    self.done = e;
                    self.tx_clock(e, out);
                }
                self.receive(edge, inputs, out);
            }
            Mode::SyncMaster | Mode::Mspim => {
                while let Some(e) = self.tx_next()
                    && e <= edge
                {
                    self.done = e;
                    self.tick(e, inputs, out);
                }
            }
            Mode::SyncSlave => self.follow_xck(edge, inputs, out),
        }
        self.done = self.done.max(edge);
    }

    /// XCK's level as it idles: UCPOL0's (Table 20-12, Table 21-2).
    fn xck_idle(&self) -> bool {
        self.c & UCPOL0 != 0
    }

    /// USART0 drives XCK to `level` from edge `e` (PVOV, Table 14-10; the direction stays
    /// DDRD4's).
    fn drive_xck(&mut self, level: bool, e: u64, out: &mut SerialReport) {
        if !self.xck.driving || self.xck.level != level {
            self.xck.driving = true;
            self.xck.level = level;
            let xck = Override {
                direction: None,
                level: Some(level),
                pull_up: None,
            };
            out.pins.push((e, self.unit.xck, xck));
        }
    }

    /// A tick of the counter at edge `e` while a synchronous master or the Master SPI
    /// mode has something to send.
    fn tick(&mut self, e: u64, inputs: &impl Inputs, out: &mut SerialReport) {
        if self.mode() == Mode::Mspim {
            self.spi_tick(e, inputs, out);
            return;
        }
        let idle = self.xck_idle();
        if self.counter.count_until(e).is_multiple_of(2) {
            // The transmitter's clock: XCK's change edge, leaving the idle level, if a
            // frame is on the line from here.
            self.tx_clock(e, out);
            if self.tx.shift.is_some() {
                self.drive_xck(!idle, e, out);
            }
        } else if self.xck.level != idle {
            // XCK's sampling edge, back to the idle level.
            self.drive_xck(idle, e, out);
            self.sample_sync(e, inputs, out);
        }
    }

    /// As a synchronous slave, follows XCK up to edge `until`: each edge the
    /// synchronizer passes (the first sample of it, as PINx's) acts a cycle later, after
    /// the edge detector (§20.3.3: "a two CPU clock period delay").
    fn follow_xck(&mut self, until: u64, inputs: &impl Inputs, out: &mut SerialReport) {
        loop {
            if let Some((act, level)) = self.xck.pending {
                if act > until {
                    return;
                }
                self.xck.pending = None;
                self.done = act;
                self.slave_edge(act, level, inputs, out);
                continue;
            }
            let next = inputs
                .next_change(self.unit.xck, self.xck.seen + 1)
                .map(|t| inputs.first_edge_reading(t));
            let Some(e) = next.filter(|&e| e <= until) else {
                // Seen later, if at all: its event is due then.
                self.xck.due = next;
                self.xck.seen = self.xck.seen.max(inputs.latch(until));
                return;
            };
            let latch = inputs.latch(e);
            self.xck.seen = latch;
            let level = inputs.level(self.unit.xck, latch);
            if level == self.xck.heard {
                continue;
            }
            self.xck.heard = level;
            let way = usize::from(level);
            if let Some(before) = self.xck.last[way]
                && e - before <= 4
            {
                out.forbidden.get_or_insert_with(|| {
                    format!(
                        "XCK's {} edges seen at CPU cycles {before} and {e}, a period of \
                         not more than four CPU cycles: a synchronous slave needs \
                         \"fXCK < fOSC/4\" (§20.3.3)",
                        if level { "rising" } else { "falling" }
                    )
                });
            }
            self.xck.last[way] = Some(e);
            self.xck.pending = Some((e + 1, level));
        }
    }

    /// A slave's XCK edge to `level` acts at edge `e`: on the change edge (rising with
    /// UCPOL0 = 0) the transmitter shifts; on the other, RXD is sampled (Table 20-12).
    fn slave_edge(&mut self, e: u64, level: bool, inputs: &impl Inputs, out: &mut SerialReport) {
        if level != self.xck_idle() {
            if self.tx.shift.is_some() || self.tx.buffer.is_some() {
                self.tx_clock(e, out);
            }
        } else {
            self.sample_sync(e, inputs, out);
        }
    }

    /// The synchronous receiver samples RXD at XCK's sampling edge at edge `e`: a 0
    /// while idle starts a frame; then the data bits, the parity bit and the first stop
    /// bit, as asynchronously.
    fn sample_sync(&mut self, e: u64, inputs: &impl Inputs, out: &mut SerialReport) {
        let Rx::Sync { bit, data, parity } = self.rx.state else {
            return;
        };
        let high = inputs.level(self.unit.rxd, inputs.latch(e));
        let bits = self.data_bits();
        let parity_bit = self.parity().is_some();
        let next = |data, parity| Rx::Sync {
            bit: bit + 1,
            data,
            parity,
        };
        self.rx.state = if bit == 0 {
            if high {
                return;
            }
            // A start bit while the FIFO is full and a frame waits: it is lost.
            if self.rx.fifo.len() == 2 && self.rx.waiting.take().is_some() {
                self.rx.overrun = true;
            }
            next(0, false)
        } else if bit <= bits {
            next(data | u16::from(high) << (bit - 1), parity)
        } else if bit == bits + 1 && parity_bit {
            next(data, high)
        } else {
            self.rx.state = Rx::Sync {
                bit: 0,
                data: 0,
                parity: false,
            };
            self.complete(data, parity, high, e, out);
            return;
        };
    }

    /// Master SPI mode's bit `j` (0 to 7, in the order sent) of `data`: LSB first with
    /// UDORD0 (§21.8.4).
    fn spi_bit(&self, data: u16, j: u32) -> bool {
        let k = if self.c & UDORD0 != 0 { j } else { 7 - j };
        data >> k & 1 != 0
    }

    /// Master SPI mode: `byte` moves into the shift register at edge `e`, after a byte
    /// just sent (`follows`) or from rest. With UCPHA0 = 0 its first bit is set up on
    /// TXD at once (the leading edge samples it); with UCPHA0 = 1 at its leading edge.
    fn spi_load(&mut self, byte: u8, follows: bool) {
        self.tx.shift = Some(Shift {
            data: u16::from(byte),
            bit: 0,
        });
        if self.c & UCPHA0 == 0 {
            self.tx.spi_level = self.spi_bit(u16::from(byte), 0);
        } else if !follows {
            self.tx.spi_level = true;
        }
    }

    /// Master SPI mode: a tick of the counter at edge `e`, an edge of XCK (Table 21-2):
    /// odd ones leading (from UCPOL0's level), even ones trailing. UCPHA0 = 0 samples on
    /// the leading edges and sets up on the trailing ones; UCPHA0 = 1 the other way. The
    /// 16th edge ends the byte: the next follows at once, or TXC0 sets and TXD goes
    /// back high.
    fn spi_tick(&mut self, e: u64, inputs: &impl Inputs, out: &mut SerialReport) {
        let Some(mut shift) = self.tx.shift else {
            if let Some(byte) = self.tx.buffer.take() {
                self.spi_load(byte, false);
                self.drive_txd(e, out);
            }
            return;
        };
        shift.bit += 1;
        self.tx.shift = Some(shift);
        let k = shift.bit;
        let leading = k % 2 == 1;
        let cpha = self.c & UCPHA0 != 0;
        self.drive_xck(leading != self.xck_idle(), e, out);
        let j = (k - 1) / 2;
        if leading != cpha {
            self.sample_spi(j, e, inputs, out);
        } else if cpha {
            self.tx.spi_level = self.spi_bit(shift.data, j);
        } else if j < 7 {
            self.tx.spi_level = self.spi_bit(shift.data, j + 1);
        }
        if k == 16 {
            let data = shift.data;
            out.events
                .push((e, format!("{} sent {}", self.unit.name, data_text(data, 8))));
            self.tx.shift = None;
            match self.tx.buffer.take() {
                Some(byte) => self.spi_load(byte, true),
                None => self.tx.txc = true,
            }
        }
        self.drive_txd(e, out);
    }

    /// Master SPI mode's receiver samples RXD for bit `j` at edge `e`; the 8th completes
    /// the byte (RXC0). Its error flags are not used (§21.6.1); a byte arriving while
    /// the FIFO is full and one waits loses the waiting one (§21.6, the example of p.
    /// 209), with no flag.
    fn sample_spi(&mut self, j: u32, e: u64, inputs: &impl Inputs, out: &mut SerialReport) {
        let Rx::Spi { data } = self.rx.state else {
            return;
        };
        let high = inputs.level(self.unit.rxd, inputs.latch(e));
        let data = if j == 0 {
            if self.rx.fifo.len() == 2 {
                self.rx.waiting = None;
            }
            0
        } else {
            data
        };
        let k = if self.c & UDORD0 != 0 { j } else { 7 - j };
        let data = data | u8::from(high) << k;
        self.rx.state = Rx::Spi { data };
        if j == 7 {
            let frame = Received {
                data: u16::from(data),
                bits: 8,
                fe: false,
                upe: false,
                dor: false,
            };
            if self.rx.fifo.len() < 2 {
                self.move_to_fifo(frame, e, out);
            } else {
                self.rx.waiting = Some(frame);
            }
        }
    }

    /// DDRD4 becomes `output` at edge `edge` (DDR_XCK tells a synchronous master from a
    /// slave, §20.3).
    #[inline]
    pub(crate) fn set_xck_output(
        &mut self,
        output: bool,
        edge: u64,
        inputs: &impl Inputs,
        out: &mut SerialReport,
    ) {
        let before = self.mode();
        self.xck_output = output;
        self.change_mode(before, edge, inputs, out);
    }

    /// The receiver's state as it starts, at edge `edge`: asynchronously waiting for a
    /// start bit, the line's level read from the latch before `edge`; synchronously,
    /// waiting for a 0 at a sampling edge; in Master SPI mode, before a byte.
    fn rx_start(&self, edge: u64, inputs: &impl Inputs) -> Rx {
        match self.mode() {
            Mode::Async => {
                let seen = inputs.latch(edge);
                Rx::Idle {
                    high: inputs.level(self.unit.rxd, seen),
                    seen,
                }
            }
            Mode::Mspim => Rx::Spi { data: 0 },
            Mode::SyncMaster | Mode::SyncSlave => Rx::Sync {
                bit: 0,
                data: 0,
                parity: false,
            },
        }
    }

    /// The mode was `before` until edge `edge`: a frame being received is lost, XCK is
    /// taken over or given back, and a slave starts following XCK from its level then.
    fn change_mode(
        &mut self,
        before: Mode,
        edge: u64,
        inputs: &impl Inputs,
        out: &mut SerialReport,
    ) {
        let now = self.mode();
        if now != before {
            if !matches!(self.rx.state, Rx::Off) {
                self.rx.state = self.rx_start(edge, inputs);
            }
            if now == Mode::SyncSlave {
                let seen = inputs.latch(edge);
                self.xck = Xck {
                    heard: inputs.level(self.unit.xck, seen),
                    seen,
                    ..self.xck
                };
                self.xck.last = [None; 2];
                self.xck.pending = None;
            }
        }
        if now == Mode::Async {
            if self.xck.driving {
                self.xck.driving = false;
                out.pins.push((edge, self.unit.xck, Override::default()));
            }
        } else if self.tx.shift.is_none() {
            self.drive_xck(self.xck_idle(), edge, out);
        }
    }

    /// The receiver's samples a bit, and the offset from sample 1 of its last majority
    /// sample: 16 and 9 (samples 8, 9, 10), or with U2X0 8 and 5 (4, 5, 6) (§20.8).
    fn rx_samples(&self) -> (i64, i64) {
        if self.a & U2X0 != 0 { (8, 5) } else { (16, 9) }
    }

    /// The edge of the counter's tick `count`; one before the counter's last restart is
    /// taken as its first tick after it (a setting changed during a frame).
    fn edge_of_count(&self, count: i64) -> u64 {
        let first = self.counter.count as i64 + 1;
        self.counter.edge_of(count.max(first) as u64)
    }

    /// The counter's first tick whose sample reads a latch at or after tick `t`.
    fn count_reading(&self, t: Ticks, inputs: &impl Inputs) -> i64 {
        let edge = inputs.first_edge_reading(t);
        self.counter.count_until(edge - 1) as i64 + 1
    }

    /// The receiver reads RXD's samples up to edge `until` (its tick included): it looks
    /// for a start bit, and reads and decides the bits of a frame.
    fn receive(&mut self, until: u64, inputs: &impl Inputs, out: &mut SerialReport) {
        loop {
            match self.rx.state {
                Rx::Off | Rx::Sync { .. } | Rx::Spi { .. } => return,
                Rx::Idle { high, seen } => {
                    // The next sample, then the samples where the line may have changed.
                    // With none by `until`, the samples up to it all read `high`: they
                    // are seen, and the port may forget the pin's past up to there.
                    let mut count = self.count_reading(seen + 1, inputs);
                    loop {
                        let edge = self.edge_of_count(count);
                        if edge > until {
                            let seen = inputs.latch(until).max(seen);
                            self.rx.state = Rx::Idle { high, seen };
                            // Due at that sample if it reads a change already known
                            // (`seen` may be past the change, not past the sample);
                            // else at the first sample that reads the next one.
                            let next = inputs.latch(edge);
                            self.rx.idle_due = if inputs.level(self.unit.rxd, next) != high {
                                Some(edge)
                            } else {
                                inputs
                                    .next_change(self.unit.rxd, next + 1)
                                    .map(|t| self.edge_of_count(self.count_reading(t, inputs)))
                            };
                            return;
                        }
                        let latch = inputs.latch(edge);
                        let level = inputs.level(self.unit.rxd, latch);
                        self.rx.state = Rx::Idle { high, seen: latch };
                        if level != high {
                            self.rx.state = if high {
                                // Sample 1 of a start bit.
                                Rx::Frame {
                                    first: count,
                                    bit: 0,
                                    read: 0,
                                    highs: 0,
                                    data: 0,
                                    parity: false,
                                }
                            } else {
                                Rx::Idle {
                                    high: true,
                                    seen: latch,
                                }
                            };
                            break;
                        }
                        match inputs.next_change(self.unit.rxd, latch + 1) {
                            Some(t) => count = self.count_reading(t, inputs),
                            None => {
                                let seen = inputs.latch(until).max(latch);
                                self.rx.state = Rx::Idle { high, seen };
                                self.rx.idle_due = None;
                                return;
                            }
                        }
                    }
                }
                Rx::Frame {
                    first,
                    bit,
                    read,
                    highs,
                    ..
                } => {
                    let (samples, last) = self.rx_samples();
                    let count = first + samples * i64::from(bit) + last - 2 + i64::from(read);
                    let edge = self.edge_of_count(count);
                    if edge > until {
                        return;
                    }
                    let latch = inputs.latch(edge);
                    let level = inputs.level(self.unit.rxd, latch);
                    let highs = highs + u8::from(level);
                    if let Rx::Frame {
                        read: r, highs: h, ..
                    } = &mut self.rx.state
                    {
                        *r += 1;
                        *h = highs;
                    }
                    if read == 2 {
                        self.decide(highs >= 2, level, edge, latch, out);
                    }
                }
            }
        }
    }

    /// The receiver's bit in a frame is decided `high` (or low) at edge `edge`, its last
    /// sample, `last`, read at latch tick `latch`.
    fn decide(&mut self, high: bool, last: bool, edge: u64, latch: Ticks, out: &mut SerialReport) {
        let Rx::Frame {
            first,
            bit,
            data,
            parity,
            ..
        } = self.rx.state
        else {
            return;
        };
        let bits = self.data_bits();
        let parity_bit = self.parity().is_some();
        let idle = Rx::Idle { high, seen: latch };
        let mut next = Rx::Frame {
            first,
            bit: bit + 1,
            read: 0,
            highs: 0,
            data,
            parity,
        };
        if bit == 0 {
            if high {
                // Noise, not a start bit: the receiver looks for the next high to low
                // transition (§20.8.1), so a line its last sample read low must be read
                // high first.
                self.rx.state = Rx::Idle {
                    high: last,
                    seen: latch,
                };
                return;
            }
            // A valid start bit while the FIFO is full and a frame waits: that frame is
            // lost (§20.7.4).
            if self.rx.fifo.len() == 2 && self.rx.waiting.take().is_some() {
                self.rx.overrun = true;
            }
        } else if bit <= bits {
            if let Rx::Frame { data, .. } = &mut next {
                *data |= u16::from(high) << (bit - 1);
            }
        } else if bit == bits + 1 && parity_bit {
            if let Rx::Frame { parity, .. } = &mut next {
                *parity = high;
            }
        } else {
            // The first stop bit: the frame is complete; a second one is ignored.
            self.rx.state = idle;
            self.complete(data, parity, high, edge, out);
            return;
        }
        self.rx.state = next;
    }

    /// A frame of `data` with its parity bit `parity` and first stop bit `stop` is
    /// complete at edge `edge`.
    fn complete(&mut self, data: u16, parity: bool, stop: bool, edge: u64, out: &mut SerialReport) {
        let bits = self.data_bits();
        let data = data & ((1 << bits) - 1);
        // MPCM0: the frame type is the ninth bit, or the first stop bit (§20.9).
        let address = if bits == 9 { data >> 8 & 1 != 0 } else { stop };
        if self.a & MPCM0 != 0 && !address {
            return;
        }
        let upe = self.parity().is_some_and(|odd| {
            let ones = data.count_ones();
            (ones % 2 == 1) ^ odd != parity
        });
        let frame = Received {
            data,
            bits,
            fe: !stop,
            upe,
            dor: false,
        };
        if self.rx.fifo.len() < 2 {
            self.move_to_fifo(frame, edge, out);
        } else {
            if self.rx.waiting.is_some() {
                self.rx.overrun = true;
            }
            self.rx.waiting = Some(frame);
        }
    }

    /// `frame` moves to the FIFO at edge `edge`: RXC0 is set, and the event given.
    fn move_to_fifo(&mut self, mut frame: Received, edge: u64, out: &mut SerialReport) {
        frame.dor = std::mem::take(&mut self.rx.overrun);
        let mut words = format!(
            "{} received {}",
            self.unit.name,
            data_text(frame.data, frame.bits)
        );
        for (flag, what) in [
            (frame.fe, " (frame error)"),
            (frame.upe, " (parity error)"),
            (frame.dor, " (data overrun before it)"),
        ] {
            if flag {
                words.push_str(what);
            }
        }
        out.events.push((edge, words));
        self.rx.fifo.push_back(frame);
    }

    /// A clock of the transmitter at edge `e`: the next bit, or the frame's end and the
    /// next frame.
    fn tx_clock(&mut self, e: u64, out: &mut SerialReport) {
        let mut finished = None;
        let length = self.frame_bits();
        if let Some(shift) = &mut self.tx.shift {
            shift.bit += 1;
            if shift.bit >= length {
                finished = Some(shift.data);
            }
        }
        if let Some(data) = finished {
            self.tx.shift = None;
            let bits = self.data_bits();
            let data = data & ((1 << bits) - 1);
            out.events.push((
                e,
                format!("{} sent {}", self.unit.name, data_text(data, bits)),
            ));
            if self.mode() == Mode::Async {
                out.framing.push((0, self.framing()));
            }
        }
        if self.tx.shift.is_none() {
            if let Some(byte) = self.tx.buffer.take() {
                self.tx.phase = self.counter.count_until(e);
                let ninth = u16::from(self.b & TXB80 != 0) << 8;
                self.tx.shift = Some(Shift {
                    data: u16::from(byte) | ninth,
                    bit: 0,
                });
            } else if finished.is_some() {
                self.tx.txc = true;
            }
        }
        self.drive_txd(e, out);
    }

    /// TXD from edge `e`: the bit on the line, or high (idle) while TXEN0 is set or a
    /// frame is on its way; else given back to the port (§20.6.5).
    fn drive_txd(&mut self, e: u64, out: &mut SerialReport) {
        let busy = self.tx.shift.is_some() || self.tx.buffer.is_some();
        if self.b & TXEN0 == 0 && !busy {
            if self.tx.driving {
                self.tx.driving = false;
                out.pins.push((e, self.unit.txd, Override::default()));
            }
            return;
        }
        let level = match self.tx.shift {
            None => true,
            Some(_) if self.mode() == Mode::Mspim => self.tx.spi_level,
            Some(s) => self.bit_level(s.data, s.bit),
        };
        if !self.tx.driving || level != self.tx.level {
            self.tx.driving = true;
            self.tx.level = level;
            // Table 14-11: TXEN0 makes PD1 an output of TXD, without a pull-up.
            let txd = Override {
                direction: Some(true),
                level: Some(level),
                pull_up: Some(false),
            };
            out.pins.push((e, self.unit.txd, txd));
        }
    }

    /// A warning that `register` was written during a frame.
    fn during_a_frame(register: &'static str) -> SerialWarning {
        SerialWarning {
            register,
            what: "during a frame: the datasheet says a change of the rate or the frame \
                   format corrupts the frames on their way (§20.4, §20.11.5); SimF uses the \
                   new setting at once",
        }
    }

    /// The frame size UCSZ02 (`b`) and UCSZ01:0 (`c`) select, if not reserved.
    fn check_size(b: u8, c: u8) -> Result<(), Fault> {
        let size = (b & UCSZ02) | (c & UCSZ0) >> 1;
        if (4..=6).contains(&size) {
            return Err(Fault::Reserved(format!(
                "the reserved UCSZ0 value {size:03b} (UCSZ02 in UCSR0B, UCSZ01:0 in UCSR0C; \
                 Table 20-11)"
            )));
        }
        Ok(())
    }

    /// A store of `value` (the bits of `mask`) to `address` by an instruction ending at
    /// edge `edge`; it has been brought up to it.
    pub(crate) fn write(
        &mut self,
        address: u16,
        value: u8,
        mask: u8,
        edge: u64,
        inputs: &impl Inputs,
        out: &mut SerialReport,
    ) -> Result<(), Fault> {
        let register = self.unit.register(address);
        let address = address - self.unit.base + UCSR0A;
        let merged = |old: u8, bits: u8| old & !(mask & bits) | value & mask & bits;
        match address {
            UCSR0A => {
                // TXC0 is cleared by writing 1; U2X0 and MPCM0 are stored; the others
                // are read-only (§20.11.2).
                if value & mask & TXC0 != 0 {
                    self.tx.txc = false;
                }
                let a = merged(self.a, U2X0 | MPCM0);
                if (a ^ self.a) & U2X0 != 0 {
                    if self.in_frame() {
                        out.warnings.push(Self::during_a_frame(register));
                    }
                    self.resample(edge, a & U2X0 != 0);
                }
                self.a = a;
            }
            UCSR0B => {
                let b = merged(self.b, !RXB80);
                if self.mode() != Mode::Mspim {
                    Self::check_size(b, self.c)?;
                }
                if (b ^ self.b) & UCSZ02 != 0 && self.in_frame() {
                    out.warnings.push(Self::during_a_frame(register));
                }
                let was = self.b;
                self.b = b;
                self.drive_txd(edge, out);
                if (was ^ b) & RXEN0 != 0 {
                    self.enable_receiver(b & RXEN0 != 0, edge, inputs, out);
                }
            }
            UCSR0C => {
                let c = merged(self.c, 0xff);
                if c & UMSEL0 == 0x80 {
                    return Err(Fault::Reserved(
                        "the reserved UMSEL0 value 10 in UCSR0C (Table 20-8)".into(),
                    ));
                }
                // In Master SPI mode UPM0 and UCSZ0 are not there (§21.8.4).
                if c & UMSEL0 != UMSEL0 {
                    if c & UPM0 == 0x10 {
                        return Err(Fault::Reserved(
                            "the reserved UPM0 value 01 in UCSR0C (Table 20-9)".into(),
                        ));
                    }
                    Self::check_size(self.b, c)?;
                }
                if c != self.c && self.in_frame() {
                    out.warnings.push(Self::during_a_frame(register));
                }
                let before = self.mode();
                self.c = c;
                self.change_mode(before, edge, inputs, out);
            }
            UBRR0L => {
                self.ubrr = self.ubrr & 0xf00 | u16::from(merged(self.ubrr as u8, 0xff));
                if self.in_frame() {
                    out.warnings.push(Self::during_a_frame(register));
                }
                // The counter's ticks are counted from the restart: a frame being
                // received keeps its place in its bit.
                let before = self.counter.count_until(edge) as i64;
                self.counter = BaudCounter::restart(edge, self.ubrr);
                self.tx.phase = 0;
                if let Rx::Frame { first, .. } = &mut self.rx.state {
                    *first -= before;
                }
            }
            UBRR0H => {
                let high = merged((self.ubrr >> 8) as u8, 0x0f);
                let ubrr = self.ubrr & 0xff | u16::from(high) << 8;
                if ubrr != self.ubrr {
                    if self.in_frame() {
                        out.warnings.push(Self::during_a_frame(register));
                    }
                    self.ubrr = ubrr;
                    self.counter.reload_after(edge, ubrr);
                }
            }
            _ => self.write_udr0(merged(0, 0xff), edge, out),
        }
        Ok(())
    }

    /// U2X0 becomes `double` at edge `edge`: a frame being received keeps its place in
    /// its bit, in proportion (the datasheet only says the frame is corrupted).
    fn resample(&mut self, edge: u64, double: bool) {
        let now = self.counter.count_until(edge) as i64;
        let (old, _) = self.rx_samples();
        let new = if double { 8 } else { 16 };
        if let Rx::Frame { first, bit, .. } = &mut self.rx.state {
            let into = now - *first - old * i64::from(*bit);
            *first = now - new * i64::from(*bit) - into * new / old;
        }
    }

    /// RXEN0 becomes `on` at edge `edge` (§20.7.6, Table 14-11): on, RXD is an input
    /// (its pull-up still PORTD0's) and the receiver waits for a start bit, the line's
    /// level read from the latch before `edge`; off, the frame on its way is lost and the
    /// FIFO flushed at once, and PD0 is the port's again.
    fn enable_receiver(
        &mut self,
        on: bool,
        edge: u64,
        inputs: &impl Inputs,
        out: &mut SerialReport,
    ) {
        let start = self.rx_start(edge, inputs);
        let rx = &mut self.rx;
        if on {
            rx.state = start;
            let input = Override {
                direction: Some(false),
                level: None,
                pull_up: None,
            };
            out.pins.push((edge, self.unit.rxd, input));
        } else {
            rx.state = Rx::Off;
            rx.fifo.clear();
            rx.waiting = None;
            rx.overrun = false;
            out.pins.push((edge, self.unit.rxd, Override::default()));
        }
    }

    /// A store to UDR0 ending at edge `edge`: into the transmit buffer, if it is empty
    /// and the transmitter on; in Master SPI mode straight into an empty shift register.
    fn write_udr0(&mut self, value: u8, edge: u64, out: &mut SerialReport) {
        let mspim = self.mode() == Mode::Mspim;
        if mspim && self.b & TXEN0 != 0 && !self.xck_output {
            out.warnings.push(SerialWarning {
                register: self.unit.registers[5],
                what: if self.unit.xck == Pin::d(4) {
                    "with DDRD4 = 0 in Master SPI mode: \"DDR_XCKn must therefore be set to \
                     one (i.e. as output) for the USART in MSPIM to operate correctly\" \
                     (§21.3); SimF runs the transfer, with no clock on PD4"
                } else {
                    "with its clock pin XCKn an input (DDRx) in Master SPI mode: the \
                     datasheet says that it must be an output for the USART to operate \
                     correctly in this mode; SimF runs the transfer, with no clock on the \
                     pin"
                },
            });
        }
        if mspim && self.b & TXEN0 != 0 && self.tx.shift.is_none() && self.tx.buffer.is_none() {
            self.spi_load(value, false);
            self.drive_txd(edge, out);
        } else if self.b & TXEN0 == 0 {
            out.warnings.push(SerialWarning {
                register: self.unit.registers[5],
                what: "while TXEN0 was 0: the transmitter takes data only when it is enabled \
                       (§20.11.1); SimF ignores the byte",
            });
        } else if self.tx.buffer.is_some() {
            out.warnings.push(SerialWarning {
                register: self.unit.registers[5],
                what: "while UDRE0 was 0: \"Data written to UDRn when the UDREn Flag is not \
                       set, will be ignored by the USART Transmitter\" (§20.11.1)",
            });
        } else {
            self.tx.buffer = Some(value);
        }
    }

    /// Its register at `address` as an instruction starting at edge `edge` reads it; it
    /// has been brought up to it. Reading UDR0 takes the FIFO's first frame, and a frame
    /// waiting in the shift register moves in.
    #[inline]
    pub(crate) fn read(&mut self, address: u16, edge: u64, out: &mut SerialReport) -> u8 {
        if address - self.unit.base + UCSR0A != UDR0 {
            return self.peek(address, edge);
        }
        if let Some(frame) = self.rx.fifo.pop_front() {
            self.rx.last = frame.data as u8;
            if let Some(waiting) = self.rx.waiting.take() {
                self.move_to_fifo(waiting, edge, out);
            }
        }
        self.rx.last
    }

    /// Its register at `address`, without side effects.
    pub(crate) fn peek(&self, address: u16, _edge: u64) -> u8 {
        let front = self.rx.fifo.front();
        match address - self.unit.base + UCSR0A {
            UCSR0A => {
                let udre = if self.tx.buffer.is_none() { UDRE0 } else { 0 };
                let txc = if self.tx.txc { TXC0 } else { 0 };
                let rx = front.map_or(0, |f| {
                    let flag = |set: bool, bit: u8| if set { bit } else { 0 };
                    RXC0 | flag(f.fe, FE0) | flag(f.dor, DOR0) | flag(f.upe, UPE0)
                });
                rx | txc | udre | self.a & (U2X0 | MPCM0)
            }
            UCSR0B => {
                let rxb8 = front.is_some_and(|f| f.data & 0x100 != 0);
                self.b & !RXB80 | if rxb8 { RXB80 } else { 0 }
            }
            UCSR0C => self.c,
            UBRR0L => self.ubrr as u8,
            UBRR0H => (self.ubrr >> 8) as u8,
            _ => front.map_or(self.rx.last, |f| f.data as u8),
        }
    }

    /// The interrupts it requests, bit k for vector k: RXC0, UDRE0 and TXC0 while
    /// enabled (§20.11.3).
    pub(crate) fn requests(&self) -> u64 {
        if self.b & (RXCIE0 | UDRIE0 | TXCIE0) == 0 {
            return 0;
        }
        let [received, empty, sent] = self.unit.vectors;
        let mut requests = 0;
        if self.b & RXCIE0 != 0 && !self.rx.fifo.is_empty() {
            requests |= 1 << received;
        }
        if self.b & UDRIE0 != 0 && self.tx.buffer.is_none() {
            requests |= 1 << empty;
        }
        if self.b & TXCIE0 != 0 && self.tx.txc {
            requests |= 1 << sent;
        }
        requests
    }

    /// The core enters `vector`: TXC0 "is automatically cleared when a transmit complete
    /// interrupt is executed" (§20.11.2).
    #[inline]
    pub(crate) fn enter(&mut self, vector: usize) {
        if vector == self.unit.vectors[2] {
            self.tx.txc = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_sent_text_reads_back_as_its_data() {
        for bits in 5..=9 {
            for data in 0..(1u16 << bits) {
                let words = format!("USART0 sent {}", data_text(data, bits));
                assert_eq!(usart_sent(&words), Some(("", data)), "{words}");
                let named = format!("X12:chip {words}");
                assert_eq!(usart_sent(&named), Some(("X12:chip", data)), "{named}");
            }
        }
    }

    #[test]
    fn every_received_text_reads_back_as_its_data() {
        for bits in 5..=9 {
            for data in 0..(1u16 << bits) {
                let words = format!("USART0 received {}", data_text(data, bits));
                assert_eq!(usart_received(&words), Some(("", data)), "{words}");
                assert_eq!(usart_sent(&words), None, "{words}");
                let named = format!("X12:chip {words} (frame error)");
                assert_eq!(usart_received(&named), Some(("X12:chip", data)), "{named}");
            }
        }
        for words in [
            "X1:chip USART0 sent 0x41 'A'",
            "USART0 received 0x",
            "USART0 received 0x1234",
            "",
        ] {
            assert_eq!(usart_received(words), None, "{words}");
        }
    }

    #[test]
    fn other_events_are_not_sent_data() {
        for words in [
            "USART0 received 0x41 'A'",
            "X1:chip USART0 received 0x41 'A'",
            "X1:chip SPI master sent 0x3c, received 0xa5",
            "USART0 sent 0x",
            "USART0 sent 0x4",
            "USART0 sent 0x1234",
            "X1:chip USART0 frame error",
            "",
        ] {
            assert_eq!(usart_sent(words), None, "{words}");
        }
    }
}
