//! The I2C controller as a slave (TRM v1.4 chapter 28): the address match and the general
//! call, bytes in and out through the FIFOs, clock stretching and its causes, NACKs, a
//! repeated START, the timeout, light sleep, and SYSTEM's reset bit. The test is the bus's master, and
//! writes and reads the chip's registers as its program would.

mod common;

use common::*;
use simf_esp32c3::{Boot, Esp32c3, GPIOS};
use simf_mcu::{Drive, Mcu, Ticks};

const I2C: u32 = 0x6001_3000;
const CTR: u32 = I2C + 0x04;
const SR: u32 = I2C + 0x08;
const TO: u32 = I2C + 0x0C;
const SLAVE_ADDR: u32 = I2C + 0x10;
const FIFO_CONF: u32 = I2C + 0x18;
const DATA: u32 = I2C + 0x1C;
const INT_RAW: u32 = I2C + 0x20;
const INT_CLR: u32 = I2C + 0x24;
const SDA_HOLD: u32 = I2C + 0x30;
const CLK_CONF: u32 = I2C + 0x54;
const SDA_SAMPLE: u32 = I2C + 0x34;
const STRETCH_CONF: u32 = I2C + 0x84;

// CTR's bits: the pads' direct outputs, the slave's mode, and:
const SLAVE: u32 = 3;
const RX_FULL_NACK: u32 = 1 << 3;
const MASTER: u32 = 1 << 4;
const TX_LSB_FIRST: u32 = 1 << 6;
const RX_LSB_FIRST: u32 = 1 << 7;
const FSM_RST: u32 = 1 << 10;
const CONF_UPGATE: u32 = 1 << 11;
const BROADCAST: u32 = 1 << 14;
// STRETCH_CONF's.
const STRETCH_EN: u32 = 1 << 10;
const STRETCH_CLR: u32 = 1 << 11;
const ACK_CTL: u32 = 1 << 12;
const ACK_LVL: u32 = 1 << 13;

// The interrupts (§28.6).
const RXFIFO_OVF: u32 = 1 << 2;
const BYTE_TRANS_DONE: u32 = 1 << 4;
const TRANS_COMPLETE: u32 = 1 << 7;
const TIME_OUT: u32 = 1 << 8;
const NACK: u32 = 1 << 10;
const DET_START: u32 = 1 << 15;
const SLAVE_STRETCH: u32 = 1 << 16;
const GENERAL_CALL: u32 = 1 << 17;

const SDA: usize = 4;
const SCL: usize = 5;
/// The slave's address here.
const ME: u8 = 0x42;
/// 100 kHz: half a period.
const HALF: Ticks = 2400;
/// A cycle of I2C_SCLK, XTAL_CLK from reset.
const T: Ticks = 12;
/// The SDA hold and sample times set here, in cycles, + 1.
const HOLD: Ticks = 11 * T;

/// The chip on a pulled-up bus whose master is the test.
struct Bus {
    chip: Esp32c3,
    /// The time the master has come to.
    now: Ticks,
    /// What the master, and the chip, let the lines do.
    master: [bool; 2],
    slave: [bool; 2],
    /// The chip's changes of SDA and SCL.
    sda: Vec<(Ticks, bool)>,
    scl: Vec<(Ticks, bool)>,
}

const LOAD: u32 = IRAM + 0x100;

