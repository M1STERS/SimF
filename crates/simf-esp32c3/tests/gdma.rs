//! The GDMA (TRM v1.4 chapter 2) with SPI2 (§27.5.8, DMA-controlled transfers) and from
//! memory to memory: linked lists of one and many descriptors, what is written back, the
//! interrupts and their sources (44–46), lists too short and too long, descriptor errors,
//! restart, priorities, the reset bits, snapshots and the fast path.
//!
//! The program sets the registers, waits by polling and stores what it read in memory;
//! MOSI is looped back to MISO.

mod common;

use common::*;
use simf_esp32c3::{Boot, Esp32c3};
use simf_mcu::{Change, Drive, Mcu, Ticks};

const GDMA: u32 = 0x6003_F000;
const SPI: u32 = 0x6002_4000;
const CMD: u32 = SPI;
const CLOCK: u32 = SPI + 0x0C;
const USER: u32 = SPI + 0x10;
const MS_DLEN: u32 = SPI + 0x1C;
const MISC: u32 = SPI + 0x20;
const DMA_CONF: u32 = SPI + 0x30;
const SPI_INT_CLR: u32 = SPI + 0x38;
const SPI_INT_RAW: u32 = SPI + 0x3C;
const W0: u32 = SPI + 0x98;
const CLK_GATE: u32 = SPI + 0xE8;
const USR: u32 = 1 << 24;
const RX_ENA: u32 = 1 << 27;
const TX_ENA: u32 = 1 << 28;
/// Full duplex, both ways, with CS's setup and hold.
const DUPLEX: u32 = 1 | 1 << 6 | 1 << 7 | 1 << 27 | 1 << 28;
const INFIFO_FULL: u32 = 1 << 0;
const OUTFIFO_EMPTY: u32 = 1 << 1;
const TRANS_DONE: u32 = 1 << 12;

const PERIP_RST_EN0: u32 = 0x600C_0018;
const PERIP_RST_EN1: u32 = 0x600C_001C;
/// PERIP_RST_EN1's reset without SYSTEM_DMA_RST.
const DMA_ON: u32 = 0x1FE & !(1 << 6);

const IN_DONE: u32 = 1 << 0;
const IN_SUC_EOF: u32 = 1 << 1;
const OUT_DONE: u32 = 1 << 3;
const OUT_EOF: u32 = 1 << 4;
const IN_DSCR_ERR: u32 = 1 << 5;
const OUT_DSCR_ERR: u32 = 1 << 6;
const IN_DSCR_EMPTY: u32 = 1 << 7;
const OUT_TOTAL_EOF: u32 = 1 << 8;

const OWNER: u32 = 1 << 31;
const EOF: u32 = 1 << 30;

/// Channel `n`'s registers.
fn raw(n: u32) -> u32 {
    GDMA + 0x10 * n
}
fn in_conf0(n: u32) -> u32 {
    GDMA + 0x70 + 0xC0 * n
}
fn in_conf1(n: u32) -> u32 {
    GDMA + 0x74 + 0xC0 * n
}
fn in_link(n: u32) -> u32 {
    GDMA + 0x80 + 0xC0 * n
}
fn in_state(n: u32) -> u32 {
    GDMA + 0x84 + 0xC0 * n
}
fn in_eof_des(n: u32) -> u32 {
    GDMA + 0x88 + 0xC0 * n
}
fn in_peri(n: u32) -> u32 {
    GDMA + 0xA0 + 0xC0 * n
}
fn out_conf0(n: u32) -> u32 {
    GDMA + 0xD0 + 0xC0 * n
}
fn out_conf1(n: u32) -> u32 {
    GDMA + 0xD4 + 0xC0 * n
}
fn outfifo(n: u32) -> u32 {
    GDMA + 0xD8 + 0xC0 * n
}
fn out_link(n: u32) -> u32 {
    GDMA + 0xE0 + 0xC0 * n
}
fn out_state(n: u32) -> u32 {
    GDMA + 0xE4 + 0xC0 * n
}
fn out_eof_des(n: u32) -> u32 {
    GDMA + 0xE8 + 0xC0 * n
}
fn out_peri(n: u32) -> u32 {
    GDMA + 0x100 + 0xC0 * n
}
const LOOP_TEST: u32 = 1 << 1;
const MEM_TRANS_EN: u32 = 1 << 4;
const AUTO_WRBACK: u32 = 1 << 2;
const EOF_MODE: u32 = 1 << 3;
const CHECK_OWNER: u32 = 1 << 12;
const IN_START: u32 = 1 << 22;
const IN_RESTART: u32 = 1 << 23;
const OUT_START: u32 = 1 << 21;
const OUT_RESTART: u32 = 1 << 22;

/// Where the lists and buffers are.
const TX_LIST: u32 = DRAM + 0x1_0000;
const RX_LIST: u32 = DRAM + 0x1_1000;
const TX_BUF: u32 = DRAM + 0x2_0000;
const RX_BUF: u32 = DRAM + 0x3_0000;
/// Where the program keeps what it read, and tells it is done.
const RESULTS: u32 = DRAM + 0x4_0000;
const DONE: u32 = DRAM + 0x4_1000;

#[derive(Clone, Copy)]
enum Do {
    Write(u32, u32),
    /// Kept as the next result.
    Read(u32),
    /// Until any of the bits is 1.
    Wait(u32, u32),
    /// Until all of the bits are 0.
    WaitClear(u32, u32),
    /// So many loops of 4 cycles or so.
    Spin(u32),
}
use Do::*;

fn program(ops: &[Do]) -> Vec<u32> {
    let mut code = Vec::new();
    let mut result = RESULTS;
    let store = |code: &mut Vec<u32>, a, v| {
        code.extend(li(5, a));
        code.extend(li(6, v));
        code.push(asm::sw(6, 5, 0));
    };
    for op in ops {
        match *op {
            Write(a, v) => store(&mut code, a, v),
            Read(a) => {
                code.extend(li(5, a));
                code.push(asm::lw(7, 5, 0));
                code.extend(li(5, result));
                code.push(asm::sw(7, 5, 0));
                result += 4;
            }
            Wait(a, bits) | WaitClear(a, bits) => {
                code.extend(li(5, a));
                code.extend(li(7, bits));
                code.push(asm::lw(6, 5, 0));
                code.push(asm::and(6, 6, 7));
                code.push(match op {
                    Wait(..) => asm::beq(6, 0, -8),
                    _ => asm::bne(6, 0, -8),
                });
            }
            Spin(n) => {
                code.extend(li(5, n));
                code.push(asm::addi(5, 5, -1));
                code.push(asm::bne(5, 0, -4));
            }
        }
    }
    store(&mut code, DONE, 1);
    code.push(asm::jal(0, 0));
    code
}

