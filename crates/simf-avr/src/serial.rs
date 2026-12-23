//! The serial interfaces: USART0 (DS40002061B §20, and §21 as an SPI master), SPI
//! (§19) and TWI (§22), and what the core asks of them.
//!
//! As the timers, they are brought up to date lazily: only when the core reaches the
//! tick of their next event ([`Serial::next_event`]), when a register of theirs is
//! accessed, and while the chip sleeps. Bringing them up to date reports what the core
//! must act on (a [`SerialReport`]): the pins they take over or give back, and what they
//! did. Their registers' stores take effect at the end of the instruction (the core's
//! `io_writes`), and their flags are theirs: [`Serial::requests`] says which interrupts
//! they request. They count the CPU clock's edges, as the timers count the I/O clock's:
//! a change of CLKPR moves the ticks of the edges, not the edges.

use simf_mcu::Framing;

use crate::port::{Override, Pin, Ticks};
use crate::spi::{self, Spi};
use crate::twi::{self, Twi};
use crate::usart::{self, Usart};

/// The pins the serial interfaces read, as the port's synchronizer gives them: a sample
/// taken at CPU clock edge `e` reads the level latched at the falling edge before `e`,
/// as an instruction starting at `e` reads PINx (§14.2.4; the 7f plan's ruling C3).
pub(crate) trait Inputs {
    /// The tick of the latch that a sample at CPU clock edge `edge` reads.
    fn latch(&self, edge: u64) -> Ticks;
    /// `pin`'s level at latch tick `latch`.
    fn level(&self, pin: Pin, latch: Ticks) -> bool;
    /// The first tick at or after `from` at which `pin`'s level may change.
    fn next_change(&self, pin: Pin, from: Ticks) -> Option<Ticks>;
    /// The first CPU clock edge whose sample reads a latch at or after tick `t`.
    fn first_edge_reading(&self, t: Ticks) -> u64;
}

/// The interrupt vectors of the serial interfaces (Table 12-6): SPI's transfer
/// complete, USART0's receive complete, data register empty and transmit complete, and
/// TWI's. Numbered from 0 at the reset vector, as the core numbers them (vector k at
/// word 2k): Table 12-6's "Vec No." counts from 1 (SPI_STC is its 18, at 0x0022).
pub(crate) const SPI_STC: usize = 17;
pub(crate) const USART_RX: usize = 18;
pub(crate) const USART_UDRE: usize = 19;
pub(crate) const USART_TX: usize = 20;
pub(crate) const TWI: usize = 24;

/// Whether a vector is one of theirs.
pub(crate) fn is_vector(vector: usize) -> bool {
    matches!(vector, SPI_STC | USART_RX | USART_UDRE | USART_TX | TWI)
}

/// A pin a peripheral follows through the synchronizer and reacts to (an SPI slave's SS
/// and SCK, say): the level it last saw, read up to latch tick `seen`. An edge is seen
/// at the first CPU clock edge whose latch reads the new level; a change undone before
/// a latch is not seen.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Watch {
    pub(crate) level: bool,
    seen: Ticks,
}

impl Watch {
    /// Starts following `pin` at CPU clock edge `edge`, from the level latched before it.
    pub(crate) fn start(pin: Pin, edge: u64, inputs: &impl Inputs) -> Self {
        let seen = inputs.latch(edge);
        Self {
            level: inputs.level(pin, seen),
            seen,
        }
    }

    /// The next CPU clock edge at which `pin` is seen at another level, with the level;
    /// changes nothing.
    pub(crate) fn peek(&self, pin: Pin, inputs: &impl Inputs) -> Option<(u64, bool)> {
        let mut from = self.seen + 1;
        loop {
            let t = inputs.next_change(pin, from)?;
            let edge = inputs.first_edge_reading(t);
            let latch = inputs.latch(edge);
            let level = inputs.level(pin, latch);
            if level != self.level {
                return Some((edge, level));
            }
            from = latch + 1;
        }
    }

    /// The pin is seen at `level` from edge `edge` (as [`Watch::peek`] gave it).
    pub(crate) fn take(&mut self, edge: u64, level: bool, inputs: &impl Inputs) {
        self.seen = inputs.latch(edge);
        self.level = level;
    }

    /// Nothing new is seen on the pin by edge `until` (its next change is seen later):
    /// it is read up to there.
    pub(crate) fn pass(&mut self, until: u64, inputs: &impl Inputs) {
        self.seen = self.seen.max(inputs.latch(until));
    }
}

/// A write the datasheet says corrupts or loses data, which SimF carries out all the
/// same: the register, and the end of a sentence "the program wrote {register} ...".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SerialWarning {
    pub(crate) register: &'static str,
    pub(crate) what: &'static str,
}