impl Bus {
    /// The slave set up as esp-hal does, with STRETCH_CONF `stretch` and CTR's `more`.
    fn new(stretch: u32, more: u32) -> Self {
        let mut code = vec![asm::jal(0, 0)];
        code.resize(0x40, asm::NOP);
        // `lw x7, 0(x5)`, then spin: a program's load, for `read`.
        code.extend([asm::lw(7, 5, 0), asm::jal(0, 0)]);
        let mut chip = Esp32c3::new(&firmware(&code), Boot::Bootloader).unwrap();
        for p in 0..GPIOS {
            chip.set_initial_input(p, true);
        }
        let mut bus = Bus {
            chip,
            now: 0,
            master: [true; 2],
            slave: [true; 2],
            sda: Vec::new(),
            scl: Vec::new(),
        };
        const GPIO: u32 = 0x6000_4000;
        const IO_MUX: u32 = 0x6000_9000;
        bus.run(1000);
        for (n, signal) in [(SDA as u32, 54), (SCL as u32, 53)] {
            bus.write(IO_MUX + 0x04 + 4 * n, 1 << 12 | 1 << 9 | 2 << 10);
            bus.write(GPIO + 0x74 + 4 * n, 1 << 2);
            bus.write(GPIO + 0x554 + 4 * n, signal);
            bus.write(GPIO + 0x154 + 4 * signal, 0x40 | n);
        }
        bus.write(SLAVE_ADDR, ME.into());
        bus.write(SDA_HOLD, 10);
        bus.write(SDA_SAMPLE, 10);
        bus.write(STRETCH_CONF, stretch);
        bus.write(CTR, SLAVE | more | CONF_UPGATE);
        bus.run(1000);
        bus
    }

    /// Runs `ticks` on, the lines following both ends.
    fn run(&mut self, ticks: Ticks) {
        self.now += ticks;
        let mut changes = Vec::new();
        while self.chip.now() < self.now {
            self.chip.run(self.now).unwrap();
            self.chip.take_changes(&mut changes);
            for c in changes.drain(..) {
                let Drive::Pad { out, .. } = c.drive else {
                    continue;
                };
                let line = match c.pin {
                    SDA => 0,
                    SCL => 1,
                    _ => continue,
                };
                let level = out != Some(false);
                if self.slave[line] != level {
                    self.slave[line] = level;
                    [&mut self.sda, &mut self.scl][line].push((c.ticks, level));
                    self.chip
                        .set_input(c.pin, level && self.master[line], c.ticks);
                }
            }
        }
        self.now = self.chip.now();
    }

    fn write(&mut self, address: u32, value: u32) {
        assert!(self.chip.store_word(address, value));
        self.run(24);
    }

    /// The program's load from `address`.
    fn read(&mut self, address: u32) -> u32 {
        self.chip.hart_mut().set_x(5, address);
        self.chip.hart_mut().set_pc(LOAD);
        self.run(60);
        self.chip.hart().x(7)
    }

    fn set(&mut self, line: usize, level: bool) {
        self.master[line] = level;
        let at = self.chip.now();
        let pin = [SDA, SCL][line];
        self.chip.set_input(pin, level && self.slave[line], at);
    }

    fn sda_level(&self) -> bool {
        self.master[0] && self.slave[0]
    }

    fn scl_level(&self) -> bool {
        self.master[1] && self.slave[1]
    }

    /// A START, from idle or repeated: SCL ends low.
    fn start(&mut self) {
        self.set(0, true);
        self.run(HALF);
        self.set(1, true);
        self.run(HALF);
        self.set(0, false);
        self.run(HALF);
        self.set(1, false);
        self.run(HALF / 2);
    }

    fn stop(&mut self) {
        self.set(0, false);
        self.run(HALF);
        self.set(1, true);
        self.run(HALF);
        self.set(0, true);
        self.run(HALF);
    }

    /// A clock pulse with SDA let to `level`: SDA in its middle.
    fn pulse(&mut self, level: bool) -> bool {
        self.set(0, level);
        self.run(HALF / 2);
        self.set(1, true);
        self.run(HALF / 2);
        assert!(self.scl_level(), "SCL is held low");
        let read = self.sda_level();
        self.run(HALF / 2);
        self.set(1, false);
        self.run(HALF / 2);
        read
    }

    /// A byte's eight bits out.
    fn bits(&mut self, byte: u8) {
        for k in (0..8).rev() {
            self.pulse(byte >> k & 1 != 0);
        }
    }

    /// A byte out: whether it was ACKed.
    fn send(&mut self, byte: u8) -> bool {
        self.bits(byte);
        !self.pulse(true)
    }