/// What a run gave.
struct Run {
    chip: Esp32c3,
    results: Vec<u32>,
    /// The bytes on MOSI, sampled at SPI_CLK's rises, one list a CS low time.
    mosi: Vec<Vec<u8>>,
}

impl Run {
    fn word(&self, a: u32) -> u32 {
        u32::from_le_bytes(self.bytes(a, 4).try_into().unwrap())
    }
    fn bytes(&self, a: u32, n: u32) -> Vec<u8> {
        (a..a + n).map(|a| self.chip.peek(a).unwrap()).collect()
    }
}

/// The chip about to run `ops`, `memory` in its RAM, the DMA out of its reset.
fn ready(ops: &[Do], memory: &[(u32, Vec<u8>)]) -> Esp32c3 {
    let mut all = vec![Write(PERIP_RST_EN1, DMA_ON)];
    all.extend_from_slice(ops);
    let mut chip = Esp32c3::new(&firmware(&program(&all)), Boot::Bootloader).unwrap();
    for p in 0..simf_esp32c3::GPIOS {
        chip.set_initial_input(p, true);
    }
    for (a, bytes) in memory {
        chip.poke(*a, bytes);
    }
    chip
}

/// Runs `chip` until its program is done, MOSI looped back; its pads' changes.
fn finish(chip: &mut Esp32c3) -> Vec<Change> {
    let mut all = Vec::new();
    // 100 ms at the most.
    let limit = chip.now() + 48_000_000;
    let mut changes = Vec::new();
    loop {
        // In slices, so that the end is seen soon.
        chip.run((chip.now() + 48_000).min(limit)).unwrap();
        chip.take_changes(&mut changes);
        for c in &changes {
            if c.pin == 5
                && let Drive::Pad {
                    out: Some(level), ..
                } = c.drive
            {
                chip.set_input(6, level, c.ticks);
            }
        }
        all.append(&mut changes);
        if chip.peek(DONE) == Some(1) {
            return all;
        }
        assert!(chip.now() < limit, "the program never came to its end");
    }
}

fn decode(changes: &[Change]) -> Vec<Vec<u8>> {
    let (mut mosi, mut clk) = (false, false);
    let mut frames: Vec<Vec<bool>> = Vec::new();
    for c in changes {
        let Drive::Pad { out: Some(on), .. } = c.drive else {
            continue;
        };
        match c.pin {
            5 => mosi = on,
            4 => {
                if on && !clk {
                    frames.last_mut().expect("CS low").push(mosi);
                }
                clk = on;
            }
            7 if !on => frames.push(Vec::new()),
            _ => {}
        }
    }
    frames
        .iter()
        .map(|bits| {
            let byte = |b: &[bool]| b.iter().fold(0, |v, &b| v << 1 | u8::from(b));
            bits.chunks(8).map(byte).collect()
        })
        .collect()
}

fn run(ops: &[Do], memory: &[(u32, Vec<u8>)]) -> Run {
    let mut chip = ready(ops, memory);
    let changes = finish(&mut chip);
    let count = ops.iter().filter(|o| matches!(o, Read(_))).count() as u32;
    let mut run = Run {
        chip,
        results: Vec::new(),
        mosi: decode(&changes),
    };
    run.results = (0..count).map(|k| run.word(RESULTS + 4 * k)).collect();
    run
}

/// `n` bytes that do not repeat soon.
fn pattern(n: usize) -> Vec<u8> {
    (0..n as u32)
        .map(|i| (i.wrapping_mul(0x9E37_79B1) >> 21) as u8 ^ i as u8)
        .collect()
}

/// A list at `at` of the (buffer, size, length, extra flags), linked in order.
fn list(at: u32, items: &[(u32, u32, u32, u32)]) -> (u32, Vec<u8>) {
    let mut w = Vec::new();
    for (k, &(buffer, size, length, flags)) in items.iter().enumerate() {
        let next = if k + 1 == items.len() {
            0
        } else {
            at + 12 * (k as u32 + 1)
        };
        w.extend([flags | length << 12 | size, buffer, next]);
    }
    (at, words(&w))
}

/// A list over the `n` bytes at `buffer`, `each` in a descriptor, for sending (`length`
/// set, EOF in the last) or receiving.
fn spread(at: u32, buffer: u32, n: u32, each: u32, sends: bool) -> (u32, Vec<u8>) {
    let items: Vec<_> = (0..n.div_ceil(each))
        .map(|k| {
            let part = each.min(n - k * each);
            let last = (k + 1) * each >= n;
            let (length, eof) = if sends {
                (part, if last { EOF } else { 0 })
            } else {
                (0, 0)
            };
            (buffer + k * each, part, length, OWNER | eof)
        })
        .collect();
    list(at, &items)
}

/// SCK, MOSI and CS on GPIO4, 5 and 7, MISO from GPIO6; mode 0, 10 MHz.
fn spi() -> Vec<Do> {
    const GPIO: u32 = 0x6000_4000;
    const IO_MUX: u32 = 0x6000_9000;
    let mut ops: Vec<Do> = (4..8)
        .map(|n| Write(IO_MUX + 0x04 + 4 * n, 1 << 12 | 1 << 9 | 2 << 10))
        .collect();
    ops.extend([
        Write(GPIO + 0x554 + 16, 63),
        Write(GPIO + 0x554 + 20, 65),
        Write(GPIO + 0x554 + 28, 68),
        Write(GPIO + 0x154 + 4 * 64, 0x40 | 6),
        Write(CLK_GATE, 7),
        Write(CLOCK, 7 | 3 << 6 | 7 << 12),
        Write(MISC, 0x3E),
        Write(USER, DUPLEX),
    ]);
    ops
}

/// Channel `n` sends TX_LIST to SPI2, once its first bytes are in.
fn send_on(n: u32) -> Vec<Do> {
    vec![
        Write(out_conf0(n), EOF_MODE | AUTO_WRBACK | 1),
        Write(out_conf0(n), EOF_MODE | AUTO_WRBACK),
        Write(out_peri(n), 0),
        Write(out_link(n), TX_LIST & 0xF_FFFF),
        Write(out_link(n), TX_LIST & 0xF_FFFF | OUT_START),
        WaitClear(outfifo(n), 2),
    ]
}

