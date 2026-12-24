//! The USB-Serial-JTAG's serial side (TRM v1.4 chapter 30) as esp-println uses it: a host
//! connected by default (SOF frames every millisecond, the host reading at once), bytes
//! sent at WR_DONE or at the 64th; with no host, nothing is read. The host's own bytes come in
//! packets of up to 64, one a frame, once the last is read.

mod common;

use common::*;
use simf_esp32c3::{Boot, EN, Esp32c3, Options, Serial};
use simf_mcu::{Mcu, Ticks};
use simf_riscv::{StepKind, csr};

const BASE: u32 = 0x6004_3000;
const EP1: u32 = BASE;
const EP1_CONF: u32 = BASE + 0x04;
const INT_RAW: u32 = BASE + 0x08;
const INT_CLR: u32 = BASE + 0x14;

const WR_DONE: u32 = 1 << 0;
const DATA_FREE: u32 = 1 << 1;
const SOF: u32 = 1 << 1;

fn usb(chip: &mut Esp32c3) -> Vec<u8> {
    let mut out = Vec::new();
    chip.take_serial(Serial::UsbSerialJtag, &mut out);
    out
}

fn unplugged(ops: &[Op]) -> Exec {
    let options = Options {
        usb: false,
        ..Options::default()
    };
    exec_on(ops, |f| {
        Esp32c3::with_options(f, Boot::Bare, options).unwrap()
    })
}

#[test]
fn a_host_is_there_from_the_start() {
    let mut e = exec(&[Op::Read(INT_RAW), Op::Read(EP1_CONF)], Boot::Bare);
    assert_eq!(e.reads[0].1 & SOF, SOF);
    assert_eq!(e.reads[1].1 & DATA_FREE, DATA_FREE);
    assert!(warnings(&mut e.chip).is_empty());
}

#[test]
fn bytes_are_sent_at_wr_done() {
    let mut e = exec(
        &[Op::Write(EP1, b'H'.into()), Op::Write(EP1, b'i'.into())],
        Boot::Bare,
    );
    assert!(usb(&mut e.chip).is_empty(), "not before WR_DONE");
    let mut e = exec(
        &[
            Op::Write(EP1, b'H'.into()),
            Op::Write(EP1, b'i'.into()),
            Op::Write(EP1_CONF, WR_DONE),
        ],
        Boot::Bare,
    );
    assert_eq!(usb(&mut e.chip), b"Hi");
    // The WR_DONE's sw is the 15th instruction: 14 cycles of 24 ticks before it.
    let at = 14 * 24;
    assert_eq!(
        events(&mut e.chip),
        vec![
            (at, "USB Serial/JTAG sent 0x48 'H'".to_string()),
            (at, "USB Serial/JTAG sent 0x69 'i'".to_string()),
        ]
    );
    let mut uart = Vec::new();
    e.chip.take_serial(Serial::Uart0, &mut uart);
    assert!(uart.is_empty());
}

#[test]
fn the_64th_byte_sends_the_buffer() {
    let ops: Vec<Op> = (0..64).map(|k| Op::Write(EP1, 0x20 + k)).collect();
    let mut e = exec(&ops[..63], Boot::Bare);
    assert!(usb(&mut e.chip).is_empty());
    let mut e = exec(&ops, Boot::Bare);
    assert_eq!(usb(&mut e.chip), (0x20..0x60).collect::<Vec<u8>>());
}

#[test]
fn only_a_write_to_the_fifos_low_byte_puts_a_byte_in() {
    let ops = [
        Op::WriteByte(EP1 + 1, b'x'.into()),
        Op::WriteByte(EP1 + 3, b'x'.into()),
        Op::WriteByte(EP1, b'H'.into()),
        Op::Write(EP1_CONF, WR_DONE),
    ];
    let mut e = exec(&ops, Boot::Bare);
    assert_eq!(usb(&mut e.chip), b"H");
}

#[test]
fn a_cleared_sof_comes_back_with_the_next_frame() {
    let ops = [
        Op::Write(INT_CLR, SOF),
        Op::Read(INT_RAW),
        Op::Delay(1000),
        Op::Read(INT_RAW),
    ];
    let e = exec(&ops, Boot::Bare);
    assert_eq!(e.reads[0].1 & SOF, 0);
    assert_eq!(e.reads[1].1 & SOF, SOF, "a frame every millisecond");
}

