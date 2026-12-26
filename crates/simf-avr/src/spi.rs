//! SPI (DS40002061B §19): master and slave, its one shift register and its registers.
//!
//! Its time is the CPU clock's edges. The rulings (the 7f plan, where the datasheet is
//! silent):
//! - Master: the clock divider (Table 19-5's N) restarts at the end of the SPDR write;
//!   SCK's 16 edges come every N/2 cycles from then, the first N/2 after it, leaving
//!   CPOL's level on the odd (leading) ones. SPIF sets at the 16th, the end of the 8th
//!   period, and the clock stops. MISO is read as PINx would read it at each sampling
//!   edge.
//! - The shift register is a ring (Figure 19-2): a bit shifts in at each sampling edge,
//!   and its outgoing bit (MSB, or LSB with DORD) is shown from each setup edge (Table
//!   19-2); a master with CPHA = 0 shows it from the moment a byte is written, and a
//!   slave from the moment SS falls, whatever CPHA (with CPHA = 1 its first SCK edge, a
//!   setup edge, shows it again). At SPIF it is copied to the receive buffer, which an overrun overwrites
//!   silently. A slave not given a new byte sends back the byte it last received.
//! - Slave: SS and SCK are followed through the synchronizer; an edge acts at the first
//!   CPU clock edge whose latch reads it, MOSI read at that latch; SPIF at the 8th
//!   sampling edge. SS high resets the logic: a partial byte is dropped, with no SPIF,
//!   and the byte to send comes back. SCK high or low for under two CPU cycles is an
//!   error (Table 29-13's 2·tck; §19.2's "longer than 2" would refuse fosc/4 masters).
//!   With SS high, MISO floats ("MISO tri-stated", §19.2).
//! - SPDR written during a transfer (a master's, or a slave's from the first edge of a
//!   byte) sets WCOL and is discarded; the transfer goes on. Reading SPSR with SPIF or
//!   WCOL set, then accessing SPDR, clears the flags read set (WCOL with SPIF, as
//!   §19.5.2 says); the vector clears SPIF.
//! - A master whose SS is an input sees it low (as a level, through the synchronizer):
//!   MSTR clears, SPIF sets, the transfer stops, and it is a selected slave.
//! - SPE = 0 stops a transfer without SPIF and gives the pins back; another change of
//!   SPCR or SPSR during a transfer is warned of and acts at once.

use crate::model::SpiPins;
use crate::port::{Override, Pin};
use crate::serial::{Inputs, SerialReport, SerialWarning, Watch};

// Data addresses (I/O 0x2C–0x2E, Register Summary).
pub(crate) const SPCR: u16 = 0x4c;
pub(crate) const SPSR: u16 = 0x4d;
pub(crate) const SPDR: u16 = 0x4e;

// SPCR (§19.5.1).
const SPIE: u8 = 0x80;
const SPE: u8 = 0x40;
const DORD: u8 = 0x20;
const MSTR: u8 = 0x10;
const CPOL: u8 = 0x08;
const CPHA: u8 = 0x04;
const SPR: u8 = 0x03;
// SPSR (§19.5.2).
const SPIF: u8 = 0x80;
const WCOL: u8 = 0x40;
const SPI2X: u8 = 0x01;

/// Whether `address` is one of SPI's registers.
#[inline]
pub(crate) fn owns(address: u16) -> bool {
    (SPCR..=SPDR).contains(&address)
}

/// The register at `address`, by name.
#[inline]
pub(crate) fn name(address: u16) -> &'static str {
    match address {
        SPCR => "SPCR",
        SPSR => "SPSR",
        _ => "SPDR",
    }
}

/// A master's transfer: the CPU clock edge of SCK's next edge, and the edges so far.
#[derive(Debug, Clone, Copy)]
struct Transfer {
    next: u64,
    edges: u32,
}

