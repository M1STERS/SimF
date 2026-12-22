//! The I2C controller as a master (TRM v1.4 chapter 28, `0x6001_3000`): its command
//! list, FIFOs and timing on SCL and SDA, output signals 53/54 of the GPIO matrix
//! (open drain by the pads' PAD_DRIVER, as esp-hal sets them; a 1 releases the line).
//!
//! - **I2C_SCLK** (§28.4.1, Register 28.16) is XTAL_CLK (12 ticks a cycle) or RC_FAST_CLK
//!   (192/7 ticks) divided by SCLK_DIV_NUM + 1 + A/B; each phase's length is rounded
//!   down to a tick from its start (an assumption: the TRM does not say how the
//!   fraction is spread). With SCLK_ACTIVE clear nothing runs (warned of).
//! - **The timing** (§28.4.7, Figure 28.4-1) in I2C_SCLK cycles T: SCL low lasts
//!   (LOW_PERIOD + 1)·T, then is released; SDA takes a bit's level (SDA_HOLD_TIME + 1)·T
//!   after SCL falls (the register's "hold after the falling edge", where §28.4.7's text
//!   says before it). The master looks at SCL (WAIT_HIGH_PERIOD + 1)·T after releasing
//!   it: high, it pulls it low (HIGH_PERIOD + 1)·T later and samples SDA at
//!   (SDA_SAMPLE_TIME + 1)·T from the release, so a period is LOW + WAIT_HIGH + HIGH + 3
//!   cycles as the TRM's fSCL formula gives; still low (a slave stretching the clock),
//!   it waits until SCL is seen high and counts the sample and the high period from
//!   there (the TRM only says the high period "may be incorrect": an assumption). A
//!   START pulls SDA low (RSTART_SETUP_TIME + 1)·T after SCL is high (after TRANS_START
//!   from an idle bus) and SCL low (START_HOLD_TIME + 1)·T later; a STOP releases SDA
//!   (STOP_SETUP_TIME + 1)·T after SCL rose, and the bus is free (STOP_HOLD_TIME + 1)·T
//!   later. These registers and CTR's mode bits take effect at CONF_UPGATE (Table
//!   28.4-1).
//! - **Commands** (§28.4.9): TRANS_START runs COMD0–7 in order: RSTART, WRITE (bytes
//!   from the TX FIFO, the slave's ACK checked against ack_exp when ack_check_en is
//!   set), READ (bytes to the RX FIFO, ack_value sent), STOP (the sequence ends) and
//!   END (SCL held low, END_DETECT; the next TRANS_START resumes at COMD0 as if SCL had
//!   just fallen). Each command's CMD_DONE sets when it ends. A NACK not expected
//!   raises NACK and sends a STOP; the rest is not run. Arbitration is lost (with
//!   ARBITRATION_EN) when SDA reads low while the master sends a 1: both lines are
//!   released and the master stops (an assumption, as the TRM gives no algorithm).
//! - **RESP_REC** (SR bit 0) reads 1 after the slave's ACK and 0 after its NACK: the
//!   opposite of Register 28.19's text, because esp-hal, tested on boards, takes
//!   TRANS_COMPLETE with RESP_REC clear for a NACK.
//! - **Timeouts** (§28.4.8) are counted only while the master waits for SCL to rise:
//!   TIME_OUT (with TIME_OUT_EN) after 2^TIME_OUT_VALUE cycles, SCL_ST_TO and
//!   SCL_MAIN_ST_TO after 2^their values; the first releases both lines and stops.
//! - **Bus clear** (SCL_RST_SLV_EN at CONF_UPGATE): SCL_RST_SLV_NUM pulses on SCL with
//!   SDA released, then the bit clears itself.
//! - **The FIFOs** (§28.4.10): 32 bytes each through DATA, with their counts,
//!   pointers, watermarks, overflows and underflows. Not modeled, warned of: slave
//!   mode, the non-FIFO mode, sampling on SCL's low level, the forced-low pads
//!   (SCL_PD_EN, SDA_PD_EN). The glitch filters are not modeled (they remove pulses
//!   shorter than their thresholds, which an ideal circuit does not have).

use std::collections::VecDeque;

use simf_mcu::Ticks;