#[test]
fn with_no_host_there_is_no_sof_and_nothing_is_read() {
    let mut ops = vec![Op::Read(INT_RAW)];
    ops.extend((0..64).map(|k| Op::Write(EP1, 0x20 + k)));
    ops.push(Op::Read(EP1_CONF));
    ops.push(Op::Write(EP1_CONF, WR_DONE));
    ops.push(Op::Delay(2000));
    ops.push(Op::Read(INT_RAW));
    let mut e = unplugged(&ops);
    assert_eq!(e.reads[0].1 & SOF, 0);
    assert_eq!(e.reads[1].1 & DATA_FREE, 0, "the buffer is full");
    assert_eq!(e.reads[2].1 & SOF, 0);
    assert!(usb(&mut e.chip).is_empty());
}

#[test]
fn sof_comes_once_a_millisecond() {
    // Cleared every 200 µs for 3 ms: set again only at the three frames' starts.
    let mut ops = Vec::new();
    for _ in 0..15 {
        ops.push(Op::Write(INT_CLR, SOF));
        ops.push(Op::Delay(200));
        ops.push(Op::Read(INT_RAW));
    }
    let e = exec(&ops, Boot::Bare);
    let set = e.reads.iter().filter(|(_, v)| v & SOF != 0).count();
    assert!((2..=4).contains(&set), "{set} of 15 reads");
}

#[test]
fn serial_in_empty_sets_again_when_the_host_takes_the_buffer() {
    // SERIAL_IN_EMPTY (INT_RAW bit 3, set at reset) is an interrupt's raw bit: cleared by
    // INT_CLR, set again when the buffer has been read.
    const SERIAL_IN_EMPTY: u32 = 1 << 3;
    let ops = [
        Op::Write(INT_CLR, SERIAL_IN_EMPTY),
        Op::Read(INT_RAW),
        Op::Write(EP1, u32::from(b'A')),
        Op::Write(EP1_CONF, WR_DONE),
        Op::Read(INT_RAW),
    ];
    let e = exec(&ops, Boot::Bare);
    assert_eq!(e.reads[0].1 & SERIAL_IN_EMPTY, 0);
    assert_eq!(e.reads[1].1 & SERIAL_IN_EMPTY, SERIAL_IN_EMPTY);
    // With no host the buffer is not read.
    let e = unplugged(&ops);
    assert_eq!(e.reads[1].1 & SERIAL_IN_EMPTY, 0);
}

// ---- Bytes from the host (§30.3.2) ----

const INT_ST: u32 = BASE + 0x0C;
const INT_ENA: u32 = BASE + 0x10;
const DATA_AVAIL: u32 = 1 << 2;
const RECV_PKT: u32 = 1 << 2;
const PORT: &str = "USB Serial/JTAG";
/// A USB full-speed frame, in ticks.
const FRAME: Ticks = 480_000;
/// USB_SERIAL_JTAG_INTR's number (Table 8.3-1).
const SOURCE: u32 = 26;

/// A bare chip that runs `code`, to which the host sends `typed`, each at its tick.
fn typed_to(code: &[u32], typed: &[(Ticks, &[u8])]) -> Esp32c3 {
    let mut chip = chip(code, Boot::Bare);
    for &(at, bytes) in typed {
        chip.takes_bytes(PORT).unwrap();
        chip.send_bytes(PORT, bytes, at);
    }
    chip
}

/// A program that polls DATA_AVAIL and stores each byte it reads from DATA on, waiting
/// `slow` nops after each: x8 is one past the last byte stored.
fn reader(slow: usize) -> Vec<u32> {
    let mut code = Vec::new();
    code.extend(li(5, BASE));
    code.extend(li(8, DATA));
    let top = code.len() as i32;
    code.push(asm::lw(7, 5, 4));
    code.push(asm::andi(7, 7, DATA_AVAIL as i32));
    code.push(asm::beq(7, 0, -8));
    code.push(asm::lw(7, 5, 0));
    code.push(asm::sb(7, 8, 0));
    code.push(asm::addi(8, 8, 1));
    code.extend((0..slow).map(|_| asm::addi(0, 0, 0)));
    let here = code.len() as i32;
    code.push(asm::jal(0, 4 * (top - here)));
    code
}