    /// A byte in, answered with an ACK or a NACK.
    fn receive(&mut self, ack: bool) -> u8 {
        let byte = (0..8).fold(0, |b, _| b << 1 | u8::from(self.pulse(true)));
        self.pulse(!ack);
        byte
    }

    /// The interrupts raised of `bits`, then cleared.
    fn take(&mut self, bits: u32) -> u32 {
        let raw = self.read(INT_RAW) & bits;
        self.write(INT_CLR, raw);
        raw
    }

    /// The RX FIFO's bytes, read as a program does.
    fn fifo(&mut self) -> Vec<u8> {
        let n = self.read(SR) >> 8 & 0x3F;
        (0..n).map(|_| self.read(DATA) as u8).collect()
    }

    fn fill(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.write(DATA, b.into());
        }
    }

    fn cause(&mut self) -> u32 {
        self.read(SR) >> 14 & 3
    }
}

const SLAVES: u32 = TRANS_COMPLETE | NACK | SLAVE_STRETCH | TIME_OUT;

#[test]
fn a_write_to_its_address_is_acked_and_lands_in_the_fifo() {
    for n in [1, 2, 31] {
        let mut bus = Bus::new(STRETCH_EN | 1023, 0);
        let data: Vec<u8> = (0..n).map(|k| 0xA5 ^ (k as u8).wrapping_mul(29)).collect();
        bus.start();
        let raw = bus.take(!0);
        assert_eq!(raw & (DET_START | TRANS_COMPLETE), DET_START);
        assert!(bus.send(ME << 1), "the address");
        assert_eq!(bus.read(SR) & 0x32, 1 << 5 | 1 << 4, "addressed, to write");
        for &b in &data {
            assert!(bus.send(b));
        }
        assert_eq!(bus.take(SLAVES | BYTE_TRANS_DONE), BYTE_TRANS_DONE);
        bus.stop();
        assert_eq!(bus.take(SLAVES), TRANS_COMPLETE);
        assert_eq!(bus.read(SR) & 0x30, 0, "the bus free, nobody addressed");
        assert_eq!(bus.fifo(), data);
        assert!(bus.scl.is_empty(), "SCL never held");
        let mut events = events(&mut bus.chip);
        events.retain(|(_, e)| e.starts_with("I2C"));
        assert_eq!(events.len(), 1 + n);
        assert_eq!(events[0].1, "I2C slave 0x42 addressed to write");
        assert_eq!(events[1].1, "I2C slave received 0xa5, sent ACK");
        assert_eq!(warnings(&mut bus.chip), [""; 0]);
    }
}

#[test]
fn sda_moves_the_hold_time_after_scl_falls() {
    let mut bus = Bus::new(0, 0);
    bus.start();
    bus.bits(ME << 1);
    // SCL's last fall was half of HALF ago.
    let fall = bus.now - HALF / 2;
    let (low, level) = bus.sda[0];
    assert!(
        !level && (low as i64 - (fall + HOLD) as i64).abs() <= 24,
        "{low}, {fall}"
    );
    bus.pulse(true);
    let fall = bus.now - HALF / 2;
    let (high, level) = bus.sda[1];
    assert!(level && (high as i64 - (fall + HOLD) as i64).abs() <= 24);
    assert_eq!(bus.sda.len(), 2);
}

#[test]
fn another_address_is_left_alone_and_only_the_general_call_enabled_is_answered() {
    let mut bus = Bus::new(STRETCH_EN | 1023, 0);
    for address in [(ME ^ 1) << 1, (ME ^ 0x40) << 1 | 1, 0] {
        bus.start();
        assert!(!bus.send(address));
        assert!(!bus.send(0x55));
        bus.stop();
    }
    assert_eq!(bus.take(SLAVES | BYTE_TRANS_DONE), 0);
    assert!(bus.fifo().is_empty());
    assert!(bus.sda.is_empty() && bus.scl.is_empty());
    let mut bus = Bus::new(STRETCH_EN | 1023, BROADCAST);
    bus.start();
    assert!(bus.send(ME << 1));
    bus.stop();
    assert_eq!(bus.take(GENERAL_CALL), 0, "its own address");
    bus.start();
    assert!(bus.send(0));
    assert_eq!(bus.take(GENERAL_CALL), GENERAL_CALL);
    assert!(bus.send(0x55));
    bus.stop();
    assert_eq!(bus.take(GENERAL_CALL), 0);
    assert_eq!(bus.fifo(), [0x55]);
    // Its R/W bit must be 0 (0x01 is the START byte).
    bus.start();
    assert!(!bus.send(1));
    bus.stop();
}

