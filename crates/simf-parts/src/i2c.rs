//! The side of an I2C bus that answers, for the chips that are on one: starts, stops, the
//! address, the acknowledges and the bytes, at each edge of the bus.
//!
//! What a chip does with its bytes is its own. A byte written is given as the clock of its
//! acknowledge rises; the next byte to read is asked for as the clock of the acknowledge before
//! it rises.

/// Where it is in a transfer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// Waiting for a start: no transfer, or one with another address.
    Idle,
    Address,
    Write,
    Read,
}

/// The listener of one chip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Target {
    sda: bool,
    scl: bool,
    phase: Phase,
    /// The clock pulses seen of this byte, 9 with its acknowledge.
    clocks: u8,
    shift: u8,
    acknowledged: bool,
    pulls_sda: bool,
}

impl Target {
    /// With no transfer, on a bus at these levels.
    pub(crate) fn new(sda: bool, scl: bool) -> Self {
        Self {
            sda,
            scl,
            phase: Phase::Idle,
            clocks: 0,
            shift: 0,
            acknowledged: false,
            pulls_sda: false,
        }
    }

    /// SDA and SCL, as it last read them.
    pub(crate) fn bus(&self) -> (bool, bool) {
        (self.sda, self.scl)
    }

    /// The bus's levels, with no edge.
    pub(crate) fn set_bus(&mut self, sda: bool, scl: bool) {
        (self.sda, self.scl) = (sda, scl);
    }

    /// Whether it pulls SDA low.
    pub(crate) fn pulls_sda(&self) -> bool {
        self.pulls_sda
    }

    /// SDA changes. While SCL is high it is a start or a stop. Returns whether it is a start (or
    /// a repeated one).
    pub(crate) fn sda(&mut self, high: bool) -> bool {
        if high == self.sda {
            return false;
        }
        self.sda = high;
        if !self.scl {
            return false;
        }
        self.clocks = 0;
        self.pulls_sda = false;
        self.phase = if high { Phase::Idle } else { Phase::Address };
        !high
    }

    /// SCL changes. `mine` says whether an address (of seven bits) is the chip's, and `next`
    /// gives the byte to send when one is asked for. Returns a byte written to the chip.
    pub(crate) fn scl(
        &mut self,
        high: bool,
        mine: impl FnOnce(u8) -> bool,
        next: impl FnOnce() -> u8,
    ) -> Option<u8> {
        if high == self.scl {
            return None;
        }
        self.scl = high;
        if high {
            self.clock_rises(next)
        } else {
            self.clock_falls(mine);
            None
        }
    }

    fn clock_rises(&mut self, next: impl FnOnce() -> u8) -> Option<u8> {
        if self.phase == Phase::Idle {
            return None;
        }
        self.clocks += 1;
        if self.clocks <= 8 {
            if self.phase != Phase::Read {
                self.shift = self.shift << 1 | u8::from(self.sda);
            }
            return None;
        }
        // The acknowledge's clock.
        let mut written = None;
        match self.phase {
            Phase::Write => written = Some(self.shift),
            Phase::Address => {
                if self.shift & 1 == 1 {
                    // A read: its first byte.
                    self.acknowledged = true;
                }
            }
            Phase::Read => self.acknowledged = !self.sda,
            Phase::Idle => {}
        }
        if self.reads() && self.acknowledged {
            self.phase = Phase::Read;
            self.shift = next();
        }
        written
    }

    fn reads(&self) -> bool {
        self.phase == Phase::Read || (self.phase == Phase::Address && self.shift & 1 == 1)
    }

    fn clock_falls(&mut self, mine: impl FnOnce(u8) -> bool) {
        match (self.phase, self.clocks) {
            (Phase::Idle, _) => {}
            (Phase::Address, 8) => {
                if mine(self.shift >> 1) {
                    self.pulls_sda = true;
                } else {
                    self.phase = Phase::Idle;
                }
            }
            (Phase::Write, 8) => self.pulls_sda = true,
            (Phase::Address | Phase::Write, 9) => {
                self.phase = Phase::Write;
                self.clocks = 0;
                self.pulls_sda = false;
            }
            (Phase::Read, 9) if !self.acknowledged => {
                // No acknowledge: the last byte. It waits for the stop.
                self.phase = Phase::Idle;
                self.pulls_sda = false;
            }
            (Phase::Read, 9) => {
                self.clocks = 0;
                self.pulls_sda = self.shift & 0x80 == 0;
            }
            // The master's acknowledge comes next.
            (Phase::Read, 8) => self.pulls_sda = false,
            (Phase::Read, bit) => self.pulls_sda = self.shift & (0x80 >> bit) == 0,
            _ => {}
        }
    }
}
