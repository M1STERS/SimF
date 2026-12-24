//! The registers esp-hal's init reads or keeps, which need no more than their values: the
//! eFuse image, the RNG, the interrupt matrix's registers,
//! ASSIST_DEBUG, RTC_CNTL's reset cause and scratch registers, UART0's status.

mod common;

use common::*;
use simf_esp32c3::{Boot, Esp32c3, Options};

/// Where Espressif's own header (ESP-IDF's `soc/esp32c3/register/soc/reg_base.h`,
/// DR_REG_EFUSE_BASE) and the esp32c3 PAC 0.33 put it. The TRM v1.4's Table 3.3-3 says
/// 0x6001_A000, which no program was found to use.
const EFUSE: u32 = 0x6000_8800;
const RD_WR_DIS: u32 = EFUSE + 0x2C;
const MAC_0: u32 = EFUSE + 0x44;
const MAC_1: u32 = EFUSE + 0x48;
const SYS_3: u32 = EFUSE + 0x50;
const SYS_5: u32 = EFUSE + 0x58;
const RD_LAST: u32 = EFUSE + 0x178;

fn with(options: Options, ops: &[Op]) -> Exec {
    exec_on(ops, |f| {
        Esp32c3::with_options(f, Boot::Bare, options).unwrap()
    })
}

#[test]
fn the_mac_is_the_options_in_esp_hals_byte_order() {
    // esp-hal's base_mac_address: MAC_0 holds bytes 5..2, MAC_1's low half bytes 1..0.
    let options = Options {
        mac: [0x02, 0x11, 0x22, 0x33, 0x44, 0x55],
        ..Options::default()
    };
    let mut e = with(options, &[Op::Read(MAC_0), Op::Read(MAC_1)]);
    assert_eq!(e.reads[0].1, 0x2233_4455);
    assert_eq!(e.reads[1].1, 0x0211);
    assert!(warnings(&mut e.chip).is_empty());
}

#[test]
fn the_default_mac_is_locally_administered() {
    let mac = Options::default().mac;
    assert_eq!(mac[0] & 0b11, 0b10, "unicast, locally administered");
}

#[test]
fn the_chip_is_revision_v0_4() {
    // esp-hal's fields: WAFER_VERSION_MINOR_LO = block 1 bits 114..117 (SYS_3 bits
    // 20:18), MINOR_HI = bit 183 (SYS_5 bit 23), MAJOR = bits 184..186 (SYS_5 25:24).
    let e = exec(&[Op::Read(SYS_3), Op::Read(SYS_5)], Boot::Bare);
    assert_eq!(e.reads[0].1 >> 18 & 7, 4);
    assert_eq!(e.reads[1].1 >> 23 & 7, 0);
}

#[test]
fn the_rest_of_the_efuse_image_is_blank_and_read_only() {
    let mut e = exec(
        &[
            Op::Read(RD_WR_DIS),
            Op::Read(RD_LAST),
            Op::Write(MAC_0, 0x1234),
            Op::Read(MAC_0),
        ],
        Boot::Bare,
    );
    assert_eq!(e.reads[0].1, 0);
    assert_eq!(e.reads[1].1, 0);
    let mac = Options::default().mac;
    assert_eq!(
        e.reads[2].1,
        u32::from_le_bytes([mac[5], mac[4], mac[3], mac[2]]),
        "unchanged"
    );
    assert!(warnings(&mut e.chip).is_empty());
}

#[test]
fn efuse_and_rtc_cntl_share_a_page_without_sharing_registers() {
    // RTC_CNTL_STORE0 (0x50) and eFuse's SYS_3, 0x800 above it.
    let mut e = exec(
        &[
            Op::Write(0x6000_8050, 0xffff_ffff),
            Op::Read(SYS_3),
            Op::Write(SYS_3, 0),
            Op::Read(0x6000_8050),
        ],
        Boot::Bare,
    );
    assert_eq!([e.reads[0].1, e.reads[1].1], [4 << 18, 0xffff_ffff]);
    assert!(warnings(&mut e.chip).is_empty());
    // A register of eFuse that SimF does not model is named as eFuse's.
    let mut e = exec(&[Op::Read(EFUSE + 0x1CC)], Boot::Bare);
    let told = warnings(&mut e.chip);
    assert!(told[0].contains("eFuse at 0x600089cc"), "{told:?}");
}

const RNG_DATA: u32 = 0x6002_60B0;

