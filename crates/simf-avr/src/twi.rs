//! TWI (DS40002061B §22): master and slave on an open-drain bus, its bus watcher and
//! its registers.
//!
//! Its time is the CPU clock's edges. The rulings (the 7f plan, where the datasheet is
//! silent):
//! - SDA and SCL are followed through the synchronizer (as [`Watch`]es): an edge is
//!   seen at the first CPU clock edge whose latch reads it. START is SDA seen falling
//!   while SCL is seen high, STOP SDA seen rising; the bus is busy from a START to a
//!   STOP, and free when TWEN is set. The 50 ns spike filter and the slew-rate limiter
//!   are not modeled: the synchronizer stands in for them.
//! - Driving a line low makes the pin an output of 0; releasing it makes it an input
//!   whose pull-up is PORTCx·!PUD (Table 14-7).
//! - Master: P = 16 + 2·TWBR·4^TWPS cycles and H = P/2. Each half of SCL lasts H, counted
//!   from the cycle whose latch sees the SCL edge (on an ideal bus that is the cycle the
//!   chip moved it, so the period is P; a slow rise, a slave stretching SCL or another
//!   master lengthen it). SDA changes H/2 into a low half and is sampled, with the
//!   arbitration check, H/2 into a high half; another device pulling SCL low ends the
//!   high half at once (the wired-AND clock, §22.4).
//! - A START from a free bus: SDA falls at the end of the write; SCL H later, with
//!   TWINT and 0x08. On a busy bus it waits for the STOP, then H more. TWINT sets at the
//!   9th SCL falling edge and SCL is held low while it is set (§22.5.5). A repeated
//!   START releases SDA mid-low and pulls it low mid-high (0x10); a STOP pulls SDA low
//!   mid-low and releases it mid-high, then TWSTO clears and TWINT stays 0.
//! - A master losing arbitration releases both lines and follows the rest of the byte
//!   as a slave: 0x38 at its 9th falling edge, or 0x68/0x78/0xB0 if the address it
//!   received is its own or a general call (which it ACKs).
//! - Slave: the address matches TWAR's under TWAMR's mask; a general call (with TWGCE)
//!   is not masked. SDA is read at each SCL rising edge seen; the ACK is decided (TWEA
//!   read) and driven at the 8th falling edge seen and released at the 9th, where TWINT
//!   sets. A slave transmitter puts each bit on SDA as TWINT is cleared and after each
//!   falling edge seen. An SCL period under 16 CPU cycles seen by a slave is an error
//!   (Table 29-14: fCK > 16·fSCL).
//! - TWEA and TWIE act at once; TWSTA and TWSTO when TWINT is cleared, or at once when
//!   the TWI is idle with no TWINT pending. TWEN = 0 stops everything and releases the
//!   pins. TWDR written while TWINT = 0 is discarded and sets TWWC.
//! - A START or STOP inside a byte the chip takes part in is a bus error: 0x00 at once,
//!   the lines released. A STOP or repeated START between bytes while addressed as a
//!   slave receiver is 0xA0.
//! - That 0xA0 comes with SCL high, and a slave does not affect SCL's high period
//!   (§22.3.5): SCL is held from its next falling edge seen, if TWINT is still set then.
//!   (The datasheet says both that SCL "is held low", §22.5.5, and that its "low period
//!   is stretched", §22.9.2; held at once, the master would lose a clock pulse.)

use crate::model::TwiPins;
use crate::port::Override;
use crate::serial::{Inputs, SerialReport, Watch};

// Data addresses (Register Summary, p. 622).
pub(crate) const TWBR: u16 = 0xb8;
pub(crate) const TWSR: u16 = 0xb9;
pub(crate) const TWAR: u16 = 0xba;
pub(crate) const TWDR: u16 = 0xbb;
pub(crate) const TWCR: u16 = 0xbc;
pub(crate) const TWAMR: u16 = 0xbd;

// TWCR (§22.9.2).
const TWINT: u8 = 0x80;
const TWEA: u8 = 0x40;
const TWSTA: u8 = 0x20;
const TWSTO: u8 = 0x10;
const TWWC: u8 = 0x08;
const TWEN: u8 = 0x04;
const TWIE: u8 = 0x01;
/// TWCR's bits a write stores.
const STORED: u8 = TWEA | TWSTA | TWSTO | TWEN | TWIE;

/// "No relevant state information available" (Table 22-6).
const IDLE: u8 = 0xf8;

/// Whether `address` is one of TWI's registers.
#[inline]
pub(crate) fn owns(address: u16) -> bool {
    (TWBR..=TWAMR).contains(&address)
}