#[test]
fn a_read_holds_scl_until_the_program_answers_then_sends_its_bytes() {
    let mut bus = Bus::new(STRETCH_EN | 1023, 0);
    bus.start();
    assert!(bus.send(ME << 1 | 1), "the address");
    // Held from the ACK's end.
    let fall = bus.now - HALF / 2;
    assert!(!bus.slave[1]);
    assert!(bus.scl[0].0.abs_diff(fall) <= 24);
    assert_eq!(bus.take(SLAVES), SLAVE_STRETCH);
    assert_eq!(bus.cause(), 0);
    assert_eq!(bus.read(SR) & 0x22, 0x22, "addressed, to read");
    // Nothing moves until the program lets it.
    bus.run(20 * HALF);
    assert!(!bus.slave[1]);
    bus.fill(&[0xC3, 0x5A, 0x01]);
    let cleared = bus.now;
    bus.write(STRETCH_CONF, STRETCH_EN | STRETCH_CLR | 1023);
    // The first bit at once, SCL 1023 cycles after it.
    bus.run(1200 * T);
    let (up, level) = *bus.scl.last().unwrap();
    assert!(
        level && up.abs_diff(cleared + 1023 * T) <= 48,
        "{up}, {cleared}"
    );
    assert_eq!(bus.receive(true), 0xC3);
    assert_eq!(bus.receive(true), 0x5A);
    assert_eq!(bus.receive(false), 0x01);
    // The NACK: told of, and the slave lets go.
    assert_eq!(bus.take(SLAVES), NACK);
    assert!(bus.slave[0] && bus.slave[1]);
    bus.stop();
    assert_eq!(bus.take(SLAVES), TRANS_COMPLETE);
    let sent: Vec<String> = events(&mut bus.chip)
        .into_iter()
        .map(|e| e.1)
        .filter(|e| e.starts_with("I2C"))
        .collect();
    assert_eq!(
        sent,
        [
            "I2C slave 0x42 addressed to read",
            "I2C slave sent 0xc3, got ACK",
            "I2C slave sent 0x5a, got ACK",
            "I2C slave sent 0x01, got NACK",
        ]
    );
}

#[test]
fn a_read_past_the_answer_stretches_again_and_the_rest_stays_after_a_short_one() {
    let mut bus = Bus::new(STRETCH_EN, 0);
    bus.start();
    assert!(bus.send(ME << 1 | 1));
    bus.fill(&[0x11]);
    bus.take(SLAVES);
    bus.write(STRETCH_CONF, STRETCH_EN | STRETCH_CLR);
    bus.run(HALF);
    assert_eq!(bus.receive(true), 0x11);
    // (Bytes ready before the address do not spare the first stretch: below.)
    // The FIFO is empty and the master wants more.
    assert_eq!(bus.take(SLAVES), SLAVE_STRETCH);
    assert_eq!(bus.cause(), 1);
    // Cleared with nothing to send: held again.
    bus.write(STRETCH_CONF, STRETCH_EN | STRETCH_CLR);
    bus.run(HALF);
    assert!(!bus.slave[1]);
    assert_eq!(bus.take(SLAVES), SLAVE_STRETCH);
    bus.fill(&[0x22, 0x33, 0x44]);
    bus.write(STRETCH_CONF, STRETCH_EN | STRETCH_CLR);
    bus.run(HALF);
    assert_eq!(bus.receive(true), 0x22);
    assert_eq!(bus.receive(false), 0x33);
    bus.stop();
    assert_eq!(bus.take(SLAVES), NACK | TRANS_COMPLETE);
    assert_eq!(bus.read(SR) >> 18 & 0x3F, 1, "0x44 unsent");
    bus.start();
    assert!(bus.send(ME << 1 | 1));
    assert_eq!(bus.take(SLAVES), SLAVE_STRETCH);
    assert_eq!(bus.cause(), 0);
    assert!(!bus.slave[1]);
}

