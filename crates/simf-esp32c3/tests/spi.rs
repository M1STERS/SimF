//! GP-SPI2 as a master (TRM v1.4 chapter 27): its registers' reset values, SPI_CLK from
//! the module clock and CLOCK's dividers, the four modes of Table 27.7-1, CS's setup
//! and hold (§27.6), the CMD, ADDR, DUMMY and data phases, the bit orders, W0–W15,
//! TRANS_DONE and its source (19), with MOSI looped back to MISO.
//!
//! The rulings where the TRM is silent are in the module's docs: an SPI_CLK cycle's
//! trailing edge comes CLKCNT_H + 1 counts after its leading edge; CS falls at the
//! store that sets USR; MISO is read at the latch edge's tick.

mod common;

use common::*;
use simf_esp32c3::{Boot, Esp32c3, GPIOS};
use simf_mcu::{Drive, Mcu, Ticks};
use simf_riscv::StepKind;

const SPI: u32 = 0x6002_4000;
const CMD: u32 = SPI;
const ADDR: u32 = SPI + 0x04;
const CTRL: u32 = SPI + 0x08;
const CLOCK: u32 = SPI + 0x0C;
const USER: u32 = SPI + 0x10;
const USER1: u32 = SPI + 0x14;
const USER2: u32 = SPI + 0x18;
const MS_DLEN: u32 = SPI + 0x1C;
const MISC: u32 = SPI + 0x20;
const DMA_CONF: u32 = SPI + 0x30;
const DMA_INT_ENA: u32 = SPI + 0x34;
const DMA_INT_CLR: u32 = SPI + 0x38;
const DMA_INT_RAW: u32 = SPI + 0x3C;
const W0: u32 = SPI + 0x98;
const SLAVE: u32 = SPI + 0xE0;
const CLK_GATE: u32 = SPI + 0xE8;
const DATE: u32 = SPI + 0xF0;

const USR: u32 = 1 << 24;
const UPDATE: u32 = 1 << 23;
const TRANS_DONE: u32 = 1 << 12;
// USER's bits (Register 27.3).
const DOUTDIN: u32 = 1 << 0;
const CS_HOLD: u32 = 1 << 6;
const CS_SETUP: u32 = 1 << 7;
const CK_OUT_EDGE: u32 = 1 << 9;
const DUMMY_IDLE: u32 = 1 << 26;
const USR_MOSI: u32 = 1 << 27;
const USR_MISO: u32 = 1 << 28;
const USR_DUMMY: u32 = 1 << 29;
const USR_ADDR: u32 = 1 << 30;
const USR_COMMAND: u32 = 1 << 31;
const FULL_DUPLEX: u32 = DOUTDIN | USR_MOSI | USR_MISO | CS_SETUP | CS_HOLD;
// MISC's (Register 27.8).
const CS0_DIS: u32 = 1 << 0;
const MASTER_CS0_POL: u32 = 1 << 7;
const CK_IDLE_EDGE: u32 = 1 << 29;
const CS_KEEP_ACTIVE: u32 = 1 << 30;
// CTRL's (Register 27.6).
const WR_BIT_ORDER: u32 = 1 << 26;
// CLK_GATE's (Register 27.13).
const CLOCK_ON: u32 = 1 | 1 << 1;
const PLL: u32 = 1 << 2;

/// The interrupt matrix's INTR_STATUS_0: the sources' levels, 0–31.
const INTR_STATUS_0: u32 = 0x600C_20F8;

const GPIO: u32 = 0x6000_4000;
const IO_MUX: u32 = 0x6000_9000;
const SCK: usize = 4;
const MOSI: usize = 5;
const MISO: usize = 6;
const CS: usize = 7;

/// PLL_F80M_CLK: 6 ticks a cycle; with CLKCNT_N 7, CLKCNT_H 3 an SPI_CLK of 48 ticks,
/// its trailing edge 24 ticks after its leading one.
const PERIOD: Ticks = 48;
const HALF: Ticks = 24;
const DIVIDE_BY_8: u32 = 7 | 3 << 6 | 7 << 12;

/// SCK, MOSI and CS on GPIO4, 5 and 7 from signals 63, 65 and 68; MISO (64) from GPIO6.
fn pads() -> Vec<Op> {
    let mut ops = Vec::new();
    for n in [SCK, MOSI, MISO, CS] {
        ops.push(Op::Write(
            IO_MUX + 0x04 + 4 * n as u32,
            1 << 12 | 1 << 9 | 2 << 10,
        ));
    }
    for (n, s) in [(SCK, 63), (MOSI, 65), (CS, 68)] {
        ops.push(Op::Write(GPIO + 0x554 + 4 * n as u32, s));
    }
    ops.push(Op::Write(GPIO + 0x154 + 4 * 64, 0x40 | MISO as u32));
    ops
}

