//! UART0 and UART1 (TRM v1.4 chapter 26) on the pins: the baud rate from the clock
//! registers, frames bit by bit on GPIO21 (UART0's IO MUX function 0) and through the
//! GPIO matrix (UART1, signal 9), the receiver on GPIO20 with its errors, the FIFOs, the
//! interrupts and their matrix sources (21, 22), and UART0's state after the bootloader.

mod common;

use common::*;
use simf_esp32c3::{Boot, Serial};
use simf_mcu::{Mcu, Ticks};

const UART0: u32 = 0x6000_0000;
const UART1: u32 = 0x6001_0000;

const FIFO: u32 = 0x00;
const INT_RAW: u32 = 0x04;
const INT_ST: u32 = 0x08;
const INT_ENA: u32 = 0x0C;
const INT_CLR: u32 = 0x10;
const CLKDIV: u32 = 0x14;
const RX_FILT: u32 = 0x18;
const STATUS: u32 = 0x1C;
const CONF0: u32 = 0x20;
const CONF1: u32 = 0x24;
const TXBRK_CONF: u32 = 0x44;
const IDLE_CONF: u32 = 0x48;
const MEM_CONF: u32 = 0x60;
const MEM_RX_STATUS: u32 = 0x68;
const FSM_STATUS: u32 = 0x6C;
const CLK_CONF: u32 = 0x78;
const DATE: u32 = 0x7C;
const ID: u32 = 0x80;

// INT_RAW's bits (§26.4.11, Register 26.2).
const RXFIFO_FULL: u32 = 1 << 0;
const TXFIFO_EMPTY: u32 = 1 << 1;
const PARITY_ERR: u32 = 1 << 2;
const FRM_ERR: u32 = 1 << 3;
const RXFIFO_OVF: u32 = 1 << 4;
const BRK_DET: u32 = 1 << 7;
const RXFIFO_TOUT: u32 = 1 << 8;
const GLITCH_DET: u32 = 1 << 11;
const TX_BRK_DONE: u32 = 1 << 12;

const TX_DONE: u32 = 1 << 14;

// CONF0's fields (the PAC's: the TRM gives no encodings, E1).
const CONF0_RESET: u32 = 0x1000_001C;
const PARITY_ODD: u32 = 1 << 0;
const PARITY_EN: u32 = 1 << 1;
const fn bit_num(n: u32) -> u32 {
    n << 2
}
const fn stop_bit_num(n: u32) -> u32 {
    n << 4
}
const TXD_BRK: u32 = 1 << 8;
const RXFIFO_RST: u32 = 1 << 17;
const RXD_INV: u32 = 1 << 19;
const TXD_INV: u32 = 1 << 22;
const ERR_WR_MASK: u32 = 1 << 26;
const MEM_CLK_EN: u32 = 1 << 28;

/// CONF1: RX_TOUT_EN.
const RX_TOUT_EN: u32 = 1 << 21;

/// CLK_CONF after reset: TX/RX_SCLK_EN, SCLK_EN, SCLK_SEL 3 (XTAL), SCLK_DIV_NUM 1.
const CLK_CONF_RESET: u32 = 0x0370_1000;
/// CLK_CONF with the crystal undivided (SCLK_DIV_NUM 0).
const XTAL_UNDIVIDED: u32 = 0x0370_0000;
/// CLK_CONF's source fields: SCLK_SEL, SCLK_DIV_NUM, SCLK_DIV_A (numerator, bits 6–11)
/// and SCLK_DIV_B (denominator, bits 0–5), as the PAC names them (E1).
const fn clk_conf(sel: u32, num: u32, a: u32, b: u32) -> u32 {
    0x0340_0000 | sel << 20 | num << 12 | a << 6 | b
}

/// The interrupt matrix's INTR_STATUS_0 (§8.3): the sources' levels, 0–31.
const INTR_STATUS_0: u32 = 0x600C_20F8;

const GPIO: u32 = 0x6000_4000;
const IO_MUX: u32 = 0x6000_9000;
fn out_sel(n: u32) -> u32 {
    GPIO + 0x554 + 4 * n
}
fn in_sel(y: u32) -> u32 {
    GPIO + 0x154 + 4 * y
}
fn mux(n: u32) -> u32 {
    IO_MUX + 0x04 + 4 * n
}

/// 20 MHz from reset (Bare): 24 ticks a cycle.
const CYCLE: Ticks = 24;
/// The crystal, 40 MHz: 12 ticks.
const XTAL: Ticks = 12;
/// A bit at CLKDIV 10 from the undivided crystal: 120 ticks.
const FAST_BIT: Ticks = 10 * XTAL;
/// After reset: CLKDIV 694 of SCLK, the crystal divided by SCLK_DIV_NUM + 1 = 2.
const RESET_BIT: Ticks = 694 * 2 * XTAL;

/// A register of `base`.
fn r(base: u32, offset: u32) -> u32 {
    base + offset
}

/// The operations that set UART `base` to CLKDIV 10 from the undivided crystal: 120
/// ticks a bit.
fn fast(base: u32) -> [Op; 2] {
    [
        Op::Write(r(base, CLK_CONF), XTAL_UNDIVIDED),
        Op::Write(r(base, CLKDIV), 10),
    ]
}

/// A frame's bits, start bit to the first stop bit: `data` data bits of `byte` LSB first,
/// then the parity bit if any (`Some(true)` odd).
fn frame(byte: u8, data: u32, parity: Option<bool>) -> Vec<bool> {
    let mut bits = vec![false];
    let ones = (0..data).filter(|k| byte >> k & 1 != 0).count();
    bits.extend((0..data).map(|k| byte >> k & 1 != 0));
    if let Some(odd) = parity {
        bits.push((ones % 2 == 1) != odd);
    }
    bits.push(true);
    bits
}

/// The level changes of `bits` sent from `start`, bit `k` starting `bit(k)` ticks in,
/// from an idle (high) line.
fn edges(start: Ticks, bits: &[bool], bit: impl Fn(u64) -> Ticks) -> Vec<(Ticks, Option<bool>)> {
    let mut level = true;
    let mut out = Vec::new();
    for (k, &b) in bits.iter().enumerate() {
        if b != level {
            out.push((start + bit(k as u64), Some(b)));
            level = b;
        }
    }
    out
}