/// What a store to a serial interface's register may not do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Fault {
    /// Set a reserved value.
    Reserved(String),
}

/// What bringing the serial interfaces up to date did that the core must act on: their
/// pins' overrides from their CPU clock edges on, in time order per pin; what they did
/// for the simulation's events (a byte sent, say), each at its edge; and the warnings of
/// a store.
#[derive(Debug, Default)]
pub(crate) struct SerialReport {
    pub(crate) pins: Vec<(u64, Pin, Override)>,
    pub(crate) events: Vec<(u64, String)>,
    /// How USART0 sent the bytes of `events`, if it did, asynchronously: with its rate in
    /// bits a CPU clock cycle.
    pub(crate) framing: Option<Framing>,
    pub(crate) warnings: Vec<SerialWarning>,
    /// What a pin did from outside that the datasheet does not allow (a clock too
    /// fast), with the datasheet's words: the step returns it as an error.
    pub(crate) forbidden: Option<String>,
    /// Registers read or written while PRR stopped their interface: (register,
    /// interface).
    pub(crate) frozen: Vec<(&'static str, &'static str)>,
}

/// PRR's bits for USART0, SPI and TWI (§10.11.3), in the order of [`Serial::frozen_at`].
const PRUSART0: u8 = 0x02;
const PRSPI: u8 = 0x04;
const PRTWI: u8 = 0x80;
const POWER: [u8; 3] = [PRUSART0, PRSPI, PRTWI];

/// USART0, SPI and TWI.
#[derive(Debug, Clone, Default)]
pub(crate) struct Serial {
    usart: Usart,
    spi: Spi,
    twi: Twi,
    /// PRR's bits that stop them, and the CPU clock edge each stopped at.
    frozen: u8,
    frozen_at: [u64; 3],
}

impl Serial {
    /// Whether the register at data address `address` is one of theirs.
    pub(crate) fn owns(address: u16) -> bool {
        usart::owns(address) || spi::owns(address) || twi::owns(address)
    }

    /// Whether PRR stops USART0, SPI or TWI (by index of [`POWER`]).
    fn stopped(&self, k: usize) -> bool {
        self.frozen & POWER[k] != 0
    }

    /// The interface of the register at `address` and the register's name, if PRR
    /// stops it.
    fn stopped_register(&self, address: u16) -> Option<(&'static str, &'static str)> {
        if spi::owns(address) {
            self.stopped(1).then(|| (spi::name(address), "SPI"))
        } else if twi::owns(address) {
            self.stopped(2).then(|| (twi::name(address), "TWI"))
        } else {
            self.stopped(0).then(|| (usart::name(address), "USART0"))
        }
    }