#[test]
fn an_exact_read_ends_without_asking_for_more() {
    let mut bus = Bus::new(STRETCH_EN, 0);
    bus.start();
    assert!(bus.send(ME << 1 | 1));
    let data: Vec<u8> = (0..32).map(|k| 7 * k + 3).collect();
    bus.fill(&data);
    bus.take(SLAVES);
    bus.write(STRETCH_CONF, STRETCH_EN | STRETCH_CLR);
    bus.run(HALF);
    for (k, &b) in data.iter().enumerate() {
        assert_eq!(bus.receive(k < 31), b);
    }
    assert_eq!(bus.take(SLAVES), NACK);
    bus.stop();
}

#[test]
fn without_stretching_a_read_takes_what_is_ready_and_then_ones() {
    let mut bus = Bus::new(0, 0);
    bus.fill(&[0x9A]);
    bus.start();
    assert!(bus.send(ME << 1 | 1));
    assert_eq!(bus.receive(true), 0x9A);
    assert_eq!(bus.receive(false), 0xFF);
    bus.stop();
    assert!(bus.scl.is_empty());
}

#[test]
fn a_full_fifo_stretches_before_the_ack_until_the_program_has_read() {
    let mut bus = Bus::new(STRETCH_EN, 0);
    let data: Vec<u8> = (0..60).collect();
    bus.start();
    assert!(bus.send(ME << 1));
    for &b in &data[..31] {
        assert!(bus.send(b));
    }
    assert_eq!(bus.take(SLAVES), 0);
    bus.bits(data[31]);
    assert_eq!(bus.take(SLAVES), SLAVE_STRETCH);
    assert_eq!(bus.cause(), 2);
    assert!(!bus.slave[1]);
    assert_eq!(bus.fifo(), data[..32]);
    bus.write(STRETCH_CONF, STRETCH_EN | STRETCH_CLR);
    bus.run(HALF);
    assert!(!bus.pulse(true), "ACK");
    for &b in &data[32..] {
        assert!(bus.send(b));
    }
    bus.stop();
    assert_eq!(bus.fifo(), data[32..]);
    assert_eq!(bus.take(SLAVES | RXFIFO_OVF), TRANS_COMPLETE);
}

#[test]
fn without_stretching_a_full_fifo_loses_bytes_and_answers_as_rx_full_ack_level_says() {
    for (level, acked) in [(0, true), (RX_FULL_NACK, false)] {
        let mut bus = Bus::new(0, level);
        bus.start();
        assert!(bus.send(ME << 1));
        for b in 0..31 {
            assert!(bus.send(b));
        }
        assert_eq!(bus.send(31), acked);
        assert_eq!(bus.take(RXFIFO_OVF), 0);
        bus.send(32);
        bus.stop();
        // After its NACK the slave takes no more.
        assert_eq!(bus.take(RXFIFO_OVF) != 0, acked);
        assert_eq!(bus.fifo(), (0..32).collect::<Vec<u8>>());
    }
}

#[test]
fn the_program_can_choose_each_ack() {
    let mut bus = Bus::new(STRETCH_EN | ACK_CTL, 0);
    bus.start();
    assert!(bus.send(ME << 1), "the address is not asked for");
    for (level, acked) in [(0, true), (ACK_LVL, false)] {
        bus.bits(0x77);
        assert_eq!(bus.take(SLAVES), SLAVE_STRETCH);
        assert_eq!(bus.cause(), 3);
        bus.write(STRETCH_CONF, STRETCH_EN | ACK_CTL | level);
        bus.write(CTR, SLAVE | CONF_UPGATE);
        bus.write(STRETCH_CONF, STRETCH_EN | ACK_CTL | level | STRETCH_CLR);
        bus.run(HALF);
        assert_eq!(!bus.pulse(true), acked);
    }
    bus.stop();
}