/// Channel `n` receives from SPI2 into RX_LIST.
fn receive_on(n: u32) -> Vec<Do> {
    vec![
        Write(in_conf0(n), 1),
        Write(in_conf0(n), 0),
        Write(in_peri(n), 0),
        Write(in_link(n), RX_LIST & 0xF_FFFF),
        Write(in_link(n), RX_LIST & 0xF_FFFF | IN_START),
    ]
}

/// A transfer of `bytes` bytes, waited for.
fn transfer(bytes: u32) -> Vec<Do> {
    vec![
        Write(MS_DLEN, 8 * bytes - 1),
        Write(SPI_INT_CLR, !0),
        Write(CMD, USR),
        WaitClear(CMD, USR),
        // The GDMA's last accesses.
        Spin(20),
    ]
}

/// Both ways through channel `n`.
fn duplex(n: u32, bytes: u32) -> Vec<Do> {
    let mut ops = spi();
    ops.push(Write(DMA_CONF, RX_ENA | TX_ENA));
    ops.extend(receive_on(n));
    ops.extend(send_on(n));
    ops.extend(transfer(bytes));
    ops
}

/// Memory to memory through channel `n`, not waited for.
fn copy_on(n: u32, tx: u32, rx: u32) -> Vec<Do> {
    vec![
        Write(out_conf0(n), EOF_MODE | AUTO_WRBACK),
        Write(in_conf0(n), MEM_TRANS_EN),
        Write(out_link(n), tx & 0xF_FFFF | OUT_START),
        Write(in_link(n), rx & 0xF_FFFF | IN_START),
    ]
}

#[test]
fn the_registers_read_their_reset_values() {
    let mut ops = Vec::new();
    let expected = [
        (0x70, 0),
        (0x74, 0),
        (0x7C, 0x800),
        (0x80, 0x0110_0000),
        (0x84, 0),
        (0x88, 0),
        (0x9C, 0),
        (0xA0, 0x3F),
        (0xD0, 8),
        (0xD4, 0),
        (0xD8, 0x0780_0002),
        (0xDC, 0),
        (0xE0, 0x0080_0000),
        (0xE4, 0),
        (0xE8, 0),
        (0xEC, 0),
        (0xF0, 0),
        (0xFC, 0),
        (0x100, 0x3F),
    ];
    for n in 0..3 {
        ops.extend(expected.map(|(o, _)| Read(GDMA + o + 0xC0 * n)));
    }
    ops.extend([Read(GDMA + 0x44), Read(GDMA + 0x48), Read(raw(0) + 8)]);
    let mut r = run(&ops, &[]);
    for n in 0..3 {
        for (k, (o, v)) in expected.iter().enumerate() {
            let got = r.results[n * expected.len() + k];
            assert_eq!(got, *v, "channel {n}, 0x{o:x}: 0x{got:x}");
        }
    }
    assert_eq!(r.results[3 * expected.len()..], [0, 0x0200_8250, 0]);
    assert_eq!(warnings(&mut r.chip), [""; 0]);
}

#[test]
fn a_descriptor_of_any_length_goes_out_and_comes_back() {
    for (k, n) in [1, 2, 3, 4, 5, 31, 32, 33, 64, 100, 4095]
        .into_iter()
        .enumerate()
    {
        let channel = k as u32 % 3;
        // Buffers at any address.
        let (from, to) = (TX_BUF + k as u32 % 4, RX_BUF + k as u32 / 4 % 4);
        let data = pattern(n as usize);
        let mut ops = duplex(channel, n);
        ops.extend([
            Read(raw(channel)),
            Read(SPI_INT_RAW),
            Read(in_eof_des(channel)),
            Read(out_eof_des(channel)),
        ]);
        let mut r = run(
            &ops,
            &[
                (from, data.clone()),
                spread(TX_LIST, from, n, 4095, true),
                spread(RX_LIST, to, n, 4095, false),
            ],
        );
        assert_eq!(warnings(&mut r.chip), [""; 0], "{n} bytes");
        assert_eq!(r.mosi, [&data[..]], "{n} bytes");
        assert_eq!(r.bytes(to, n), data, "{n} bytes");
        assert_eq!(r.bytes(to + n, 1), [0], "{n} bytes: nothing past the end");
        assert_eq!(
            r.results,
            [
                IN_DONE | IN_SUC_EOF | OUT_DONE | OUT_EOF | OUT_TOTAL_EOF,
                TRANS_DONE,
                RX_LIST,
                TX_LIST
            ],
            "{n} bytes"
        );
        // Written back: the CPU owns both, the length received, the end of the frame.
        assert_eq!(r.word(RX_LIST), EOF | n << 12 | n, "{n} bytes");
        assert_eq!(r.word(TX_LIST), EOF | n << 12 | n, "{n} bytes");
    }
}

#[test]
fn a_list_of_32_kb_goes_out_and_comes_back_whole() {
    let n = 32768;
    let data = pattern(n as usize);
    let mut ops = duplex(1, n);
    ops.extend([Read(raw(1)), Read(SPI_INT_RAW), Read(in_eof_des(1))]);
    let mut r = run(
        &ops,
        &[
            (TX_BUF, data.clone()),
            spread(TX_LIST, TX_BUF, n, 4095, true),
            spread(RX_LIST, RX_BUF, n, 4001, false),
        ],
    );
    assert!(r.mosi == [&data[..]], "what went out");
    assert!(r.bytes(RX_BUF, n) == data, "what came back");
    assert_eq!(r.results[1], TRANS_DONE);
    assert_eq!(r.results[2], RX_LIST + 12 * 8);
    // The first eight full, without the end of the frame; the ninth with it.
    for k in 0..8 {
        assert_eq!(
            r.word(RX_LIST + 12 * k),
            4001 << 12 | 4001,
            "descriptor {k}"
        );
    }
    let last = n - 8 * 4001;
    assert_eq!(r.word(RX_LIST + 96), EOF | last << 12 | last);
    // The event says how much, not all of it.
    let sent = events(&mut r.chip)
        .into_iter()
        .find(|(_, e)| e.starts_with("SPI2 sent"))
        .unwrap()
        .1;
    assert!(sent.len() < 500, "{}", sent.len());
    assert!(sent.contains("(32768 bytes)"), "{sent}");
}