/// The input changes of a line sending `bits` from `start` at `bit` ticks a bit.
fn line(pin: usize, start: Ticks, bits: &[bool], bit: Ticks) -> Vec<(usize, bool, Ticks)> {
    edges(start, bits, |k| k * bit)
        .into_iter()
        .map(|(t, l)| (pin, l.unwrap(), t))
        .collect()
}

#[test]
fn the_registers_reset_as_the_trm_and_the_pac_say() {
    let offsets = [
        INT_RAW,
        INT_ST,
        INT_ENA,
        CLKDIV,
        RX_FILT,
        STATUS,
        CONF0,
        CONF1,
        TXBRK_CONF,
        IDLE_CONF,
        MEM_CONF,
        MEM_RX_STATUS,
        FSM_STATUS,
        CLK_CONF,
        DATE,
        ID,
    ];
    let reset = [
        0x2,
        0,
        0,
        0x2B6,
        0x8,
        0xE000_C000,
        CONF0_RESET,
        0xC060,
        0xA,
        0x0004_0100,
        0x000A_0012,
        0x0008_0100,
        0,
        CLK_CONF_RESET,
        0x0200_8270,
        0x4000_0500,
    ];
    let mut ops: Vec<Op> = offsets.iter().map(|&o| Op::Read(r(UART0, o))).collect();
    ops.extend(offsets.iter().map(|&o| Op::Read(r(UART1, o))));
    let got: Vec<u32> = exec(&ops, Boot::Bare).reads.iter().map(|r| r.1).collect();
    // UART1's RX FIFO lies at 0x180 in the shared memory (the PAC's MEM_RX_STATUS).
    let mut uart1 = reset;
    uart1[11] = 0x000C_0180;
    assert_eq!(got[..16], reset);
    assert_eq!(got[16..], uart1);
}

#[test]
fn the_bootloader_leaves_uart0_at_115200_baud_from_the_crystal() {
    // After Espressif's ROM and bootloader: CLKDIV 347 + 3/16 of the
    // undivided crystal (40 MHz / 347.1875 = 115 211 baud), CONF0 with ERR_WR_MASK.
    let ops = [
        Op::Read(r(UART0, CLKDIV)),
        Op::Read(r(UART0, CONF0)),
        Op::Read(r(UART0, CLK_CONF)),
        Op::Read(r(UART1, CLKDIV)),
    ];
    let got: Vec<u32> = exec(&ops, Boot::Bootloader)
        .reads
        .iter()
        .map(|r| r.1)
        .collect();
    assert_eq!(
        got,
        [
            0x0030_015B,
            CONF0_RESET | ERR_WR_MASK,
            XTAL_UNDIVIDED,
            0x2B6
        ]
    );
}

#[test]
fn a_byte_goes_out_on_gpio21_lsb_first_at_the_reset_baud() {
    // 0x4B: start 0, data 1 1 0 1 0 0 1 0, stop 1; a bit is 694 SCLK cycles of the
    // crystal divided by 2: 16 656 ticks (34.7 µs, 28 818 baud).
    let ops = [Op::Write(r(UART0, FIFO), 0x4B)];
    let mut p = run_program(&ops, &[], End::Spin, 2_000_000);
    let s = p.stores[0];
    let b = RESET_BIT;
    assert_eq!(b, 16_656);
    assert_eq!(
        outs(&mut p.chip, 21),
        [
            (s, Some(false)),
            (s + b, Some(true)),
            (s + 3 * b, Some(false)),
            (s + 4 * b, Some(true)),
            (s + 5 * b, Some(false)),
            (s + 7 * b, Some(true)),
            (s + 8 * b, Some(false)),
            (s + 9 * b, Some(true)),
        ]
    );
    let mut bytes = Vec::new();
    p.chip.take_serial(Serial::Uart0, &mut bytes);
    assert_eq!(bytes, [0x4B]);
    assert_eq!(
        events(&mut p.chip),
        [
            (s, "UART0 sends at 28818 baud, 8N1".to_string()),
            (s, "UART0 sent 0x4b 'K'".to_string())
        ]
    );
}

#[test]
fn a_waiting_core_still_sends_each_bit_at_its_tick() {
    // The program ends in WFI with nothing to wake it: the bits are the chip's own
    // events, which stop the run.
    let mut ops = fast(UART0).to_vec();
    ops.push(Op::Write(r(UART0, FIFO), 0x55));
    let mut p = run_program(&ops, &[], End::Wfi, 10_000);
    let s = p.stores[2];
    let expected = edges(s, &frame(0x55, 8, None), |k| k * FAST_BIT);
    assert_eq!(outs(&mut p.chip, 21), expected);
}

#[test]
fn frag_spreads_its_sixteenths_evenly_over_the_bits() {
    // CLKDIV 10 + 5/16 of the undivided crystal (12 ticks): bit k starts 10k + ⌊5k/16⌋
    // SCLK cycles in (§26.4.3.1; the spread is an assumption, the TRM does not give it).
    let ops = [
        Op::Write(r(UART0, CLK_CONF), XTAL_UNDIVIDED),
        Op::Write(r(UART0, CLKDIV), 5 << 20 | 10),
        Op::Write(r(UART0, FIFO), 0x55),
    ];
    let mut p = run_program(&ops, &[], End::Spin, 10_000);
    let s = p.stores[2];
    let sclk = [0, 10, 20, 30, 41, 51, 61, 72, 82, 92];
    let expected: Vec<_> = sclk
        .iter()
        .enumerate()
        .map(|(k, c)| (s + c * XTAL, Some(k % 2 == 1)))
        .collect();
    assert_eq!(outs(&mut p.chip, 21), expected);
}

