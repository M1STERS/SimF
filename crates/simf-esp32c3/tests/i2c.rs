//! The I2C controller as a master (TRM v1.4 chapter 28): its registers' reset values,
//! the waveform on SCL and SDA in I2C_SCLK cycles from the timing registers, the
//! command list (RSTART, WRITE, READ, STOP, END), the ACK check and NACK, reads into
//! the RX FIFO, a slave stretching SCL, the timeouts, arbitration, the bus clear, the
//! interrupts and their source (29), on an open-drain bus with a scripted slave.
//!
//! The rulings where the TRM is silent are in the module's docs: SDA changes
//! (SDA_HOLD + 1)·T after SCL falls; the master looks at SCL (WAIT_HIGH + 1)·T after
//! releasing it, samples SDA (SDA_SAMPLE + 1)·T from the release and pulls SCL low
//! (HIGH + 1)·T after the look, or counts both from SCL's rise when a slave held it;
//! a START from an idle bus pulls SDA (RSTART_SETUP + 1)·T after TRANS_START; RESP_REC
//! is 1 after an ACK.

mod common;

use common::*;
use simf_esp32c3::{Boot, Esp32c3, GPIOS};
use simf_mcu::{Drive, Mcu, Ticks};
use simf_riscv::StepKind;

const I2C: u32 = 0x6001_3000;
const SCL_LOW: u32 = I2C;
const CTR: u32 = I2C + 0x04;
const SR: u32 = I2C + 0x08;
const TO: u32 = I2C + 0x0C;
const FIFO_ST: u32 = I2C + 0x14;
const FIFO_CONF: u32 = I2C + 0x18;
const DATA: u32 = I2C + 0x1C;
const INT_RAW: u32 = I2C + 0x20;
const INT_CLR: u32 = I2C + 0x24;
const INT_ENA: u32 = I2C + 0x28;
const INT_ST: u32 = I2C + 0x2C;
const SDA_HOLD: u32 = I2C + 0x30;
const SDA_SAMPLE: u32 = I2C + 0x34;
const SCL_HIGH: u32 = I2C + 0x38;
const START_HOLD: u32 = I2C + 0x40;
const RSTART_SETUP: u32 = I2C + 0x44;
const STOP_HOLD: u32 = I2C + 0x48;
const STOP_SETUP: u32 = I2C + 0x4C;
const FILTER_CFG: u32 = I2C + 0x50;
const CLK_CONF: u32 = I2C + 0x54;
const ST_TO: u32 = I2C + 0x78;
const MAIN_ST_TO: u32 = I2C + 0x7C;
const SP_CONF: u32 = I2C + 0x80;
const DATE: u32 = I2C + 0xF8;
fn comd(n: u32) -> u32 {
    I2C + 0x58 + 4 * n
}

// CTR's bits (Register 28.11).
const MS_MODE: u32 = 1 << 4;
const TRANS_START_BIT: u32 = 1 << 5;
const ARBITRATION_EN: u32 = 1 << 9;
const CONF_UPGATE: u32 = 1 << 11;
const MASTER: u32 = MS_MODE | ARBITRATION_EN | 3;

// The commands (§28.4.9).
const RSTART: u32 = 6 << 11;
const STOP: u32 = 2 << 11;
const END: u32 = 4 << 11;
const fn write(n: u32) -> u32 {
    1 << 11 | 1 << 8 | n
}
const fn read(n: u32, nack: bool) -> u32 {
    3 << 11 | (nack as u32) << 10 | n
}
const CMD_DONE: u32 = 1 << 31;

// The interrupts (§28.6).
const TXFIFO_WM: u32 = 1 << 1;
const END_DETECT: u32 = 1 << 3;
const BYTE_TRANS_DONE: u32 = 1 << 4;
const ARBITRATION_LOST: u32 = 1 << 5;
const TRANS_COMPLETE: u32 = 1 << 7;
const TIME_OUT: u32 = 1 << 8;
const TRANS_START: u32 = 1 << 9;
const NACK: u32 = 1 << 10;
const DET_START: u32 = 1 << 15;