#[test]
fn small_descriptors_and_empty_ones_make_one_stream() {
    let data = pattern(40);
    let tx = list(
        TX_LIST,
        &[
            (TX_BUF, 1, 1, OWNER),
            (0, 0, 0, OWNER),
            (TX_BUF + 1, 7, 7, OWNER | EOF),
            (TX_BUF + 8, 40, 30, OWNER),
            (TX_BUF + 38, 2, 2, OWNER | EOF),
            (0, 0, 0, OWNER),
        ],
    );
    let rx = list(
        RX_LIST,
        &[
            (RX_BUF + 1, 3, 0, OWNER),
            (RX_BUF + 4, 1, 0, OWNER),
            (RX_BUF + 5, 64, 0, OWNER),
        ],
    );
    let mut ops = duplex(0, 40);
    ops.extend([Read(raw(0)), Read(out_eof_des(0))]);
    let r = run(&ops, &[(TX_BUF, data.clone()), tx, rx]);
    assert_eq!(r.mosi, [&data[..]]);
    assert_eq!(r.bytes(RX_BUF + 1, 40), data);
    assert_eq!(r.word(RX_LIST), 3 << 12 | 3);
    assert_eq!(r.word(RX_LIST + 12), 1 << 12 | 1);
    assert_eq!(r.word(RX_LIST + 24), EOF | 36 << 12 | 64, "the rest unused");
    assert_eq!(
        r.results,
        [
            IN_DONE | IN_SUC_EOF | OUT_DONE | OUT_EOF | OUT_TOTAL_EOF,
            TX_LIST + 48
        ]
    );
}

#[test]
fn a_list_too_short_to_send_repeats_its_last_byte_and_flags_the_fifo_empty() {
    let mut ops = duplex(0, 8);
    ops.extend([Read(SPI_INT_RAW), Read(raw(0))]);
    let r = run(
        &ops,
        &[
            (TX_BUF, vec![0x11, 0x22, 0x33]),
            spread(TX_LIST, TX_BUF, 3, 4095, true),
            spread(RX_LIST, RX_BUF, 8, 4095, false),
        ],
    );
    let sent = [0x11, 0x22, 0x33, 0x33, 0x33, 0x33, 0x33, 0x33];
    assert_eq!(r.mosi, [&sent[..]]);
    assert_eq!(r.bytes(RX_BUF, 8), sent);
    assert_eq!(r.results[0], TRANS_DONE | OUTFIFO_EMPTY);
    assert_ne!(r.results[1] & OUT_TOTAL_EOF, 0);
}

#[test]
fn a_list_too_short_to_receive_loses_the_rest_and_flags_the_fifo_full() {
    for extra in [1, 2, 50] {
        let n = 5 + extra;
        let data = pattern(n as usize);
        let mut ops = duplex(0, n);
        ops.extend([Read(SPI_INT_RAW), Read(raw(0))]);
        let r = run(
            &ops,
            &[
                (TX_BUF, data.clone()),
                spread(TX_LIST, TX_BUF, n, 4095, true),
                spread(RX_LIST, RX_BUF, 5, 4095, false),
            ],
        );
        assert_eq!(r.mosi, [&data[..]]);
        assert_eq!(r.bytes(RX_BUF, 5), data[..5], "{extra} too many");
        assert_eq!(r.bytes(RX_BUF + 5, 4), [0; 4], "{extra} too many");
        assert_eq!(r.results[0], TRANS_DONE | INFIFO_FULL, "{extra} too many");
        let rx = r.results[1] & (IN_DONE | IN_SUC_EOF | IN_DSCR_EMPTY);
        assert_eq!(rx, IN_DONE | IN_DSCR_EMPTY, "{extra} too many");
        assert_eq!(r.word(RX_LIST), 5 << 12 | 5, "{extra} too many");
    }
}

#[test]
fn what_a_transfer_leaves_unsent_goes_out_in_the_next() {
    let data = pattern(100);
    let mut ops = duplex(2, 30);
    ops.push(Read(raw(2)));
    ops.extend(transfer(70));
    ops.push(Read(raw(2)));
    let r = run(
        &ops,
        &[
            (TX_BUF, data.clone()),
            spread(TX_LIST, TX_BUF, 100, 4095, true),
            list(
                RX_LIST,
                &[(RX_BUF, 40, 0, OWNER), (RX_BUF + 40, 80, 0, OWNER)],
            ),
        ],
    );
    assert_eq!(r.mosi, [&data[..30], &data[30..]]);
    // Each transfer ends its descriptor, what is left of the buffer unused.
    assert_eq!(r.bytes(RX_BUF, 30), data[..30]);
    assert_eq!(r.bytes(RX_BUF + 30, 10), [0; 10]);
    assert_eq!(r.bytes(RX_BUF + 40, 70), data[30..]);
    assert_eq!(r.word(RX_LIST), EOF | 30 << 12 | 40);
    assert_eq!(r.word(RX_LIST + 12), EOF | 70 << 12 | 80);
    assert_eq!(r.results[0] & OUT_TOTAL_EOF, 0);
    assert_ne!(r.results[1] & OUT_TOTAL_EOF, 0);
}

#[test]
fn each_way_goes_through_the_dma_or_the_registers_by_its_own_bit() {
    // Sent by the DMA, received in W0.
    let mut ops = spi();
    ops.push(Write(DMA_CONF, TX_ENA));
    ops.extend(send_on(0));
    ops.extend(transfer(4));
    ops.push(Read(W0));
    let r = run(
        &ops,
        &[
            (TX_BUF, vec![1, 2, 3, 4]),
            spread(TX_LIST, TX_BUF, 4, 4095, true),
        ],
    );
    assert_eq!(r.mosi, [&[1, 2, 3, 4][..]]);
    assert_eq!(r.results, [0x0403_0201]);
    // Sent from W0, received by the DMA.
    let mut ops = spi();
    ops.push(Write(DMA_CONF, RX_ENA));
    ops.push(Write(W0, 0xA1B2_C3D4));
    ops.extend(receive_on(0));
    ops.extend(transfer(4));
    ops.push(Read(W0));
    let r = run(&ops, &[spread(RX_LIST, RX_BUF, 4, 4095, false)]);
    assert_eq!(r.mosi, [&[0xD4, 0xC3, 0xB2, 0xA1][..]]);
    assert_eq!(r.word(RX_BUF), 0xA1B2_C3D4);
    assert_eq!(r.results, [0xA1B2_C3D4], "W0 as it was");
}