#[test]
fn sclk_divides_its_source_by_num_plus_one_and_a_over_b() {
    // XTAL with SCLK_DIV_NUM 0, A 1, B 3: SCLK cycle m ends 1·m + ⌊m/3⌋ crystal cycles
    // in; CLKDIV 10, so bit k starts at SCLK cycle 10k.
    let ops = [
        Op::Write(r(UART0, CLK_CONF), clk_conf(3, 0, 1, 3)),
        Op::Write(r(UART0, CLKDIV), 10),
        Op::Write(r(UART0, FIFO), 0x55),
    ];
    let mut p = run_program(&ops, &[], End::Spin, 10_000);
    let s = p.stores[2];
    let xtal = [0, 13, 26, 40, 53, 66, 80, 93, 106, 120];
    let expected: Vec<_> = xtal
        .iter()
        .enumerate()
        .map(|(k, c)| (s + c * XTAL, Some(k % 2 == 1)))
        .collect();
    assert_eq!(outs(&mut p.chip, 21), expected);

    // RC_FAST_CLK, 17.5 MHz: 192/7 ticks a cycle; CLKDIV 7 makes a bit 192 ticks.
    let ops = [
        Op::Write(r(UART0, CLK_CONF), clk_conf(2, 0, 0, 0)),
        Op::Write(r(UART0, CLKDIV), 7),
        Op::Write(r(UART0, FIFO), 0x55),
    ];
    let mut p = run_program(&ops, &[], End::Spin, 10_000);
    let s = p.stores[2];
    assert_eq!(
        outs(&mut p.chip, 21),
        edges(s, &frame(0x55, 8, None), |k| 192 * k)
    );

    // APB_CLK, the CPU's 20 MHz from reset: 24 ticks.
    let ops = [
        Op::Write(r(UART0, CLK_CONF), clk_conf(1, 0, 0, 0)),
        Op::Write(r(UART0, CLKDIV), 3),
        Op::Write(r(UART0, FIFO), 0x55),
    ];
    let mut p = run_program(&ops, &[], End::Spin, 10_000);
    let s = p.stores[2];
    assert_eq!(
        outs(&mut p.chip, 21),
        edges(s, &frame(0x55, 8, None), |k| 72 * k)
    );
}

#[test]
fn five_bits_even_parity_and_two_stop_bits_back_to_back() {
    // BIT_NUM 0 (5 bits), even parity, STOP_BIT_NUM 3 (2 bits): 9 bits a frame, the
    // second frame from the first's end.
    let mut ops = fast(UART0).to_vec();
    ops.extend([
        Op::Write(
            r(UART0, CONF0),
            MEM_CLK_EN | bit_num(0) | PARITY_EN | stop_bit_num(3),
        ),
        Op::Write(r(UART0, FIFO), 0x13),
        Op::Write(r(UART0, FIFO), 0x0A),
    ]);
    let mut p = run_program(&ops, &[], End::Spin, 10_000);
    let s = p.stores[3];
    let mut bits = frame(0x13, 5, Some(false));
    bits.push(true);
    let second = s + 9 * FAST_BIT;
    let mut expected = edges(s, &bits, |k| k * FAST_BIT);
    expected.extend(edges(second, &frame(0x0A, 5, Some(false)), |k| {
        k * FAST_BIT
    }));
    assert_eq!(
        expected,
        [
            (s, Some(false)),
            (s + 120, Some(true)),
            (s + 360, Some(false)),
            (s + 600, Some(true)),
            (second, Some(false)),
            (second + 240, Some(true)),
            (second + 360, Some(false)),
            (second + 480, Some(true)),
            (second + 600, Some(false)),
            (second + 840, Some(true)),
        ],
        "the frames as the TRM draws them"
    );
    assert_eq!(outs(&mut p.chip, 21), expected);
}

#[test]
fn seven_bits_odd_parity_and_one_and_a_half_stop_bits() {
    // STOP_BIT_NUM 2: 1.5 bits, so the next frame starts 21 half-bits in.
    let mut ops = fast(UART0).to_vec();
    ops.extend([
        Op::Write(
            r(UART0, CONF0),
            MEM_CLK_EN | bit_num(2) | PARITY_EN | PARITY_ODD | stop_bit_num(2),
        ),
        Op::Write(r(UART0, FIFO), 0x41),
        Op::Write(r(UART0, FIFO), 0x00),
    ]);
    let mut p = run_program(&ops, &[], End::Spin, 10_000);
    let s = p.stores[3];
    let second = s + 21 * FAST_BIT / 2;
    let mut expected = edges(s, &frame(0x41, 7, Some(true)), |k| k * FAST_BIT);
    expected.extend(edges(second, &frame(0x00, 7, Some(true)), |k| k * FAST_BIT));
    assert_eq!(second, s + 1260);
    assert_eq!(outs(&mut p.chip, 21), expected);
}

#[test]
fn txd_inv_inverts_the_line_from_the_end_of_its_write() {
    let mut ops = fast(UART0).to_vec();
    ops.extend([
        Op::Write(r(UART0, CONF0), CONF0_RESET | TXD_INV),
        Op::Write(r(UART0, FIFO), 0x01),
    ]);
    let mut p = run_program(&ops, &[], End::Spin, 10_000);
    let (w, s) = (p.stores[2], p.stores[3]);
    assert_eq!(
        outs(&mut p.chip, 21),
        [
            (w + CYCLE, Some(false)),
            (s, Some(true)),
            (s + FAST_BIT, Some(false)),
            (s + 2 * FAST_BIT, Some(true)),
            (s + 9 * FAST_BIT, Some(false)),
        ]
    );
}

#[test]
fn uart1_sends_through_the_matrix_on_signal_9() {
    // GPIO4 to the matrix (function 1), its output signal 9 (U1TXD_out), enabled by the
    // UART (OEN_SEL 0).
    let mut ops = vec![
        Op::Write(mux(4), 1 << 12 | 2 << 10),
        Op::Write(out_sel(4), 9),
    ];
    ops.extend(fast(UART1));
    ops.push(Op::Write(r(UART1, FIFO), 0x80));
    let mut p = run_program(&ops, &[], End::Spin, 10_000);
    let (routed, s) = (p.stores[1] + CYCLE, p.stores[4]);
    assert_eq!(
        outs(&mut p.chip, 4),
        [
            (routed, Some(true)),
            (s, Some(false)),
            (s + 8 * FAST_BIT, Some(true)),
        ]
    );
    let mut bytes = Vec::new();
    p.chip.take_serial(Serial::Uart1, &mut bytes);
    assert_eq!(bytes, [0x80]);
    p.chip.take_serial(Serial::Uart0, &mut bytes);
    assert_eq!(bytes, [0x80], "nothing on UART0");
}

