//! The I2C controller (TRM v1.4 chapter 28, `0x6001_3000`): its registers and FIFOs, as a
//! [`master`] or a [`slave`] on SCL and SDA, output signals 53/54 of the GPIO matrix (open
//! drain by the pads' PAD_DRIVER, as esp-hal sets them; a 1 releases the line).
//!
//! - **I2C_SCLK** (§28.4.1, Register 28.16) is XTAL_CLK (12 ticks a cycle) or RC_FAST_CLK
//!   (192/7 ticks) divided by SCLK_DIV_NUM + 1 + A/B; each phase's length is rounded
//!   down to a tick from its start (an assumption: the TRM does not say how the
//!   fraction is spread). With SCLK_ACTIVE clear nothing runs (warned of).
//! - **The FIFOs** (§28.4.10): 32 bytes each through DATA, with their counts,
//!   pointers, watermarks, overflows and underflows. Not modeled, warned of: the
//!   non-FIFO mode, sampling on SCL's low level, the forced-low pads
//!   (SCL_PD_EN, SDA_PD_EN). The glitch filters are not modeled (they remove pulses
//!   shorter than their thresholds, which an ideal circuit does not have).

mod master;
mod slave;

use std::collections::VecDeque;

use simf_mcu::Ticks;

use super::uart::Line;
use master::{Pulse, Step};

pub(crate) const BASE: u32 = 0x6001_3000;
/// The interrupt matrix's source (I2C_EXT0_INTR, Table 8.3-1).
pub(crate) const SOURCE: u32 = 29;
/// The GPIO matrix's signals, in and out (Table 5.11-1); both default to 1.
pub(crate) const SCL: usize = 53;
pub(crate) const SDA: usize = 54;

const SCL_LOW: u32 = 0x00;
const CTR: u32 = 0x04;
const SR: u32 = 0x08;
const TO: u32 = 0x0C;
const SLAVE_ADDR: u32 = 0x10;
const FIFO_ST: u32 = 0x14;
const FIFO_CONF: u32 = 0x18;
pub(crate) const DATA: u32 = 0x1C;
const INT_RAW: u32 = 0x20;
const INT_CLR: u32 = 0x24;
const INT_ENA: u32 = 0x28;
const INT_ST: u32 = 0x2C;
const SDA_HOLD: u32 = 0x30;
const SDA_SAMPLE: u32 = 0x34;
const SCL_HIGH: u32 = 0x38;
const START_HOLD: u32 = 0x40;
const RSTART_SETUP: u32 = 0x44;
const STOP_HOLD: u32 = 0x48;
const STOP_SETUP: u32 = 0x4C;
const CLK_CONF: u32 = 0x54;
const COMD0: u32 = 0x58;
const ST_TO: u32 = 0x78;
const MAIN_ST_TO: u32 = 0x7C;
const SP_CONF: u32 = 0x80;
const STRETCH_CONF: u32 = 0x84;
const DATE: u32 = 0xF8;

/// Each register word's writable bits and reset value (Registers 28.1–28.34), by
/// offset / 4; CTR's write-only bits (5, 10, 11) and the read-only, write-to-clear
/// and FIFO registers are handled apart.
const WORDS: [(u32, u32, u32); 21] = [
    (SCL_LOW, 0x1FF, 0),
    (CTR, 0x7FFF & !(1 << 5 | 1 << 10 | 1 << 11), 0x20B),
    (TO, 0x3F, 0x10),
    (SLAVE_ADDR, 0x8000_7FFF, 0),
    (FIFO_CONF, 0x7FFF, 0x408B),
    (INT_ENA, 0x3_FFFF, 0),
    (SDA_HOLD, 0x1FF, 0),
    (SDA_SAMPLE, 0x1FF, 0),
    (SCL_HIGH, 0xFFFF, 0),
    (START_HOLD, 0x1FF, 8),
    (RSTART_SETUP, 0x1FF, 8),
    (STOP_HOLD, 0x1FF, 8),
    (STOP_SETUP, 0x1FF, 8),
    (0x50, 0x3FF, 0x300), // FILTER_CFG
    (CLK_CONF, 0x3F_FFFF, 0x20_0000),
    (ST_TO, 0x1F, 0x10),
    (MAIN_ST_TO, 0x1F, 0x10),
    (SP_CONF, 0xFF, 0),
    (STRETCH_CONF, 0x37FF, 0), // (bit 11 is write-only)
    (DATE, 0xFFFF_FFFF, 0x2007_0201),
    (COMD0, 0, 0), // the commands: masked apart
];