use super::uart::Line;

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
const DATE: u32 = 0xF8;

/// Each register word's writable bits and reset value (Registers 28.1–28.34), by
/// offset / 4; CTR's write-only bits (5, 10, 11) and the read-only, write-to-clear
/// and FIFO registers are handled apart.
const WORDS: [(u32, u32, u32); 21] = [
    (SCL_LOW, 0x1FF, 0),
    (CTR, 0x7FFF & !(1 << 5 | 1 << 10 | 1 << 11), 0x20B),
    (TO, 0x3F, 0x10),
    (0x10, 0x8000_7FFF, 0), // SLAVE_ADDR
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
    (0x84, 0x37FF, 0), // SCL_STRETCH_CONF (bit 11 is write-only)
    (DATE, 0xFFFF_FFFF, 0x2007_0201),
    (COMD0, 0, 0), // the commands: masked apart
];

/// The words CONF_UPGATE latches (Table 28.4-1).
const LATCHED: [u32; 16] = [
    SCL_LOW,
    CTR,
    TO,
    0x10,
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
    0x84,
];

// CTR's bits.
const SAMPLE_SCL_LEVEL: u32 = 1 << 2;
const MS_MODE: u32 = 1 << 4;
const TRANS_START_BIT: u32 = 1 << 5;
const TX_LSB_FIRST: u32 = 1 << 6;
const RX_LSB_FIRST: u32 = 1 << 7;
const ARBITRATION_EN: u32 = 1 << 9;
const FSM_RST: u32 = 1 << 10;
const CONF_UPGATE: u32 = 1 << 11;
// FIFO_CONF's.
const NONFIFO_EN: u32 = 1 << 10;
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
const INTS: u32 = 0x3_FFFF;

const FIFO: usize = 32;
const CMD_DONE: u32 = 1 << 31;

/// What the master does at its next tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Idle,
    /// SDA falls: a START.
    StartSda,
    /// SCL falls after a START: the RSTART ends.
    StartScl,
    /// SDA takes the level of the pulse to come (a bit, or a STOP's or RSTART's).
    Sda,
    /// SCL is released.
    Release,
    /// SCL is looked at, WAIT_HIGH + 1 after its release.
    Check,
    /// SCL is stretched: waiting for it to be seen high.
    WaitHigh,
    /// SDA is sampled.
    Sample,
    /// SCL is pulled low.
    Fall,
    /// SDA is released: a STOP.
    StopSda,
    /// The bus is free after a STOP.
    BusFree,
    /// An END holds SCL low.
    Suspended,
    /// Bus clear: SCL low, then released.
    ClearLow,
    ClearHigh,
}