fn run_to(chip: &mut Esp32c3, until: Ticks) {
    while chip.now() < until {
        chip.run(until).unwrap();
    }
}

fn stored(chip: &Esp32c3) -> Vec<u8> {
    (DATA..chip.hart().x(8))
        .map(|a| chip.peek(a).unwrap())
        .collect()
}

/// The bytes the events say the chip received, and when.
fn received(chip: &mut Esp32c3) -> Vec<(Ticks, u8)> {
    events(chip)
        .into_iter()
        .filter_map(|(t, e)| {
            let e = simf_esp32c3::serial_event(&e)?;
            (e.line == PORT && !e.sent).then_some((t, e.byte))
        })
        .collect()
}

#[test]
fn what_the_host_sends_arrives_at_the_next_frame() {
    let mut chip = typed_to(&reader(0), &[(1000, b"Hi\n")]);
    run_to(&mut chip, FRAME);
    assert_eq!(stored(&chip), b"", "not before the frame");
    run_to(&mut chip, 2 * FRAME);
    assert_eq!(stored(&chip), b"Hi\n");
    assert_eq!(
        received(&mut chip),
        [(FRAME, b'H'), (FRAME, b'i'), (FRAME, b'\n')]
    );
    assert!(warnings(&mut chip).is_empty());
}

#[test]
fn two_hundred_bytes_arrive_in_order_64_at_a_time() {
    let sent: Vec<u8> = (0..200).collect();
    let mut chip = typed_to(&reader(0), &[(0, &sent)]);
    run_to(&mut chip, 6 * FRAME);
    assert_eq!(stored(&chip), sent);
    let times: Vec<Ticks> = received(&mut chip).into_iter().map(|(t, _)| t).collect();
    let packets: Vec<(Ticks, usize)> = (1..=4)
        .map(|k| (k * FRAME, times.iter().filter(|&&t| t == k * FRAME).count()))
        .collect();
    assert_eq!(
        packets,
        [
            (FRAME, 64),
            (2 * FRAME, 64),
            (3 * FRAME, 64),
            (4 * FRAME, 8)
        ]
    );
}

#[test]
fn a_slow_program_loses_nothing() {
    // 1000 nops at 20 MHz are 50 µs a byte: 64 bytes take over three frames.
    let sent: Vec<u8> = (0..150).map(|k| k ^ 0x5A).collect();
    let mut chip = typed_to(
        &reader(1000),
        &[(0, &sent[..100]), (3 * FRAME, &sent[100..])],
    );
    run_to(&mut chip, 16 * FRAME);
    assert_eq!(stored(&chip), sent);
    // A packet comes only once the last is read whole.
    let mut times: Vec<Ticks> = received(&mut chip).into_iter().map(|(t, _)| t).collect();
    times.dedup();
    assert_eq!(times.len(), 3);
    assert!(
        times.windows(2).all(|w| w[1] - w[0] >= 3 * FRAME),
        "{times:?}"
    );
    assert!(times.iter().all(|t| t % FRAME == 0));
}

#[test]
fn an_empty_buffer_says_so_and_reads_0() {
    let e = exec(
        &[Op::Read(EP1_CONF), Op::Read(EP1), Op::Read(EP1_CONF)],
        Boot::Bare,
    );
    assert_eq!(e.reads[0].1, DATA_FREE);
    assert_eq!(e.reads[1].1, 0);
    assert_eq!(e.reads[2].1, DATA_FREE);
}

/// A program that takes interrupt 5 from the USB-Serial-JTAG, enabled for `ena`, and waits.
fn waiter(ena: u32) -> Vec<u32> {
    let mut code = Vec::new();
    for (a, v) in [
        (0x600C_2000 + 4 * SOURCE, 5),
        (0x600C_2114 + 4 * 5, 3),
        (0x600C_2104, 1 << 5),
        (0x600C_2194, 1),
        (INT_CLR, 0xFFF),
        (INT_ENA, ena),
    ] {
        code.extend(li(5, a));
        code.extend(li(6, v));
        code.push(asm::sw(6, 5, 0));
    }
    code.push(asm::WFI);
    code.push(asm::jal(0, -4));
    code
}

