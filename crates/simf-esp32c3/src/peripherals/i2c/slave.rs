//! The I2C controller as a slave: from CONF_UPGATE with MS_MODE clear.
//!
//! - **The bus**: a START is SDA falling while SCL is high, a STOP SDA rising. SDA is read
//!   (SDA_SAMPLE_TIME + 1)·T after SCL rises, at SCL's fall at the latest, and driven
//!   (SDA_HOLD_TIME + 1)·T after it falls.
//! - **The address** (§28.4.12): SLAVE_ADDR's 7 bits, or with ADDR_BROADCASTING_EN the
//!   general call (0x00 to write). The address is not kept in the RX FIFO. SR's SLAVE_RW
//!   and SLAVE_ADDRESSED tell of it.
//! - **Data**: bytes received go to the RX FIFO and are ACKed; those sent come from the TX
//!   FIFO, until the master's NACK, which raises NACK. A repeated START begins again with
//!   an address.
//! - **Clock stretching** (§28.4.3, SLAVE_SCL_STRETCH_EN): SCL is held low and
//!   SLAVE_STRETCH raised, with its STRETCH_CAUSE: 0, addressed to read, after the
//!   address's ACK; 1, the TX FIFO empty when the master has ACKed a byte and wants the
//!   next; 2, the RX FIFO full, before the ACK of the byte that filled it; 3, before each
//!   byte's ACK, for the program to choose it (SLAVE_BYTE_ACK_CTL_EN). With
//!   SLAVE_SCL_STRETCH_CLR SDA takes its level and SCL is let go STRETCH_PROTECT_NUM
//!   cycles later. Cleared with the TX FIFO still empty, it stretches again, cause 1.
//! - **The ACK** with the RX FIFO full is RX_FULL_ACK_LEVEL's; a byte that finds it full is
//!   lost (RXFIFO_OVF).
//!
//! Assumptions, where the TRM is silent or esp-hal shows otherwise:
//!
//! - where each stretch falls in the byte, as above, and cause 3's number;
//! - TRANS_COMPLETE comes at the STOP of a transaction that addressed this slave, not of
//!   others' (else esp-hal's `listen` would return for them);
//! - TIME_OUT (§28.4.8) is counted from a START until the slave has no more part in the
//!   transaction (another's address, the master's NACK, the STOP), and not while the slave
//!   itself holds SCL: §28.4.8 counts it whenever SCL stays high or low, but I2C_TO_REG
//!   calls it the timeout "for receiving a data bit", and esp-hal's slave waits on an idle
//!   bus with it on. After it the slave lets go and waits for a START;
//! - the manual start: the TRM says that without SLV_TX_AUTO_START_EN the program must set
//!   TRANS_START before each address, or the slave's behavior is undefined; esp-hal's
//!   slave does neither, and works on boards. SimF's slave needs neither;
//! - with nothing to send and no stretching it sends ones;
//! - SCL_ST_TO and SCL_MAIN_ST_TO are the master's only;
//! - GENERAL_CALL_INT comes with the match of the general call's address;
//! - in light sleep I2C_SCLK stops, RC_FAST_CLK too: the slave sees nothing, its lines stay
//!   as they are, and what it was counting goes on after the wake-up. Of what the lines did
//!   meanwhile it sees only that they are at other levels.
//!
//! Not modeled, warned of: 10-bit addresses (the slave then answers nothing), double
//! addressing, the non-FIFO mode (taken as the FIFO mode) and sampling on SCL's low level.

use simf_mcu::Ticks;

use super::super::uart::Line;
use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// Waiting for a START; after one, another's transaction.
    Idle,
    Address,
    AddressAck,
    Receive,
    ReceiveAck,
    Send,
    SendAck,
}