/// The register at `address`, by name.
#[inline]
pub(crate) fn name(address: u16) -> &'static str {
    match address {
        TWBR => "TWBR",
        TWSR => "TWSR",
        TWAR => "TWAR",
        TWDR => "TWDR",
        TWCR => "TWCR",
        _ => "TWAMR",
    }
}

/// A status code's words in Tables 22-2 to 22-6.
fn words(status: u8) -> &'static str {
    match status {
        0x08 => "A START condition has been transmitted",
        0x10 => "A repeated START condition has been transmitted",
        0x18 => "SLA+W has been transmitted; ACK has been received",
        0x20 => "SLA+W has been transmitted; NOT ACK has been received",
        0x28 => "Data byte has been transmitted; ACK has been received",
        0x30 => "Data byte has been transmitted; NOT ACK has been received",
        0x38 => "Arbitration lost in SLA+R/W or data bytes",
        0x40 => "SLA+R has been transmitted; ACK has been received",
        0x48 => "SLA+R has been transmitted; NOT ACK has been received",
        0x50 => "Data byte has been received; ACK has been returned",
        0x58 => "Data byte has been received; NOT ACK has been returned",
        0x60 => "Own SLA+W has been received; ACK has been returned",
        0x68 => {
            "Arbitration lost in SLA+R/W as Master; own SLA+W has been received; ACK has \
             been returned"
        }
        0x70 => "General call address has been received; ACK has been returned",
        0x78 => {
            "Arbitration lost in SLA+R/W as Master; General call address has been received; \
             ACK has been returned"
        }
        0x80 => {
            "Previously addressed with own SLA+W; data has been received; ACK has been \
             returned"
        }
        0x88 => {
            "Previously addressed with own SLA+W; data has been received; NOT ACK has been \
             returned"
        }
        0x90 => {
            "Previously addressed with general call; data has been received; ACK has been \
             returned"
        }
        0x98 => {
            "Previously addressed with general call; data has been received; NOT ACK has \
             been returned"
        }
        0xa0 => {
            "A STOP condition or repeated START condition has been received while still \
             addressed as Slave"
        }
        0xa8 => "Own SLA+R has been received; ACK has been returned",
        0xb0 => {
            "Arbitration lost in SLA+R/W as Master; own SLA+R has been received; ACK has \
             been returned"
        }
        0xb8 => "Data byte in TWDR has been transmitted; ACK has been received",
        0xc0 => "Data byte in TWDR has been transmitted; NOT ACK has been received",
        0xc8 => {
            "Last data byte in TWDR has been transmitted (TWEA = \"0\"); ACK has been \
             received"
        }
        _ => "Bus error due to an illegal START or STOP condition",
    }
}

/// An address byte as an event shows it.
fn address_text(byte: u8) -> String {
    let way = if byte & 1 != 0 { "read" } else { "write" };
    format!(" (address 0x{:02x} {way})", byte >> 1)
}

/// What a master does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    /// A START: SDA falls, SCL H later: 0x08.
    Start,
    /// A repeated START: SDA released mid-low, pulled low mid-high, SCL low: 0x10.
    Repeated,
    /// A STOP, then a START when `then_start`.
    Stop { then_start: bool },
    /// A byte, an address (SLA+R/W) or data, sent or received.
    Byte { address: bool, receive: bool },
}

/// Where a master is in its SCL period.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// A START waiting for the bus to be free.
    Waiting,
    /// A START waiting H from cycle `from` (the STOP seen) before SDA falls.
    Delay { from: u64 },
    /// SCL's low half from cycle `from`.
    Low { from: u64 },
    /// SCL released, until it is seen high.
    Rise,
    /// SCL's high half from cycle `from`.
    High { from: u64 },
}

/// A master's operation under way.
#[derive(Debug, Clone, Copy)]
struct Master {
    op: Op,
    phase: Phase,
    /// Whether the half's middle action is done.
    mid: bool,
    /// The bit of a byte (0 to 7, 8: the ACK bit).
    bit: u32,
    out: u8,
    received: u8,
    /// A byte received: whether to ACK it; a byte sent: whether it was ACKed.
    ack: bool,
}

impl Master {
    fn new(op: Op, phase: Phase) -> Self {
        Self {
            op,
            phase,
            mid: false,
            bit: 0,
            out: 0,
            received: 0,
            ack: false,
        }
    }
}

/// What the slave side is following.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// Not taking part: waiting for a START.
    Ignore,
    /// An address byte after a START; `lost`: this chip lost arbitration in it.
    Address { lost: bool },
    /// Data received as an addressed slave (`general`: after a general call).
    Receive { general: bool },
    /// Data sent as an addressed slave; `last`: TWEA was 0 (the last byte).
    Send { last: bool },
    /// A data byte in which this chip, a master, lost arbitration.
    Lost,
}

