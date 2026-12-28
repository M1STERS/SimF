//! The serial interfaces: the USARTs (DS40002061B §20, and §21 as an SPI master), SPI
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

use crate::model::{List, MAX_USARTS, Model};
use crate::port::{Override, Pin, Ticks};
use crate::spi::{self, Spi};
use crate::twi::{self, Twi};
use crate::usart::Usart;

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

/// The sooner of two events.
#[inline(always)]
pub(crate) fn sooner(a: Option<u64>, b: Option<u64>) -> Option<u64> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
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
#[derive(Debug, Clone, Default)]
pub(crate) struct SerialReport {
    pub(crate) pins: Vec<(u64, Pin, Override)>,
    pub(crate) events: Vec<(u64, String)>,
    /// How a USART sent the bytes of `events`, if it did, asynchronously, by its number:
    /// with its rate in bits a CPU clock cycle.
    pub(crate) framing: Vec<(usize, Framing)>,
    pub(crate) warnings: Vec<SerialWarning>,
    /// What a pin did from outside that the datasheet does not allow (a clock too
    /// fast), with the datasheet's words: the step returns it as an error.
    pub(crate) forbidden: Option<String>,
    /// Registers read or written while PRR stopped their interface: (register,
    /// interface, the interface's place in [`Serial::busy_units`]).
    pub(crate) frozen: Vec<(&'static str, &'static str, usize)>,
}

impl SerialReport {
    /// Whether it says nothing.
    #[inline]
    pub(crate) fn is_empty(&self) -> bool {
        self.pins.is_empty()
            && self.events.is_empty()
            && self.framing.is_empty()
            && self.warnings.is_empty()
            && self.forbidden.is_none()
            && self.frozen.is_empty()
    }
}

/// PRR's bits for SPI and TWI (§10.11.3); a USART's is in its [`Unit`](usart::Unit).
const PRSPI: u16 = 0x04;
const PRTWI: u16 = 0x80;

/// The USARTs, SPI and TWI.
#[derive(Debug, Clone)]
pub(crate) struct Serial<M: Model> {
    usarts: M::PerUsart<Usart>,
    spi: Spi,
    twi: Twi,
    /// PRR's bits that stop them, and the CPU clock edge each stopped at: the USARTs,
    /// SPI, TWI.
    frozen: u16,
    frozen_at: [u64; MAX_USARTS + 2],
    /// The CPU clock edge of the next event of each: the USARTs, SPI, TWI (`u64::MAX` if
    /// none is coming, or it is stopped). Kept as they change, so that those with nothing
    /// to do cost nothing.
    due: [u64; MAX_USARTS + 2],
}

/// The places of SPI and TWI after the USARTs.
const SPI: usize = MAX_USARTS;
const TWI: usize = MAX_USARTS + 1;

/// Some of them: bit k for the one at place k.
pub(crate) type Units = u8;
/// Every one of them.
pub(crate) const ALL_UNITS: Units = !0;

impl<M: Model> Serial<M> {
    /// As a reset leaves them.
    pub(crate) fn new() -> Self {
        Self {
            usarts: List::from_fn(|k| Usart::new(M::CHIP.usarts[k])),
            spi: Spi::new(M::CHIP.spi, M::CHIP.vectors.spi),
            twi: Twi::new(M::CHIP.twi, M::CHIP.vectors.twi),
            frozen: 0,
            frozen_at: [0; MAX_USARTS + 2],
            due: [u64::MAX; MAX_USARTS + 2],
        }
    }

    /// When the one at place `k` next acts, from its state.
    fn due_of(&self, k: usize) -> u64 {
        let next = match k {
            SPI if !self.spi_stopped() => self.spi.next_event(),
            TWI if !self.twi_stopped() => self.twi.next_event(),
            SPI | TWI => None,
            _ if self.usart_stopped(k) => None,
            _ => self.usarts[k].next_event(),
        };
        next.unwrap_or(u64::MAX)
    }

    /// The places of the ones the chip has.
    fn places() -> impl Iterator<Item = usize> {
        (0..M::CHIP.usarts.len()).chain([SPI, TWI])
    }

    /// Finds each one's next event again, after a store or another change of theirs.
    fn refresh_dues(&mut self) {
        for k in Self::places() {
            self.due[k] = self.due_of(k);
        }
    }

    /// The USART whose register is at data address `address`.
    fn usart_of(address: u16) -> Option<usize> {
        M::CHIP.usarts.iter().position(|u| u.owns(address))
    }

    /// Whether the register at data address `address` is one of theirs.
    pub(crate) fn owns(address: u16) -> bool {
        spi::owns(address) || twi::owns(address) || Self::usart_of(address).is_some()
    }