#[test]
fn a_descriptor_that_fails_a_check_halts_the_channel_until_its_reset() {
    let good = (TX_BUF, 4, 4, OWNER | EOF);
    for (what, check, bad, next) in [
        ("owned by the CPU", CHECK_OWNER, (TX_BUF, 4, 4, EOF), None),
        ("a buffer in flash", 0, (DROM, 4, 4, OWNER), None),
        (
            "a buffer past RAM's end",
            0,
            (0x3FCD_FFFE, 4, 4, OWNER),
            None,
        ),
        ("a link outside RAM", 0, good, Some(DROM)),
    ] {
        let mut tx = list(TX_LIST, &[bad]);
        let mut rx = list(RX_LIST, &[bad]);
        if let Some(next) = next {
            tx.1[8..12].copy_from_slice(&next.to_le_bytes());
            rx.1[8..12].copy_from_slice(&next.to_le_bytes());
        }
        let start = [
            Write(out_link(0), TX_LIST & 0xF_FFFF | OUT_START),
            Write(in_link(0), RX_LIST & 0xF_FFFF | IN_START),
            Spin(50),
        ];
        let mut ops = vec![
            Write(in_conf0(0), MEM_TRANS_EN),
            Write(in_conf1(0), check),
            Write(out_conf1(0), check),
        ];
        ops.extend(start);
        ops.push(Read(raw(0)));
        // A start without a reset does nothing; with one the list runs, now good.
        ops.push(Write(raw(0) + 0x0C, !0));
        for (a, bytes) in [
            list(TX_LIST, &[good]),
            list(RX_LIST, &[(RX_BUF, 4, 0, OWNER)]),
        ] {
            for (k, w) in bytes.chunks(4).enumerate() {
                let w = u32::from_le_bytes(w.try_into().unwrap());
                ops.push(Write(a + 4 * k as u32, w));
            }
        }
        ops.extend(start);
        ops.push(Read(raw(0)));
        ops.extend([
            Write(out_conf0(0), EOF_MODE | 1),
            Write(out_conf0(0), EOF_MODE),
            Write(in_conf0(0), MEM_TRANS_EN | 1),
            Write(in_conf0(0), MEM_TRANS_EN),
        ]);
        ops.extend(start);
        ops.push(Read(raw(0)));
        let r = run(&ops, &[(TX_BUF, vec![9, 8, 7, 6]), tx, rx]);
        assert_eq!(r.results[0], IN_DSCR_ERR | OUT_DSCR_ERR, "{what}");
        assert_eq!(r.results[1], 0, "{what}: halted");
        assert_eq!(
            r.results[2] & (IN_SUC_EOF | OUT_TOTAL_EOF | IN_DSCR_ERR | OUT_DSCR_ERR),
            IN_SUC_EOF | OUT_TOTAL_EOF,
            "{what}: after its reset"
        );
        assert_eq!(r.bytes(RX_BUF, 4), [9, 8, 7, 6], "{what}");
    }
}

#[test]
fn the_owner_bit_is_looked_at_only_when_asked_and_kept_without_write_back() {
    let mut ops = duplex(0, 4);
    // (`send_on` sets the write-back: off, before the start.)
    for op in &mut ops {
        if let Write(a, v) = op
            && *a == out_conf0(0)
        {
            *v &= !AUTO_WRBACK;
        }
    }
    ops.push(Read(raw(0)));
    let r = run(
        &ops,
        &[
            (TX_BUF, vec![1, 2, 3, 4]),
            list(TX_LIST, &[(TX_BUF, 4, 4, OWNER | EOF)]),
            list(RX_LIST, &[(RX_BUF, 4, 0, 0)]),
        ],
    );
    assert_eq!(r.results[0] & (IN_DSCR_ERR | OUT_DSCR_ERR), 0);
    assert_eq!(r.bytes(RX_BUF, 4), [1, 2, 3, 4]);
    assert_eq!(r.word(TX_LIST), OWNER | EOF | 4 << 12 | 4, "left as it was");
}

#[test]
fn out_eof_comes_when_the_data_enters_the_channel_or_leaves_it() {
    for (mode, before) in [(0, OUT_EOF), (EOF_MODE, 0)] {
        let mut ops = spi();
        ops.push(Write(DMA_CONF, TX_ENA));
        let mut send = send_on(0);
        send[1] = Write(out_conf0(0), mode);
        ops.extend(send);
        ops.extend([Spin(20), Read(raw(0))]);
        ops.extend(transfer(4));
        ops.push(Read(raw(0)));
        let r = run(
            &ops,
            &[
                (TX_BUF, vec![1, 2, 3, 4]),
                spread(TX_LIST, TX_BUF, 4, 4095, true),
            ],
        );
        assert_eq!(r.results[0], before);
        assert_eq!(r.results[1], OUT_DONE | OUT_EOF | OUT_TOTAL_EOF);
    }
}

#[test]
fn memory_is_copied_to_memory_at_any_address_and_length() {
    for (k, n) in [1, 3, 4, 7, 32, 33, 4095, 9000].into_iter().enumerate() {
        let k = k as u32;
        let (from, to) = (TX_BUF + k % 4, RX_BUF + k / 2 % 4);
        let data = pattern(n as usize);
        let c = k % 3;
        let mut ops = copy_on(c, TX_LIST, RX_LIST);
        ops.extend([Wait(raw(c), IN_SUC_EOF), Spin(20), Read(raw(c))]);
        let mut r = run(
            &ops,
            &[
                (from, data.clone()),
                spread(TX_LIST, from, n, 4095, true),
                spread(RX_LIST, to, n + 5, 4092, false),
            ],
        );
        assert!(r.bytes(to, n) == data, "{n} bytes");
        assert_eq!(r.bytes(to + n, 5), [0; 5], "{n} bytes");
        assert_eq!(
            r.results[0],
            IN_DONE | IN_SUC_EOF | OUT_DONE | OUT_EOF | OUT_TOTAL_EOF
        );
        assert_eq!(warnings(&mut r.chip), [""; 0]);
    }
}