/// The slave side's byte: the SCL rising and falling edges seen in it (1 to 9), the
/// bits read, the byte to send, the status an address will enter (decided at the 8th
/// falling edge), and the ACK (given by this chip as a receiver, by the master as a
/// transmitter).
#[derive(Debug, Clone, Copy)]
struct Follow {
    kind: Kind,
    rises: u32,
    falls: u32,
    value: u8,
    out: u8,
    answer: Option<u8>,
    ack: bool,
}

impl Follow {
    fn new(kind: Kind) -> Self {
        Self {
            kind,
            rises: 0,
            falls: 0,
            value: 0,
            out: 0,
            answer: None,
            ack: false,
        }
    }
}

/// TWI.
#[derive(Debug, Clone)]
pub(crate) struct Twi {
    pins: &'static TwiPins,
    /// Its interrupt vector.
    vector: usize,
    twbr: u8,
    twps: u8,
    twar: u8,
    twamr: u8,
    twdr: u8,
    /// TWCR's stored bits (TWEA, TWSTA, TWSTO, TWEN, TWIE), TWINT and TWWC.
    twcr: u8,
    twint: bool,
    twwc: bool,
    status: u8,
    sda: Watch,
    scl: Watch,
    busy: bool,
    /// Whether it pulls SDA and SCL low.
    low_sda: bool,
    low_scl: bool,
    shown: [Override; 2],
    master: Option<Master>,
    /// A master receiver (after SLA+R).
    reading: bool,
    follow: Follow,
    /// The CPU clock edge of the last SCL rising edge seen.
    last_rise: Option<u64>,
    /// The CPU clock edge where SDA or SCL is next seen to change, if known.
    due: Option<u64>,
}

impl Twi {
    /// As a reset leaves it, on `pins`, with the interrupt `vector`.
    pub(crate) fn new(pins: &'static TwiPins, vector: usize) -> Self {
        Self {
            pins,
            vector,
            twbr: 0,
            twps: 0,
            // Table B.1's reset values: TWAR 0xFE, TWDR 0xFF, TWSR 0xF8.
            twar: 0xfe,
            twamr: 0,
            twdr: 0xff,
            twcr: 0,
            twint: false,
            twwc: false,
            status: IDLE,
            sda: Watch::default(),
            scl: Watch::default(),
            busy: false,
            low_sda: false,
            low_scl: false,
            shown: [Override::default(); 2],
            master: None,
            reading: false,
            follow: Follow::new(Kind::Ignore),
            last_rise: None,
            due: None,
        }
    }
}

impl Twi {
    /// Whether TWEN is set: it drives and reads SDA and SCL.
    #[inline]
    pub(crate) fn enabled(&self) -> bool {
        self.twcr & TWEN != 0
    }

    /// Half the SCL period, H = (16 + 2·TWBR·4^TWPS)/2 cycles (§22.5.2, Table 22-7).
    fn half(&self) -> u64 {
        8 + u64::from(self.twbr) * (1 << (2 * self.twps))
    }

    /// PRR lets it go at edge `edge`, after it stood still for `stopped` edges (PRTWI): a
    /// master's half resumes where it was; what SDA and SCL did meanwhile is lost (they
    /// are followed from the latch before `edge`), but a master waiting for SCL to rise
    /// that finds it high takes the rise as seen at `edge`.
    pub(crate) fn thaw(&mut self, stopped: u64, edge: u64, inputs: &impl Inputs) {
        if let Some(m) = &mut self.master {
            m.phase = match m.phase {
                Phase::Delay { from } => Phase::Delay {
                    from: from + stopped,
                },
                Phase::Low { from } => Phase::Low {
                    from: from + stopped,
                },
                Phase::High { from } => Phase::High {
                    from: from + stopped,
                },
                other => other,
            };
        }
        self.last_rise = self.last_rise.map(|e| e + stopped);
        if self.enabled() {
            self.sda = Watch::start(self.pins.sda, edge, inputs);
            self.scl = Watch::start(self.pins.scl, edge, inputs);
            // A master waiting for its SCL to rise that finds it high: the rise counts
            // as seen at `edge` (else, unseen, it would wait for good).
            if let Some(m) = &mut self.master
                && m.phase == Phase::Rise
                && self.scl.level
            {
                m.phase = Phase::High { from: edge - 1 };
                m.mid = false;
            }
        }
        self.due = None;
    }

    /// The pins of port C it reads now, as a mask: SDA and SCL while enabled.
    #[inline]
    pub(crate) fn input_pins(&self) -> u8 {
        if self.enabled() {
            1 << self.pins.sda.bit | 1 << self.pins.scl.bit
        } else {
            0
        }
    }