/// A run: each pin's levels as they changed, each read's time and value, each store's
/// time.
struct Run {
    chip: Esp32c3,
    /// Which store set USR.
    usr_store: usize,
    lines: [Vec<(Ticks, bool)>; GPIOS],
    reads: Vec<(Ticks, u32)>,
    stores: Vec<Ticks>,
}

impl Run {
    /// Pin `pin`'s changes to `level` from the store that set USR on.
    fn changes(&self, pin: usize, level: bool) -> Vec<Ticks> {
        let s = self.start();
        self.lines[pin]
            .iter()
            .filter(|c| c.1 == level && c.0 >= s)
            .map(|c| c.0)
            .collect()
    }

    /// Pin `pin`'s level just before the store that set USR, and at the end.
    fn idle(&self, pin: usize) -> (bool, bool) {
        let s = self.start();
        let before = self.lines[pin]
            .iter()
            .rev()
            .find(|c| c.0 < s)
            .is_some_and(|c| c.1);
        (before, self.lines[pin].last().is_some_and(|c| c.1))
    }

    /// MOSI's level at `t`.
    fn mosi_at(&self, t: Ticks) -> bool {
        self.lines[MOSI]
            .iter()
            .rev()
            .find(|c| c.0 <= t)
            .is_some_and(|c| c.1)
    }

    /// The store that set USR: the last before the reads.
    fn start(&self) -> Ticks {
        self.stores[self.usr_store]
    }
}

/// Runs `ops` on a bare chip with MOSI looped back to MISO.
fn run(ops: &[Op]) -> Run {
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
        chip.set_initial_input(p, p == 20);
    }
    let mut lines: [Vec<(Ticks, bool)>; GPIOS] = Default::default();
    let mut take = |chip: &mut Esp32c3| {
        let mut changes = Vec::new();
        chip.take_changes(&mut changes);
        for c in changes {
            let Drive::Pad {
                out: Some(level), ..
            } = c.drive
            else {
                continue;
            };
            if lines[c.pin].last().is_none_or(|l| l.1 != level) {
                lines[c.pin].push((c.ticks, level));
                if c.pin == MOSI {
                    chip.set_input(MISO, level, c.ticks);
                }
            }
        }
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
        take(&mut chip);
    }
    let usr_store = ops
        .iter()
        .filter(|op| matches!(op, Op::Write(..)))
        .position(|op| matches!(op, Op::Write(CMD, v) if v & USR != 0))
        .unwrap_or(0);
    Run {
        chip,
        usr_store,
        lines,
        reads,
        stores,
    }
}

/// A full-duplex transfer of the 16 bits of `data` in `mode` (CPOL, CPHA), then
/// `nops` cycles and `reads`.
fn exchange(mode: (bool, bool), data: u32, extra: &[Op], reads: &[u32]) -> Vec<Op> {
    let (cpol, cpha) = mode;
    let mut ops = pads();
    ops.extend([
        Op::Write(CLK_GATE, CLOCK_ON | PLL),
        Op::Write(CLOCK, DIVIDE_BY_8),
        Op::Write(MISC, u32::from(cpol) * CK_IDLE_EDGE),
        Op::Write(USER, FULL_DUPLEX | (u32::from(cpol != cpha) * CK_OUT_EDGE)),
        Op::Write(MS_DLEN, 15),
        Op::Write(W0, data),
    ]);
    ops.extend_from_slice(extra);
    ops.push(Op::Write(CMD, USR));
    ops.push(Op::Nop(60));
    ops.extend(reads.iter().map(|&a| Op::Read(a)));
    ops
}

#[test]
fn registers_read_their_reset_values() {
    let ops: Vec<Op> = [
        CMD, CTRL, CLOCK, USER, USER1, USER2, MISC, SLAVE, CLK_GATE, DATE,
    ]
    .iter()
    .map(|&a| Op::Read(a))
    .collect();
    let values: Vec<u32> = run(&ops).reads.iter().map(|r| r.1).collect();
    assert_eq!(
        values,
        [
            0,
            0x003C_0000,
            0x8000_3043,
            0x8000_00C0,
            0xB841_0007,
            0x7800_0000,
            0x3E,
            0x0280_0000,
            0,
            0x0200_7220
        ]
    );
}