    /// The CPU clock edge of their next event, if one is coming (a stopped one has
    /// none).
    pub(crate) fn next_event(&self) -> Option<u64> {
        [
            (!self.stopped(0))
                .then(|| self.usart.next_event())
                .flatten(),
            (!self.stopped(1)).then(|| self.spi.next_event()).flatten(),
            (!self.stopped(2)).then(|| self.twi.next_event()).flatten(),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    /// Whether one of them reads back pins it drives itself: the TWI (SDA and SCL are
    /// wired-AND), unless PRR stops it.
    pub(crate) fn reads_own_pins(&self) -> bool {
        !self.stopped(2) && self.twi.enabled()
    }

    /// The pins they read from outside now, as masks of ports B, C and D: they must be
    /// brought up to date before a port forgets such a pin's past. A stopped one reads
    /// none.
    pub(crate) fn input_pins(&self) -> [u8; 3] {
        let pins = |k: usize, mask: u8| if self.stopped(k) { 0 } else { mask };
        [
            pins(1, self.spi.input_pins()),
            pins(2, self.twi.input_pins()),
            pins(0, self.usart.input_pins()),
        ]
    }

    /// DDRB2 as they last heard of it.
    pub(crate) fn ss_output(&self) -> bool {
        self.spi.ss_output()
    }

    /// DDRB2 becomes `output` at CPU clock edge `edge` (they have been brought up to it):
    /// a master SPI whose SS is an input follows it.
    pub(crate) fn set_ss_output(
        &mut self,
        output: bool,
        edge: u64,
        inputs: &impl Inputs,
        out: &mut SerialReport,
    ) {
        self.spi.set_ss_output(output, edge, inputs, out);
    }

    /// DDRD4 as they last heard of it.
    pub(crate) fn xck_output(&self) -> bool {
        self.usart.xck_output()
    }

    /// DDRD4 becomes `output` at CPU clock edge `edge` (they have been brought up to it):
    /// XCK's direction tells USART0's synchronous master from its slave.
    pub(crate) fn set_xck_output(
        &mut self,
        output: bool,
        edge: u64,
        inputs: &impl Inputs,
        out: &mut SerialReport,
    ) {
        self.usart.set_xck_output(output, edge, inputs, out);
    }

    /// Brings them up to CPU clock edge `edge` (its tick included), reading every sample
    /// of their input pins up to it.
    pub(crate) fn catch_up(&mut self, edge: u64, inputs: &impl Inputs, out: &mut SerialReport) {
        if !self.stopped(0) {
            self.usart.catch_up(edge, inputs, out);
        }
        if !self.stopped(1) {
            self.spi.catch_up(edge, inputs, out);
        }
        if !self.stopped(2) {
            self.twi.catch_up(edge, inputs, out);
        }
    }

    /// A store to their register at `address`, the bits of `mask`, by an instruction
    /// ending at CPU clock edge `edge`; they have been brought up to it.
    pub(crate) fn write(
        &mut self,
        address: u16,
        value: u8,
        mask: u8,
        edge: u64,
        inputs: &impl Inputs,
        out: &mut SerialReport,
    ) -> Result<(), Fault> {
        if let Some(stopped) = self.stopped_register(address) {
            // "the I/O registers can not be read or written" (§10.9): ignored.
            out.frozen.push(stopped);
            return Ok(());
        }
        if spi::owns(address) {
            self.spi.write(address, value, mask, edge, inputs, out);
            return Ok(());
        }
        if twi::owns(address) {
            self.twi.write(address, value, mask, edge, inputs, out);
            return Ok(());
        }
        self.usart.write(address, value, mask, edge, inputs, out)
    }

    /// Their register at `address` as an instruction starting at CPU clock edge `edge`
    /// reads it, which may change their state (reading UDR0 takes a byte from the
    /// receive buffer; reading SPSR arms the clearing of SPIF); they have been brought
    /// up to it.
    pub(crate) fn read(&mut self, address: u16, edge: u64, out: &mut SerialReport) -> u8 {
        if let Some(stopped) = self.stopped_register(address) {
            // Read as 0 (the ruling, as a stopped timer's).
            out.frozen.push(stopped);
            return 0;
        }
        if spi::owns(address) {
            return self.spi.read(address);
        }
        if twi::owns(address) {
            return self.twi.peek(address);
        }
        self.usart.read(address, edge, out)
    }

    /// Their register at `address` at CPU clock edge `edge`, without side effects.
    pub(crate) fn peek(&self, address: u16, edge: u64) -> u8 {
        if self.stopped_register(address).is_some() {
            return 0;
        }
        if spi::owns(address) {
            return self.spi.peek(address);
        }
        if twi::owns(address) {
            return self.twi.peek(address);
        }
        self.usart.peek(address, edge)
    }

    /// Which of USART0, SPI and TWI (in that order, with their names) have work under
    /// way that does not wait for the program: a frame sent or received, a transfer. One
    /// PRR stops is not.
    pub(crate) fn busy_units(&self) -> [(&'static str, bool); 3] {
        [
            ("USART0", !self.stopped(0) && self.usart.busy()),
            ("SPI", !self.stopped(1) && self.spi.busy()),
            ("TWI", !self.stopped(2) && self.twi.transferring()),
        ]
    }

    /// The interrupts they request now, bit k for vector k.
    pub(crate) fn requests(&self) -> u32 {
        self.usart.requests() | self.spi.requests() | self.twi.requests()
    }

    /// The core enters `vector`, one of theirs: the flag the hardware clears then
    /// (SPIF, TXC0) is cleared.
    pub(crate) fn enter(&mut self, vector: usize) {
        self.usart.enter(vector);
        self.spi.enter(vector);
    }

    /// PRR's PRUSART0, PRSPI and PRTWI from CPU clock edge `edge` on (they have been
    /// brought up to it), as PRTIMn stops a timer (the 7f plan's ruling C15): a stopped
    /// interface stands still, its pins keep their levels, its flags stay (and are
    /// served); let go, it resumes where it stopped.
    pub(crate) fn set_power(&mut self, prr: u8, edge: u64, inputs: &impl Inputs) {
        for (k, bit) in POWER.into_iter().enumerate() {
            let was = self.frozen & bit != 0;
            let now = prr & bit != 0;
            if now && !was {
                self.frozen_at[k] = edge;
            } else if was && !now {
                let stopped = edge - self.frozen_at[k];
                match k {
                    0 => self.usart.thaw(stopped, edge, inputs),
                    1 => self.spi.thaw(stopped, edge, inputs),
                    _ => self.twi.thaw(stopped, edge, inputs),
                }
            }
        }
        self.frozen = prr & (PRUSART0 | PRSPI | PRTWI);
    }
}