    /// The CPU clock edge of a master's next action.
    fn master_action(&self) -> Option<u64> {
        let m = self.master?;
        let h = self.half();
        match m.phase {
            Phase::Delay { from } => Some(from + h),
            Phase::Low { from } | Phase::High { from } => {
                Some(from + if m.mid { h } else { h / 2 })
            }
            Phase::Waiting | Phase::Rise => None,
        }
    }

    /// The CPU clock edge of its next event: a master's next action, or the next edge
    /// seen on SDA or SCL.
    #[inline]
    pub(crate) fn next_event(&self) -> Option<u64> {
        [self.master_action(), self.due].into_iter().flatten().min()
    }

    /// Brings it up to CPU clock edge `until`: the edges seen on SDA and SCL and a
    /// master's actions, in time order (at one edge: SDA, SCL, then the action).
    pub(crate) fn catch_up(&mut self, until: u64, inputs: &impl Inputs, out: &mut SerialReport) {
        loop {
            if !self.enabled() {
                self.due = None;
                return;
            }
            let sda = self.sda.peek(self.pins.sda, inputs);
            let scl = self.scl.peek(self.pins.scl, inputs);
            let action = self.master_action();
            let mut next: Option<(u64, u8)> = None;
            for (which, at) in [(0, sda.map(|s| s.0)), (1, scl.map(|s| s.0)), (2, action)] {
                if let Some(at) = at
                    && next.is_none_or(|(e, _)| at < e)
                {
                    next = Some((at, which));
                }
            }
            match next {
                Some((e, 0)) if e <= until => {
                    let level = sda.is_some_and(|s| s.1);
                    self.sda.take(e, level, inputs);
                    self.sda_seen(e, level, out);
                }
                Some((e, 1)) if e <= until => {
                    let level = scl.is_some_and(|s| s.1);
                    self.scl.take(e, level, inputs);
                    if level {
                        self.scl_rose(e, inputs, out);
                    } else {
                        self.scl_fell(e, inputs, out);
                    }
                }
                Some((e, _)) if e <= until => self.act(e, inputs, out),
                _ => {
                    self.sda.pass(until, inputs);
                    self.scl.pass(until, inputs);
                    self.due = [sda, scl].into_iter().flatten().map(|s| s.0).min();
                    return;
                }
            }
        }
    }

    /// Whether it takes part in a transfer that goes on without the program: as a master
    /// or a slave, TWINT clear (with TWINT set it waits for the program).
    #[inline]
    pub(crate) fn transferring(&self) -> bool {
        !self.twint && (self.master.is_some() || self.follow.kind != Kind::Ignore)
    }

    /// Whether it takes part in a byte under way, a whole bit of it passed (a START or
    /// STOP now is a bus error; one in a byte's first SCL high is where they belong).
    fn in_byte(&self) -> bool {
        let master = matches!(
            self.master,
            Some(Master {
                op: Op::Byte { .. },
                ..
            })
        );
        let slave = self.follow.kind != Kind::Ignore && self.follow.falls >= 1;
        master || slave
    }

    /// Whether it is addressed as a slave receiver between bytes.
    fn addressed_between_bytes(&self) -> bool {
        matches!(self.follow.kind, Kind::Receive { .. }) && self.follow.falls == 0
    }

    /// SDA is seen at `level` from edge `e`: with SCL high, a START or a STOP.
    fn sda_seen(&mut self, e: u64, level: bool, out: &mut SerialReport) {
        if !self.scl.level {
            return;
        }
        if level {
            self.stop_seen(e, out);
        } else {
            self.start_seen(e, out);
        }
    }

    /// A START (or repeated START) seen at edge `e`.
    fn start_seen(&mut self, e: u64, out: &mut SerialReport) {
        self.busy = true;
        if let Some(m) = self.master
            && matches!(m.op, Op::Start | Op::Repeated)
            && m.phase != Phase::Waiting
        {
            // Its own.
            return;
        }
        if self.in_byte() {
            self.bus_error(e, out);
            return;
        }
        if self.addressed_between_bytes() {
            self.enter(0xa0, String::new(), e, out);
        }
        self.follow = Follow::new(Kind::Address { lost: false });
    }

    /// A STOP seen at edge `e`: the bus is free; a START waiting for it follows H later.
    fn stop_seen(&mut self, e: u64, out: &mut SerialReport) {
        self.busy = false;
        if let Some(m) = &mut self.master {
            if m.op == Op::Start && m.phase == Phase::Waiting {
                m.phase = Phase::Delay { from: e - 1 };
            }
            if matches!(m.op, Op::Stop { .. } | Op::Start) {
                self.follow = Follow::new(Kind::Ignore);
                return;
            }
        }
        if self.in_byte() {
            self.bus_error(e, out);
            return;
        }
        if self.addressed_between_bytes() {
            self.enter(0xa0, String::new(), e, out);
        }
        self.follow = Follow::new(Kind::Ignore);
    }