    /// Whether a vector is one of theirs.
    pub(crate) fn is_vector(vector: usize) -> bool {
        vector == M::CHIP.vectors.spi
            || vector == M::CHIP.vectors.twi
            || M::CHIP.usarts.iter().any(|u| u.vectors.contains(&vector))
    }

    /// Whether PRR stops USART `k`, SPI or TWI.
    fn usart_stopped(&self, k: usize) -> bool {
        self.frozen & M::CHIP.usarts[k].power != 0
    }

    fn spi_stopped(&self) -> bool {
        self.frozen & PRSPI != 0
    }

    fn twi_stopped(&self) -> bool {
        self.frozen & PRTWI != 0
    }

    /// The register at `address`, its interface and that one's place, if PRR stops it.
    fn stopped_register(&self, address: u16) -> Option<(&'static str, &'static str, usize)> {
        if spi::owns(address) {
            self.spi_stopped().then(|| (spi::name(address), "SPI", SPI))
        } else if twi::owns(address) {
            self.twi_stopped().then(|| (twi::name(address), "TWI", TWI))
        } else {
            let k = Self::usart_of(address)?;
            let unit = M::CHIP.usarts[k];
            self.usart_stopped(k)
                .then(|| (unit.register(address), unit.name, k))
        }
    }

    /// The CPU clock edge of their next event, if one is coming (a stopped one has
    /// none).
    pub(crate) fn next_event(&self) -> Option<u64> {
        debug_assert!(Self::places().all(|k| self.due[k] == self.due_of(k)));
        let next = self.due.iter().fold(u64::MAX, |a, &b| a.min(b));
        (next != u64::MAX).then_some(next)
    }

    /// Whether one of them reads back pins it drives itself: the TWI (SDA and SCL are
    /// wired-AND), unless PRR stops it.
    pub(crate) fn reads_own_pins(&self) -> bool {
        !self.twi_stopped() && self.twi.enabled()
    }

    /// The pins they read from outside now, as a mask for each port: they must be
    /// brought up to date before a port forgets such a pin's past. A stopped one reads
    /// none.
    pub(crate) fn input_pins(&self) -> M::PerPort<u8> {
        let mut pins = M::PerPort::<u8>::from_fn(|_| 0);
        if !self.spi_stopped() {
            pins[M::CHIP.port(M::CHIP.spi.ss.port)] |= self.spi.input_pins();
        }
        if !self.twi_stopped() {
            pins[M::CHIP.port(M::CHIP.twi.sda.port)] |= self.twi.input_pins();
        }
        for (k, usart) in self.usarts.all().iter().enumerate() {
            if !self.usart_stopped(k) {
                pins[M::CHIP.port(M::CHIP.usarts[k].rxd.port)] |= usart.input_pins();
            }
        }
        pins
    }

    /// The direction of SPI's SS as they last heard of it: an output or not.
    pub(crate) fn ss_output(&self) -> bool {
        self.spi.ss_output()
    }

    /// SS becomes an `output` or not at CPU clock edge `edge` (they have been brought up
    /// to it): a master SPI whose SS is an input follows it.
    pub(crate) fn set_ss_output(
        &mut self,
        output: bool,
        edge: u64,
        inputs: &impl Inputs,
        out: &mut SerialReport,
    ) {
        self.spi.set_ss_output(output, edge, inputs, out);
        self.refresh_dues();
    }

    /// The direction of USART `k`'s XCK as they last heard of it.
    pub(crate) fn xck_output(&self, k: usize) -> bool {
        self.usarts[k].xck_output()
    }

    /// USART `k`'s XCK becomes an `output` or not at CPU clock edge `edge` (they have been
    /// brought up to it): that tells its synchronous master from its slave.
    pub(crate) fn set_xck_output(
        &mut self,
        k: usize,
        output: bool,
        edge: u64,
        inputs: &impl Inputs,
        out: &mut SerialReport,
    ) {
        self.usarts[k].set_xck_output(output, edge, inputs, out);
        self.refresh_dues();
    }

    /// The ones that read a pin of `pins` on port `port` (its index) now.
    pub(crate) fn readers(&self, port: usize, pins: u8) -> Units {
        let mut units = 0;
        let mut add = |k: usize, id, mask: u8| {
            if M::CHIP.port(id) == port && mask & pins != 0 {
                units |= 1 << k;
            }
        };
        if !self.spi_stopped() {
            add(SPI, M::CHIP.spi.ss.port, self.spi.input_pins());
        }
        if !self.twi_stopped() {
            add(TWI, M::CHIP.twi.sda.port, self.twi.input_pins());
        }
        for (k, usart) in self.usarts.all().iter().enumerate() {
            if !self.usart_stopped(k) {
                add(k, M::CHIP.usarts[k].rxd.port, usart.input_pins());
            }
        }
        units
    }