/// The words CONF_UPGATE latches (Table 28.4-1).
const LATCHED: [u32; 16] = [
    SCL_LOW,
    CTR,
    TO,
    SLAVE_ADDR,
    SDA_HOLD,
    SDA_SAMPLE,
    SCL_HIGH,
    START_HOLD,
    RSTART_SETUP,
    STOP_HOLD,
    STOP_SETUP,
    0x50,
    ST_TO,
    MAIN_ST_TO,
    SP_CONF,
    STRETCH_CONF,
];

// CTR's bits.
const SAMPLE_SCL_LEVEL: u32 = 1 << 2;
const RX_FULL_ACK_LEVEL: u32 = 1 << 3;
const MS_MODE: u32 = 1 << 4;
const TRANS_START_BIT: u32 = 1 << 5;
const TX_LSB_FIRST: u32 = 1 << 6;
const RX_LSB_FIRST: u32 = 1 << 7;
const ARBITRATION_EN: u32 = 1 << 9;
const FSM_RST: u32 = 1 << 10;
const CONF_UPGATE: u32 = 1 << 11;
const ADDR_BROADCASTING_EN: u32 = 1 << 14;
// SLAVE_ADDR's.
const ADDR_10BIT_EN: u32 = 1 << 31;
// SCL_STRETCH_CONF's.
const STRETCH_EN: u32 = 1 << 10;
const STRETCH_CLR: u32 = 1 << 11;
const ACK_CTL_EN: u32 = 1 << 12;
const ACK_LVL: u32 = 1 << 13;
// FIFO_CONF's.
const NONFIFO_EN: u32 = 1 << 10;
const FIFO_ADDR_CFG_EN: u32 = 1 << 11;
const RX_FIFO_RST: u32 = 1 << 12;
const TX_FIFO_RST: u32 = 1 << 13;
const FIFO_PRT_EN: u32 = 1 << 14;
// CLK_CONF's.
const SCLK_SEL: u32 = 1 << 20;
const SCLK_ACTIVE: u32 = 1 << 21;
// TO's.
const TIME_OUT_EN: u32 = 1 << 5;
// SCL_SP_CONF's.
const SCL_RST_SLV_EN: u32 = 1;
const PD_EN: u32 = 3 << 6;

// The interrupts (§28.6).
const RXFIFO_WM: u32 = 1 << 0;
const TXFIFO_WM: u32 = 1 << 1;
const RXFIFO_OVF: u32 = 1 << 2;
const END_DETECT: u32 = 1 << 3;
const BYTE_TRANS_DONE: u32 = 1 << 4;
const ARBITRATION_LOST: u32 = 1 << 5;
const MST_TXFIFO_UDF: u32 = 1 << 6;
const TRANS_COMPLETE: u32 = 1 << 7;
const TIME_OUT: u32 = 1 << 8;
const TRANS_START: u32 = 1 << 9;
const NACK: u32 = 1 << 10;
const TXFIFO_OVF: u32 = 1 << 11;
const RXFIFO_UDF: u32 = 1 << 12;
const SCL_ST_TO: u32 = 1 << 13;
const SCL_MAIN_ST_TO: u32 = 1 << 14;
const DET_START: u32 = 1 << 15;
const SLAVE_STRETCH: u32 = 1 << 16;
const GENERAL_CALL: u32 = 1 << 17;
const INTS: u32 = 0x3_FFFF;

const FIFO: usize = 32;
const CMD_DONE: u32 = 1 << 31;