    /// SCL is seen rising at edge `e`.
    fn scl_rose(&mut self, e: u64, inputs: &impl Inputs, out: &mut SerialReport) {
        let clocking = self
            .master
            .is_some_and(|m| !matches!(m.phase, Phase::Waiting));
        if !clocking
            && let Some(before) = self.last_rise
            && e - before < 16
        {
            out.forbidden.get_or_insert_with(|| {
                format!(
                    "SCL's rising edges seen at CPU cycles {before} and {e}: a TWI slave \
                     needs a CPU clock over 16 times SCL's (Table 29-14: fCK > 16·fSCL)"
                )
            });
        }
        self.last_rise = Some(e);
        if clocking {
            if let Some(m) = &mut self.master
                && m.phase == Phase::Rise
            {
                m.phase = Phase::High { from: e - 1 };
                m.mid = false;
            }
            return;
        }
        let f = &mut self.follow;
        if f.kind == Kind::Ignore || f.rises >= 9 {
            return;
        }
        f.rises += 1;
        let bit = inputs.level(self.pins.sda, inputs.latch(e));
        if f.rises <= 8 {
            f.value = f.value << 1 | u8::from(bit);
        } else if matches!(f.kind, Kind::Send { .. }) {
            f.ack = !bit;
        }
    }

    /// SCL is seen falling at edge `e`.
    fn scl_fell(&mut self, e: u64, inputs: &impl Inputs, out: &mut SerialReport) {
        if let Some(m) = self.master
            && m.phase != Phase::Waiting
        {
            // Another device ends a master's high half (§22.4).
            if let Phase::High { .. } = m.phase {
                self.high_end(e, inputs, out);
            }
            return;
        }
        // 0xA0 came with SCL high and still waits for the program.
        if self.twint && self.status == 0xa0 {
            self.set_scl(true, e, out);
        }
        if self.follow.kind != Kind::Ignore && self.follow.rises > self.follow.falls {
            self.follow.falls += 1;
        }
        let f = self.follow;
        match (f.kind, f.rises) {
            (Kind::Ignore, _) => {}
            (_, 8) => self.eighth_fall(e, out),
            (_, 9) => self.ninth_fall(e, out),
            (Kind::Send { .. }, k @ 1..=7) => {
                let bit = f.out >> (7 - k) & 1 != 0;
                self.set_sda(!bit, e, out);
            }
            _ => {}
        }
    }

    /// The 8th falling edge of a byte the slave side follows: the ACK is decided and
    /// driven (TWEA read now), or SDA released for the master's.
    fn eighth_fall(&mut self, e: u64, out: &mut SerialReport) {
        let ea = self.twcr & TWEA != 0;
        let f = &mut self.follow;
        match f.kind {
            Kind::Address { lost } => {
                let address = f.value >> 1;
                let read = f.value & 1 != 0;
                let mask = !(self.twamr >> 1) & 0x7f;
                let own = (address ^ self.twar >> 1) & mask == 0;
                let general = address == 0 && !read && self.twar & 1 != 0;
                f.answer = if ea && (own || general) {
                    Some(match (general, read, lost) {
                        (true, _, false) => 0x70,
                        (true, _, true) => 0x78,
                        (false, false, false) => 0x60,
                        (false, false, true) => 0x68,
                        (false, true, false) => 0xa8,
                        (false, true, true) => 0xb0,
                    })
                } else {
                    None
                };
                if f.answer.is_some() {
                    self.set_sda(true, e, out);
                }
            }
            Kind::Receive { .. } => {
                f.ack = ea;
                if ea {
                    self.set_sda(true, e, out);
                }
            }
            Kind::Send { .. } => self.set_sda(false, e, out),
            Kind::Ignore | Kind::Lost => {}
        }
    }