#[test]
fn the_rng_gives_a_new_number_each_read_from_its_seed() {
    let ops = [Op::Read(RNG_DATA), Op::Read(RNG_DATA), Op::Read(RNG_DATA)];
    let mut a = exec(&ops, Boot::Bare);
    let b = exec(&ops, Boot::Bare);
    let values: Vec<u32> = a.reads.iter().map(|r| r.1).collect();
    assert_ne!(values[0], values[1]);
    assert_ne!(values[1], values[2]);
    assert_eq!(
        values,
        b.reads.iter().map(|r| r.1).collect::<Vec<_>>(),
        "same seed"
    );
    let c = with(
        Options {
            seed: 7,
            ..Options::default()
        },
        &ops,
    );
    assert_ne!(values, c.reads.iter().map(|r| r.1).collect::<Vec<_>>());
    assert!(warnings(&mut a.chip).is_empty());
}

#[test]
fn a_copy_of_the_chip_draws_the_same_numbers() {
    let mut e = exec(&[Op::Read(RNG_DATA)], Boot::Bare);
    let mut copy = e.chip.clone();
    // Both run the same `lw` again.
    let pc = e.chip.hart().pc() - 4;
    e.chip.hart_mut().set_pc(pc);
    copy.hart_mut().set_pc(pc);
    e.chip.step().unwrap();
    copy.step().unwrap();
    assert_eq!(e.chip.hart().x(7), copy.hart().x(7));
}

const INTMTX: u32 = 0x600C_2000;

#[test]
fn the_interrupt_matrix_keeps_what_is_written_without_warnings() {
    let mut e = exec(
        &[
            Op::Write(INTMTX, 5),
            Op::Write(INTMTX + 0xF4, 7),
            Op::Write(INTMTX + 0x104, 0x8000_0002),
            Op::Write(INTMTX + 0x194, 3),
            Op::Read(INTMTX),
            Op::Read(INTMTX + 0xF4),
            Op::Read(INTMTX + 0x104),
            Op::Read(INTMTX + 0x194),
            Op::Read(INTMTX + 0x100),
            Op::Read(INTMTX + 0x7FC),
        ],
        Boot::Bare,
    );
    let values: Vec<u32> = e.reads.iter().map(|r| r.1).collect();
    assert_eq!(
        values,
        [5, 7, 0x8000_0002, 3, 1, 0x0200_7210],
        "CLOCK_GATE resets to 1, DATE is the TRM's (Registers 8.54, 8.61)"
    );
    assert!(warnings(&mut e.chip).is_empty());
}

#[test]
fn the_matrixs_status_registers_read_nothing_pending() {
    let e = exec(
        &[
            Op::Write(INTMTX + 0xF8, 0xffff_ffff),
            Op::Read(INTMTX + 0xF8),
            Op::Read(INTMTX + 0xFC),
            Op::Read(INTMTX + 0x110),
        ],
        Boot::Bare,
    );
    assert!(e.reads.iter().all(|r| r.1 == 0), "{:?}", e.reads);
}

#[test]
fn no_debugger_is_attached() {
    let mut e = exec(&[Op::Read(0x600C_E098)], Boot::Bare);
    assert_eq!(e.reads[0].1, 0);
    assert!(warnings(&mut e.chip).is_empty());
}

const RTC_CNTL: u32 = 0x6000_8000;

#[test]
fn the_reset_cause_is_power_on() {
    let e = exec(&[Op::Read(RTC_CNTL + 0x38)], Boot::Bare);
    assert_eq!(
        e.reads[0].1 & 0x3f,
        1,
        "RESET_CAUSE_PROCPU: chip reset (Table 6.1-1)"
    );
}

#[test]
fn the_rtc_scratch_registers_keep_what_is_written() {
    let stores = [0x50, 0x54, 0x58, 0x5C, 0xB8, 0xBC, 0xC0, 0xC4];
    let mut ops: Vec<Op> = stores
        .iter()
        .enumerate()
        .map(|(k, o)| Op::Write(RTC_CNTL + o, 0x1000 + k as u32))
        .collect();
    ops.extend(stores.iter().map(|o| Op::Read(RTC_CNTL + o)));
    let mut e = exec(&ops, Boot::Bare);
    let values: Vec<u32> = e.reads.iter().map(|r| r.1).collect();
    assert_eq!(values, (0x1000..0x1008).collect::<Vec<u32>>());
    assert!(warnings(&mut e.chip).is_empty());
}

#[test]
fn uart0s_status_shows_an_empty_tx_fifo() {
    // Register 26.19's reset: TXD, RTSN, DTRN, RXD, CTSN high, both FIFOs empty. A byte
    // written to an idle transmitter starts its frame at once: TXFIFO_CNT stays 0, and
    // TXD is low (the start bit).
    let mut e = exec(
        &[
            Op::Read(0x6000_001C),
            Op::Write(0x6000_0000, b'x'.into()),
            Op::Read(0x6000_001C),
        ],
        Boot::Bare,
    );
    assert_eq!(e.reads[0].1, 0xE000_C000);
    assert_eq!(e.reads[1].1, 0x6000_C000);
    assert!(warnings(&mut e.chip).is_empty());
}