#[test]
fn a_repeated_start_turns_a_write_into_a_read_and_back() {
    let mut bus = Bus::new(STRETCH_EN, 0);
    bus.start();
    assert!(bus.send(ME << 1));
    assert!(bus.send(0x10));
    bus.start();
    assert_eq!(bus.take(TRANS_COMPLETE), 0, "no STOP yet");
    assert!(bus.send(ME << 1 | 1));
    assert_eq!(bus.take(SLAVES), SLAVE_STRETCH);
    assert_eq!(bus.fifo(), [0x10]);
    bus.fill(&[0xAB, 0xCD]);
    bus.write(STRETCH_CONF, STRETCH_EN | STRETCH_CLR);
    bus.run(HALF);
    assert_eq!(bus.receive(true), 0xAB);
    assert_eq!(bus.receive(false), 0xCD);
    bus.start();
    assert!(bus.send(ME << 1));
    assert!(bus.send(0x20));
    // To another slave: this one is done, and hears the STOP that ends the transaction.
    bus.start();
    assert!(!bus.send(0x18));
    assert_eq!(bus.read(SR) & 1 << 5, 0);
    bus.stop();
    assert_eq!(bus.take(TRANS_COMPLETE | NACK), TRANS_COMPLETE | NACK);
    assert_eq!(bus.fifo(), [0x20]);
}

#[test]
fn the_bit_orders_are_the_registers() {
    let mut bus = Bus::new(0, TX_LSB_FIRST | RX_LSB_FIRST);
    bus.fill(&[0x01]);
    // (The address too, by the one register there is.)
    bus.start();
    assert!(bus.send((ME << 1).reverse_bits()));
    assert!(bus.send(0x80));
    bus.stop();
    assert_eq!(bus.fifo(), [0x01]);
    bus.start();
    assert!(bus.send((ME << 1 | 1).reverse_bits()));
    assert_eq!(bus.receive(false), 0x80);
    bus.stop();
}

#[test]
fn the_timeout_counts_in_its_own_transaction_and_not_while_the_slave_holds_scl() {
    // TIME_OUT_EN, 2^10 cycles: 2.6 periods of the bus.
    let limit = 1024 * T;
    let mut bus = Bus::new(STRETCH_EN, 0);
    bus.write(TO, 1 << 5 | 10);
    bus.write(CTR, SLAVE | CONF_UPGATE);
    bus.run(4 * limit);
    assert_eq!(bus.take(TIME_OUT), 0, "an idle bus");
    // Another's address, and then nothing more: a master that got no ACK and was reset
    // before its STOP, as esp-hal's does.
    bus.start();
    assert!(!bus.send((ME ^ 1) << 1));
    bus.run(4 * limit);
    assert_eq!(bus.take(TIME_OUT), 0, "another's transaction");
    bus.stop();
    // An address that stops halfway.
    bus.start();
    bus.pulse(true);
    bus.run(2 * limit);
    assert_eq!(bus.take(TIME_OUT), TIME_OUT, "in the address");
    bus.stop();
    bus.start();
    assert!(bus.send(ME << 1 | 1));
    bus.run(4 * limit);
    assert_eq!(bus.take(TIME_OUT), 0, "held by the slave");
    bus.fill(&[0]);
    bus.write(STRETCH_CONF, STRETCH_EN | STRETCH_CLR);
    bus.run(HALF);
    bus.pulse(true);
    let fall = bus.now - HALF / 2;
    bus.run(limit - HALF);
    assert_eq!(bus.read(INT_RAW) & TIME_OUT, 0);
    assert!(!bus.slave[0], "a 0 bit");
    bus.run(HALF);
    assert!(bus.now > fall + limit);
    assert_eq!(bus.take(TIME_OUT), TIME_OUT);
    // It gives up: the line let go, the STOP not its own.
    assert!(bus.slave[0]);
    bus.set(1, true);
    bus.stop();
    assert_eq!(bus.take(TRANS_COMPLETE | NACK), 0);
    // And answers the next.
    bus.start();
    assert!(bus.send(ME << 1));
    bus.stop();
}