/// SPI.
#[derive(Debug, Clone)]
pub(crate) struct Spi {
    pins: &'static SpiPins,
    /// Its interrupt vector.
    vector: usize,
    spcr: u8,
    spi2x: bool,
    spif: bool,
    wcol: bool,
    /// The flags (SPSR's bits) a read of SPSR found set, which the next access to SPDR
    /// clears.
    armed: u8,
    /// The shift register, the receive buffer, and the byte the transfer under way
    /// started with.
    shift: u8,
    buffer: u8,
    sent: u8,
    /// The shift register's outgoing bit as shown on MOSI (master) or MISO (slave), and
    /// a master's SCK.
    out: bool,
    sck_level: bool,
    transfer: Option<Transfer>,
    /// A slave's state: SS seen low; a byte begun (its first edge seen); its bits read.
    selected: bool,
    started: bool,
    bits: u8,
    /// DDRB2 as the core last told it: SS an output (a master's general output).
    ss_output: bool,
    ss: Watch,
    sck: Watch,
    /// The CPU clock edge of the last SCK edge a slave saw.
    last_sck: Option<u64>,
    /// The CPU clock edge where a followed pin is next seen to change, if known.
    due: Option<u64>,
    /// The overrides of SS, MOSI, MISO and SCK as last given.
    shown: [Override; 4],
}

impl Spi {
    /// As a reset leaves it, on `pins`, with the interrupt `vector`.
    pub(crate) fn new(pins: &'static SpiPins, vector: usize) -> Self {
        Self {
            pins,
            vector,
            spcr: 0,
            spi2x: false,
            spif: false,
            wcol: false,
            armed: 0,
            shift: 0,
            buffer: 0,
            sent: 0,
            out: false,
            sck_level: false,
            transfer: None,
            selected: false,
            started: false,
            bits: 0,
            ss_output: false,
            ss: Watch::default(),
            sck: Watch::default(),
            last_sck: None,
            due: None,
            shown: [Override::default(); 4],
        }
    }

    fn enabled(&self) -> bool {
        self.spcr & SPE != 0
    }

    fn master(&self) -> bool {
        self.enabled() && self.spcr & MSTR != 0
    }

    /// Whether SS is followed: a slave's, or a master's that is an input.
    fn watches_ss(&self) -> bool {
        self.enabled() && (self.spcr & MSTR == 0 || !self.ss_output)
    }

    /// Whether a byte is on its way (a setting changed now would corrupt it).
    #[inline]
    pub(crate) fn busy(&self) -> bool {
        self.transfer.is_some() || self.started
    }

    /// Half a period of a master's SCK, in CPU cycles (Table 19-5).
    fn half(&self) -> u64 {
        let n = match (self.spi2x, self.spcr & SPR) {
            (false, 0) => 4,
            (false, 1) => 16,
            (false, 2) => 64,
            (false, _) => 128,
            (true, 0) => 2,
            (true, 1) => 8,
            (true, 2) => 32,
            (true, _) => 64,
        };
        n / 2
    }

    /// The shift register's outgoing bit: its MSB, or with DORD its LSB.
    fn out_bit(&self) -> bool {
        if self.spcr & DORD != 0 {
            self.shift & 1 != 0
        } else {
            self.shift & 0x80 != 0
        }
    }

    /// A bit shifts into the ring, at the end the outgoing bit leaves.
    fn shift_in(&mut self, bit: bool) {
        self.shift = if self.spcr & DORD != 0 {
            self.shift >> 1 | u8::from(bit) << 7
        } else {
            self.shift << 1 | u8::from(bit)
        };
    }

    /// The pins of port B it reads now, as a mask: a master's MISO, and SS if it is an
    /// input; a slave's SS, and SCK and MOSI while selected.
    #[inline]
    pub(crate) fn input_pins(&self) -> u8 {
        let bit = |p: Pin| 1 << p.bit;
        if !self.enabled() {
            0
        } else if self.master() {
            bit(self.pins.miso) | if self.ss_output { 0 } else { bit(self.pins.ss) }
        } else if self.selected {
            bit(self.pins.ss) | bit(self.pins.sck) | bit(self.pins.mosi)
        } else {
            bit(self.pins.ss)
        }
    }

    /// DDRB2, the last the core told it.
    #[inline]
    pub(crate) fn ss_output(&self) -> bool {
        self.ss_output
    }