#[test]
fn a_restart_goes_on_from_the_last_descriptor() {
    let data = pattern(24);
    // The first list alone; the second linked to it while it runs, or after its end.
    for wait in [0, 200] {
        let mut ops = copy_on(0, TX_LIST, RX_LIST);
        if wait != 0 {
            ops.push(Spin(wait));
        }
        ops.extend([
            Write(TX_LIST + 8, TX_LIST + 0x100),
            Write(RX_LIST + 8, RX_LIST + 0x100),
            Write(in_link(0), RX_LIST & 0xF_FFFF | IN_RESTART),
            Write(out_link(0), TX_LIST & 0xF_FFFF | OUT_RESTART),
            Wait(raw(0), IN_SUC_EOF),
        ]);
        let r = run(
            &ops,
            &[
                (TX_BUF, data.clone()),
                list(TX_LIST, &[(TX_BUF, 16, 16, OWNER)]),
                list(TX_LIST + 0x100, &[(TX_BUF + 16, 8, 8, OWNER | EOF)]),
                list(RX_LIST, &[(RX_BUF, 16, 0, OWNER)]),
                list(RX_LIST + 0x100, &[(RX_BUF + 16, 16, 0, OWNER)]),
            ],
        );
        assert_eq!(r.bytes(RX_BUF, 24), data, "after {wait}");
        assert_eq!(r.word(RX_LIST + 0x100), EOF | 8 << 12 | 16, "after {wait}");
    }
}

#[test]
fn two_channels_run_at_once() {
    let (a, b) = (pattern(200), pattern(6000)[2000..].to_vec());
    let mut ops = spi();
    ops.push(Write(DMA_CONF, RX_ENA | TX_ENA));
    ops.extend(receive_on(0));
    ops.extend(send_on(0));
    ops.extend([Write(MS_DLEN, 1599), Write(CMD, USR)]);
    ops.extend(copy_on(2, TX_LIST + 0x100, RX_LIST + 0x100));
    ops.extend([
        Wait(raw(2), IN_SUC_EOF),
        Read(CMD),
        WaitClear(CMD, USR),
        Spin(20),
        Read(SPI_INT_RAW),
    ]);
    let r = run(
        &ops,
        &[
            (TX_BUF, a.clone()),
            (TX_BUF + 0x1000, b.clone()),
            spread(TX_LIST, TX_BUF, 200, 64, true),
            spread(RX_LIST, RX_BUF, 200, 50, false),
            spread(TX_LIST + 0x100, TX_BUF + 0x1000, 4000, 1000, true),
            spread(RX_LIST + 0x100, RX_BUF + 0x1000, 4000, 4092, false),
        ],
    );
    assert_eq!(r.results, [USR, TRANS_DONE], "the copy inside the transfer");
    assert_eq!(r.bytes(RX_BUF, 200), a);
    assert!(r.bytes(RX_BUF + 0x1000, 4000) == b);
}

#[test]
fn a_buffer_changed_after_it_was_read_goes_out_as_it_was() {
    let mut ops = duplex(0, 200);
    ops.truncate(ops.len() - 2);
    // About 250 cycles into the transfer: byte 0 has gone out, byte 199 has not been read.
    ops.extend([
        Spin(80),
        Write(TX_BUF, 0),
        Write(TX_BUF + 196, 0),
        WaitClear(CMD, USR),
        Spin(20),
    ]);
    let r = run(
        &ops,
        &[
            (TX_BUF, vec![0xEE; 200]),
            spread(TX_LIST, TX_BUF, 200, 4095, true),
            spread(RX_LIST, RX_BUF, 200, 4095, false),
        ],
    );
    let mut sent = [0xEE; 200];
    sent[196..].fill(0);
    assert_eq!(r.mosi, [&sent[..]]);
    assert_eq!(r.word(TX_BUF), 0);
}

#[test]
fn the_interrupts_reach_sources_44_to_46_and_wake_the_core() {
    const INTR_STATUS_1: u32 = 0x600C_20FC;
    for n in 0..3 {
        let mut ops = copy_on(n, TX_LIST, RX_LIST);
        ops.extend([
            Wait(raw(n), IN_SUC_EOF),
            Read(INTR_STATUS_1),
            Write(raw(n) + 8, IN_SUC_EOF),
            Read(INTR_STATUS_1),
            Read(raw(n) + 4),
            Write(raw(n) + 0x0C, IN_SUC_EOF),
            Read(INTR_STATUS_1),
        ]);
        let r = run(
            &ops,
            &[
                (TX_BUF, vec![1; 4]),
                spread(TX_LIST, TX_BUF, 4, 4095, true),
                spread(RX_LIST, RX_BUF, 4, 4095, false),
            ],
        );
        assert_eq!(r.results, [0, 1 << (12 + n), IN_SUC_EOF, 0]);
    }
}

/// The registers that tell where a list is (Registers 2.16–2.31): the state's descriptor
/// is the next one, the last its own.
#[test]
fn the_registers_tell_the_descriptors_of_now_the_next_and_the_one_before() {
    let told = |state: u32| {
        // STATE, and DSCR, BF0 and BF1 (the next, this one, the one before).
        [state, state + 12, state + 16, state + 20].map(Read)
    };
    let mut ops = vec![
        Write(out_link(0), TX_LIST & 0xF_FFFF | OUT_START),
        Write(in_link(0), RX_LIST & 0xF_FFFF | IN_START),
        Spin(60),
    ];
    // Each in its first descriptor: the FIFO full, and nothing to receive.
    ops.extend(told(out_state(0)));
    ops.extend(told(in_state(0)));
    ops.extend([Write(in_conf0(0), MEM_TRANS_EN), Wait(raw(0), IN_SUC_EOF)]);
    ops.push(Spin(20));
    ops.extend(told(out_state(0)));
    ops.extend(told(in_state(0)));
    // OUT_EOF_BFR_DES: the one before the frame's last.
    ops.push(Read(out_eof_des(0) + 4));
    let r = run(
        &ops,
        &[
            (TX_BUF, pattern(120)),
            spread(TX_LIST, TX_BUF, 120, 40, true),
            spread(RX_LIST, RX_BUF, 120, 40, false),
        ],
    );
    let low = |a: u32| a & 0x3_FFFF;
    let first = |l: u32| [low(l + 12), l + 12, l, 0];
    let last = |l: u32| [low(l + 24), 0, l + 24, l + 12];
    assert_eq!(r.results[..4], first(TX_LIST));
    assert_eq!(r.results[4..8], first(RX_LIST));
    assert_eq!(r.results[8..12], last(TX_LIST));
    assert_eq!(r.results[12..16], last(RX_LIST));
    assert_eq!(r.results[16], TX_LIST + 12);
    assert_eq!(r.bytes(RX_BUF, 120), pattern(120));
}