#[test]
fn the_tx_fifo_counts_its_bytes_and_tx_done_comes_at_the_last_stop_bits_end() {
    let mut ops = fast(UART0).to_vec();
    ops.extend([
        Op::Write(r(UART0, FIFO), 1),
        Op::Write(r(UART0, FIFO), 2),
        Op::Write(r(UART0, FIFO), 3),
        Op::Read(r(UART0, STATUS)),
    ]);
    // Reads every 3 cycles across the third frame's end.
    ops.extend((0..60).map(|_| Op::Read(r(UART0, INT_RAW))));
    ops.extend([
        Op::Read(r(UART0, STATUS)),
        Op::Read(r(UART0, FSM_STATUS)),
        Op::Write(r(UART0, INT_CLR), TX_DONE | TXFIFO_EMPTY),
        Op::Read(r(UART0, INT_RAW)),
    ]);
    let p = run_program(&ops, &[], End::Spin, 0);
    let s = p.stores[2];
    let end = s + 30 * FAST_BIT;
    // The first byte left the FIFO at once: two wait. TXD is low (the start bit).
    assert_eq!(p.reads[0].1, 0x6000_C000 | 2 << 16);
    let mut seen = false;
    for &(t, v) in &p.reads[1..61] {
        assert_eq!(
            v & TX_DONE != 0,
            t >= end,
            "INT_RAW 0x{v:x} at {t}, end {end}"
        );
        assert!(
            v & TXFIFO_EMPTY != 0,
            "under TXFIFO_EMPTY_THRHD from the start"
        );
        seen |= t >= end;
    }
    assert!(seen, "the reads reach the end");
    assert_eq!(p.reads[61].1, 0xE000_C000, "empty, TXD high");
    assert_eq!(p.reads[62].1, 0, "the transmitter is idle");
    // TX_DONE cleared; TXFIFO_EMPTY comes back while the FIFO stays under its threshold.
    assert_eq!(p.reads[63].1, TXFIFO_EMPTY);
}

#[test]
fn txfifo_empty_is_set_below_its_threshold_and_not_at_it() {
    // "less than TXFIFO_EMPTY_THRHD" (Registers 26.2 and 26.10): threshold 3, four bytes
    // written, the first sent at once: with 3 waiting it is clear, and set once the
    // second leaves the FIFO, at the first frame's end.
    let mut ops = fast(UART0).to_vec();
    ops.push(Op::Write(r(UART0, CONF1), 3 << 9 | 0x60));
    ops.extend((1..=4).map(|b| Op::Write(r(UART0, FIFO), b)));
    ops.extend([
        Op::Write(r(UART0, INT_CLR), TXFIFO_EMPTY),
        Op::Read(r(UART0, INT_RAW)),
        Op::Read(r(UART0, STATUS)),
        Op::Nop(60),
        Op::Read(r(UART0, INT_RAW)),
        Op::Read(r(UART0, STATUS)),
    ]);
    let p = run_program(&ops, &[], End::Spin, 0);
    let seen: Vec<(u32, bool)> = p
        .reads
        .chunks(2)
        .map(|r| (r[1].1 >> 16 & 0x3FF, r[0].1 & TXFIFO_EMPTY != 0))
        .collect();
    assert_eq!(seen, [(3, false), (2, true)], "bytes waiting, TXFIFO_EMPTY");
}

#[test]
fn a_break_and_the_idle_interval_follow_the_last_frame() {
    // TXD_BRK: after the FIFO empties, TX_BRK_NUM (4) bits of 0, TX_BRK_DONE; then
    // TX_IDLE_NUM (2) bits idle, TX_BRK_IDLE_DONE. A byte written meanwhile waits.
    let mut ops = fast(UART0).to_vec();
    ops.extend([
        Op::Write(r(UART0, TXBRK_CONF), 4),
        Op::Write(r(UART0, IDLE_CONF), 2 << 10),
        Op::Write(r(UART0, CONF0), CONF0_RESET | TXD_BRK),
        Op::Write(r(UART0, FIFO), 0xFF),
        // To the break's last bit: 14 bits of 120 ticks, 70 cycles.
        Op::Nop(60),
        Op::Write(r(UART0, CONF0), CONF0_RESET),
        Op::Write(r(UART0, FIFO), 0xFF),
        Op::Read(r(UART0, INT_RAW)),
    ]);
    let mut p = run_program(&ops, &[], End::Spin, 20_000);
    let s = p.stores[5];
    let brk = s + 10 * FAST_BIT;
    let next = brk + 6 * FAST_BIT;
    assert!(
        p.stores[7] < next,
        "the second byte is written in the idle interval"
    );
    assert_eq!(
        outs(&mut p.chip, 21),
        [
            (s, Some(false)),
            (s + FAST_BIT, Some(true)),
            (brk, Some(false)),
            (brk + 4 * FAST_BIT, Some(true)),
            (next, Some(false)),
            (next + FAST_BIT, Some(true)),
        ]
    );
    let (t, raw) = p.reads[0];
    assert!(t >= brk + 4 * FAST_BIT && t < next);
    assert_eq!(raw, TXFIFO_EMPTY | TX_DONE | TX_BRK_DONE);
}

#[test]
fn a_byte_written_to_a_full_tx_fifo_is_lost_and_warned_of() {
    // At the reset baud a frame lasts 166 560 ticks: 130 writes come before the first
    // frame ends, one in the shifter and 128 in the FIFO.
    let mut ops: Vec<Op> = (0..130).map(|k| Op::Write(r(UART0, FIFO), k)).collect();
    ops.push(Op::Read(r(UART0, STATUS)));
    let mut p = run_program(&ops, &[], End::Spin, 0);
    assert_eq!(p.reads[0].1 >> 16 & 0x3FF, 128);
    let w = warnings(&mut p.chip);
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].contains("UART0") && w[0].contains("full"), "{w:?}");
}

#[test]
fn the_receiver_reads_a_byte_from_gpio20() {
    let start = 10_000;
    let inputs = line(20, start, &frame(0xA5, 8, None), FAST_BIT);
    let mut ops = fast(UART0).to_vec();
    ops.extend([
        Op::Nop(500),
        Op::Read(r(UART0, STATUS)),
        Op::Read(r(UART0, FIFO)),
        Op::Read(r(UART0, STATUS)),
        Op::Read(r(UART0, INT_RAW)),
    ]);
    let mut p = run_program(&ops, &inputs, End::Spin, 0);
    let got: Vec<u32> = p.reads.iter().map(|r| r.1).collect();
    assert_eq!(got, [0xE000_C001, 0xA5, 0xE000_C000, TXFIFO_EMPTY]);
    // Stored at the stop bit's middle: 19 half-bits from the start bit's edge.
    let stop = start + 19 * FAST_BIT / 2;
    assert_eq!(
        events(&mut p.chip),
        [(stop, "UART0 received 0xa5".to_string())]
    );
}