#[derive(Debug, Clone)]
pub(super) struct Slave {
    /// Whether the controller is a slave, and since when, until it has read the lines.
    on: bool,
    begins: Option<Ticks>,
    phase: Phase,
    /// The byte's bits so far, and the byte.
    bit: u32,
    shift: u8,
    /// The lines as last read, and when.
    seen: Ticks,
    scl: bool,
    sda: bool,
    /// SCL's last change, or the last time it was let go.
    changed: Ticks,
    /// This START's address was this slave's; one since the bus was taken was.
    addressed: bool,
    taken: bool,
    /// The master reads (R/W 1).
    reads: bool,
    /// The level of the ACK bit read, or sent.
    ack: bool,
    /// When SDA is to be read; when it is to be driven, and to what.
    sample: Option<Ticks>,
    drive: Option<(Ticks, bool)>,
    /// SCL is held for the program, and why (or was last); when it is to be let go.
    holds: bool,
    cause: u32,
    release: Option<Ticks>,
    /// In light sleep, since when.
    slept: Option<Ticks>,
}

impl Slave {
    pub(super) fn new() -> Self {
        Slave {
            on: false,
            begins: None,
            phase: Phase::Idle,
            bit: 0,
            shift: 0,
            seen: 0,
            scl: true,
            sda: true,
            changed: 0,
            addressed: false,
            taken: false,
            reads: false,
            ack: false,
            sample: None,
            drive: None,
            holds: false,
            cause: 3,
            release: None,
            slept: None,
        }
    }

    /// Whether a transaction with this slave is under way.
    pub(super) fn busy(&self) -> bool {
        self.taken
    }

    /// SR's bits: SLAVE_RW, SLAVE_ADDRESSED and STRETCH_CAUSE.
    pub(super) fn status(&self) -> u32 {
        u32::from(self.reads) << 1 | u32::from(self.addressed) << 5 | self.cause << 14
    }

    pub(super) fn on(&self) -> bool {
        self.on
    }

    /// SR's SCL_MAIN_STATE_LAST.
    pub(super) fn main_state(&self) -> u32 {
        match self.phase {
            Phase::Idle => 0,
            Phase::Address => 1,
            Phase::AddressAck => 2,
            Phase::Receive => 3,
            Phase::Send => 4,
            Phase::ReceiveAck => 5,
            Phase::SendAck => 6,
        }
    }

    /// The state machine's start: the lines as they are.
    fn clear(&mut self) {
        let fresh = Slave::new();
        *self = Slave {
            on: self.on,
            begins: self.begins,
            seen: self.seen,
            scl: self.scl,
            sda: self.sda,
            changed: self.changed,
            cause: self.cause,
            slept: self.slept,
            ..fresh
        };
    }
}

impl I2c {
    /// CONF_UPGATE at `now`: the controller is, or is no more, a slave.
    pub(super) fn slave_upgate(&mut self, now: Ticks, warnings: &mut Vec<String>) {
        let slave = self.reg(CTR) & MS_MODE == 0;
        let ten_bits = self.reg(SLAVE_ADDR) & ADDR_10BIT_EN != 0;
        if slave {
            if ten_bits {
                warnings.push(unmodeled("10-bit slave address (ADDR_10BIT_EN)"));
            }
            if self.reg(CTR) & SAMPLE_SCL_LEVEL != 0 {
                warnings.push(unmodeled("sampling on SCL's low level (SAMPLE_SCL_LEVEL)"));
            }
            self.slave_fifo_warnings(warnings);
            if self.regs[CLK_CONF as usize / 4] & SCLK_ACTIVE == 0 {
                warnings.push(
                    "the program set the I2C controller up as a slave with SCLK_ACTIVE clear, \
                     its clock off: it answers nothing"
                        .to_string(),
                );
            }
        }
        let on = slave && !ten_bits && self.regs[CLK_CONF as usize / 4] & SCLK_ACTIVE != 0;
        if on && !self.slave.on {
            self.slave = Slave::new();
            self.slave.on = true;
            self.slave.begins = Some(now);
        } else if !on && self.slave.on {
            self.slave_reset();
            self.slave.on = false;
        }
    }

    /// What SimF does not model of FIFO_CONF for a slave.
    pub(super) fn slave_fifo_warnings(&self, warnings: &mut Vec<String>) {
        let fifo = self.regs[FIFO_CONF as usize / 4];
        if fifo & NONFIFO_EN != 0 {
            warnings.push(unmodeled("non-FIFO mode (NONFIFO_EN)"));
        }
        if fifo & FIFO_ADDR_CFG_EN != 0 {
            warnings.push(unmodeled("double addressing (FIFO_ADDR_CFG_EN)"));
        }
    }

