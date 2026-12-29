//! The I2C controller as a master.
//!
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

use simf_mcu::Ticks;

use super::super::uart::Line;
use super::*;

/// What the master does at its next tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Step {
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
pub(super) enum Pulse {
    Bit,
    Stop,
    Restart,
}

impl I2c {
    /// TRANS_START at `now`.
    pub(super) fn trans_start(&mut self, now: Ticks) -> Vec<String> {
        let ctr = self.reg(CTR);
        let mut warnings = Vec::new();
        if ctr & MS_MODE == 0 {
            return warnings; // a slave's: see `slave`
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
    pub(super) fn stop_all(&mut self) {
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

    pub(super) fn reading(&self) -> bool {
        self.comd.get(self.cmd).is_some_and(|c| c >> 11 & 7 == 3)
    }

    fn start_byte(&mut self) {
        self.bit = 0;
        self.shift = 0;
        if !self.reading() {
            self.shift = self.take_tx().unwrap_or_else(|| {
                self.raw |= MST_TXFIFO_UDF;
                0xFF
            });
        }
    }

    /// The master's next event, if any; while it waits for SCL, the line's next
    /// change it knows of, or its deadline.
    pub(super) fn master_next(&self, scl: &impl Line) -> Option<Ticks> {
        match self.step {
            Step::Idle | Step::Suspended => None,
            Step::WaitHigh => {
                // A rise on the very tick of the last look, given after it, still counts.
                let missed = scl.level(self.at).then_some(self.at);
                let change = missed.or_else(|| scl.next_change(self.at));
                [change, self.deadline.map(|d| d.0)]
                    .into_iter()
                    .flatten()
                    .min()
            }
            _ => Some(self.at),
        }
    }

    /// Runs what is due of the master at `at`.
    pub(super) fn master_fire(
        &mut self,
        at: Ticks,
        scl: &impl Line,
        sda: &impl Line,
        fired: &mut Fired,
    ) {
        // A step may make the next one due at once.
        while self.master_next(scl) == Some(at) || self.step == Step::WaitHigh && scl.level(at) {
            if !self.step_at(at, scl, sda, &mut fired.log, &mut fired.warnings) {
                break;
            }
        }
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
                        self.shift |= u8::from(level) << self.rx_shift(self.bit);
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
                    self.store_rx(self.shift);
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
        self.shift >> self.tx_shift(self.bit) & 1 != 0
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