/// When the core takes its first interrupt, by `until`.
fn interrupted(chip: &mut Esp32c3, until: Ticks) -> Option<Ticks> {
    chip.hart_mut().set_csr(csr::MSTATUS, 1 << 3);
    while chip.now() < until {
        let s = step(chip);
        if matches!(s.kind, StepKind::Interrupt(5)) {
            return Some(chip.now());
        }
        assert!(
            matches!(s.kind, StepKind::Retired | StepKind::Waiting),
            "{:?}",
            s.kind
        );
        if chip.hart().waiting() {
            let next = chip
                .next_step()
                .map_or(until, |t| t.clamp(chip.now() + 1, until));
            chip.run(next).unwrap();
            if chip.hart().pc() >= HANDLER {
                return Some(chip.now());
            }
        }
    }
    None
}

#[test]
fn a_packet_wakes_the_core_by_its_interrupt() {
    let mut chip = typed_to(&waiter(RECV_PKT), &[(3 * FRAME + 5, b"x")]);
    let at = interrupted(&mut chip, 10 * FRAME).expect("no interrupt");
    assert!((4 * FRAME..4 * FRAME + 1000).contains(&at), "{at}");
    // Nothing typed, or not enabled: none.
    let mut chip = typed_to(&waiter(RECV_PKT), &[]);
    assert_eq!(interrupted(&mut chip, 10 * FRAME), None);
    let mut chip = typed_to(&waiter(0), &[(0, b"x")]);
    assert_eq!(interrupted(&mut chip, 10 * FRAME), None);
}

#[test]
fn a_frame_wakes_the_core_when_sofs_interrupt_is_enabled() {
    let mut chip = typed_to(&waiter(SOF), &[]);
    let at = interrupted(&mut chip, 10 * FRAME).expect("no interrupt");
    assert!((FRAME..FRAME + 1000).contains(&at), "{at}");
}

/// A program that makes `stores`, then polls GPIO's STATUS into DATA for good.
fn then_poll_gpio_status(stores: &[(u32, u32)]) -> Vec<u32> {
    let mut code = Vec::new();
    for &(a, v) in stores {
        code.extend(li(5, a));
        code.extend(li(6, v));
        code.push(asm::sw(6, 5, 0));
    }
    code.extend(li(5, 0x6000_4000));
    code.extend(li(8, DATA));
    code.push(asm::lw(7, 5, 0x44));
    code.push(asm::sw(7, 8, 0));
    code.push(asm::jal(0, -8));
    code
}

#[test]
fn a_frame_that_passed_in_a_light_sleep_replays_no_pads_level() {
    // GPIO9 going low ends the sleep at 3.5 ms, as GPIO10 rises: GPIO10's interrupt is
    // by falling edges (type 2), so none is due, whether SOF's interrupt is on or not.
    const RTC: u32 = 0x6000_8000;
    for ena in [0, SOF] {
        let code = then_poll_gpio_status(&[
            (0x6000_9000 + 0x04 + 4 * 9, 1 << 12 | 1 << 9),
            (0x6000_9000 + 0x04 + 4 * 10, 1 << 12 | 1 << 9),
            (0x6000_4000 + 0x74 + 4 * 9, 4 << 7 | 1 << 10),
            (0x6000_4000 + 0x74 + 4 * 10, 2 << 7),
            (INT_CLR, SOF),
            (INT_ENA, ena),
            (RTC + 0x3C, 1 << 2 << 15),
            (RTC + 0x18, 1 << 31),
        ]);
        let mut chip = chip(&code, Boot::Bare);
        chip.set_initial_input(9, true);
        chip.set_initial_input(10, false);
        chip.set_input(9, false, FRAME * 35 / 10);
        chip.set_input(10, true, FRAME * 35 / 10);
        run_to(&mut chip, 5 * FRAME);
        let status = chip.peek(DATA + 1).unwrap();
        assert_eq!(
            status & 0b100,
            0,
            "GPIO10's falling edge, SOF's enable {ena}"
        );
        assert_eq!(status & 0b10, 0b10, "GPIO9's level");
    }
}