#[test]
fn a_start_bit_given_at_the_tick_the_chip_has_run_to_is_seen() {
    // The scheduler may give the chip an input at the tick it has stopped at: such an edge
    // is not behind it (`earliest_input`). Lost, the receiver would start at a later edge.
    // (A waiting chip has run everything of that tick; a running one, of the tick before.)
    for end in [End::Spin, End::Wfi] {
        let mut chip = run_program(&fast(UART0), &[], end, 10_000).chip;
        for byte in [0x85, 0xA5] {
            let start = chip.now();
            assert_eq!(chip.earliest_input(), start);
            for (pin, high, at) in line(20, start, &frame(byte, 8, None), FAST_BIT) {
                chip.set_input(pin, high, at);
            }
            while chip.now() < start + 12 * FAST_BIT {
                chip.run(start + 12 * FAST_BIT).unwrap();
            }
            // Stored at the stop bit's middle, 19 half-bits from the start bit's edge.
            assert_eq!(
                events(&mut chip),
                [(
                    start + 19 * FAST_BIT / 2,
                    format!("UART0 received 0x{byte:02x}")
                )]
            );
        }
    }
}

#[test]
fn uart1_receives_through_the_matrix() {
    // Input signal 9 (U1RXD_in) from GPIO5 through the matrix.
    let start = 10_000;
    let mut inputs = vec![(5, true, 0)];
    inputs.extend(line(5, start, &frame(b'z', 8, None), FAST_BIT));
    let mut ops = vec![Op::Write(in_sel(9), 1 << 6 | 5)];
    ops.extend(fast(UART1));
    ops.extend([
        Op::Nop(500),
        Op::Read(r(UART1, FIFO)),
        Op::Read(r(UART0, STATUS)),
    ]);
    let p = run_program(&ops, &inputs, End::Spin, 0);
    assert_eq!(p.reads[0].1, u32::from(b'z'));
    assert_eq!(p.reads[1].1 & 0x3FF, 0, "nothing for UART0");
}

#[test]
fn parity_and_frame_errors_are_flagged_and_err_wr_mask_drops_the_bytes() {
    let bit = FAST_BIT;
    let mut inputs = Vec::new();
    // Even parity: 0x01 with a parity bit of 0 (wrong), at 10 000.
    let mut bad_parity = frame(0x01, 8, Some(false));
    bad_parity[9] = false;
    inputs.extend(line(20, 10_000, &bad_parity, bit));
    // 0x02 with a stop bit of 0, the line high again 2 bits later, at 13 000.
    let mut bad_stop = frame(0x02, 8, Some(false));
    let n = bad_stop.len();
    bad_stop[n - 1] = false;
    bad_stop.extend([false, true]);
    inputs.extend(line(20, 13_000, &bad_stop, bit));
    // With ERR_WR_MASK, the bad parity again at 20 000.
    inputs.extend(line(20, 20_000, &bad_parity, bit));
    let mut ops = fast(UART0).to_vec();
    ops.extend([
        Op::Write(r(UART0, CONF0), CONF0_RESET | PARITY_EN),
        Op::Nop(700),
        Op::Read(r(UART0, INT_RAW)),
        Op::Read(r(UART0, STATUS)),
        Op::Write(r(UART0, CONF0), CONF0_RESET | PARITY_EN | ERR_WR_MASK),
        Op::Write(r(UART0, INT_CLR), PARITY_ERR | FRM_ERR),
        Op::Nop(300),
        Op::Read(r(UART0, INT_RAW)),
        Op::Read(r(UART0, STATUS)),
        Op::Read(r(UART0, FIFO)),
        Op::Read(r(UART0, FIFO)),
    ]);
    let p = run_program(&ops, &inputs, End::Spin, 0);
    let got: Vec<u32> = p.reads.iter().map(|r| r.1).collect();
    assert_eq!(
        got,
        [
            TXFIFO_EMPTY | PARITY_ERR | FRM_ERR,
            0xE000_C002,
            TXFIFO_EMPTY | PARITY_ERR,
            0xE000_C002,
            0x01,
            0x02
        ]
    );
}

#[test]
fn a_break_is_detected_and_stores_nothing() {
    // The line low for 30 bits, then high.
    let inputs = [(20, false, 10_000), (20, true, 10_000 + 30 * FAST_BIT)];
    let mut ops = fast(UART0).to_vec();
    ops.extend([
        Op::Nop(700),
        Op::Read(r(UART0, INT_RAW)),
        Op::Read(r(UART0, STATUS)),
    ]);
    let p = run_program(&ops, &inputs, End::Spin, 0);
    assert_eq!(p.reads[0].1, TXFIFO_EMPTY | BRK_DET);
    assert_eq!(p.reads[1].1, 0xE000_C000);
}

#[test]
fn a_glitch_in_the_start_bit_is_no_byte() {
    // Low for a quarter bit: high again at the start bit's middle.
    let inputs = [(20, false, 10_000), (20, true, 10_030)];
    let mut ops = fast(UART0).to_vec();
    ops.extend([
        Op::Nop(500),
        Op::Read(r(UART0, INT_RAW)),
        Op::Read(r(UART0, STATUS)),
    ]);
    let p = run_program(&ops, &inputs, End::Spin, 0);
    assert_eq!(p.reads[0].1, TXFIFO_EMPTY | GLITCH_DET);
    assert_eq!(p.reads[1].1, 0xE000_C000);
}