/// The interrupt matrix's INTR_STATUS_0: the sources' levels, 0–31.
const INTR_STATUS_0: u32 = 0x600C_20F8;

const GPIO: u32 = 0x6000_4000;
const IO_MUX: u32 = 0x6000_9000;
const SDA: usize = 4;
const SCL: usize = 5;

/// I2C_SCLK from reset: XTAL_CLK, 40 MHz, 12 ticks a cycle.
const T: Ticks = 12;

/// GPIO4 (SDA) and GPIO5 (SCL) open drain on the matrix's signals 54 and 53, both ways.
fn pads() -> Vec<Op> {
    let mut ops = Vec::new();
    for (n, signal) in [(SDA as u32, 54), (SCL as u32, 53)] {
        ops.push(Op::Write(IO_MUX + 0x04 + 4 * n, 1 << 12 | 1 << 9 | 2 << 10));
        ops.push(Op::Write(GPIO + 0x74 + 4 * n, 1 << 2));
        ops.push(Op::Write(GPIO + 0x554 + 4 * n, signal));
        ops.push(Op::Write(GPIO + 0x154 + 4 * signal, 0x40 | n));
    }
    ops
}

/// Short timing: low 10 cycles, wait 3, high 5 (a period of 18), SDA 2 after a fall,
/// sampled 4 after a release, START and STOP 5 and 5.
fn timing() -> Vec<Op> {
    vec![
        Op::Write(SCL_LOW, 9),
        Op::Write(SCL_HIGH, 2 << 9 | 4),
        Op::Write(SDA_HOLD, 1),
        Op::Write(SDA_SAMPLE, 3),
        Op::Write(START_HOLD, 4),
        Op::Write(RSTART_SETUP, 4),
        Op::Write(STOP_SETUP, 4),
        Op::Write(STOP_HOLD, 4),
        Op::Write(CTR, MASTER | CONF_UPGATE),
    ]
}

/// A slave scripted by SCL pulse, counted from 1 at each release of SCL by the master
/// after a START: it pulls SDA low through the pulses of `low` (from the fall before
/// each), and holds SCL low for `stretch.1` ticks after the fall ending pulse
/// `stretch.0`.
#[derive(Default)]
struct Slave {
    low: Vec<u32>,
    stretch: Vec<(u32, Ticks)>,
}

impl Slave {
    /// ACKs at pulses 9, 18, …: `bytes` bytes written to it.
    fn acking(bytes: u32) -> Self {
        Slave {
            low: (1..=bytes).map(|b| 9 * b).collect(),
            stretch: Vec::new(),
        }
    }
}

/// A run on the bus: the master's levels of SCL and SDA as they changed, each read's
/// time and value, each store's time.
struct Bus {
    chip: Esp32c3,
    scl: Vec<(Ticks, bool)>,
    sda: Vec<(Ticks, bool)>,
    reads: Vec<(Ticks, u32)>,
    stores: Vec<Ticks>,
}

impl Bus {
    /// The master's SCL releases and falls after `from`.
    fn edges(&self, line: &[(Ticks, bool)], high: bool, from: Ticks) -> Vec<Ticks> {
        line.iter()
            .filter(|&&(t, l)| l == high && t >= from)
            .map(|&(t, _)| t)
            .collect()
    }
}

/// The wired-AND bus of the chip's open-drain pads and `slave`.
struct Wires<'a> {
    slave: &'a Slave,
    master_scl: bool,
    master_sda: bool,
    pulse: u32,
    started: bool,
    slave_low: bool,
    stretch_end: Ticks,
    scl: Vec<(Ticks, bool)>,
    sda: Vec<(Ticks, bool)>,
}

