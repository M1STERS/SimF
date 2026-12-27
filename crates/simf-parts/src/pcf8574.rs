//! The PCF8574, eight pins on an I2C bus: what it does at each edge of the bus.
//!
//! Source: TI, "PCF8574 Remote 8-Bit I/O Expander for I2C Bus", SCPS068K (revised
//! September 2024): sections 7.3.1 to 7.3.3, Figures 7-2 to 7-4.
//!
//! Each data byte of a write sets the port, as Fig. 7-3 draws it with two of them; a
//! sentence of 7.3.1 says that those after the first are ignored, which its figure denies.

/// Where it is in a transfer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// Waiting for a start: no transfer, or one with another address.
    Idle,
    Address,
    Write,
    Read,
}

/// The logic of a PCF8574, without its delays or its supply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pcf8574 {
    /// Its address without its pins' three bits.
    base: u8,
    sda: bool,
    scl: bool,
    phase: Phase,
    /// The clock pulses seen of this byte, 9 with its acknowledge.
    clocks: u8,
    shift: u8,
    acknowledged: bool,
    pulls_sda: bool,
    port: u8,
    strong: u8,
}

impl Pcf8574 {
    /// As after its power-on reset: every pin high, no transfer. `base` is its address
    /// with A2 to A0 low.
    pub fn new(base: u8) -> Self {
        Self {
            base,
            sda: true,
            scl: true,
            phase: Phase::Idle,
            clocks: 0,
            shift: 0,
            acknowledged: false,
            pulls_sda: false,
            port: 0xFF,
            strong: 0,
        }
    }

    /// Its power-on reset, with the bus as it is.
    pub fn power_on(&mut self) {
        let (sda, scl) = (self.sda, self.scl);
        *self = Self::new(self.base);
        self.set_bus(sda, scl);
    }

    /// The bus's levels, with no edge.
    pub fn set_bus(&mut self, sda: bool, scl: bool) {
        (self.sda, self.scl) = (sda, scl);
    }

    /// Whether it pulls SDA low.
    pub fn pulls_sda(&self) -> bool {
        self.pulls_sda
    }

    /// What was written to its pins: a 1 is a pin that is let go, and pulled up weakly.
    pub fn port(&self) -> u8 {
        self.port
    }

    /// The pins pulled up strongly: those written high, until SCL falls.
    pub fn strong(&self) -> u8 {
        self.strong
    }

    /// SDA changes. While SCL is high it is a start or a stop.
    pub fn sda(&mut self, high: bool) {
        if high == self.sda {
            return;
        }
        self.sda = high;
        if self.scl {
            self.phase = if high { Phase::Idle } else { Phase::Address };
            self.clocks = 0;
            self.pulls_sda = false;
        }
    }

    /// SCL changes. `address` is what A2 to A0 read, and `pins` what the port's pins read.
    pub fn scl(&mut self, high: bool, address: u8, pins: u8) {
        if high == self.scl {
            return;
        }
        self.scl = high;
        if high {
            self.clock_rises(pins);
        } else {
            self.strong = 0;
            self.clock_falls(address);
        }
    }

    fn clock_rises(&mut self, pins: u8) {
        if self.phase == Phase::Idle {
            return;
        }
        self.clocks += 1;
        if self.clocks <= 8 {
            if self.phase != Phase::Read {
                self.shift = self.shift << 1 | u8::from(self.sda);
            }
            return;
        }
        // The acknowledge's clock.
        match self.phase {
            Phase::Write => {
                self.port = self.shift;
                self.strong = self.shift;
            }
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
            // The pins as they are now ("Read From Port" of Fig. 7-4).
            self.phase = Phase::Read;
            self.shift = pins;
        }
    }

    fn reads(&self) -> bool {
        self.phase == Phase::Read || (self.phase == Phase::Address && self.shift & 1 == 1)
    }