#[test]
fn the_timeout_comes_rx_tout_thrhd_bit_times_after_the_last_frame() {
    // RX_TOUT_THRHD 2: two bit times after the stop bit's end, 22 bits from the start.
    let start = 10_000;
    let inputs = line(20, start, &frame(0x33, 8, None), FAST_BIT);
    let deadline = start + 12 * FAST_BIT;
    let mut ops = fast(UART0).to_vec();
    ops.extend([
        Op::Write(r(UART0, MEM_CONF), 0x0002_0012),
        Op::Write(r(UART0, CONF1), 0xC060 | RX_TOUT_EN),
        Op::Nop(440),
    ]);
    ops.extend((0..40).map(|_| Op::Read(r(UART0, INT_RAW))));
    let p = run_program(&ops, &inputs, End::Spin, 0);
    let mut seen = (false, false);
    for &(t, v) in &p.reads {
        assert_eq!(v & RXFIFO_TOUT != 0, t >= deadline, "at {t}: 0x{v:x}");
        seen = (seen.0 | (t < deadline), seen.1 | (t >= deadline));
    }
    assert_eq!(seen, (true, true), "the reads straddle the deadline");
}

#[test]
fn rxfifo_full_holds_while_the_fifo_is_at_its_threshold() {
    // RXFIFO_FULL_THRHD 3: raised with the third byte (at the threshold, as esp-hal's
    // driver and its hardware tests have it, not over it as the TRM's words say), again
    // after INT_CLR while three remain, gone once one is read and cleared.
    let mut inputs = Vec::new();
    for k in 0..3 {
        inputs.extend(line(
            20,
            10_000 + 2_000 * k,
            &frame(k as u8, 8, None),
            FAST_BIT,
        ));
    }
    let mut ops = fast(UART0).to_vec();
    ops.extend([
        Op::Write(r(UART0, CONF1), 0xC000 | 3),
        Op::Write(r(UART0, INT_ENA), RXFIFO_FULL),
        Op::Nop(600),
        Op::Read(r(UART0, INT_RAW)),
        Op::Read(INTR_STATUS_0),
        Op::Nop(150),
        Op::Read(r(UART0, INT_ST)),
        Op::Read(INTR_STATUS_0),
        Op::Write(r(UART0, INT_CLR), RXFIFO_FULL),
        Op::Read(r(UART0, INT_RAW)),
        Op::Read(r(UART0, FIFO)),
        Op::Write(r(UART0, INT_CLR), RXFIFO_FULL),
        Op::Read(r(UART0, INT_RAW)),
        Op::Read(INTR_STATUS_0),
    ]);
    let p = run_program(&ops, &inputs, End::Spin, 0);
    let got: Vec<u32> = p.reads.iter().map(|r| r.1).collect();
    assert_eq!(
        got,
        [
            TXFIFO_EMPTY,
            0,
            RXFIFO_FULL,
            1 << 21,
            TXFIFO_EMPTY | RXFIFO_FULL,
            0,
            TXFIFO_EMPTY,
            0
        ]
    );
}

#[test]
fn a_129th_byte_overflows_the_rx_fifo() {
    let mut inputs = Vec::new();
    for k in 0..129u64 {
        inputs.extend(line(
            20,
            10_000 + 10 * FAST_BIT * k,
            &frame(k as u8, 8, None),
            FAST_BIT,
        ));
    }
    let after = 10_000 + 1290 * FAST_BIT;
    let mut ops = fast(UART0).to_vec();
    ops.extend([
        Op::Nop((after / CYCLE) as u32),
        Op::Read(r(UART0, STATUS)),
        Op::Read(r(UART0, INT_RAW)),
        Op::Read(r(UART0, FIFO)),
        Op::Write(r(UART0, CONF0), CONF0_RESET | RXFIFO_RST),
        Op::Write(r(UART0, CONF0), CONF0_RESET),
        Op::Read(r(UART0, STATUS)),
    ]);
    let p = run_program(&ops, &inputs, End::Spin, 0);
    let got: Vec<u32> = p.reads.iter().map(|r| r.1).collect();
    assert_eq!(
        got,
        [
            0xE000_C000 | 128,
            TXFIFO_EMPTY | RXFIFO_FULL | RXFIFO_OVF,
            0,
            0xE000_C000
        ],
        "the first byte (0) read; RXFIFO_RST empties the FIFO"
    );
}

#[test]
fn tx_done_raises_source_21_and_uart1_source_22() {
    let mut ops = fast(UART0).to_vec();
    ops.extend(fast(UART1));
    ops.extend([
        Op::Write(r(UART0, INT_ENA), TX_DONE),
        Op::Write(r(UART1, INT_ENA), TX_DONE),
        Op::Write(r(UART0, FIFO), 0),
        Op::Read(INTR_STATUS_0),
        Op::Nop(60),
        Op::Read(INTR_STATUS_0),
        Op::Write(r(UART1, FIFO), 0),
        Op::Nop(60),
        Op::Read(INTR_STATUS_0),
        Op::Write(r(UART0, INT_CLR), TX_DONE),
        Op::Read(INTR_STATUS_0),
    ]);
    let p = run_program(&ops, &[], End::Spin, 0);
    let got: Vec<u32> = p.reads.iter().map(|r| r.1).collect();
    assert_eq!(got, [0, 1 << 21, 3 << 21, 1 << 22]);
}

#[test]
fn reg_update_clears_itself_and_high_speed_keeps_what_was_written() {
    // esp-hal's sync_regs: HIGH_SPEED cleared, REG_UPDATE set, then it waits for
    // REG_UPDATE to clear (Register 26.33: "cleared by hardware after synchronization").
    let ops = [
        Op::Write(r(UART0, ID), 0x8000_0500),
        Op::Read(r(UART0, ID)),
        Op::Write(r(UART0, ID), 0x4000_0123),
        Op::Read(r(UART0, ID)),
    ];
    let got: Vec<u32> = exec(&ops, Boot::Bare).reads.iter().map(|r| r.1).collect();
    assert_eq!(got, [0x0000_0500, 0x4000_0123]);
}

#[test]
fn flow_control_irda_and_the_rx_filter_are_warned_of() {
    let ops = [
        Op::Write(r(UART0, CONF0), CONF0_RESET | 1 << 15),
        Op::Write(r(UART0, CONF0), CONF0_RESET | 1 << 16),
        Op::Write(r(UART1, RX_FILT), 1 << 8 | 8),
    ];
    let mut e = exec(&ops, Boot::Bare);
    let w = warnings(&mut e.chip);
    assert_eq!(w.len(), 3, "{w:?}");
    assert!(
        w[0].contains("UART0") && w[0].contains("flow control"),
        "{w:?}"
    );
    assert!(w[1].contains("IrDA"), "{w:?}");
    assert!(w[2].contains("UART1") && w[2].contains("RX_FILT"), "{w:?}");
}