impl Wires<'_> {
    fn take(&mut self, chip: &mut Esp32c3) {
        let mut changes = Vec::new();
        chip.take_changes(&mut changes);
        for c in changes {
            let Drive::Pad { out, .. } = c.drive else {
                continue;
            };
            let level = out != Some(false);
            let t = c.ticks;
            if c.pin == SDA && level != self.master_sda {
                self.master_sda = level;
                self.sda.push((t, level));
                if !level && self.master_scl {
                    self.started = true;
                    self.pulse = 0;
                }
                chip.set_input(SDA, level && !self.slave_low, t);
            } else if c.pin == SCL && level != self.master_scl {
                self.master_scl = level;
                self.scl.push((t, level));
                if level {
                    if self.started {
                        self.pulse += 1;
                    }
                    chip.set_input(SCL, true, t.max(self.stretch_end));
                } else {
                    chip.set_input(SCL, false, t);
                    if let Some(&(_, d)) = self.slave.stretch.iter().find(|s| s.0 == self.pulse) {
                        self.stretch_end = t + d;
                    }
                    let low = self.started && self.slave.low.contains(&(self.pulse + 1));
                    if low != self.slave_low {
                        self.slave_low = low;
                        chip.set_input(SDA, self.master_sda && !low, t);
                    }
                }
            }
        }
    }
}

/// Runs `ops` (writes, reads, nops) on a bare chip, its GPIO4 and GPIO5 on a bus with
/// `slave` (pulled up), then on to `until`.
fn bus(ops: &[Op], slave: &Slave, until: Ticks) -> Bus {
    let mut code = Vec::new();
    let mut loads = Vec::new();
    let mut store_pcs = Vec::new();
    for op in ops {
        match *op {
            Op::Write(a, v) => {
                code.extend(li(5, a));
                code.extend(li(6, v));
                store_pcs.push(CODE + 4 * code.len() as u32);
                code.push(asm::sw(6, 5, 0));
            }
            Op::Read(a) => {
                code.extend(li(5, a));
                loads.push(CODE + 4 * code.len() as u32);
                code.push(asm::lw(7, 5, 0));
            }
            Op::Nop(n) => code.extend((0..n).map(|_| asm::addi(0, 0, 0))),
            _ => unreachable!(),
        }
    }
    let end = CODE + 4 * code.len() as u32;
    code.push(asm::jal(0, 0));
    let mut chip = Esp32c3::new(&firmware(&code), Boot::Bare).unwrap();
    chip.hart_mut().set_csr(simf_riscv::csr::MTVEC, HANDLER | 1);
    for p in 0..GPIOS {
        chip.set_initial_input(p, p == 20 || p == SDA || p == SCL);
    }
    let mut wires = Wires {
        slave,
        master_scl: true,
        master_sda: true,
        pulse: 0,
        started: false,
        slave_low: false,
        stretch_end: 0,
        scl: Vec::new(),
        sda: Vec::new(),
    };
    let (mut reads, mut stores) = (Vec::new(), Vec::new());
    while chip.hart().pc() != end {
        let pc = chip.hart().pc();
        let t = chip.now();
        let s = chip.step().unwrap();
        assert_eq!(s.kind, StepKind::Retired, "at 0x{pc:x}");
        if loads.contains(&pc) {
            reads.push((t, chip.hart().x(7)));
        }
        if store_pcs.contains(&pc) {
            stores.push(t);
        }
        wires.take(&mut chip);
    }
    while chip.now() < until {
        chip.run(until).unwrap();
        wires.take(&mut chip);
    }
    Bus {
        chip,
        scl: wires.scl,
        sda: wires.sda,
        reads,
        stores,
    }
}

/// The ops of a master writing `bytes` to the FIFO, running `cmds` and waiting `nops`
/// cycles, then reading `reads`.
fn transfer(bytes: &[u32], cmds: &[u32], nops: u32, reads: &[u32]) -> Vec<Op> {
    let mut ops = pads();
    ops.extend(timing());
    ops.extend(bytes.iter().map(|&b| Op::Write(DATA, b)));
    ops.extend(
        cmds.iter()
            .enumerate()
            .map(|(n, &c)| Op::Write(comd(n as u32), c)),
    );
    ops.push(Op::Write(CTR, MASTER | TRANS_START_BIT));
    ops.push(Op::Nop(nops));
    ops.extend(reads.iter().map(|&a| Op::Read(a)));
    ops
}

