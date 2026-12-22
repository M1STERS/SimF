//! The USB-Serial-JTAG's serial side (TRM v1.4 chapter 30) as esp-println uses it: a host
//! connected by default (SOF frames every millisecond, the host reading at once), bytes
//! sent at WR_DONE or at the 64th; with no host, nothing is read.

mod common;

use common::*;
use simf_esp32c3::{Boot, Esp32c3, Options, Serial};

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