/// What a clock pulse is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pulse {
    Bit,
    Stop,
    Restart,
}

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
    /// Whether a transfer is under way (not idle, not held at an END).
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
                    | 3 << 14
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
            (Step::Idle, _) => 0,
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
                }
                if value & CONF_UPGATE != 0 {
                    for &o in &LATCHED {
                        self.active[o as usize / 4] = self.regs[o as usize / 4];
                    }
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
            }
        }
        warnings
    }

    /// TRANS_START at `now`.
    fn trans_start(&mut self, now: Ticks) -> Vec<String> {
        let ctr = self.reg(CTR);
        let mut warnings = Vec::new();
        if ctr & MS_MODE == 0 {
            warnings.push(
                "the program started the I2C controller in slave mode, which SimF does not \
                 model: nothing happens"
                    .to_string(),
            );
            return warnings;
        }
        if self.regs[CLK_CONF as usize / 4] & SCLK_ACTIVE == 0 {
            warnings.push(
                "the program started the I2C controller with SCLK_ACTIVE clear, its clock off: \
                 nothing happens"
                    .to_string(),
            );
            return warnings;
        }
        if self.regs[FIFO_CONF as usize / 4] & NONFIFO_EN != 0 {
            warnings.push(unmodeled("non-FIFO mode (NONFIFO_EN)"));
        }
        if ctr & SAMPLE_SCL_LEVEL != 0 {
            warnings.push(unmodeled("sampling on SCL's low level (SAMPLE_SCL_LEVEL)"));
        }
        match self.step {
            Step::Idle => {
                self.cmd = 0;
                self.arb_lost = false;
                self.next_command(now, &mut warnings);
            }
            Step::Suspended => {
                self.cmd = 0;
                self.fall = now;
                self.next_command(now, &mut warnings);
            }
            _ => warnings.push(
                "the program set TRANS_START while the I2C controller was running: SimF \
                 ignores it"
                    .to_string(),
            ),
        }
        warnings
    }

    /// Releases both lines and stops.
    fn stop_all(&mut self) {
        self.scl = true;
        self.sda = true;
        self.busy = false;
        self.step = Step::Idle;
        self.deadline = None;
    }

    fn done(&mut self) {
        if let Some(c) = self.comd.get_mut(self.cmd) {
            *c |= CMD_DONE;
        }
        self.cmd += 1;
    }

    /// Starts command `self.cmd` at `t`, SCL low since `self.fall` if the bus is ours.
    fn next_command(&mut self, t: Ticks, warnings: &mut Vec<String>) {
        loop {
            let Some(&c) = self.comd.get(self.cmd) else {
                warnings.push(
                    "the I2C controller ran past COMD7 without a STOP or END (§28.4.9): it \
                     stops"
                        .to_string(),
                );
                self.step = Step::Idle;
                return;
            };
            let op = c >> 11 & 7;
            match op {
                6 => {
                    if self.busy {
                        self.pulse = Pulse::Restart;
                        self.step = Step::Sda;
                        self.at = self.fall + self.time(SDA_HOLD, 0x1FF);
                    } else {
                        self.step = Step::StartSda;
                        self.at = t + self.time(RSTART_SETUP, 0x1FF);
                    }
                    return;
                }
                1 | 3 => {
                    if !self.busy {
                        warnings.push(
                            "the I2C controller's command list has a WRITE or READ before \
                             any RSTART: SimF stops it"
                                .to_string(),
                        );
                        self.step = Step::Idle;
                        return;
                    }
                    self.left = c & 0xFF;
                    if self.left == 0 {
                        warnings.push(
                            "the I2C controller ran a WRITE or READ of 0 bytes, which the \
                             TRM does not define (byte_num is 1 to 255): SimF skips it"
                                .to_string(),
                        );
                        self.done();
                        continue;
                    }
                    self.start_byte();
                    self.pulse = Pulse::Bit;
                    self.step = Step::Sda;
                    self.at = self.fall + self.time(SDA_HOLD, 0x1FF);
                    return;
                }
                2 => {
                    if self.busy {
                        self.pulse = Pulse::Stop;
                        self.step = Step::Sda;
                        self.at = self.fall + self.time(SDA_HOLD, 0x1FF);
                    } else {
                        self.done();
                        self.raw |= TRANS_COMPLETE;
                        self.step = Step::Idle;
                    }
                    return;
                }
                4 => {
                    self.done();
                    self.raw |= END_DETECT;
                    self.step = Step::Suspended;
                    return;
                }
                _ => {
                    warnings.push(format!(
                        "the I2C controller's COMD{} has op_code {op}, which §28.4.9 does not \
                         define: it stops",
                        self.cmd
                    ));
                    self.step = Step::Idle;
                    return;
                }
            }
        }
    }

    fn reading(&self) -> bool {
        self.comd.get(self.cmd).is_some_and(|c| c >> 11 & 7 == 3)
    }

    fn start_byte(&mut self) {
        self.bit = 0;
        self.shift = 0;
        if !self.reading() {
            let old = self.tx.len();
            match self.tx.pop_front() {
                Some(b) => {
                    self.shift = b;
                    self.ptr[0] = (self.ptr[0] + 1) & 31;
                }
                None => {
                    self.raw |= MST_TXFIFO_UDF;
                    self.shift = 0xFF;
                }
            }
            self.set_tx_level(old);
        }
    }

    /// The master's next event, if any; while it waits for SCL, the line's next
    /// change it knows of, or its deadline.
    pub(crate) fn next_event(&self, scl: &impl Line) -> Option<Ticks> {
        match self.step {
            Step::Idle | Step::Suspended => None,
            Step::WaitHigh => {
                let change = scl.next_change(self.at);
                [change, self.deadline.map(|d| d.0)]
                    .into_iter()
                    .flatten()
                    .min()
            }
            _ => Some(self.at),
        }
    }

    /// Runs what is due at `at`.
    pub(crate) fn fire(&mut self, at: Ticks, scl: &impl Line, sda: &impl Line) -> Fired {
        let mut fired = Fired::default();
        let mut warnings = Vec::new();
        // A step may make the next one due at once.
        while self.next_event(scl) == Some(at) || self.step == Step::WaitHigh && scl.level(at) {
            if !self.step_at(at, scl, sda, &mut fired.log, &mut warnings) {
                break;
            }
        }
        fired.warnings = warnings;
        let outputs = (self.scl, self.sda);
        fired.output = outputs != self.shown;
        self.shown = outputs;
        fired
    }

    /// One step at `at`: whether it did something.
    fn step_at(
        &mut self,
        at: Ticks,
        scl: &impl Line,
        sda: &impl Line,
        log: &mut Vec<String>,
        warnings: &mut Vec<String>,
    ) -> bool {
        match self.step {
            Step::Idle | Step::Suspended => return false,
            Step::StartSda => {
                self.sda = false;
                self.busy = true;
                self.raw |= TRANS_START | DET_START;
                self.step = Step::StartScl;
                self.at = at + self.time(START_HOLD, 0x1FF);
            }
            Step::StartScl => {
                self.scl = false;
                self.fall = at;
                self.done();
                self.next_command(at, warnings);
            }
            Step::Sda => {
                self.sda = match self.pulse {
                    Pulse::Stop => false,
                    Pulse::Restart => true,
                    Pulse::Bit => self.bit_level(),
                };
                self.step = Step::Release;
                self.at = self.fall + self.time(SCL_LOW, 0x1FF);
                self.at = self.at.max(at);
            }
            Step::Release => {
                self.scl = true;
                self.released = at;
                self.step = Step::Check;
                self.at = at + self.cycles(u64::from(self.reg(SCL_HIGH) >> 9 & 0x7F) + 1);
            }
            Step::Check => {
                if scl.level(at) {
                    let rise = self.released;
                    self.high(rise, at, at);
                } else {
                    self.step = Step::WaitHigh;
                    self.deadline = self.stretch_deadline();
                    self.at = at;
                }
            }
            Step::WaitHigh => {
                if scl.level(at) {
                    self.deadline = None;
                    self.high(at, at, at);
                } else if let Some((d, ints)) = self.deadline
                    && at >= d
                {
                    self.raw |= ints;
                    log.push("I2C master timed out waiting for SCL to rise".to_string());
                    self.stop_all();
                } else {
                    self.at = at;
                    return false;
                }
            }
            Step::Sample => {
                let level = sda.level(at);
                let read = self.reading();
                if self.bit < 8 {
                    if read {
                        let k = if self.reg(CTR) & RX_LSB_FIRST != 0 {
                            self.bit
                        } else {
                            7 - self.bit
                        };
                        self.shift |= u8::from(level) << k;
                    } else if self.bit_level() && !level && self.reg(CTR) & ARBITRATION_EN != 0 {
                        self.raw |= ARBITRATION_LOST;
                        self.arb_lost = true;
                        log.push("I2C master lost arbitration".to_string());
                        self.stop_all();
                        return true;
                    }
                } else if !read {
                    self.resp_rec = !level;
                    let c = self.comd[self.cmd];
                    if c >> 8 & 1 != 0 && u32::from(level) != c >> 9 & 1 {
                        self.nack = true;
                    }
                }
                self.step = Step::Fall;
                self.at = self.fall_at.max(at);
            }
            Step::Fall => {
                self.scl = false;
                self.fall = at;
                let hold = self.time(SDA_HOLD, 0x1FF);
                if self.bit < 8 {
                    self.bit += 1;
                    self.step = Step::Sda;
                    self.at = at + hold;
                    return true;
                }
                self.raw |= BYTE_TRANS_DONE;
                let c = self.comd[self.cmd];
                if self.reading() {
                    let ack = if c >> 10 & 1 == 0 { "ACK" } else { "NACK" };
                    log.push(format!("I2C master read {:#04x}, sent {ack}", self.shift));
                    let old = self.rx.len();
                    if self.rx.len() < FIFO {
                        self.rx.push_back(self.shift);
                        self.ptr[3] = (self.ptr[3] + 1) & 31;
                    } else {
                        self.raw |= RXFIFO_OVF;
                    }
                    self.set_rx_level(old);
                } else {
                    let ack = if self.resp_rec { "ACK" } else { "NACK" };
                    log.push(format!("I2C master wrote {:#04x}, got {ack}", self.shift));
                }
                if std::mem::take(&mut self.nack) {
                    self.raw |= NACK;
                    self.cmd = usize::MAX;
                    self.pulse = Pulse::Stop;
                    self.step = Step::Sda;
                    self.at = at + hold;
                    return true;
                }
                self.left -= 1;
                if self.left > 0 {
                    self.start_byte();
                    self.step = Step::Sda;
                    self.at = at + hold;
                } else {
                    self.done();
                    self.next_command(at, warnings);
                }
            }
            Step::StopSda => {
                self.sda = true;
                self.busy = false;
                self.raw |= TRANS_COMPLETE;
                if self.cmd != usize::MAX {
                    self.done();
                }
                self.step = Step::BusFree;
                self.at = at + self.time(STOP_HOLD, 0x1FF);
            }
            Step::BusFree => self.step = Step::Idle,
            Step::ClearLow => {
                if self.clear_left == 0 {
                    self.regs[SP_CONF as usize / 4] &= !SCL_RST_SLV_EN;
                    self.active[SP_CONF as usize / 4] &= !SCL_RST_SLV_EN;
                    self.step = Step::Idle;
                } else {
                    self.scl = false;
                    self.step = Step::ClearHigh;
                    self.at = at + self.time(SCL_LOW, 0x1FF);
                }
            }
            Step::ClearHigh => {
                self.scl = true;
                self.clear_left -= 1;
                let high = self.reg(SCL_HIGH);
                self.step = Step::ClearLow;
                self.at =
                    at + self.cycles(u64::from(high & 0x1FF) + u64::from(high >> 9 & 0x7F) + 2);
            }
        }
        true
    }

    /// The level SDA takes for the bit about to be clocked.
    fn bit_level(&self) -> bool {
        let read = self.reading();
        if self.bit == 8 {
            return if read {
                self.comd[self.cmd] >> 10 & 1 != 0
            } else {
                true
            };
        }
        if read {
            return true;
        }
        let k = if self.reg(CTR) & TX_LSB_FIRST != 0 {
            self.bit
        } else {
            7 - self.bit
        };
        self.shift >> k & 1 != 0
    }

    /// SCL is high, risen at `rise` and counted high from `from`, at `now`: the rest of
    /// the pulse.
    fn high(&mut self, rise: Ticks, from: Ticks, now: Ticks) {
        match self.pulse {
            Pulse::Bit => {
                self.fall_at = from + self.time(SCL_HIGH, 0x1FF);
                self.step = Step::Sample;
                self.at = (rise + self.time(SDA_SAMPLE, 0x1FF)).max(now);
            }
            Pulse::Stop => {
                self.step = Step::StopSda;
                self.at = (rise + self.time(STOP_SETUP, 0x1FF)).max(now);
            }
            Pulse::Restart => {
                self.step = Step::StartSda;
                self.at = (rise + self.time(RSTART_SETUP, 0x1FF)).max(now);
            }
        }
    }

    /// The first timeout of a wait for SCL from its release, with its interrupts.
    fn stretch_deadline(&self) -> Option<(Ticks, u32)> {
        let to = self.reg(TO);
        let mut limits = vec![
            (u64::from(self.reg(ST_TO) & 0x1F), SCL_ST_TO),
            (u64::from(self.reg(MAIN_ST_TO) & 0x1F), SCL_MAIN_ST_TO),
        ];
        if to & TIME_OUT_EN != 0 {
            limits.push((u64::from(to & 0x1F), TIME_OUT));
        }
        let first = limits.iter().map(|l| l.0).min()?;
        let ints = limits
            .iter()
            .filter(|l| l.0 == first)
            .fold(0, |i, l| i | l.1);
        Some((self.released + self.cycles(1 << first), ints))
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