    /// Brings them up to CPU clock edge `edge` (its tick included), reading every sample
    /// of their input pins up to it: those of `units`, and those with an event by then. The
    /// others need it only once a pin they read changes, or for a store.
    pub(crate) fn catch_up(
        &mut self,
        edge: u64,
        units: Units,
        inputs: &impl Inputs,
        out: &mut SerialReport,
    ) {
        for k in 0..M::CHIP.usarts.len() {
            if !(units & 1 << k != 0 || self.due[k] <= edge) || self.usart_stopped(k) {
                continue;
            }
            let framed = out.framing.len();
            self.usarts[k].catch_up(edge, inputs, out);
            self.due[k] = self.due_of(k);
            if out.framing.len() > framed {
                // The frames of one report are alike: the last says how.
                let last = out.framing.pop().map(|(_, framing)| (k, framing));
                out.framing.truncate(framed);
                out.framing.extend(last);
            }
        }
        if (units & 1 << SPI != 0 || self.due[SPI] <= edge) && !self.spi_stopped() {
            self.spi.catch_up(edge, inputs, out);
            self.due[SPI] = self.due_of(SPI);
        }
        if (units & 1 << TWI != 0 || self.due[TWI] <= edge) && !self.twi_stopped() {
            self.twi.catch_up(edge, inputs, out);
            self.due[TWI] = self.due_of(TWI);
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
        } else if twi::owns(address) {
            self.twi.write(address, value, mask, edge, inputs, out);
        } else if let Some(k) = Self::usart_of(address) {
            self.usarts[k].write(address, value, mask, edge, inputs, out)?;
        }
        self.refresh_dues();
        Ok(())
    }

    /// Their register at `address` as an instruction starting at CPU clock edge `edge`
    /// reads it, which may change their state (reading UDRn takes a byte from the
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
        let Some(k) = Self::usart_of(address) else {
            return 0;
        };
        let value = self.usarts[k].read(address, edge, out);
        self.due[k] = self.due_of(k);
        value
    }

    /// Whether a read of their register at `address` only gives its value: it wakes
    /// nothing, nor changes when they next act (reading SPSR arms the clearing of SPIF,
    /// which the program does by an access to SPDR). Not so UDRn and SPDR.
    pub(crate) fn only_reads(address: u16) -> bool {
        address != spi::SPDR && !M::CHIP.usarts.iter().any(|u| u.is_data(address))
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
        Self::usart_of(address).map_or(0, |k| self.usarts[k].peek(address, edge))
    }

    /// Which of the USARTs, SPI and TWI (in that order, with their names) have work under
    /// way that does not wait for the program: a frame sent or received, a transfer. One
    /// PRR stops is not.
    pub(crate) fn busy_units(&self) -> Vec<(&'static str, bool)> {
        let usarts = self.usarts.all().iter().enumerate();
        usarts
            .map(|(k, u)| (M::CHIP.usarts[k].name, !self.usart_stopped(k) && u.busy()))
            .chain([
                ("SPI", !self.spi_stopped() && self.spi.busy()),
                ("TWI", !self.twi_stopped() && self.twi.transferring()),
            ])
            .collect()
    }

    /// The interrupts they request now, bit k for vector k.
    pub(crate) fn requests(&self) -> u64 {
        let usarts = self.usarts.all().iter().fold(0, |r, u| r | u.requests());
        usarts | self.spi.requests() | self.twi.requests()
    }

    /// The core enters `vector`, one of theirs: the flag the hardware clears then
    /// (SPIF, TXCn) is cleared.
    pub(crate) fn enter(&mut self, vector: usize) {
        for usart in self.usarts.all_mut() {
            usart.enter(vector);
        }
        self.spi.enter(vector);
    }

    /// PRR's bits `stop` from CPU clock edge `edge` on (they have been brought up to it),
    /// as PRTIMn stops a timer (the 7f plan's ruling C15): a stopped interface stands
    /// still, its pins keep their levels, its flags stay (and are served); let go, it
    /// resumes where it stopped.
    pub(crate) fn set_power(&mut self, stop: u16, edge: u64, inputs: &impl Inputs) {
        let units = M::CHIP.usarts.iter().enumerate().map(|(k, u)| (k, u.power));
        let mut all = 0;
        for (k, bit) in units.chain([(SPI, PRSPI), (TWI, PRTWI)]) {
            all |= bit;
            let was = self.frozen & bit != 0;
            let now = stop & bit != 0;
            if now && !was {
                self.frozen_at[k] = edge;
            } else if was && !now {
                let stopped = edge - self.frozen_at[k];
                match k {
                    SPI => self.spi.thaw(stopped, edge, inputs),
                    TWI => self.twi.thaw(stopped, edge, inputs),
                    _ => self.usarts[k].thaw(stopped, edge, inputs),
                }
            }
        }
        self.frozen = stop & all;
        self.refresh_dues();
    }
}