    /// The chip goes into light sleep at `now`: the slave's clock stops.
    pub(crate) fn sleep(&mut self, now: Ticks) {
        self.slave.slept = Some(now);
    }

    /// The clocks run again from `at`: what was counted goes on.
    pub(crate) fn woke(&mut self, at: Ticks) {
        let s = &mut self.slave;
        let Some(since) = s.slept.take() else {
            return;
        };
        let slept = at - since;
        s.seen = at;
        s.changed += slept;
        for t in [&mut s.begins, &mut s.sample, &mut s.release] {
            *t = t.map(|t| t + slept);
        }
        s.drive = s.drive.map(|(t, level)| (t + slept, level));
    }

    /// Everything due by `now` has run: a line that changes on that very tick, given after
    /// it, still counts.
    pub(crate) fn settle(&mut self, now: Ticks) {
        if self.slave.slept.is_none() {
            self.slave.seen = self.slave.seen.max(now);
            if self.step == Step::WaitHigh {
                self.at = self.at.max(now);
            }
        }
    }

    /// The state machine starts again, the lines let go.
    pub(super) fn slave_reset(&mut self) {
        self.slave.clear();
        if self.slave.on {
            self.scl = true;
            self.sda = true;
            self.busy = false;
        }
    }

    fn stretches(&self) -> bool {
        self.reg(STRETCH_CONF) & STRETCH_EN != 0
    }

    /// The SDA hold time after SCL's fall at `t`.
    fn slave_drives(&mut self, t: Ticks, level: bool) {
        self.slave.drive = Some((t + self.time(SDA_HOLD, 0x1FF), level));
    }

    /// Holds SCL for the program.
    fn hold_scl(&mut self, cause: u32) {
        self.scl = false;
        self.slave.holds = true;
        self.slave.cause = cause;
        self.raw |= SLAVE_STRETCH;
    }

    /// SLAVE_SCL_STRETCH_CLR written at `now`.
    pub(super) fn clear_stretch(&mut self, now: Ticks) {
        if !self.slave.holds {
            return;
        }
        let level = if self.slave.phase == Phase::Send {
            if self.tx.is_empty() {
                self.hold_scl(1);
                return;
            }
            self.next_sent();
            self.slave_bit()
        } else {
            self.slave.ack = self.ack_level();
            self.slave.ack
        };
        self.slave.holds = false;
        self.slave.drive = Some((now, level));
        let protect = u64::from(self.reg(STRETCH_CONF) & 0x3FF);
        self.slave.release = Some(if protect == 0 {
            now
        } else {
            now + self.cycles(protect)
        });
    }

    /// The level of the ACK bit for the byte just received.
    fn ack_level(&self) -> bool {
        if self.rx.len() >= FIFO {
            self.reg(CTR) & RX_FULL_ACK_LEVEL != 0
        } else {
            let conf = self.reg(STRETCH_CONF);
            conf & ACK_CTL_EN != 0 && conf & ACK_LVL != 0
        }
    }

    /// Takes the next byte to send from the TX FIFO.
    fn next_sent(&mut self) {
        self.slave.bit = 0;
        self.slave.shift = self.take_tx().unwrap_or(0xFF);
    }

    /// The bit to send now.
    fn slave_bit(&self) -> bool {
        self.slave.shift >> self.tx_shift(self.slave.bit) & 1 != 0
    }

    /// When the timeout comes if SCL does not move.
    fn slave_deadline(&self) -> Option<Ticks> {
        let to = self.reg(TO);
        let s = &self.slave;
        (s.phase != Phase::Idle && to & TIME_OUT_EN != 0 && !s.holds && s.release.is_none())
            .then(|| s.changed + self.cycles(1 << (to & 0x1F)))
    }