#[test]
fn with_loop_test_the_owner_stays() {
    let mut ops = copy_on(0, TX_LIST, RX_LIST);
    ops[0] = Write(out_conf0(0), EOF_MODE | AUTO_WRBACK | LOOP_TEST);
    ops[1] = Write(in_conf0(0), MEM_TRANS_EN | LOOP_TEST);
    ops.extend([Wait(raw(0), IN_SUC_EOF), Spin(20)]);
    let r = run(
        &ops,
        &[
            spread(TX_LIST, TX_BUF, 9, 4095, true),
            spread(RX_LIST, RX_BUF, 9, 4095, false),
        ],
    );
    assert_eq!(r.word(TX_LIST), OWNER | EOF | 9 << 12 | 9);
    assert_eq!(r.word(RX_LIST), OWNER | EOF | 9 << 12 | 9);
}

#[test]
fn a_channel_that_copies_is_not_spi2s_whatever_its_peripheral_says() {
    let mut ops = vec![Write(in_peri(0), 0), Write(out_peri(0), 0)];
    ops.extend(copy_on(0, TX_LIST + 0x100, RX_LIST + 0x100));
    ops.extend(duplex(1, 6));
    ops.push(Read(SPI_INT_RAW));
    let r = run(
        &ops,
        &[
            (TX_BUF, pattern(6)),
            (TX_BUF + 0x100, vec![0x77; 5]),
            spread(TX_LIST, TX_BUF, 6, 4095, true),
            spread(RX_LIST, RX_BUF, 6, 4095, false),
            spread(TX_LIST + 0x100, TX_BUF + 0x100, 5, 4095, true),
            spread(RX_LIST + 0x100, RX_BUF + 0x100, 5, 4095, false),
        ],
    );
    assert_eq!(r.mosi, [pattern(6)]);
    assert_eq!(r.bytes(RX_BUF, 6), pattern(6));
    assert_eq!(r.bytes(RX_BUF + 0x100, 5), [0x77; 5]);
    assert_eq!(r.results, [TRANS_DONE]);
}

#[test]
fn a_channel_not_started_takes_its_fifo_full_and_no_more() {
    for (n, full) in [(32, 0), (33, INFIFO_FULL)] {
        let mut ops = spi();
        ops.extend([Write(DMA_CONF, RX_ENA), Write(W0, 0x0403_0201)]);
        ops.push(Write(in_peri(0), 0));
        ops.extend(transfer(n));
        ops.push(Read(SPI_INT_RAW));
        // Started after it, the list gets what the FIFO held.
        ops.push(Write(in_link(0), RX_LIST & 0xF_FFFF | IN_START));
        ops.push(Spin(60));
        let r = run(&ops, &[spread(RX_LIST, RX_BUF, 64, 4095, false)]);
        assert_eq!(r.results, [TRANS_DONE | full], "{n} bytes");
        assert_eq!(r.bytes(RX_BUF, 4), [1, 2, 3, 4]);
        assert_eq!(r.word(RX_LIST), EOF | 32 << 12 | 64, "{n} bytes");
    }
}

/// A core asleep in WFI is woken by the end of a copy, at the same tick whether the chip
/// is run whole, in slices, from a snapshot, or without the fast path.
#[test]
fn a_run_is_the_same_whole_sliced_from_a_snapshot_and_without_the_fast_path() {
    let mut code = program(&[
        Write(PERIP_RST_EN1, DMA_ON),
        Write(raw(1) + 8, IN_SUC_EOF),
        // Source 45 to CPU interrupt 5, enabled at priority 1.
        Write(0x600C_2000 + 4 * 45, 5),
        Write(0x600C_2000 + 0x114 + 4 * 5, 1),
        Write(0x600C_2000 + 0x104, 1 << 5),
    ]);
    code.truncate(code.len() - 6);
    let mut all = spi();
    all.push(Write(DMA_CONF, TX_ENA));
    all.extend(send_on(0));
    all.extend([Write(MS_DLEN, 799), Write(CMD, USR)]);
    all.extend(copy_on(1, TX_LIST + 0x100, RX_LIST));
    let more = program(&all);
    code.extend(&more[..more.len() - 6]);
    // GPIO2 an output, low. MSTATUS.MIE; WFI; then, in the handler's place, GPIO2 high:
    // its rise tells the wake-up's tick.
    for (a, v) in [
        (0x6000_4000 + 0x554 + 8, 0x80),
        (0x6000_9000 + 0x04 + 8, 1 << 12),
        (0x6000_4000 + 0x24, 1 << 2),
    ] {
        code.extend(li(5, a));
        code.extend(li(6, v));
        code.push(asm::sw(6, 5, 0));
    }
    code.extend([asm::csrrci(0, 0x300, 8), asm::WFI]);
    code.extend(li(5, 0x6000_4000 + 0x08));
    code.extend(li(6, 1 << 2));
    code.push(asm::sw(6, 5, 0));
    code.extend(li(5, DONE));
    code.extend(li(6, 1));
    code.extend([asm::sw(6, 5, 0), asm::jal(0, 0)]);
    let mut chip = Esp32c3::new(&firmware(&code), Boot::Bootloader).unwrap();
    for (a, bytes) in [
        (TX_BUF, pattern(3000)),
        spread(TX_LIST, TX_BUF, 100, 33, true),
        spread(TX_LIST + 0x100, TX_BUF, 3000, 1000, true),
        spread(RX_LIST, RX_BUF, 3000, 700, false),
    ] {
        chip.poke(a, &bytes);
    }
    const UNTIL: Ticks = 100_000;
    let show = |mut chip: Esp32c3, slice: Ticks, fast: bool| {
        chip.set_fast(fast);
        let mut changes = Vec::new();
        while chip.now() < UNTIL {
            let until = (chip.now() + slice).min(UNTIL);
            chip.run(until).unwrap();
            chip.take_changes(&mut changes);
        }
        assert_eq!(chip.peek(DONE), Some(1), "woken");
        let ram: Vec<u8> = (DRAM..DRAM + 0x6_0000)
            .map(|a| chip.peek(a).unwrap())
            .collect();
        (changes, events(&mut chip), ram, chip.now())
    };
    let whole = show(chip.clone(), UNTIL, true);
    let rises = |c: &&Change| {
        let high = matches!(c.drive, Drive::Pad { out: Some(on), .. } if on);
        c.pin == 2 && high
    };
    assert_eq!(whole.0.iter().filter(rises).count(), 1, "the wake-up");
    assert!(whole.2[(RX_BUF - DRAM) as usize..][..3000] == pattern(3000));
    for (what, other) in [
        ("without the fast path", show(chip.clone(), UNTIL, false)),
        ("sliced", show(chip.clone(), 137, true)),
    ] {
        assert!(whole.0 == other.0, "{what}: the pads and the wake-up");
        assert!(whole.1 == other.1, "{what}: the events");
        assert!(whole.2 == other.2, "{what}: the memory");
        assert_eq!(whole.3, other.3, "{what}: the time");
    }
    // A snapshot in the middle, run on, and again.
    let mut before = Vec::new();
    while chip.now() < 12_000 {
        chip.run(12_000).unwrap();
    }
    chip.take_changes(&mut before);
    let snapshot = chip.clone();
    for k in 0..2 {
        let other = show(snapshot.clone(), UNTIL, true);
        let pads: Vec<_> = before.iter().chain(&other.0).cloned().collect();
        assert!(whole.0 == pads, "snapshot {k}: the pads and the wake-up");
        assert!(whole.1 == other.1, "snapshot {k}: the events");
        assert!(whole.2 == other.2, "snapshot {k}: the memory");
        assert_eq!(whole.3, other.3, "snapshot {k}: the time");
    }
}