/// SR's SCL_MAIN_STATE_LAST and RESP_REC through a write and a read, and the master's NACK
/// seen where SDA_SAMPLE_TIME says.
#[test]
fn the_status_follows_the_byte_and_sda_is_read_at_its_sample_time() {
    let mut bus = Bus::new(0, 0);
    bus.fill(&[0x0F, 0xF0]);
    bus.write(SDA_SAMPLE, 99);
    bus.write(CTR, SLAVE | CONF_UPGATE);
    let state = |bus: &mut Bus| bus.read(SR) >> 24 & 7;
    assert_eq!(state(&mut bus), 0);
    bus.start();
    assert_eq!(state(&mut bus), 1, "the address");
    bus.bits(ME << 1);
    assert_eq!(state(&mut bus), 2, "its ACK");
    bus.pulse(true);
    assert_eq!(state(&mut bus), 3, "receiving");
    bus.bits(0x5A);
    assert_eq!(state(&mut bus), 5, "sending the ACK");
    bus.pulse(true);
    bus.start();
    assert!(bus.send(ME << 1 | 1));
    assert_eq!(state(&mut bus), 4, "sending");
    for _ in 0..8 {
        bus.pulse(true);
    }
    assert_eq!(state(&mut bus), 6, "waiting for the ACK");
    bus.pulse(false);
    assert_eq!(bus.read(SR) & 1, 1, "ACKed");
    for _ in 0..8 {
        bus.pulse(true);
    }
    // The master's NACK: read 100 cycles after SCL's rise, not before.
    bus.set(0, true);
    bus.run(HALF / 2);
    bus.set(1, true);
    bus.run(100 * T - 200);
    assert_eq!(bus.take(NACK), 0);
    bus.run(200);
    assert_eq!(bus.take(NACK), NACK);
    assert_eq!(bus.read(SR) & 1, 0);
    bus.set(1, false);
    bus.run(HALF / 2);
    bus.stop();
}

/// Light sleep stops I2C_SCLK: the slave answers nobody and keeps its lines as they are,
/// and goes on from there after the wake-up.
#[test]
fn a_slave_stands_still_in_a_light_sleep() {
    const RTC: u32 = 0x6000_8000;
    /// Sleeps for `n` of RC_SLOW_CLK's cycles (60000/17 ticks) or so.
    fn sleep(bus: &mut Bus, n: u64) -> Ticks {
        let k = bus.now * 17 / 60_000 + n;
        bus.write(RTC + 0x04, k as u32);
        bus.write(RTC + 0x08, 1 << 16);
        bus.write(RTC + 0x3C, 1 << 3 << 15);
        // The last alarm, which would wake it at once.
        bus.write(RTC + 0x4C, !0);
        bus.write(RTC + 0x18, 1 << 31);
        (k * 60_000).div_ceil(17)
    }
    let mut bus = Bus::new(STRETCH_EN, 0);
    let wake = sleep(&mut bus, 60);
    bus.start();
    assert!(!bus.send(ME << 1), "asleep");
    bus.stop();
    assert!(bus.now < wake);
    assert!(bus.sda.is_empty() && bus.scl.is_empty());
    let rest = wake - bus.now + 1000;
    bus.run(rest);
    assert_eq!(bus.take(!2), 0, "nothing seen of it");
    bus.start();
    assert!(bus.send(ME << 1));
    assert!(bus.send(0x31));
    bus.stop();
    assert_eq!(bus.fifo(), [0x31]);
    // Asleep in the middle of a read, SCL held: held until the program answers, and the
    // timeout does not count the sleep.
    bus.write(TO, 1 << 5 | 12);
    bus.write(CTR, SLAVE | CONF_UPGATE);
    bus.take(!0);
    bus.start();
    assert!(bus.send(ME << 1 | 1));
    bus.fill(&[0xC5]);
    bus.write(STRETCH_CONF, STRETCH_EN | STRETCH_CLR);
    bus.run(HALF);
    let bits: Vec<bool> = (0..4).map(|_| bus.pulse(true)).collect();
    assert_eq!(bits, [true, true, false, false]);
    let wake = sleep(&mut bus, 60);
    let rest = wake - bus.now + 1000;
    assert!(rest > 2 * 4096 * T);
    bus.run(rest);
    let bits: Vec<bool> = (0..4).map(|_| bus.pulse(true)).collect();
    assert_eq!(bits, [false, true, false, true]);
    bus.pulse(true);
    bus.stop();
    assert_eq!(bus.take(SLAVES), SLAVE_STRETCH | NACK | TRANS_COMPLETE);
    // SDA fell in the sleep and is low at the wake-up, SCL high: a START, then.
    let wake = sleep(&mut bus, 10);
    bus.set(0, false);
    let rest = wake - bus.now - 100;
    bus.run(rest);
    bus.run(1000);
    assert_eq!(bus.take(DET_START), DET_START);
    assert_eq!(warnings(&mut bus.chip), [""; 0]);
}