    /// PRR lets it go at edge `edge`, after it stood still for `stopped` edges (PRSPI):
    /// a master's transfer resumes where it was; what SS and SCK did meanwhile is lost
    /// (they are followed from the latch before `edge`).
    #[inline]
    pub(crate) fn thaw(&mut self, stopped: u64, edge: u64, inputs: &impl Inputs) {
        if let Some(t) = &mut self.transfer {
            t.next += stopped;
        }
        self.last_sck = self.last_sck.map(|e| e + stopped);
        self.ss = Watch::start(self.pins.ss, edge, inputs);
        if self.selected {
            self.sck = Watch::start(self.pins.sck, edge, inputs);
        }
        self.due = None;
    }

    /// The CPU clock edge of its next event: a master's next SCK edge, or the next edge
    /// seen on a followed pin.
    #[inline]
    pub(crate) fn next_event(&self) -> Option<u64> {
        [self.transfer.map(|t| t.next), self.due]
            .into_iter()
            .flatten()
            .min()
    }

    /// Brings it up to CPU clock edge `until`: a master's SCK edges and the edges seen
    /// on SS (and a slave's SCK), in time order.
    pub(crate) fn catch_up(&mut self, until: u64, inputs: &impl Inputs, out: &mut SerialReport) {
        loop {
            let ss = if self.watches_ss() {
                self.ss.peek(self.pins.ss, inputs)
            } else {
                None
            };
            let sck = if self.enabled() && !self.master() && self.selected {
                self.sck.peek(self.pins.sck, inputs)
            } else {
                None
            };
            let edge = self.transfer.map(|t| t.next);
            let mut next: Option<(u64, u8)> = None;
            for (which, at) in [(0, ss.map(|s| s.0)), (1, sck.map(|s| s.0)), (2, edge)] {
                if let Some(at) = at
                    && next.is_none_or(|(e, _)| at < e)
                {
                    next = Some((at, which));
                }
            }
            match next {
                Some((e, 0)) if e <= until => {
                    let level = ss.is_some_and(|s| s.1);
                    self.ss.take(e, level, inputs);
                    self.ss_edge(e, level, inputs, out);
                }
                Some((e, 1)) if e <= until => {
                    let level = sck.is_some_and(|s| s.1);
                    self.sck.take(e, level, inputs);
                    self.sck_edge(e, level, inputs, out);
                }
                Some((e, _)) if e <= until => self.master_edge(e, inputs, out),
                _ => {
                    if self.watches_ss() {
                        self.ss.pass(until, inputs);
                    }
                    if self.selected && !self.master() {
                        self.sck.pass(until, inputs);
                    }
                    self.due = [ss, sck].into_iter().flatten().map(|s| s.0).min();
                    return;
                }
            }
        }
    }

    /// A master's SCK edge at CPU clock edge `e`.
    fn master_edge(&mut self, e: u64, inputs: &impl Inputs, out: &mut SerialReport) {
        let Some(mut t) = self.transfer else {
            return;
        };
        t.edges += 1;
        let leading = t.edges % 2 == 1;
        self.sck_level = leading != (self.spcr & CPOL != 0);
        if leading != (self.spcr & CPHA != 0) {
            let bit = inputs.level(self.pins.miso, inputs.latch(e));
            self.shift_in(bit);
        } else {
            self.out = self.out_bit();
        }
        if t.edges == 16 {
            self.transfer = None;
            self.complete(e, "master", out);
        } else {
            t.next = e + self.half();
            self.transfer = Some(t);
        }
        self.show_pins(e, out);
    }

    /// A byte is complete at edge `e`: the receive buffer takes it, SPIF sets.
    fn complete(&mut self, e: u64, who: &str, out: &mut SerialReport) {
        self.buffer = self.shift;
        self.spif = true;
        out.events.push((
            e,
            format!(
                "SPI {who} sent 0x{:02x}, received 0x{:02x}",
                self.sent, self.shift
            ),
        ));
    }

    /// SS is seen at `level` from edge `e`.
    fn ss_edge(&mut self, e: u64, level: bool, inputs: &impl Inputs, out: &mut SerialReport) {
        if self.master() {
            if !level {
                self.lose_master(e, inputs, out);
            }
            return;
        }
        if level {
            // "the SPI slave will immediately reset the send and receive logic, and drop
            // any partially received data in the Shift Register" (§19.3.1).
            if self.started {
                self.shift = self.sent;
            }
            self.selected = false;
            self.started = false;
            self.bits = 0;
        } else {
            self.select(e, inputs);
        }
        self.show_pins(e, out);
    }