/// The bits clocked: SDA's master level at each SCL release after `from`.
fn bits(bus: &Bus, from: Ticks) -> Vec<bool> {
    bus.edges(&bus.scl, true, from)
        .iter()
        .map(|&r| {
            bus.sda
                .iter()
                .rev()
                .find(|&&(t, _)| t <= r)
                .is_none_or(|s| s.1)
        })
        .collect()
}

#[test]
fn registers_read_their_reset_values() {
    let ops: Vec<Op> = [
        CTR, SR, TO, FIFO_CONF, INT_RAW, START_HOLD, FILTER_CFG, CLK_CONF, ST_TO, MAIN_ST_TO, DATE,
        SCL_LOW,
    ]
    .iter()
    .map(|&a| Op::Read(a))
    .collect();
    let bus = bus(&ops, &Slave::default(), 0);
    let values: Vec<u32> = bus.reads.iter().map(|r| r.1).collect();
    assert_eq!(
        values,
        [
            0x20B,
            3 << 14,
            0x10,
            0x408B,
            TXFIFO_WM,
            8,
            0x300,
            0x20_0000,
            0x10,
            0x10,
            0x2007_0201,
            0
        ]
    );
}

#[test]
fn a_write_clocks_its_bytes_at_the_timing_registers_periods() {
    // START, 0x84 (0x42 and W) and 0xA5, each ACKed, STOP.
    let cmds = [RSTART, write(2), STOP];
    let ops = transfer(
        &[0x84, 0xA5],
        &cmds,
        400,
        &[INT_RAW, SR, comd(0), comd(1), comd(2), FIFO_ST],
    );
    let bus = bus(&ops, &Slave::acking(2), 0);
    let start = *bus.stores.last().unwrap();
    // SDA falls (RSTART_SETUP + 1)·T after TRANS_START, SCL (START_HOLD + 1)·T later.
    assert_eq!(bus.sda[0], (start + 5 * T, false));
    assert_eq!(bus.scl[0], (start + 10 * T, false));
    let rises = bus.edges(&bus.scl, true, start);
    let falls = bus.edges(&bus.scl, false, start);
    // 18 pulses, then the STOP's: low 10 cycles, then high 3 + 5.
    assert_eq!(rises.len(), 19);
    for k in 0..18 {
        assert_eq!(rises[k], falls[k] + 10 * T, "pulse {}", k + 1);
        assert_eq!(falls[k + 1], rises[k] + 8 * T, "pulse {}", k + 1);
    }
    // SDA moves 2 cycles after each fall.
    let bit_changes: Vec<Ticks> = bus.sda.iter().skip(1).map(|s| s.0).collect();
    for t in &bit_changes[..bit_changes.len() - 1] {
        assert!(falls.iter().any(|&f| *t == f + 2 * T), "SDA changed at {t}");
    }
    let sent = bits(&bus, start);
    let byte = |k: usize| {
        sent[9 * k..9 * k + 8]
            .iter()
            .fold(0, |b, &x| b << 1 | u8::from(x))
    };
    assert_eq!((byte(0), byte(1)), (0x84, 0xA5));
    assert!(sent[8] && sent[17], "SDA released for the ACKs");
    // The STOP: SDA low 2 after the last fall, released (STOP_SETUP + 1)·T after SCL rose.
    let last = *bus.sda.last().unwrap();
    assert_eq!(last, (rises[18] + 5 * T, true));
    let values: Vec<u32> = bus.reads.iter().map(|r| r.1).collect();
    assert_eq!(
        values[0],
        TXFIFO_WM | BYTE_TRANS_DONE | TRANS_COMPLETE | TRANS_START | DET_START
    );
    // RESP_REC 1 after the ACK; the bus free; the FIFOs empty.
    assert_eq!(values[1], 1 | 3 << 14);
    assert_eq!(
        &values[2..5],
        &[RSTART | CMD_DONE, write(2) | CMD_DONE, STOP | CMD_DONE]
    );
    // FIFO_ST: TX read and write pointers at 2.
    assert_eq!(values[5], 2 << 10 | 2 << 15);
}