#[derive(Debug, Clone)]
pub(crate) struct I2c {
    regs: [u32; 64],
    /// What CONF_UPGATE latched of [`LATCHED`].
    active: [u32; 64],
    comd: [u32; 8],
    raw: u32,
    tx: VecDeque<u8>,
    rx: VecDeque<u8>,
    /// The FIFOs' 5-bit pointers: TX read and write, RX read and write.
    ptr: [u8; 4],
    step: Step,
    at: Ticks,
    pulse: Pulse,
    /// The command running, the bytes left in it, the bit of its byte (8: the ACK).
    cmd: usize,
    left: u32,
    bit: u32,
    shift: u8,
    /// SCL's last fall, its last release, and when its high period's count starts.
    fall: Ticks,
    released: Ticks,
    fall_at: Ticks,
    /// The deadline of a stretch's wait, with the interrupts it raises.
    deadline: Option<(Ticks, u32)>,
    nack: bool,
    resp_rec: bool,
    arb_lost: bool,
    busy: bool,
    clear_left: u32,
    slave: slave::Slave,
    scl: bool,
    sda: bool,
    shown: (bool, bool),
}

/// What [`I2c::fire`] did.
#[derive(Debug, Default)]
pub(crate) struct Fired {
    pub(crate) output: bool,
    pub(crate) log: Vec<String>,
    pub(crate) warnings: Vec<String>,
}

fn unmodeled(what: &str) -> String {
    format!("the program enabled the I2C controller's {what}, which SimF does not model")
}

impl I2c {
    /// Whether a master's transfer is under way (not held at an END).
    pub(crate) fn busy(&self) -> bool {
        !matches!(self.step, Step::Idle | Step::Suspended)
    }

    pub(crate) fn reset() -> Self {
        let mut regs = [0; 64];
        for &(offset, _, value) in &WORDS {
            regs[offset as usize / 4] = value;
        }
        I2c {
            regs,
            active: regs,
            comd: [0; 8],
            raw: TXFIFO_WM,
            tx: VecDeque::new(),
            rx: VecDeque::new(),
            ptr: [0; 4],
            step: Step::Idle,
            at: 0,
            pulse: Pulse::Bit,
            cmd: 0,
            left: 0,
            bit: 0,
            shift: 0,
            fall: 0,
            released: 0,
            fall_at: 0,
            deadline: None,
            nack: false,
            resp_rec: false,
            arb_lost: false,
            busy: false,
            clear_left: 0,
            slave: slave::Slave::new(),
            scl: true,
            sda: true,
            shown: (true, true),
        }
    }

    fn reg(&self, offset: u32) -> u32 {
        self.active[offset as usize / 4]
    }

    pub(crate) fn int_st(&self) -> u32 {
        self.raw & self.regs[INT_ENA as usize / 4]
    }

    /// The output signal `signal`'s level ([`SCL`] or [`SDA`]).
    pub(crate) fn level(&self, signal: usize) -> bool {
        if signal == SCL { self.scl } else { self.sda }
    }

    /// Ticks for `cycles` of I2C_SCLK, rounded down, at least 1.
    fn cycles(&self, cycles: u64) -> Ticks {
        let conf = self.regs[CLK_CONF as usize / 4];
        let (src_num, src_den) = if conf & SCLK_SEL != 0 {
            (192, 7)
        } else {
            (12, 1)
        };
        let num = u64::from(conf & 0xFF) + 1;
        let a = u64::from(conf >> 8 & 0x3F);
        let b = u64::from(conf >> 14 & 0x3F);
        let (d_num, d_den) = if a != 0 && b != 0 {
            (b * num + a, b)
        } else {
            (num, 1)
        };
        (cycles * src_num * d_num / (src_den * d_den)).max(1)
    }

    /// A timing register's `+ 1` in ticks.
    fn time(&self, offset: u32, mask: u32) -> Ticks {
        self.cycles(u64::from(self.reg(offset) & mask) + 1)
    }

    fn set_tx_level(&mut self, old: usize) {
        let thr = (self.regs[FIFO_CONF as usize / 4] >> 5 & 0x1F) as usize;
        if self.regs[FIFO_CONF as usize / 4] & FIFO_PRT_EN != 0 && self.tx.len() < thr && old >= thr
        {
            self.raw |= TXFIFO_WM;
        }
    }

    fn set_rx_level(&mut self, old: usize) {
        let thr = (self.regs[FIFO_CONF as usize / 4] & 0x1F) as usize;
        if self.regs[FIFO_CONF as usize / 4] & FIFO_PRT_EN != 0 && self.rx.len() > thr && old <= thr
        {
            self.raw |= RXFIFO_WM;
        }
    }