    /// A slave is selected at edge `e`: it follows SCK from then.
    fn select(&mut self, e: u64, inputs: &impl Inputs) {
        self.selected = true;
        self.started = false;
        self.bits = 0;
        self.sck = Watch::start(self.pins.sck, e, inputs);
        self.last_sck = None;
        self.out = self.out_bit();
    }

    /// A master's SS, an input, is seen low at edge `e` (§19.3.2): MSTR clears, SPIF
    /// sets, the transfer stops; it is a slave, selected.
    fn lose_master(&mut self, e: u64, inputs: &impl Inputs, out: &mut SerialReport) {
        self.spcr &= !MSTR;
        self.spif = true;
        if self.transfer.take().is_some() {
            self.shift = self.sent;
        }
        self.select(e, inputs);
        self.show_pins(e, out);
    }

    /// A slave's SCK is seen at `level` from edge `e`.
    fn sck_edge(&mut self, e: u64, level: bool, inputs: &impl Inputs, out: &mut SerialReport) {
        if let Some(before) = self.last_sck
            && e - before < 2
        {
            out.forbidden.get_or_insert_with(|| {
                format!(
                    "SCK's edges seen at CPU cycles {before} and {e}: an SPI slave needs SCK \
                     high and low for at least two CPU cycles (Table 29-13)"
                )
            });
        }
        self.last_sck = Some(e);
        let leading = level != (self.spcr & CPOL != 0);
        if leading && !self.started {
            self.started = true;
            self.sent = self.shift;
        }
        if leading != (self.spcr & CPHA != 0) {
            let bit = inputs.level(self.pins.mosi, inputs.latch(e));
            self.shift_in(bit);
            self.bits += 1;
            if self.bits == 8 {
                self.complete(e, "slave", out);
                self.bits = 0;
                self.started = false;
            }
        } else {
            self.out = self.out_bit();
        }
        self.show_pins(e, out);
    }

    /// The pins' overrides from edge `e` (Table 19-1, Tables 14-4 and 14-5): a master
    /// drives SCK and MOSI's levels (their direction DDRB's) and takes MISO as an input;
    /// a slave takes SS, SCK and MOSI as inputs and drives MISO's level while selected
    /// (else MISO floats). The pull-ups stay PORTB's.
    fn show_pins(&mut self, e: u64, out: &mut SerialReport) {
        let input = Override {
            direction: Some(false),
            level: None,
            pull_up: None,
        };
        let level = |high: bool| Override {
            direction: None,
            level: Some(high),
            pull_up: None,
        };
        let wanted = if !self.enabled() {
            [Override::default(); 4]
        } else if self.master() {
            [
                Override::default(),
                level(self.out),
                input,
                level(self.sck_level),
            ]
        } else {
            let miso = if self.selected {
                level(self.out)
            } else {
                input
            };
            [input, input, miso, input]
        };
        let pins = [self.pins.ss, self.pins.mosi, self.pins.miso, self.pins.sck];
        for (k, w) in wanted.into_iter().enumerate() {
            if self.shown[k] != w {
                self.shown[k] = w;
                out.pins.push((e, pins[k], w));
            }
        }
    }

    /// A warning that `register` was written during a transfer.
    fn during_a_transfer(register: &'static str) -> SerialWarning {
        SerialWarning {
            register,
            what: "during a transfer, changing its mode or rate: the datasheet does not say \
                   what happens to the byte on its way (§19); SimF uses the new setting at once",
        }
    }