#[test]
fn a_missing_slave_gets_a_nack_and_a_stop_and_nothing_more() {
    let cmds = [RSTART, write(2), STOP];
    let ops = transfer(&[0xA0, 0x00], &cmds, 300, &[INT_RAW, SR, comd(1), comd(2)]);
    let bus = bus(&ops, &Slave::default(), 0);
    let start = *bus.stores.last().unwrap();
    // The address byte's 9 pulses, then the STOP's.
    assert_eq!(bus.edges(&bus.scl, true, start).len(), 10);
    let values: Vec<u32> = bus.reads.iter().map(|r| r.1).collect();
    assert_eq!(values[0] & (NACK | TRANS_COMPLETE), NACK | TRANS_COMPLETE);
    assert_eq!(values[1] & 1, 0, "RESP_REC after a NACK");
    assert_eq!(values[2] & CMD_DONE, 0);
    assert_eq!(values[3] & CMD_DONE, 0);
    assert!(bus.sda.last().unwrap().1 && bus.scl.last().unwrap().1);
}

#[test]
fn a_read_takes_the_slaves_bits_into_the_rx_fifo_and_acks_all_but_the_last() {
    // 0x85 (0x42 and R), then 0xC3 and 0x5A from the slave.
    let mut low = vec![9];
    for (k, byte) in [0xC3u8, 0x5A].iter().enumerate() {
        for b in 0..8 {
            if byte >> (7 - b) & 1 == 0 {
                low.push(10 + 9 * k as u32 + b);
            }
        }
    }
    let slave = Slave {
        low,
        stretch: Vec::new(),
    };
    let cmds = [RSTART, write(1), read(1, false), read(1, true), STOP];
    let ops = transfer(&[0x85], &cmds, 600, &[SR, DATA, DATA, SR]);
    let bus = bus(&ops, &slave, 0);
    let start = *bus.stores.last().unwrap();
    let sent = bits(&bus, start);
    // The master pulls SDA low for its ACK at pulse 18 and leaves it high at 27.
    assert!(!sent[17] && sent[26]);
    let values: Vec<u32> = bus.reads.iter().map(|r| r.1).collect();
    assert_eq!(values[0] >> 8 & 0x3F, 2);
    assert_eq!((values[1], values[2]), (0xC3, 0x5A));
    assert_eq!(values[3] >> 8 & 0x3F, 0);
}

#[test]
fn a_slave_holding_scl_low_stretches_the_clock() {
    // The slave holds SCL 40 cycles after the ACK's fall (pulse 9).
    let slave = Slave {
        low: vec![9, 18],
        stretch: vec![(9, 40 * T)],
    };
    let ops = transfer(&[0x84, 0x01], &[RSTART, write(2), STOP], 500, &[INT_RAW]);
    let bus = bus(&ops, &slave, 0);
    let start = *bus.stores.last().unwrap();
    let rises = bus.edges(&bus.scl, true, start);
    let falls = bus.edges(&bus.scl, false, start);
    // The master releases SCL 10 cycles after the fall as before...
    assert_eq!(rises[9], falls[9] + 10 * T);
    // ...but it is high only at the fall + 40, and the master counts its high period
    // (HIGH + 1 = 5 cycles) from there.
    assert_eq!(falls[10], falls[9] + 40 * T + 5 * T);
    assert_eq!(bus.reads[0].1 & NACK, 0);
    assert_eq!(
        bits(&bus, start)[9..17],
        [false; 7]
            .iter()
            .chain(&[true])
            .copied()
            .collect::<Vec<_>>()[..]
    );
}