#[test]
fn the_reset_bits_reset_spi2_and_the_gdma() {
    let mut ops = duplex(0, 4);
    ops.extend([
        Write(PERIP_RST_EN0, 1 << 6),
        Read(USER),
        Write(USER, 1),
        Read(USER),
        Write(PERIP_RST_EN0, 0),
        Write(USER, 1),
        Read(USER),
        Write(PERIP_RST_EN1, DMA_ON | 1 << 6),
        Read(raw(0)),
        Read(out_peri(0)),
        Write(PERIP_RST_EN1, DMA_ON),
        Write(out_peri(0), 0),
        Read(out_peri(0)),
    ]);
    let mut r = run(
        &ops,
        &[
            (TX_BUF, vec![1, 2, 3, 4]),
            spread(TX_LIST, TX_BUF, 4, 4095, true),
            spread(RX_LIST, RX_BUF, 4, 4095, false),
        ],
    );
    assert_eq!(r.results, [0x8000_00C0, 0x8000_00C0, 1, 0, 0x3F, 0]);
    assert_eq!(warnings(&mut r.chip), [""; 0]);
}

#[test]
fn what_simf_does_not_model_or_cannot_work_is_warned_of() {
    let told = |ops: &[Do]| warnings(&mut run(ops, &[]).chip);
    // Held in reset, as from the start: nothing is written.
    let w = told(&[
        Write(PERIP_RST_EN1, 0x1FE),
        Write(out_peri(0), 0),
        Write(out_peri(1), 0),
    ]);
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].contains("GDMA") && w[0].contains("reset"), "{w:?}");
    // Peripherals SimF does not move data for.
    for (peri, name) in [(2, "UHCI0"), (3, "I2S"), (6, "AES"), (7, "SHA"), (8, "ADC")] {
        let w = told(&[
            Write(in_peri(0), peri),
            Write(in_link(0), RX_LIST & 0xF_FFFF | IN_START),
            Write(out_peri(1), peri),
            Write(out_link(1), TX_LIST & 0xF_FFFF | OUT_START),
        ]);
        assert_eq!(w.len(), 1, "{w:?}");
        assert!(w[0].contains(name), "{w:?}");
        // Connected after its start too.
        let w = told(&[
            Write(in_link(0), RX_LIST & 0xF_FFFF | IN_START),
            Write(in_peri(0), peri),
        ]);
        assert_eq!(w.len(), 1, "{w:?}");
        assert!(w[0].contains(name), "{w:?}");
    }
    // SPI2's DMA with no channel for it.
    let mut ops = spi();
    ops.push(Write(DMA_CONF, RX_ENA | TX_ENA));
    ops.extend(transfer(2));
    ops.push(Read(SPI_INT_RAW));
    let mut r = run(&ops, &[]);
    let w = warnings(&mut r.chip);
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].contains("no GDMA channel"), "{w:?}");
    assert_eq!(r.results, [TRANS_DONE | OUTFIFO_EMPTY | INFIFO_FULL]);
    assert_eq!(r.mosi, [&[0, 0][..]]);
    // The configurable segmented transfer.
    let mut ops = duplex(0, 4);
    ops.insert(0, Write(SPI + 0xE0, 0x0280_0000 | 1 << 27));
    let w = warnings(
        &mut run(
            &ops,
            &[
                spread(TX_LIST, TX_BUF, 4, 4095, true),
                spread(RX_LIST, RX_BUF, 4, 4095, false),
            ],
        )
        .chip,
    );
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].contains("segmented"), "{w:?}");
}

/// A CPU reset keeps the peripherals (§6.1), and so their reset bits: the program that
/// starts again finds the GDMA as it left it.
#[test]
fn a_cpu_reset_leaves_the_gdma_out_of_its_reset() {
    const OPTIONS0: u32 = 0x6000_8000;
    const SW_PROCPU_RST: u32 = 1 << 5;
    // The first time the program sets PRI and resets the core; the second it reads.
    let mut code = Vec::new();
    code.extend(li(5, out_conf0(0) + 0x2C));
    code.push(asm::lw(7, 5, 0));
    code.push(asm::bne(7, 0, 4 * 12));
    code.extend(li(6, PERIP_RST_EN1));
    code.extend(li(7, DMA_ON));
    code.push(asm::sw(7, 6, 0));
    code.push(asm::addi(7, 0, 7));
    code.push(asm::sw(7, 5, 0));
    code.extend(li(6, OPTIONS0));
    code.extend(li(7, SW_PROCPU_RST));
    code.push(asm::sw(7, 6, 0));
    code.extend(li(6, DONE));
    code.extend([asm::sw(7, 6, 0), asm::jal(0, 0)]);
    let mut chip = Esp32c3::new(&firmware(&code), Boot::Bootloader).unwrap();
    while chip.now() < 100_000 {
        chip.run(100_000).unwrap();
    }
    assert_eq!(resets(&mut chip).len(), 1);
    assert_eq!(chip.peek(DONE), Some(7));
    // Still written to after it.
    assert!(chip.store_word(out_peri(0), 2));
    assert_eq!(warnings(&mut chip), [""; 0]);
}