const AT_CMD_PRECNT: u32 = 0x50;
const AT_CMD_POSTCNT: u32 = 0x54;
const AT_CMD_GAPTOUT: u32 = 0x58;
const AT_CMD_CHAR: u32 = 0x5C;
/// INT_RAW's AT_CMD_CHAR_DET (TRM v1.4 Register 26.2, bit 18).
const AT_CMD_CHAR_DET: u32 = 1 << 18;

/// The line for `bytes` sent at the fast rate from `start`, each 10-bit frame followed by
/// the idle bits `gaps` gives it (the last frame's own gap ends the list); and when the
/// last frame's stop bit ends.
fn at_frames(start: Ticks, bytes: &[u8], gaps: &[u64]) -> (Vec<(usize, bool, Ticks)>, Ticks) {
    let mut inputs = vec![(20, true, 0)];
    let mut t = start;
    let mut end = start;
    for (k, &b) in bytes.iter().enumerate() {
        inputs.extend(line(20, t, &frame(b, 8, None), FAST_BIT));
        end = t + 10 * FAST_BIT;
        t = end + gaps.get(k).copied().unwrap_or(0) * FAST_BIT;
    }
    (inputs, end)
}

/// The fast rate and AT_CMD set to `+` three times, 2 bit times idle before and after,
/// gaps under 3 bit times.
fn at_cmd_ops() -> Vec<Op> {
    let mut ops = fast(UART0).to_vec();
    ops.extend([
        Op::Write(r(UART0, AT_CMD_PRECNT), 2),
        Op::Write(r(UART0, AT_CMD_POSTCNT), 2),
        Op::Write(r(UART0, AT_CMD_GAPTOUT), 3),
        Op::Write(r(UART0, AT_CMD_CHAR), 3 << 8 | u32::from(b'+')),
    ]);
    ops
}

#[test]
fn at_cmd_char_det_comes_post_idle_num_bit_times_after_the_last_character() {
    // "+++" from 10 000, a bit idle between, the line idle since reset before it (TRM
    // v1.4 §26.4.5's four conditions; the interrupt once the idle after is known).
    let (inputs, end) = at_frames(10_000, b"+++", &[1, 1]);
    let deadline = end + 2 * FAST_BIT;
    let mut ops = at_cmd_ops();
    ops.push(Op::Nop(540));
    ops.extend((0..120).map(|_| Op::Read(r(UART0, INT_RAW))));
    ops.push(Op::Read(r(UART0, STATUS)));
    let p = run_program(&ops, &inputs, End::Spin, 0);
    let (status, reads) = p.reads.split_last().unwrap();
    let mut seen = (false, false);
    for &(t, v) in reads {
        assert_eq!(v & AT_CMD_CHAR_DET != 0, t >= deadline, "at {t}: 0x{v:x}");
        seen = (seen.0 | (t < deadline), seen.1 | (t >= deadline));
    }
    assert_eq!(
        seen,
        (true, true),
        "the reads straddle the deadline {deadline}"
    );
    // The characters stay in the RX FIFO (the TRM does not take them out).
    assert_eq!(status.1 & 0x3FF, 3);
}

#[test]
fn at_cmd_needs_each_of_the_trms_four_conditions() {
    // (bytes, idle bits after each, detected): PRE_IDLE_NUM "at least" 2, RX_GAP_TOUT
    // "less than" 3, CHAR_NUM "equal to or greater than" 3, POST_IDLE_NUM "at least" 2.
    let cases: [(&[u8], &[u64], bool); 9] = [
        (b"a+++", &[1, 1, 1], false),
        (b"a+++", &[2, 1, 1], true),
        (b"+++", &[3, 1], false),
        (b"+++", &[2, 2], true),
        (b"+++b", &[1, 1, 1], false),
        (b"+++b", &[1, 1, 2], true),
        (b"++", &[1], false),
        (b"++++", &[1, 1, 1], true),
        (b"+a++", &[1, 1, 1], false),
    ];
    for (bytes, gaps, detected) in cases {
        let (inputs, _) = at_frames(10_000, bytes, gaps);
        let mut ops = at_cmd_ops();
        ops.extend([Op::Nop(1500), Op::Read(r(UART0, INT_RAW))]);
        let p = run_program(&ops, &inputs, End::Spin, 0);
        assert_eq!(
            p.reads[0].1 & AT_CMD_CHAR_DET != 0,
            detected,
            "{:?} with gaps {gaps:?}",
            String::from_utf8_lossy(bytes)
        );
    }
}

#[test]
fn after_a_detection_the_idle_before_the_next_run_counts_from_its_last_character() {
    // PRE_IDLE_NUM 4, POST_IDLE_NUM 2: "+++" detected 2 bit times after it; a second
    // "+++" 3 bit times after the first's end is not 4 bit times after the last other
    // character (the first run's last '+'), so it is not detected again.
    let mut inputs = at_frames(10_000, b"+++", &[1, 1]).0;
    let end = 10_000 + 3 * 10 * FAST_BIT + 2 * FAST_BIT;
    inputs.extend(
        at_frames(end + 3 * FAST_BIT, b"+++", &[1, 1])
            .0
            .into_iter()
            .skip(1),
    );
    let mut ops = at_cmd_ops();
    ops.extend([
        Op::Write(r(UART0, AT_CMD_PRECNT), 4),
        Op::Nop(600),
        Op::Read(r(UART0, INT_RAW)),
        Op::Write(r(UART0, INT_CLR), AT_CMD_CHAR_DET),
        Op::Nop(300),
        Op::Read(r(UART0, INT_RAW)),
        Op::Read(r(UART0, STATUS)),
    ]);
    let p = run_program(&ops, &inputs, End::Spin, 0);
    let first = p.reads[0];
    assert!(first.0 > end + 2 * FAST_BIT && first.0 < end + 3 * FAST_BIT + 30 * FAST_BIT);
    assert_ne!(
        first.1 & AT_CMD_CHAR_DET,
        0,
        "the first run, at {}",
        first.0
    );
    assert_eq!(
        p.reads[1].1 & AT_CMD_CHAR_DET,
        0,
        "the second run, at {}",
        p.reads[1].0
    );
    assert_eq!(p.reads[2].1 & 0x3FF, 6, "all six in the FIFO");
}