#[test]
fn a_clock_held_low_too_long_times_out_and_frees_the_bus() {
    // TIME_OUT after 2^5 cycles of the wait; the slave holds SCL after pulse 1 for good.
    let slave = Slave {
        low: vec![],
        stretch: vec![(1, 1_000_000)],
    };
    let mut ops = pads();
    ops.extend(timing());
    ops.push(Op::Write(TO, 1 << 5 | 5));
    ops.push(Op::Write(CTR, MASTER | CONF_UPGATE));
    ops.extend([
        Op::Write(DATA, 0x84),
        Op::Write(comd(0), RSTART),
        Op::Write(comd(1), write(1)),
        Op::Write(comd(2), STOP),
        Op::Write(CTR, MASTER | TRANS_START_BIT),
        Op::Nop(200),
        Op::Read(INT_RAW),
    ]);
    let bus = bus(&ops, &slave, 0);
    let start = *bus.stores.last().unwrap();
    let rises = bus.edges(&bus.scl, true, start);
    // Pulse 1, then pulse 2's release, which the slave holds low; 0x84's bit 1 keeps
    // SDA low until the timeout, 2^5 cycles from that release, frees it.
    assert_eq!(rises.len(), 2);
    assert_eq!(rises[1], rises[0] + 8 * T + 10 * T);
    assert_eq!(*bus.sda.last().unwrap(), (rises[1] + 32 * T, true));
    assert!(bus.edges(&bus.scl, false, rises[1]).is_empty());
    assert_eq!(bus.reads[0].1 & TIME_OUT, TIME_OUT);
}

#[test]
fn end_holds_scl_low_until_trans_start_runs_the_list_again() {
    let mut ops = pads();
    ops.extend(timing());
    ops.extend([
        Op::Write(DATA, 0x84),
        Op::Write(comd(0), RSTART),
        Op::Write(comd(1), write(1)),
        Op::Write(comd(2), END),
        Op::Write(CTR, MASTER | TRANS_START_BIT),
        Op::Nop(300),
        Op::Read(INT_RAW),
        Op::Write(INT_CLR, END_DETECT),
        Op::Write(DATA, 0x11),
        Op::Write(comd(0), write(1)),
        Op::Write(comd(1), STOP),
        Op::Write(CTR, MASTER | TRANS_START_BIT),
        Op::Nop(300),
        Op::Read(INT_RAW),
    ]);
    let bus = bus(&ops, &Slave::acking(2), 0);
    let resume = *bus.stores.last().unwrap();
    assert_eq!(bus.reads[0].1 & (END_DETECT | TRANS_COMPLETE), END_DETECT);
    // SCL stayed low from the ACK's fall to the resume, which clocks on at once.
    let falls = bus.edges(&bus.scl, false, 0);
    assert!(falls[9] < resume);
    assert!(
        bus.scl
            .iter()
            .all(|&(t, l)| !(l && t > falls[9] && t < resume))
    );
    let rises = bus.edges(&bus.scl, true, resume);
    assert_eq!(rises[0], resume + 10 * T);
    assert_eq!(
        bits(&bus, resume)[..8],
        [false, false, false, true, false, false, false, true]
    );
    assert_eq!(bus.reads[1].1 & TRANS_COMPLETE, TRANS_COMPLETE);
}

#[test]
fn sda_read_low_while_the_master_sends_a_one_loses_arbitration() {
    // Another master pulls SDA through pulse 1, where 0xC4 has a 1.
    let slave = Slave {
        low: vec![1],
        stretch: Vec::new(),
    };
    let ops = transfer(&[0xC4], &[RSTART, write(1), STOP], 300, &[INT_RAW, SR]);
    let bus = bus(&ops, &slave, 0);
    assert_eq!(bus.reads[0].1 & ARBITRATION_LOST, ARBITRATION_LOST);
    assert_eq!(bus.reads[1].1 & 1 << 3, 1 << 3, "SR's ARB_LOST");
    let start = bus.stores[bus.stores.len() - 1];
    // It released both lines at pulse 1's sample and clocked no more.
    assert_eq!(bus.edges(&bus.scl, true, start).len(), 1);
    assert!(bus.scl.last().unwrap().1 && bus.sda.last().unwrap().1);
}