#[test]
fn a_reset_of_the_controller_lets_the_bus_go() {
    const PERIP_RST_EN0: u32 = 0x600C_0018;
    for system in [false, true] {
        let mut bus = Bus::new(STRETCH_EN, 0);
        bus.start();
        assert!(bus.send(ME << 1 | 1));
        assert!(!bus.slave[1]);
        if system {
            bus.write(PERIP_RST_EN0, 1 << 7);
            bus.write(SLAVE_ADDR, 0x55);
            assert_eq!(bus.read(SLAVE_ADDR), 0);
            bus.write(PERIP_RST_EN0, 0);
        } else {
            bus.write(CTR, SLAVE | FSM_RST);
        }
        assert!(bus.slave[0] && bus.slave[1]);
        bus.take(!0);
        bus.stop();
        assert_eq!(bus.take(SLAVES), 0, "not its transaction any more");
    }
}

#[test]
fn what_simf_does_not_model_is_warned_of() {
    for (address, value, text) in [
        (SLAVE_ADDR, 1 << 31 | 0x123, "10-bit"),
        (FIFO_CONF, 0x408B | 1 << 10, "non-FIFO"),
        (FIFO_CONF, 0x408B | 1 << 11, "double addressing"),
        (CTR, SLAVE | 1 << 2, "SAMPLE_SCL_LEVEL"),
        (CLK_CONF, 0, "SCLK_ACTIVE"),
    ] {
        let mut bus = Bus::new(0, 0);
        assert_eq!(warnings(&mut bus.chip), [""; 0]);
        bus.write(address, value);
        let ctr = if address == CTR { value } else { SLAVE };
        bus.write(CTR, ctr | CONF_UPGATE);
        let w = warnings(&mut bus.chip);
        assert_eq!(w.len(), 1, "{w:?}");
        assert!(w[0].contains(text), "{w:?}");
        // Without its clock, or with a 10-bit address, it answers nothing.
        let answers = address == FIFO_CONF || address == CTR;
        for byte in [ME << 1, 0x23 << 1, 0xF2] {
            bus.start();
            assert_eq!(bus.send(byte), answers && byte == ME << 1, "{text}");
            bus.stop();
        }
    }
    // FIFO_CONF needs no CONF_UPGATE: told of when a slave's program sets it later.
    let mut bus = Bus::new(0, 0);
    bus.write(FIFO_CONF, 0x408B | 1 << 10);
    bus.write(FIFO_CONF, 0x408B | 1 << 10);
    let w = warnings(&mut bus.chip);
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].contains("non-FIFO"), "{w:?}");
    // A master is not a slave.
    let mut bus = Bus::new(0, MASTER);
    bus.start();
    assert!(!bus.send(ME << 1));
}