#[test]
fn enabling_sofs_interrupt_frames_after_its_clear_interrupts_at_once() {
    // SOF cleared, 3 ms on enabled: its bit is set since the frame of 1 ms, so the source
    // is up from the store; and no event is due in the past.
    let ops = [
        Op::Write(INT_CLR, SOF),
        Op::Delay(3000),
        Op::Read(0x600C_20F8),
        Op::Write(INT_ENA, SOF),
        Op::Read(0x600C_20F8),
    ];
    let e = exec(&ops, Boot::Bare);
    let on: Vec<bool> = e.reads.iter().map(|r| r.1 >> SOURCE & 1 != 0).collect();
    assert_eq!(on, [false, true]);
}

#[test]
fn each_cleared_sof_interrupts_again_at_the_next_frame() {
    // The core waits with its interrupts off (WFI goes on all the same), counts each
    // wake-up in DATA, clears SOF and waits again: one a frame.
    let mut code = waiter(SOF);
    code.pop();
    code.extend(li(8, DATA));
    code.extend(li(5, INT_CLR));
    code.extend(li(6, SOF));
    let top = code.len() as i32;
    code.push(asm::addi(9, 9, 1));
    code.push(asm::sw(9, 8, 0));
    code.push(asm::sw(6, 5, 0));
    code.push(asm::WFI);
    let here = code.len() as i32;
    code.push(asm::jal(0, 4 * (top - here)));
    let mut chip = typed_to(&code, &[]);
    for frame in 1..=5u8 {
        run_to(&mut chip, Ticks::from(frame) * FRAME + 5000);
        assert_eq!(chip.peek(DATA), Some(frame));
    }
}

#[test]
fn an_empty_send_buffer_raises_its_interrupt() {
    const SERIAL_IN_EMPTY: u32 = 1 << 3;
    // INT_ST's bit drives the source, INTR_STATUS_0's bit 26.
    let ops = [
        Op::Write(INT_ENA, SERIAL_IN_EMPTY),
        Op::Read(0x600C_20F8),
        Op::Write(INT_CLR, SERIAL_IN_EMPTY),
        Op::Read(0x600C_20F8),
        Op::Write(EP1, b'A'.into()),
        Op::Write(EP1_CONF, WR_DONE),
        Op::Read(0x600C_20F8),
    ];
    let e = exec(&ops, Boot::Bare);
    let on: Vec<bool> = e.reads.iter().map(|r| r.1 >> SOURCE & 1 != 0).collect();
    assert_eq!(on, [true, false, true]);
}

#[test]
fn recv_pkt_is_set_by_each_packet_and_cleared_by_int_clr() {
    let mut ops = vec![
        Op::Read(INT_RAW),
        Op::Delay(1100),
        Op::Read(INT_RAW),
        Op::Read(INT_ST),
        Op::Write(INT_CLR, RECV_PKT),
        Op::Delay(1000),
        Op::Read(INT_RAW),
    ];
    // The first packet read whole, the second comes.
    ops.extend((0..64).map(|_| Op::Read(EP1)));
    ops.extend([
        Op::Read(EP1_CONF),
        Op::Delay(1000),
        Op::Read(INT_RAW),
        Op::Read(EP1_CONF),
    ]);
    let e = exec_on(&ops, |f| {
        let mut chip = Esp32c3::new(f, Boot::Bare).unwrap();
        chip.send_bytes(PORT, &[7; 65], 0);
        chip
    });
    let r: Vec<u32> = e.reads.iter().map(|r| r.1).collect();
    assert_eq!(r[0] & RECV_PKT, 0);
    assert_eq!(r[1] & RECV_PKT, RECV_PKT);
    assert_eq!(r[2] & RECV_PKT, 0, "not enabled");
    assert_eq!(
        r[3] & RECV_PKT,
        0,
        "cleared, and no packet while one is unread"
    );
    assert_eq!(r[4..68], [7; 64]);
    assert_eq!(r[68] & DATA_AVAIL, 0);
    assert_eq!(r[69] & RECV_PKT, RECV_PKT);
    assert_eq!(r[70] & DATA_AVAIL, DATA_AVAIL);
}