#[test]
fn mode_0_clocks_16_bits_with_cs_setup_and_hold_and_reads_back_what_it_sent() {
    let r = run(&exchange(
        (false, false),
        0x3C96,
        &[],
        &[CMD, DMA_INT_RAW, W0],
    ));
    let s = r.start();
    // CS falls at the store; the first latch (rising) edge 1.5 periods later (CS_SETUP,
    // CS_SETUP_TIME 0), then one a period; each falling edge half a period after.
    assert_eq!(r.changes(CS, false), [s]);
    let rises = r.changes(SCK, true);
    let falls = r.changes(SCK, false);
    assert_eq!(rises.len(), 16);
    for (k, (&rise, &fall)) in rises.iter().zip(&falls).enumerate() {
        assert_eq!(rise, s + PERIOD + HALF + PERIOD * k as Ticks, "bit {k}");
        assert_eq!(fall, rise + HALF, "bit {k}");
    }
    // CS rises 2.5 periods after the last latch edge (CS_HOLD, CS_HOLD_TIME 1).
    assert_eq!(r.changes(CS, true), [rises[15] + 2 * PERIOD + HALF]);
    // MSB first from byte 0 (0x96), then byte 1 (0x3C): each bit on MOSI at a rise.
    let sent: u32 = rises
        .iter()
        .fold(0, |b, &t| b << 1 | u32::from(r.mosi_at(t)));
    assert_eq!(sent, 0x963C);
    // The first bit is on MOSI from the store (0x96's 1), the others change at falls.
    assert_eq!(r.changes(MOSI, true)[0], s);
    assert!(
        r.lines[MOSI]
            .iter()
            .filter(|c| c.0 > s)
            .all(|c| falls.contains(&c.0))
    );
    // USR cleared, TRANS_DONE set, W0 holds what came back.
    let values: Vec<u32> = r.reads.iter().map(|r| r.1).collect();
    assert_eq!(values, [0, TRANS_DONE, 0x3C96]);
}

#[test]
fn the_four_modes_idle_shift_and_sample_on_the_edges_table_27_7_1_gives() {
    for (mode, cpol, cpha) in [
        (0, false, false),
        (1, false, true),
        (2, true, false),
        (3, true, true),
    ] {
        let r = run(&exchange((cpol, cpha), 0x5AC3, &[], &[W0]));
        let s = r.start();
        // Idle at CPOL before and after.
        assert_eq!(r.idle(SCK), (cpol, cpol), "mode {mode}");
        let leading = r.changes(SCK, !cpol);
        let trailing = r.changes(SCK, cpol);
        // The latch edges are 1.5 periods from CS's fall, then a period apart.
        let latch = if cpha { &trailing } else { &leading };
        assert_eq!(latch[0], s + PERIOD + HALF, "mode {mode}");
        let shift = if cpha { &leading } else { &trailing };
        assert!(
            r.lines[MOSI]
                .iter()
                .filter(|c| c.0 > s)
                .all(|c| shift.contains(&c.0)),
            "mode {mode}: MOSI moves on the other edge"
        );
        assert_eq!(r.reads[0].1, 0x5AC3, "mode {mode}");
    }
}

#[test]
fn the_clock_comes_from_the_pll_or_the_crystal_or_equals_it() {
    // XTAL_CLK, 12 ticks, divided by 8 and by CLKDIV_PRE + 1 = 2: 192 ticks.
    let r = run(&exchange(
        (false, false),
        1,
        &[
            Op::Write(CLK_GATE, CLOCK_ON),
            Op::Write(CLOCK, DIVIDE_BY_8 | 1 << 18),
        ],
        &[],
    ));
    let rises = r.changes(SCK, true);
    assert_eq!(rises[1] - rises[0], 192);
    assert_eq!(r.changes(SCK, false)[0] - rises[0], 96);
    // CLK_EQU_SYSCLK: the PLL's 6 ticks, high 3.
    let r = run(&exchange(
        (false, false),
        1,
        &[Op::Write(CLOCK, 1 << 31)],
        &[],
    ));
    let rises = r.changes(SCK, true);
    assert_eq!(rises[1] - rises[0], 6);
    assert_eq!(r.changes(SCK, false)[0] - rises[0], 3);
}

#[test]
fn cs_keeps_active_hides_when_disabled_and_follows_its_polarity() {
    let r = run(&exchange(
        (false, false),
        1,
        &[Op::Write(MISC, CS_KEEP_ACTIVE)],
        &[DMA_INT_RAW],
    ));
    assert_eq!(r.changes(CS, false).len(), 1);
    assert!(r.changes(CS, true).is_empty());
    assert_eq!(r.reads[0].1, TRANS_DONE);
    let r = run(&exchange(
        (false, false),
        1,
        &[Op::Write(MISC, CS0_DIS)],
        &[],
    ));
    assert!(r.changes(CS, false).is_empty() && r.idle(CS) == (true, true));
    let r = run(&exchange(
        (false, false),
        1,
        &[Op::Write(MISC, MASTER_CS0_POL)],
        &[],
    ));
    let s = r.start();
    assert_eq!(r.changes(CS, true).first(), Some(&s));
}