#[test]
fn with_arbitration_disabled_the_master_clocks_on_through_another_masters_low() {
    let slave = Slave {
        low: vec![1],
        stretch: Vec::new(),
    };
    let no_arbitration = MS_MODE | 3;
    let mut ops: Vec<Op> = transfer(&[0xC4], &[RSTART, write(1), STOP], 300, &[INT_RAW, SR])
        .into_iter()
        .map(|op| match op {
            Op::Write(CTR, v) => Op::Write(CTR, v & !ARBITRATION_EN),
            op => op,
        })
        .collect();
    ops.insert(0, Op::Write(CTR, no_arbitration));
    let bus = bus(&ops, &slave, 0);
    assert_eq!(bus.reads[0].1 & ARBITRATION_LOST, 0);
    assert_eq!(bus.reads[1].1 & 1 << 3, 0, "SR's ARB_LOST");
    let start = bus.stores[bus.stores.len() - 1];
    // All nine pulses of the byte and its ACK.
    assert!(bus.edges(&bus.scl, true, start).len() >= 9);
}

#[test]
fn bus_clear_pulses_scl_and_clears_its_enable() {
    let mut ops = pads();
    ops.extend(timing());
    ops.push(Op::Write(SP_CONF, 3 << 1 | 1));
    ops.push(Op::Write(CTR, MASTER | CONF_UPGATE));
    ops.push(Op::Nop(200));
    ops.push(Op::Read(SP_CONF));
    let bus = bus(&ops, &Slave::default(), 0);
    let at = bus.stores[bus.stores.len() - 1];
    let falls = bus.edges(&bus.scl, false, at);
    assert_eq!(falls, [at, at + 18 * T, at + 36 * T]);
    assert_eq!(
        bus.edges(&bus.scl, true, at),
        [at + 10 * T, at + 28 * T, at + 46 * T]
    );
    assert!(bus.sda.is_empty());
    assert_eq!(bus.reads[0].1, 3 << 1);
}

#[test]
fn its_interrupt_reaches_source_29() {
    let mut ops = transfer(
        &[0xA0],
        &[RSTART, write(1), STOP],
        300,
        &[INT_ST, INTR_STATUS_0],
    );
    ops.insert(ops.len() - 4, Op::Write(INT_ENA, NACK));
    let bus = bus(&ops, &Slave::default(), 0);
    assert_eq!(bus.reads[0].1, NACK);
    assert_eq!(bus.reads[1].1 >> 29 & 1, 1);
}

#[test]
fn the_unmodeled_options_and_a_clock_off_are_warned_of() {
    let mut ops = pads();
    ops.extend([
        Op::Write(SP_CONF, 3 << 6),
        Op::Write(CTR, MASTER | CONF_UPGATE),
        Op::Write(CLK_CONF, 0),
        Op::Write(CTR, MASTER | TRANS_START_BIT),
    ]);
    let mut bus = bus(&ops, &Slave::default(), 0);
    let w = warnings(&mut bus.chip);
    assert!(w.iter().any(|w| w.contains("SCL_PD_EN")), "{w:?}");
    assert!(w.iter().any(|w| w.contains("SCLK_ACTIVE")), "{w:?}");
    assert!(bus.scl.is_empty() && bus.sda.is_empty());
}