    /// The 9th falling edge of a byte the slave side follows: its end.
    fn ninth_fall(&mut self, e: u64, out: &mut SerialReport) {
        let f = self.follow;
        self.set_sda(false, e, out);
        match f.kind {
            Kind::Address { lost } => match f.answer {
                Some(status) => {
                    self.twdr = f.value;
                    let text = if matches!(status, 0x70 | 0x78) {
                        address_text(0)
                    } else {
                        address_text(f.value)
                    };
                    self.follow = Follow::new(match status {
                        0x60 | 0x68 => Kind::Receive { general: false },
                        0x70 | 0x78 => Kind::Receive { general: true },
                        _ => Kind::Send { last: false },
                    });
                    self.enter(status, text, e, out);
                }
                None => {
                    self.follow = Follow::new(Kind::Ignore);
                    if lost {
                        self.enter(0x38, String::new(), e, out);
                    }
                }
            },
            Kind::Receive { general } => {
                self.twdr = f.value;
                let status = match (general, f.ack) {
                    (false, true) => 0x80,
                    (false, false) => 0x88,
                    (true, true) => 0x90,
                    (true, false) => 0x98,
                };
                self.follow.rises = 0;
                self.follow.falls = 0;
                self.follow.value = 0;
                self.enter(status, format!(" (data 0x{:02x})", f.value), e, out);
            }
            Kind::Send { last } => {
                let status = if !f.ack {
                    0xc0
                } else if last {
                    0xc8
                } else {
                    0xb8
                };
                self.follow.rises = 0;
                self.follow.falls = 0;
                self.enter(status, format!(" (data 0x{:02x})", f.out), e, out);
            }
            Kind::Lost => {
                self.follow = Follow::new(Kind::Ignore);
                self.enter(0x38, String::new(), e, out);
            }
            Kind::Ignore => {}
        }
    }

    /// A master's action at edge `e`.
    fn act(&mut self, e: u64, inputs: &impl Inputs, out: &mut SerialReport) {
        let Some(mut m) = self.master else {
            return;
        };
        match m.phase {
            Phase::Delay { .. } => {
                // The START, then SCL low H later.
                self.set_sda(true, e, out);
                m.phase = Phase::High { from: e };
                m.mid = true;
                self.master = Some(m);
            }
            Phase::Low { .. } if !m.mid => {
                m.mid = true;
                self.master = Some(m);
                let low = match m.op {
                    Op::Byte { receive, .. } => {
                        let one = if m.bit < 8 {
                            receive || m.out >> (7 - m.bit) & 1 != 0
                        } else {
                            !(receive && m.ack)
                        };
                        !one
                    }
                    Op::Stop { .. } => true,
                    Op::Repeated | Op::Start => false,
                };
                self.set_sda(low, e, out);
            }
            Phase::Low { .. } => {
                m.phase = Phase::Rise;
                m.mid = false;
                self.master = Some(m);
                self.set_scl(false, e, out);
            }
            Phase::High { .. } if !m.mid => {
                m.mid = true;
                self.master = Some(m);
                match m.op {
                    Op::Byte { .. } => self.sample(e, inputs, out),
                    Op::Repeated => self.set_sda(true, e, out),
                    Op::Stop { then_start } => {
                        // The STOP: TWSTO clears, TWINT stays 0 (§22.6).
                        self.set_sda(false, e, out);
                        self.twcr &= !TWSTO;
                        self.master = then_start.then(|| Master::new(Op::Start, Phase::Waiting));
                    }
                    Op::Start => {}
                }
            }
            Phase::High { .. } => self.high_end(e, inputs, out),
            Phase::Waiting | Phase::Rise => {}
        }
    }

    /// A master samples SDA at edge `e`, the middle of a byte's high half: a bit of the
    /// byte, the ACK, or arbitration lost (§22.4).
    fn sample(&mut self, e: u64, inputs: &impl Inputs, out: &mut SerialReport) {
        let Some(mut m) = self.master else {
            return;
        };
        let Op::Byte { address, receive } = m.op else {
            return;
        };
        let level = inputs.level(self.pins.sda, inputs.latch(e));
        if m.bit < 8 {
            let sent = m.out >> (7 - m.bit) & 1 != 0;
            m.received = m.received << 1 | u8::from(level);
            if !receive && sent && !level {
                // Lost: the rest of the byte as a slave.
                self.master = None;
                self.set_scl(false, e, out);
                self.set_sda(false, e, out);
                let mut f = Follow::new(if address {
                    Kind::Address { lost: true }
                } else {
                    Kind::Lost
                });
                f.rises = m.bit + 1;
                f.falls = m.bit;
                f.value = m.received;
                self.follow = f;
                return;
            }
        } else if !receive {
            m.ack = !level;
        }
        self.master = Some(m);
    }