    /// An access to SPDR: the flags a read of SPSR found set are cleared (§19.5.2).
    fn access(&mut self) {
        if self.armed & WCOL != 0 {
            self.wcol = false;
            self.spif = false;
        }
        if self.armed & SPIF != 0 {
            self.spif = false;
        }
        self.armed = 0;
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
            SPCR => {
                let old = self.spcr;
                let new = merged(old, 0xff);
                let settings = MSTR | CPOL | CPHA | DORD | SPR;
                if self.busy() && new & SPE != 0 && (old ^ new) & settings != 0 {
                    out.warnings.push(Self::during_a_transfer("SPCR"));
                }
                let was_master = self.master();
                let was_enabled = self.enabled();
                self.spcr = new;
                if !self.enabled() {
                    // A transfer stops, without SPIF.
                    if self.busy() {
                        self.shift = self.sent;
                    }
                    self.transfer = None;
                    self.selected = false;
                    self.started = false;
                    self.bits = 0;
                    self.due = None;
                } else if !was_enabled || was_master != self.master() {
                    if self.busy() {
                        self.shift = self.sent;
                    }
                    self.transfer = None;
                    self.started = false;
                    self.bits = 0;
                    self.selected = false;
                    self.ss = Watch::start(self.pins.ss, edge, inputs);
                    if self.master() {
                        self.sck_level = self.spcr & CPOL != 0;
                        self.out = self.out_bit();
                        if !self.ss_output && !self.ss.level {
                            self.lose_master(edge, inputs, out);
                        }
                    } else if !self.ss.level {
                        self.select(edge, inputs);
                    }
                } else if self.master() && self.transfer.is_none() {
                    self.sck_level = self.spcr & CPOL != 0;
                }
                self.show_pins(edge, out);
            }
            SPSR => {
                let spi2x = merged(u8::from(self.spi2x), SPI2X) != 0;
                if spi2x != self.spi2x && self.busy() {
                    out.warnings.push(Self::during_a_transfer("SPSR"));
                }
                self.spi2x = spi2x;
            }
            _ => {
                let value = merged(0, 0xff);
                self.access();
                if (self.master() && self.transfer.is_some()) || (!self.master() && self.started) {
                    self.wcol = true;
                    return;
                }
                self.shift = value;
                if self.master() {
                    self.sent = value;
                    self.transfer = Some(Transfer {
                        next: edge + self.half(),
                        edges: 0,
                    });
                    if self.spcr & CPHA == 0 {
                        self.out = self.out_bit();
                    }
                } else if self.selected {
                    self.out = self.out_bit();
                }
                self.show_pins(edge, out);
            }
        }
    }

    /// Its register at `address` as an instruction reads it: reading SPSR with SPIF or
    /// WCOL set arms their clearing; reading SPDR is an access.
    #[inline]
    pub(crate) fn read(&mut self, address: u16) -> u8 {
        let value = self.peek(address);
        match address {
            SPSR => self.armed = value & (SPIF | WCOL),
            SPDR => self.access(),
            _ => {}
        }
        value
    }

    /// Its register at `address`, without side effects.
    #[inline]
    pub(crate) fn peek(&self, address: u16) -> u8 {
        let flag = |set: bool, bit: u8| if set { bit } else { 0 };
        match address {
            SPCR => self.spcr,
            SPSR => flag(self.spif, SPIF) | flag(self.wcol, WCOL) | flag(self.spi2x, SPI2X),
            _ => self.buffer,
        }
    }

    /// The interrupt it requests, bit k for vector k: SPIF while SPIE is set.
    #[inline]
    pub(crate) fn requests(&self) -> u64 {
        if self.spcr & SPIE != 0 && self.spif {
            1 << self.vector
        } else {
            0
        }
    }

    /// The core enters `vector`: SPIF "is cleared by hardware when executing the
    /// corresponding interrupt handling vector" (§19.5.2).
    #[inline]
    pub(crate) fn enter(&mut self, vector: usize) {
        if vector == self.vector {
            self.spif = false;
        }
    }

    /// DDRB2 becomes `output` at edge `edge`: a master whose SS becomes an input follows
    /// it from then.
    pub(crate) fn set_ss_output(
        &mut self,
        output: bool,
        edge: u64,
        inputs: &impl Inputs,
        out: &mut SerialReport,
    ) {
        self.ss_output = output;
        if self.master() && !output {
            self.ss = Watch::start(self.pins.ss, edge, inputs);
            if !self.ss.level {
                self.lose_master(edge, inputs, out);
            }
        }
    }
}