#[test]
fn a_chip_with_no_host_refuses_what_is_typed() {
    let options = Options {
        usb: false,
        ..Options::default()
    };
    let chip = Esp32c3::with_options(&firmware(&reader(0)), Boot::Bare, options).unwrap();
    let why = chip.takes_bytes(PORT).unwrap_err();
    assert!(why.contains("no computer"), "{why}");
    let why = Esp32c3::new(&firmware(&reader(0)), Boot::Bare)
        .unwrap()
        .takes_bytes("UART0")
        .unwrap_err();
    assert!(why.contains("UART0"), "{why}");
}

#[test]
fn what_the_host_still_holds_outlives_a_reset() {
    // The program reads from 1.5 ms after its start on; EN resets the chip at 1.2 ms, with
    // the first packet in its buffer: that one is lost, what the host still holds is not,
    // whether a frame passes while the chip is held or not.
    let sent: Vec<u8> = (0..100).collect();
    let mut code = li(5, 15_000).to_vec();
    code.push(asm::addi(5, 5, -1));
    code.push(asm::bne(5, 0, -4));
    code.extend(reader(0));
    for release in [FRAME * 14 / 10, FRAME * 35 / 10] {
        let mut chip = chip(&code, Boot::Bare);
        chip.set_initial_input(EN, true);
        chip.send_bytes(PORT, &sent, 0);
        chip.set_input(EN, false, FRAME * 12 / 10);
        chip.set_input(EN, true, release);
        run_to(&mut chip, 12 * FRAME);
        assert_eq!(stored(&chip), &sent[64..], "released at {release}");
    }
}

#[test]
fn a_copy_of_the_chip_is_given_the_same() {
    let sent: Vec<u8> = (0..90).collect();
    let mut chip = typed_to(&reader(50), &[(10, &sent)]);
    run_to(&mut chip, FRAME + 5000);
    let mut copy = chip.clone();
    run_to(&mut chip, 5 * FRAME);
    run_to(&mut copy, 5 * FRAME);
    assert_eq!(stored(&chip), sent);
    assert_eq!(stored(&copy), sent);
    assert_eq!(received(&mut chip), received(&mut copy));
}

#[test]
fn in_light_sleep_the_host_keeps_its_bytes_until_a_frame_after_the_wake_up() {
    // Asleep from its first instructions until GPIO9 goes low (level type 4 and
    // WAKEUP_ENABLE) at 2.5 ms: the frames of 1 and 2 ms bring nothing, the one of 3 ms does.
    let mut code = Vec::new();
    for (a, v) in [
        (0x6000_9000 + 0x04 + 4 * 9, 1 << 12 | 1 << 9),
        (0x6000_4000 + 0x74 + 4 * 9, 4 << 7 | 1 << 10),
        (0x6000_8000 + 0x3C, 1 << 2 << 15),
        (0x6000_8000 + 0x18, 1 << 31),
    ] {
        code.extend(li(5, a));
        code.extend(li(6, v));
        code.push(asm::sw(6, 5, 0));
    }
    code.extend(reader(0));
    let mut chip = chip(&code, Boot::Bare);
    chip.set_initial_input(9, true);
    chip.send_bytes(PORT, b"Hi", 10);
    chip.set_input(9, false, FRAME * 25 / 10);
    run_to(&mut chip, 5 * FRAME);
    assert_eq!(stored(&chip), b"Hi");
    assert_eq!(received(&mut chip), [(3 * FRAME, b'H'), (3 * FRAME, b'i')]);
}

#[test]
fn a_frame_takes_only_what_was_typed_before_it() {
    let mut chip = typed_to(
        &reader(0),
        &[(0, b"a"), (FRAME, b"b"), (2 * FRAME + 1, b"c")],
    );
    run_to(&mut chip, 5 * FRAME);
    assert_eq!(
        received(&mut chip),
        [(FRAME, b'a'), (2 * FRAME, b'b'), (3 * FRAME, b'c')]
    );
}