#[test]
fn a_repeated_start_releases_sda_while_scl_is_low_and_pulls_it_while_scl_is_high() {
    // 0x84, a repeated START (pulse 10), 0x85: the slave ACKs pulses 9 and 19.
    let cmds = [RSTART, write(1), RSTART, write(1), STOP];
    let ops = transfer(&[0x84, 0x85], &cmds, 500, &[INT_RAW, comd(2)]);
    let bus = bus(
        &ops,
        &Slave {
            low: vec![9, 19],
            stretch: Vec::new(),
        },
        0,
    );
    let start = *bus.stores.last().unwrap();
    let rises = bus.edges(&bus.scl, true, start);
    let falls = bus.edges(&bus.scl, false, start);
    // Pulse 9's fall; SCL released 10 cycles later; SDA, high since the ACK, pulled low
    // (RSTART_SETUP + 1)·T after SCL rose, SCL (START_HOLD + 1)·T after that.
    let f9 = falls[9];
    assert_eq!(rises[9], f9 + 10 * T);
    let sda_falls = bus.edges(&bus.sda, false, f9);
    assert_eq!(sda_falls[0], rises[9] + 5 * T);
    assert_eq!(falls[10], sda_falls[0] + 5 * T);
    let sent = bits(&bus, falls[10]);
    assert_eq!(
        sent[..8].iter().fold(0u8, |b, &x| b << 1 | u8::from(x)),
        0x85
    );
    assert_eq!(bus.reads[0].1 & (TRANS_COMPLETE | NACK), TRANS_COMPLETE);
    assert_eq!(bus.reads[1].1, RSTART | CMD_DONE);
}

#[test]
fn scl_rising_at_any_tick_the_chip_stops_at_ends_the_wait() {
    // The slave holds SCL low from the START on; the waiting chip is stopped every few ticks,
    // one of them the master's look at SCL, and SCL rises where it stopped. The master counts
    // its high period (HIGH + 1 = 5 cycles) from there.
    let mut ops = transfer(&[0x84], &[RSTART, write(1), STOP], 0, &[]);
    // The look 4 cycles after the release, two of the CPU's: it can stop there.
    let at = ops.len() - 2;
    ops.insert(at, Op::Write(SCL_HIGH, 3 << 9 | 4));
    ops.insert(at + 1, Op::Write(CTR, MASTER | CONF_UPGATE));
    let mut looked = false;
    for wait in (4 * T..40 * T).step_by(T as usize) {
        let (code, _, end) = ops_code(&ops, End::Wfi);
        let mut chip = Esp32c3::new(&firmware(&code), Boot::Bare).unwrap();
        chip.hart_mut().set_csr(simf_riscv::csr::MTVEC, HANDLER | 1);
        for p in 0..GPIOS {
            chip.set_initial_input(p, p == 20 || p == SDA || p == SCL);
        }
        let mut scl = Vec::new();
        let mut take = |chip: &mut Esp32c3| {
            let mut changes = Vec::new();
            chip.take_changes(&mut changes);
            for c in changes {
                if let Drive::Pad { out, .. } = c.drive
                    && c.pin == SCL
                    && scl.last().is_none_or(|&(_, l)| l != (out != Some(false)))
                {
                    scl.push((c.ticks, out != Some(false)));
                }
            }
            scl.clone()
        };
        while chip.hart().pc() != end {
            chip.step().unwrap();
        }
        // SCL's fall after the START, then its release.
        let mut edges = take(&mut chip);
        while edges.last().is_none_or(|e| e.1) {
            assert!(chip.now() < 900_000, "the master starts");
            chip.run(1_000_000).unwrap();
            edges = take(&mut chip);
        }
        chip.set_input(SCL, false, chip.now());
        while !edges.last().unwrap().1 {
            assert!(chip.now() < 900_000, "the master lets SCL go");
            chip.run(1_000_000).unwrap();
            edges = take(&mut chip);
        }
        let released = edges.last().unwrap().0;
        while chip.now() < released + wait {
            chip.run(released + wait).unwrap();
        }
        let rise = chip.now();
        looked |= rise == released + 4 * T;
        chip.set_input(SCL, true, rise);
        let count = edges.len();
        while edges.len() == count && chip.now() < rise + 100 * T {
            chip.run(rise + 100 * T).unwrap();
            edges = take(&mut chip);
        }
        assert_eq!(edges.last(), Some(&(rise + 5 * T, false)), "{wait}");
    }
    assert!(looked);
}