    fn clock_falls(&mut self, address: u8) {
        match (self.phase, self.clocks) {
            (Phase::Idle, _) => {}
            (Phase::Address, 8) => {
                if self.shift >> 1 == self.base | (address & 7) {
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A bus with one master: SDA is low when either pulls it.
    struct Bus {
        chip: Pcf8574,
        master: bool,
        address: u8,
        pins: u8,
    }

    impl Bus {
        fn new(base: u8, address: u8) -> Self {
            Self {
                chip: Pcf8574::new(base),
                master: true,
                address,
                pins: 0xFF,
            }
        }
        fn settle(&mut self) {
            self.chip.sda(self.master && !self.chip.pulls_sda());
        }
        fn sda(&mut self, high: bool) {
            self.master = high;
            self.settle();
        }
        fn scl(&mut self, high: bool) {
            self.chip.scl(high, self.address, self.pins);
            self.settle();
        }
        fn start(&mut self) {
            self.sda(true);
            self.scl(true);
            self.sda(false);
            self.scl(false);
        }
        fn stop(&mut self) {
            self.sda(false);
            self.scl(true);
            self.sda(true);
        }
        /// Sends a byte; whether it was acknowledged.
        fn send(&mut self, byte: u8) -> bool {
            for k in (0..8).rev() {
                self.sda(byte >> k & 1 == 1);
                self.scl(true);
                self.scl(false);
            }
            self.sda(true);
            self.scl(true);
            let acknowledged = !self.chip.sda;
            self.scl(false);
            acknowledged
        }
        fn receive(&mut self, acknowledge: bool) -> u8 {
            let mut byte = 0;
            self.sda(true);
            for _ in 0..8 {
                self.scl(true);
                byte = byte << 1 | u8::from(self.chip.sda);
                self.scl(false);
            }
            self.sda(!acknowledge);
            self.scl(true);
            self.scl(false);
            byte
        }
    }

    #[test]
    fn a_write_sets_the_port_byte_by_byte() {
        let mut bus = Bus::new(0x20, 0b101);
        assert_eq!(bus.chip.port(), 0xFF);
        bus.start();
        assert!(bus.send(0x25 << 1));
        assert!(bus.send(0xA5));
        assert_eq!(bus.chip.port(), 0xA5);
        assert!(bus.send(0x5A));
        assert_eq!(bus.chip.port(), 0x5A);
        bus.stop();
        assert_eq!(bus.chip.port(), 0x5A);
        assert!(!bus.chip.pulls_sda());
    }

    #[test]
    fn the_port_changes_as_the_acknowledge_s_clock_rises() {
        let mut bus = Bus::new(0x20, 0);
        bus.start();
        bus.send(0x40);
        for k in (0..8).rev() {
            bus.sda(0x0F >> k & 1 == 1);
            bus.scl(true);
            bus.scl(false);
        }
        bus.sda(true);
        assert_eq!((bus.chip.port(), bus.chip.strong()), (0xFF, 0));
        bus.scl(true);
        assert_eq!((bus.chip.port(), bus.chip.strong()), (0x0F, 0x0F));
        bus.scl(false);
        assert_eq!((bus.chip.port(), bus.chip.strong()), (0x0F, 0));
    }

    #[test]
    fn another_address_is_not_acknowledged() {
        let mut bus = Bus::new(0x20, 7);
        for address in 0..128 {
            bus.start();
            assert_eq!(bus.send(address << 1), address == 0x27, "{address:#x}");
            if address != 0x27 {
                assert!(!bus.send(0x00));
            }
            bus.stop();
        }
        assert_eq!(bus.chip.port(), 0xFF);
    }

    /// A byte that is not acknowledged is the last: SDA is let go for the master's stop.
    #[test]
    fn a_read_ends_with_no_acknowledge() {
        let mut bus = Bus::new(0x20, 0);
        bus.pins = 0x00;
        bus.start();
        assert!(bus.send(0x41));
        assert_eq!(bus.receive(true), 0x00);
        assert!(bus.chip.pulls_sda(), "the next byte's first bit");
        assert_eq!(bus.receive(false), 0x00);
        assert!(!bus.chip.pulls_sda());
    }

    #[test]
    fn a_read_gives_the_pins_as_they_are_at_each_byte() {
        let mut bus = Bus::new(0x20, 0);
        bus.pins = 0x3C;
        bus.start();
        assert!(bus.send(0x41));
        bus.pins = 0xC1;
        assert_eq!(bus.receive(true), 0x3C);
        assert_eq!(bus.receive(false), 0xC1);
        bus.stop();
        // And it is ready for the next transfer.
        bus.start();
        assert!(bus.send(0x40));
    }

    #[test]
    fn a_repeated_start_begins_again() {
        let mut bus = Bus::new(0x20, 0);
        bus.start();
        assert!(bus.send(0x40));
        assert!(bus.send(0x12));
        bus.pins = 0x34;
        bus.start();
        assert!(bus.send(0x41));
        assert_eq!(bus.receive(false), 0x34);
        // In the middle of a byte too.
        bus.start();
        for _ in 0..3 {
            bus.scl(true);
            bus.scl(false);
        }
        bus.start();
        assert!(bus.send(0x40));
    }
}