    /// The end of a master's high half at edge `e`: SCL pulled low; a START or a byte's
    /// 9th bit ends with TWINT.
    fn high_end(&mut self, e: u64, inputs: &impl Inputs, out: &mut SerialReport) {
        let Some(mut m) = self.master else {
            return;
        };
        if !m.mid && matches!(m.op, Op::Byte { .. }) {
            self.sample(e, inputs, out);
            let Some(sampled) = self.master else {
                return;
            };
            m = sampled;
        }
        self.set_scl(true, e, out);
        match m.op {
            Op::Start => {
                self.master = None;
                self.enter(0x08, String::new(), e, out);
            }
            Op::Repeated => {
                self.master = None;
                self.enter(0x10, String::new(), e, out);
            }
            Op::Stop { .. } => {}
            Op::Byte { address, receive } => {
                m.bit += 1;
                if m.bit < 9 {
                    m.phase = Phase::Low { from: e };
                    m.mid = false;
                    self.master = Some(m);
                    return;
                }
                self.master = None;
                self.twdr = m.received;
                let (status, text) = if address {
                    self.reading = m.out & 1 != 0;
                    let status = match (self.reading, m.ack) {
                        (false, true) => 0x18,
                        (false, false) => 0x20,
                        (true, true) => 0x40,
                        (true, false) => 0x48,
                    };
                    (status, address_text(m.out))
                } else if receive {
                    let status = if m.ack { 0x50 } else { 0x58 };
                    (status, format!(" (data 0x{:02x})", m.received))
                } else {
                    let status = if m.ack { 0x28 } else { 0x30 };
                    (status, format!(" (data 0x{:02x})", m.out))
                };
                self.enter(status, text, e, out);
            }
        }
    }

    /// The TWI enters `status` at edge `e`: TWINT sets, SCL is held low (from its next
    /// falling edge if it is high now: see [`Self::scl_fell`]), and the event is given.
    /// A master's SCL is already low here; a bus error always comes with SCL high, and
    /// is not held.
    fn enter(&mut self, status: u8, detail: String, e: u64, out: &mut SerialReport) {
        self.status = status;
        self.twint = true;
        if !self.scl.level {
            self.set_scl(true, e, out);
        }
        out.events
            .push((e, format!("TWI 0x{status:02x}: {}{detail}", words(status))));
    }

    /// A bus error at edge `e` (§22.7.5): 0x00, the lines released.
    fn bus_error(&mut self, e: u64, out: &mut SerialReport) {
        self.master = None;
        self.follow = Follow::new(Kind::Ignore);
        self.set_sda(false, e, out);
        self.set_scl(false, e, out);
        self.enter(0x00, String::new(), e, out);
    }

    /// It pulls SDA low (or releases it) from edge `e`.
    fn set_sda(&mut self, low: bool, e: u64, out: &mut SerialReport) {
        self.low_sda = low;
        self.show_pins(e, out);
    }

    /// It pulls SCL low (or releases it) from edge `e`.
    fn set_scl(&mut self, low: bool, e: u64, out: &mut SerialReport) {
        self.low_scl = low;
        self.show_pins(e, out);
    }

    /// The pins' overrides from edge `e` (Table 14-7): with TWEN, a line pulled low is an
    /// output of 0 and a released one an input (its pull-up PORTCx·!PUD).
    fn show_pins(&mut self, e: u64, out: &mut SerialReport) {
        let pin = |low: bool| {
            if low {
                Override {
                    direction: Some(true),
                    level: Some(false),
                    pull_up: None,
                }
            } else {
                Override {
                    direction: Some(false),
                    level: None,
                    pull_up: None,
                }
            }
        };
        let wanted = if self.enabled() {
            [pin(self.low_sda), pin(self.low_scl)]
        } else {
            [Override::default(); 2]
        };
        for (k, (w, p)) in wanted
            .into_iter()
            .zip([self.pins.sda, self.pins.scl])
            .enumerate()
        {
            if self.shown[k] != w {
                self.shown[k] = w;
                out.pins.push((e, p, w));
            }
        }
    }

    /// A START asked for at edge `e`: at once on a free bus (SDA falls now), else after
    /// the next STOP.
    fn request_start(&mut self, e: u64, out: &mut SerialReport) {
        if self.busy {
            self.master = Some(Master::new(Op::Start, Phase::Waiting));
        } else {
            let mut m = Master::new(Op::Start, Phase::High { from: e });
            m.mid = true;
            self.master = Some(m);
            self.set_sda(true, e, out);
        }
    }

    /// A master starts a byte at edge `e` (SCL low, held since TWINT).
    fn start_byte(&mut self, e: u64, address: bool, receive: bool) {
        let mut m = Master::new(Op::Byte { address, receive }, Phase::Low { from: e });
        m.out = self.twdr;
        m.ack = receive && self.twcr & TWEA != 0;
        self.master = Some(m);
    }