#[test]
fn a_frame_with_an_error_counts_as_another_character() {
    // '+', '+', a '+' whose stop bit is low (a frame error), '+': the third is not an
    // AT_CMD_CHAR, so the run is two, then one: nothing detected.
    let mut inputs = vec![(20, true, 0)];
    let mut t = 10_000;
    for k in 0..4 {
        let mut bits = frame(b'+', 8, None);
        if k == 2 {
            *bits.last_mut().unwrap() = false;
            bits.push(true);
        }
        inputs.extend(line(20, t, &bits, FAST_BIT));
        t += (bits.len() as Ticks + 1) * FAST_BIT;
    }
    let mut ops = at_cmd_ops();
    ops.extend([Op::Nop(1500), Op::Read(r(UART0, INT_RAW))]);
    let p = run_program(&ops, &inputs, End::Spin, 0);
    assert_ne!(p.reads[0].1 & FRM_ERR, 0, "the third frame's error");
    assert_eq!(p.reads[0].1 & AT_CMD_CHAR_DET, 0);
}

#[test]
fn a_glitch_after_the_run_is_no_character_and_the_detection_still_comes() {
    // "+++", then a low pulse of 30 ticks (a quarter bit: high again at the start bit's
    // middle, GLITCH_DET) 1 bit time after it, or 1.6 bit times after it, its middle past
    // the detection's time: either way no character came in POST_IDLE_NUM's 2 bit times.
    for after in [FAST_BIT, 16 * FAST_BIT / 10] {
        let (mut inputs, end) = at_frames(10_000, b"+++", &[1, 1]);
        inputs.extend([(20, false, end + after), (20, true, end + after + 30)]);
        let mut ops = at_cmd_ops();
        ops.extend([Op::Nop(1500), Op::Read(r(UART0, INT_RAW))]);
        let p = run_program(&ops, &inputs, End::Spin, 0);
        let raw = p.reads[0].1;
        assert_ne!(
            raw & GLITCH_DET,
            0,
            "the pulse {after} ticks after: a glitch"
        );
        assert_ne!(
            raw & AT_CMD_CHAR_DET,
            0,
            "the pulse {after} ticks after: 0x{raw:x}"
        );
    }
}

#[test]
fn uart1_says_which_pin_it_receives_on() {
    // FUNC9_IN_SEL (U1RXD): GPIO5, the same again, a constant level twice, then GPIO6; UART0's
    // (signal 6) says nothing.
    const IN_SEL: u32 = 0x6000_4154;
    let ops = [
        Op::Write(IN_SEL + 4 * 9, 1 << 6 | 5),
        Op::Write(IN_SEL + 4 * 9, 1 << 6 | 5),
        Op::Write(IN_SEL + 4 * 9, 1 << 6 | 0x1E),
        Op::Write(IN_SEL + 4 * 9, 1 << 6 | 0x1F),
        Op::Write(IN_SEL + 4 * 9, 1 << 6 | 6),
        Op::Write(IN_SEL + 4 * 6, 1 << 6 | 7),
    ];
    let mut e = exec(&ops, simf_esp32c3::Boot::Bare);
    let told: Vec<String> = events(&mut e.chip).into_iter().map(|(_, w)| w).collect();
    assert_eq!(
        told,
        [
            "UART1 receives on GPIO5",
            "UART1 receives on no pin",
            "UART1 receives on GPIO6"
        ]
    );
    assert_eq!(simf_esp32c3::uart1_receives(&told[0]), Some(("", Some(5))));
    let none = "XU1:chip UART1 receives on no pin";
    assert_eq!(simf_esp32c3::uart1_receives(none), Some(("XU1:chip", None)));
    let who = "XU1:chip UART1 receives on GPIO21";
    assert_eq!(
        simf_esp32c3::uart1_receives(who),
        Some(("XU1:chip", Some(21)))
    );
    assert_eq!(simf_esp32c3::uart1_receives("X1 UART1 received 0x05"), None);
}

#[test]
fn a_fall_before_the_line_was_routed_is_no_start_bit() {
    // GPIO5 falls while UART1 is not on it yet, and is low for 5 bits: an 0xF0, had it been.
    // The store comes in the middle of the low; whether instructions run one by one or in
    // batches, no start bit follows it.
    let mut ops = fast(UART1).to_vec();
    ops.extend([Op::Nop(400), Op::Write(in_sel(9), 1 << 6 | 5), Op::Nop(400)]);
    let (code, _, _) = ops_code(&ops, End::Spin);
    for batches in [false, true] {
        let mut chip = chip(&code, Boot::Bare);
        chip.set_fast(batches);
        for pin in 0..simf_esp32c3::GPIOS {
            chip.set_initial_input(pin, pin == 20 || pin == 5);
        }
        let fall = 400 * CYCLE;
        chip.set_input(5, false, fall);
        chip.set_input(5, true, fall + 5 * FAST_BIT);
        while chip.now() < 40_000 {
            chip.run(40_000).unwrap();
        }
        let events = events(&mut chip);
        let routed = events[0].0;
        assert!(
            (fall + 1..fall + 5 * FAST_BIT).contains(&routed),
            "{routed}"
        );
        assert_eq!(events.len(), 1, "batches {batches}: {events:?}");
    }
}

#[test]
fn a_rise_before_rxd_inv_is_set_is_no_start_bit() {
    // GPIO20 rises, no start bit; RXD_INV then makes the line low, and it is high again after
    // 5 bits. As above, in batches or not.
    let mut ops = fast(UART0).to_vec();
    ops.extend([
        Op::Nop(400),
        Op::Write(r(UART0, CONF0), CONF0_RESET | RXD_INV),
        Op::Nop(400),
    ]);
    let (code, _, _) = ops_code(&ops, End::Spin);
    for batches in [false, true] {
        let mut chip = chip(&code, Boot::Bare);
        chip.set_fast(batches);
        chip.set_initial_input(20, false);
        let rise = 400 * CYCLE;
        chip.set_input(20, true, rise);
        chip.set_input(20, false, rise + 5 * FAST_BIT);
        while chip.now() < 40_000 {
            chip.run(40_000).unwrap();
        }
        assert_eq!(events(&mut chip), [], "batches {batches}");
    }
}