    /// DATA read: the RX FIFO's oldest byte, which it takes.
    pub(crate) fn pop(&mut self) {
        let old = self.rx.len();
        if self.rx.pop_front().is_some() {
            self.ptr[2] = (self.ptr[2] + 1) & 31;
        } else {
            self.raw |= RXFIFO_UDF;
        }
        self.set_rx_level(old);
    }

    pub(crate) fn read(&self, offset: u32) -> Option<u32> {
        let i = offset as usize / 4;
        Some(match offset {
            SR => {
                u32::from(self.resp_rec)
                    | u32::from(self.arb_lost) << 3
                    | u32::from(self.busy) << 4
                    | (self.rx.len() as u32) << 8
                    | self.slave.status()
                    | (self.tx.len() as u32) << 18
                    | self.main_state() << 24
                    | self.scl_state() << 28
            }
            FIFO_ST => {
                u32::from(self.ptr[2])
                    | u32::from(self.ptr[3]) << 5
                    | u32::from(self.ptr[0]) << 10
                    | u32::from(self.ptr[1]) << 15
            }
            DATA => u32::from(self.rx.front().copied().unwrap_or(0)),
            INT_RAW => self.raw,
            INT_CLR => 0,
            INT_ST => self.int_st(),
            o if (COMD0..COMD0 + 32).contains(&o) => self.comd[(o - COMD0) as usize / 4],
            0x100..=0x17C => {
                // The TX RAM's direct addresses (§28.4.10): the FIFO's bytes by pointer.
                let k = ((offset - 0x100) / 4) as u8;
                let back = k.wrapping_sub(self.ptr[0]) & 31;
                u32::from(self.tx.get(usize::from(back)).copied().unwrap_or(0))
            }
            0x180..=0x1FC => {
                let k = ((offset - 0x180) / 4) as u8;
                let back = k.wrapping_sub(self.ptr[2]) & 31;
                u32::from(self.rx.get(usize::from(back)).copied().unwrap_or(0))
            }
            _ if WORDS.iter().any(|&(o, _, _)| o == offset) => self.regs[i],
            _ => return None,
        })
    }

    /// SR's SCL_MAIN_STATE_LAST: 0 idle, 3 receiving, 4 sending, 5 sending an ACK, 6
    /// waiting for one.
    fn main_state(&self) -> u32 {
        if self.slave.on() {
            return self.slave.main_state();
        }
        if self.step == Step::Idle || self.pulse != Pulse::Bit {
            return 0;
        }
        let read = self.comd.get(self.cmd).is_some_and(|c| c >> 11 & 7 == 3);
        match (self.bit, read) {
            (8, true) => 5,
            (8, false) => 6,
            (_, true) => 3,
            _ => 4,
        }
    }

    /// SR's SCL_STATE_LAST: 0 idle, 3 low, 5 high.
    fn scl_state(&self) -> u32 {
        match (self.step, self.scl) {
            (Step::Idle, _) if !self.slave.busy() => 0,
            (_, false) => 3,
            (_, true) => 5,
        }
    }