    /// TWINT, set with status `was`, is cleared at edge `e`: what the TWI does next
    /// (Tables 22-2 to 22-6).
    fn resume(&mut self, was: u8, e: u64, out: &mut SerialReport) {
        let sta = self.twcr & TWSTA != 0;
        let sto = self.twcr & TWSTO != 0;
        match was {
            0x08 | 0x10 => self.start_byte(e, true, false),
            0x18 | 0x20 | 0x28 | 0x30 | 0x48 | 0x58 => {
                if sto {
                    self.master = Some(Master::new(
                        Op::Stop { then_start: sta },
                        Phase::Low { from: e },
                    ));
                } else if sta {
                    self.master = Some(Master::new(Op::Repeated, Phase::Low { from: e }));
                } else if matches!(was, 0x18 | 0x20 | 0x28 | 0x30) {
                    self.start_byte(e, false, false);
                } else {
                    // No row of Table 22-3 (the ruling): the bus is released.
                    self.release(e, out);
                }
            }
            0x38 => {
                self.release(e, out);
                if sta {
                    self.request_start(e, out);
                }
            }
            0x40 | 0x50 => self.start_byte(e, false, true),
            0x60 | 0x68 | 0x70 | 0x78 | 0x80 | 0x90 => self.set_scl(false, e, out),
            0xa8 | 0xb0 | 0xb8 => {
                let mut f = Follow::new(Kind::Send {
                    last: self.twcr & TWEA == 0,
                });
                f.out = self.twdr;
                self.follow = f;
                self.set_sda(self.twdr & 0x80 == 0, e, out);
                self.set_scl(false, e, out);
            }
            0x88 | 0x98 | 0xa0 | 0xc0 | 0xc8 => {
                if !matches!(self.follow.kind, Kind::Address { .. }) {
                    self.follow = Follow::new(Kind::Ignore);
                }
                self.set_scl(false, e, out);
                if sta {
                    self.request_start(e, out);
                }
            }
            0x00 => {
                if sto {
                    self.twcr &= !TWSTO;
                }
                self.release(e, out);
            }
            _ => {}
        }
    }

    /// Both lines released; not a master, not addressed.
    fn release(&mut self, e: u64, out: &mut SerialReport) {
        self.master = None;
        self.follow = Follow::new(Kind::Ignore);
        self.set_sda(false, e, out);
        self.set_scl(false, e, out);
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
    ) {
        let merged = |old: u8, bits: u8| old & !(mask & bits) | value & mask & bits;
        match address {
            TWBR => self.twbr = merged(self.twbr, 0xff),
            TWSR => self.twps = merged(self.twps, 0x03),
            TWAR => self.twar = merged(self.twar, 0xff),
            TWAMR => self.twamr = merged(self.twamr, 0xfe),
            TWDR => {
                if self.twint {
                    self.twdr = merged(self.twdr, 0xff);
                    self.twwc = false;
                } else {
                    self.twwc = true;
                }
            }
            _ => {
                let was_enabled = self.enabled();
                let clear = value & mask & TWINT != 0;
                self.twcr = merged(self.twcr, STORED);
                if !self.enabled() {
                    if clear {
                        self.twint = false;
                    }
                    if was_enabled {
                        // "all TWI transmissions are terminated" (§22.9.2).
                        self.master = None;
                        self.follow = Follow::new(Kind::Ignore);
                        self.low_sda = false;
                        self.low_scl = false;
                        self.busy = false;
                        self.due = None;
                        if !self.twint {
                            self.status = IDLE;
                        }
                    }
                    self.show_pins(edge, out);
                    return;
                }
                if !was_enabled {
                    self.sda = Watch::start(self.pins.sda, edge, inputs);
                    self.scl = Watch::start(self.pins.scl, edge, inputs);
                    self.busy = false;
                    self.last_rise = None;
                    self.follow = Follow::new(Kind::Ignore);
                }
                if clear && self.twint {
                    self.twint = false;
                    let was = self.status;
                    self.status = IDLE;
                    self.resume(was, edge, out);
                } else if !self.twint && self.master.is_none() && !self.in_byte() {
                    // Idle, with no TWINT pending: TWSTA and TWSTO act at once.
                    if self.twcr & TWSTA != 0 {
                        self.request_start(edge, out);
                    } else if self.twcr & TWSTO != 0 {
                        self.twcr &= !TWSTO;
                        self.release(edge, out);
                    }
                }
                self.show_pins(edge, out);
            }
        }
    }

    /// Its register at `address`.
    #[inline]
    pub(crate) fn peek(&self, address: u16) -> u8 {
        let flag = |set: bool, bit: u8| if set { bit } else { 0 };
        match address {
            TWBR => self.twbr,
            TWSR => self.status | self.twps,
            TWAR => self.twar,
            TWDR => self.twdr,
            TWAMR => self.twamr,
            TWCR => self.twcr | flag(self.twint, TWINT) | flag(self.twwc, TWWC),
            _ => 0,
        }
    }

    /// The interrupt it requests, bit k for vector k: TWINT while TWIE is set, "for as
    /// long as the TWINT Flag is high" (§22.9.2); the vector does not clear it.
    #[inline]
    pub(crate) fn requests(&self) -> u64 {
        if self.twcr & TWIE != 0 && self.twint {
            1 << self.vector
        } else {
            0
        }
    }
}