    pub(super) fn slave_next(&self, scl: &impl Line, sda: &impl Line) -> Option<Ticks> {
        let s = &self.slave;
        if !s.on || s.slept.is_some() {
            return None;
        }
        if s.begins.is_some() {
            return s.begins;
        }
        if (scl.level(s.seen), sda.level(s.seen)) != (s.scl, s.sda) {
            return Some(s.seen);
        }
        [
            scl.next_change(s.seen),
            sda.next_change(s.seen),
            s.sample,
            s.drive.map(|d| d.0),
            s.release,
            self.slave_deadline(),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    /// Runs what is due of the slave at `at`.
    pub(super) fn slave_fire(
        &mut self,
        at: Ticks,
        scl: &impl Line,
        sda: &impl Line,
        log: &mut Vec<String>,
    ) {
        if !self.slave.on || self.slave.slept.is_some() {
            return;
        }
        let (scl, sda) = (scl.level(at), sda.level(at));
        if self.slave.begins.take_if(|t| *t <= at).is_some() {
            (self.slave.seen, self.slave.scl, self.slave.sda) = (at, scl, sda);
            return;
        }
        if self.slave.sample.is_some_and(|t| t <= at) {
            self.sampled(sda);
        }
        let (was_scl, was_sda) = (self.slave.scl, self.slave.sda);
        (self.slave.seen, self.slave.scl, self.slave.sda) = (at, scl, sda);
        if scl != was_scl {
            self.slave.changed = at;
            if scl {
                self.slave.sample = Some(at + self.time(SDA_SAMPLE, 0x1FF));
            } else {
                if self.slave.sample.is_some() {
                    self.sampled(was_sda);
                }
                self.scl_fell(at, log);
            }
        } else if sda != was_sda && scl {
            self.slave.sample = None;
            self.slave.drive = None;
            self.slave.addressed = false;
            self.sda = true;
            if sda {
                // A STOP.
                self.busy = false;
                self.slave.phase = Phase::Idle;
                if std::mem::take(&mut self.slave.taken) {
                    self.raw |= TRANS_COMPLETE;
                }
            } else {
                self.busy = true;
                self.raw |= DET_START;
                self.slave.phase = Phase::Address;
                self.slave.bit = 0;
                self.slave.shift = 0;
                self.slave.changed = at;
            }
        }
        if let Some((_, level)) = self.slave.drive.take_if(|d| d.0 <= at) {
            self.sda = level;
        }
        if self.slave.release.take_if(|t| *t <= at).is_some() {
            self.scl = true;
            self.slave.changed = at;
        }
        if self.slave_deadline().is_some_and(|t| t <= at) {
            self.raw |= TIME_OUT;
            log.push("I2C slave timed out: SCL did not move".to_string());
            self.slave_reset();
        }
    }

    /// SDA read at `level` for the pulse under way.
    fn sampled(&mut self, level: bool) {
        self.slave.sample = None;
        let bit = self.slave.bit;
        match self.slave.phase {
            Phase::Address | Phase::Receive if bit < 8 => {
                self.slave.shift |= u8::from(level) << self.rx_shift(bit);
                self.slave.bit += 1;
            }
            Phase::Send => self.slave.bit += 1,
            Phase::SendAck => {
                self.slave.ack = level;
                self.resp_rec = !level;
                if level {
                    self.raw |= NACK;
                }
            }
            _ => {}
        }
    }

    /// SCL fell at `t`, its pulse's bit read.
    fn scl_fell(&mut self, t: Ticks, log: &mut Vec<String>) {
        match self.slave.phase {
            Phase::Address if self.slave.bit == 8 => {
                let byte = self.slave.shift;
                let me = (self.reg(SLAVE_ADDR) & 0x7F) as u8;
                let general = byte == 0 && self.reg(CTR) & ADDR_BROADCASTING_EN != 0;
                if byte >> 1 != me && !general {
                    self.slave.phase = Phase::Idle;
                    return;
                }
                if general {
                    self.raw |= GENERAL_CALL;
                }
                self.slave.reads = byte & 1 != 0;
                self.slave.addressed = true;
                self.slave.taken = true;
                self.slave.phase = Phase::AddressAck;
                self.slave_drives(t, false);
                let way = if self.slave.reads { "read" } else { "write" };
                log.push(format!("I2C slave {:#04x} addressed to {way}", byte >> 1));
            }
            Phase::AddressAck if self.slave.reads => self.send_next(t, 0),
            Phase::AddressAck => self.receive_next(t),
            Phase::Receive if self.slave.bit == 8 => {
                self.store_rx(self.slave.shift);
                self.slave.phase = Phase::ReceiveAck;
                self.slave.ack = self.ack_level();
                if self.stretches() && self.rx.len() >= FIFO {
                    self.hold_scl(2);
                } else if self.stretches() && self.reg(STRETCH_CONF) & ACK_CTL_EN != 0 {
                    self.hold_scl(3);
                } else {
                    self.slave_drives(t, self.slave.ack);
                }
            }
            Phase::ReceiveAck => {
                self.raw |= BYTE_TRANS_DONE;
                let nack = self.slave.ack;
                let ack = if nack { "NACK" } else { "ACK" };
                log.push(format!(
                    "I2C slave received {:#04x}, sent {ack}",
                    self.slave.shift
                ));
                self.receive_next(t);
                if nack {
                    self.slave.phase = Phase::Idle;
                }
            }
            Phase::Send if self.slave.bit == 8 => {
                self.slave.phase = Phase::SendAck;
                self.slave_drives(t, true);
            }
            Phase::Send => self.slave_drives(t, self.slave_bit()),
            Phase::SendAck => {
                self.raw |= BYTE_TRANS_DONE;
                let nack = self.slave.ack;
                let ack = if nack { "NACK" } else { "ACK" };
                log.push(format!(
                    "I2C slave sent {:#04x}, got {ack}",
                    self.slave.shift
                ));
                if nack {
                    self.slave.phase = Phase::Idle;
                } else {
                    self.send_next(t, 1);
                }
            }
            _ => {}
        }
    }

    /// The master writes the next byte after SCL's fall at `t`.
    fn receive_next(&mut self, t: Ticks) {
        self.slave.phase = Phase::Receive;
        self.slave.bit = 0;
        self.slave.shift = 0;
        self.slave_drives(t, true);
    }

    /// The master reads the next byte after SCL's fall at `t`: it stretches for `cause`,
    /// the first byte's always, or the TX FIFO being empty.
    fn send_next(&mut self, t: Ticks, cause: u32) {
        self.slave.phase = Phase::Send;
        self.slave.bit = 0;
        if self.stretches() && (cause == 0 || self.tx.is_empty()) {
            self.slave_drives(t, true);
            self.hold_scl(cause);
        } else {
            self.next_sent();
            self.slave_drives(t, self.slave_bit());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A line's changes in time, high before them.
    struct Wire(Vec<(Ticks, bool)>);

    impl Line for Wire {
        fn level(&self, t: Ticks) -> bool {
            let past = self.0.iter().rev().find(|c| c.0 <= t);
            past.is_none_or(|c| c.1)
        }
        fn next_change(&self, t: Ticks) -> Option<Ticks> {
            self.0.iter().map(|c| c.0).find(|&u| u > t)
        }
    }

    #[test]
    fn a_change_on_a_tick_already_run_is_not_missed() {
        let mut i2c = I2c::reset();
        i2c.write(0, CTR, CONF_UPGATE);
        let (scl, mut sda) = (Wire(vec![]), Wire(vec![]));
        i2c.fire(0, &scl, &sda);
        // Everything due at 100 is run, for another peripheral's sake; then the circuit
        // gives SDA's fall there.
        i2c.fire(100, &scl, &sda);
        assert_eq!(i2c.next_event(&scl, &sda), None);
        sda.0.push((100, false));
        assert_eq!(i2c.next_event(&scl, &sda), Some(100));
        i2c.fire(100, &scl, &sda);
        assert_eq!(i2c.raw & DET_START, DET_START);
        assert_eq!(i2c.next_event(&scl, &sda), None);
        // A line that changed between the events, as when the program takes the signal from
        // another pad, changes from now on, not from the last event.
        i2c.settle(500);
        sda.0 = vec![];
        assert_eq!(i2c.next_event(&scl, &sda), Some(500));
    }
}