    /// A store at `now`: the warnings it gives.
    pub(crate) fn write(&mut self, now: Ticks, offset: u32, value: u32) -> Vec<String> {
        let mut warnings = Vec::new();
        match offset {
            DATA => {
                if self.tx.len() < FIFO {
                    self.tx.push_back(value as u8);
                    self.ptr[1] = (self.ptr[1] + 1) & 31;
                } else {
                    self.raw |= TXFIFO_OVF;
                }
            }
            INT_RAW | INT_CLR => {
                self.raw &= !(value & INTS);
            }
            o if (COMD0..COMD0 + 32).contains(&o) => {
                self.comd[(o - COMD0) as usize / 4] = value & (CMD_DONE | 0x3FFF);
            }
            FIFO_CONF => {
                self.regs[FIFO_CONF as usize / 4] = value & 0x7FFF;
                if self.slave.on() {
                    self.slave_fifo_warnings(&mut warnings);
                }
                if value & TX_FIFO_RST != 0 {
                    let old = self.tx.len();
                    self.tx.clear();
                    self.ptr[0] = 0;
                    self.ptr[1] = 0;
                    self.set_tx_level(old.max(FIFO));
                }
                if value & RX_FIFO_RST != 0 {
                    self.rx.clear();
                    self.ptr[2] = 0;
                    self.ptr[3] = 0;
                }
            }
            CTR => {
                let i = CTR as usize / 4;
                self.regs[i] = value & WORDS[1].1;
                if value & FSM_RST != 0 {
                    self.stop_all();
                    self.slave_reset();
                }
                if value & CONF_UPGATE != 0 {
                    for &o in &LATCHED {
                        self.active[o as usize / 4] = self.regs[o as usize / 4];
                    }
                    self.slave_upgate(now, &mut warnings);
                    let sp = self.reg(SP_CONF);
                    if sp & PD_EN != 0 {
                        warnings.push(unmodeled("forced-low pads (SCL_PD_EN, SDA_PD_EN)"));
                    }
                    if sp & SCL_RST_SLV_EN != 0 && self.step == Step::Idle {
                        self.clear_left = sp >> 1 & 0x1F;
                        self.step = Step::ClearLow;
                        self.at = now;
                    }
                }
                if value & TRANS_START_BIT != 0 {
                    warnings.extend(self.trans_start(now));
                }
            }
            _ => {
                let Some(&(o, mask, _)) = WORDS.iter().find(|w| w.0 == offset) else {
                    return warnings;
                };
                self.regs[o as usize / 4] = value & mask;
                if offset == STRETCH_CONF && value & STRETCH_CLR != 0 {
                    self.clear_stretch(now);
                }
            }
        }
        warnings
    }

    /// Its next event, if any.
    pub(crate) fn next_event(&self, scl: &impl Line, sda: &impl Line) -> Option<Ticks> {
        [self.master_next(scl), self.slave_next(scl, sda)]
            .into_iter()
            .flatten()
            .min()
    }

    /// Runs what is due at `at`.
    pub(crate) fn fire(&mut self, at: Ticks, scl: &impl Line, sda: &impl Line) -> Fired {
        let mut fired = Fired::default();
        self.master_fire(at, scl, sda, &mut fired);
        self.slave_fire(at, scl, sda, &mut fired.log);
        fired.output = self.moved();
        fired
    }

    /// Whether the outputs changed since the last look.
    pub(crate) fn moved(&mut self) -> bool {
        let outputs = (self.scl, self.sda);
        std::mem::replace(&mut self.shown, outputs) != outputs
    }

    /// The next byte to send, from the TX FIFO.
    fn take_tx(&mut self) -> Option<u8> {
        let old = self.tx.len();
        let byte = self.tx.pop_front();
        if byte.is_some() {
            self.ptr[0] = (self.ptr[0] + 1) & 31;
        }
        self.set_tx_level(old);
        byte
    }

    /// A byte received, into the RX FIFO.
    fn store_rx(&mut self, byte: u8) {
        let old = self.rx.len();
        if old < FIFO {
            self.rx.push_back(byte);
            self.ptr[3] = (self.ptr[3] + 1) & 31;
        } else {
            self.raw |= RXFIFO_OVF;
        }
        self.set_rx_level(old);
    }

    /// The place in its byte of bit `k` sent, by TX_LSB_FIRST, and received, by
    /// RX_LSB_FIRST.
    fn tx_shift(&self, k: u32) -> u32 {
        if self.reg(CTR) & TX_LSB_FIRST != 0 {
            k
        } else {
            7 - k
        }
    }

    fn rx_shift(&self, k: u32) -> u32 {
        if self.reg(CTR) & RX_LSB_FIRST != 0 {
            k
        } else {
            7 - k
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sclk_cycles_come_from_the_source_and_the_divider() {
        let mut i2c = I2c::reset();
        assert_eq!(i2c.cycles(1), 12);
        i2c.regs[CLK_CONF as usize / 4] = SCLK_ACTIVE | 1;
        assert_eq!(i2c.cycles(200), 4800);
        // RC_FAST, divided by 1 + 1 + 1/2: 192/7 · 5/2 ticks a cycle.
        i2c.regs[CLK_CONF as usize / 4] = SCLK_ACTIVE | SCLK_SEL | 1 | 1 << 8 | 2 << 14;
        assert_eq!(i2c.cycles(7), 480);
    }
}