#[test]
fn lsb_first_sends_each_byte_from_bit_0() {
    let r = run(&exchange(
        (false, false),
        0x0196,
        &[Op::Write(CTRL, WR_BIT_ORDER)],
        &[],
    ));
    let rises = r.changes(SCK, true);
    let sent: Vec<bool> = rises.iter().map(|&t| r.mosi_at(t)).collect();
    let expected: Vec<bool> = [0x96u8, 0x01]
        .iter()
        .flat_map(|b| (0..8).map(move |k| b >> k & 1 != 0))
        .collect();
    assert_eq!(sent, expected);
}

#[test]
fn a_half_duplex_write_sends_command_address_dummy_and_data_in_order() {
    let mut ops = pads();
    ops.extend([
        Op::Write(CLK_GATE, CLOCK_ON | PLL),
        Op::Write(CLOCK, DIVIDE_BY_8),
        Op::Write(MISC, 0),
        Op::Write(
            USER,
            USR_COMMAND | USR_ADDR | USR_DUMMY | DUMMY_IDLE | USR_MOSI | CS_HOLD,
        ),
        // An 8-bit command 0x9F, a 16-bit address 0x1234, 2 idle dummy cycles, 1 byte.
        Op::Write(USER2, 7 << 28 | 0x9F),
        Op::Write(USER1, 15 << 27 | 1 << 22 | 1),
        Op::Write(ADDR, 0x1234 << 16),
        Op::Write(MS_DLEN, 7),
        Op::Write(W0, 0xE7),
        Op::Write(CMD, USR | UPDATE),
        Op::Nop(80),
        Op::Read(CMD),
    ]);
    let r = run(&ops);
    let s = r.start();
    let rises = r.changes(SCK, true);
    // 8 + 16 clocked, 2 without clock, 8 clocked; CS_SETUP clear: the first edge half a
    // period after CS falls.
    assert_eq!(rises.len(), 32);
    assert_eq!(rises[0], s + HALF);
    assert_eq!(rises[24] - rises[23], 3 * PERIOD);
    let sent: Vec<u8> = rises
        .chunks(8)
        .map(|c| c.iter().fold(0, |b, &t| b << 1 | u8::from(r.mosi_at(t))))
        .collect();
    assert_eq!(sent, [0x9F, 0x12, 0x34, 0xE7]);
    assert_eq!(r.reads[0].1, 0, "USR and UPDATE read 0 when done");
}

#[test]
fn trans_done_reaches_source_19_and_clears() {
    let r = run(&exchange(
        (false, false),
        1,
        &[Op::Write(DMA_INT_ENA, TRANS_DONE)],
        &[INTR_STATUS_0, DMA_INT_RAW],
    ));
    assert_eq!(r.reads[0].1 >> 19 & 1, 1);
    let mut ops = exchange((false, false), 1, &[], &[]);
    ops.push(Op::Write(DMA_INT_CLR, TRANS_DONE));
    ops.push(Op::Read(DMA_INT_RAW));
    assert_eq!(run(&ops).reads[0].1, 0);
    assert_eq!(r.reads[1].1, TRANS_DONE);
}

#[test]
fn a_transfer_without_its_clock_or_in_an_unmodeled_mode_is_warned_of() {
    let mut r = run(&exchange(
        (false, false),
        1,
        &[Op::Write(CLK_GATE, PLL)],
        &[CMD],
    ));
    let w = warnings(&mut r.chip);
    assert!(w.iter().any(|w| w.contains("clock off")), "{w:?}");
    assert_eq!(r.reads[0].1 & USR, 0);
    assert!(r.changes(SCK, true).is_empty() && r.changes(CS, false).is_empty());
    let mut r = run(&exchange(
        (false, false),
        1,
        &[Op::Write(DMA_CONF, 1 << 27), Op::Write(CTRL, 1 << 15)],
        &[],
    ));
    let w = warnings(&mut r.chip);
    assert!(w.iter().any(|w| w.contains("DMA")), "{w:?}");
    assert!(w.iter().any(|w| w.contains("dual, quad")), "{w:?}");
    let mut r = run(&exchange(
        (false, false),
        1,
        &[Op::Write(SLAVE, 1 << 26)],
        &[],
    ));
    assert!(
        warnings(&mut r.chip)
            .iter()
            .any(|w| w.contains("slave mode"))
    );
}
