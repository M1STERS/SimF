//! The chip around the cores, with small programs: pins, the interrupt matrix, UART0, the
//! timers, the flash, the resets, the second core and what stops a run. Registers by the
//! ESP32 Technical Reference Manual v5.9; the code is the GNU assembler's, its source above
//! it.

mod common;

use common::{CODE, CYCLE, US, chip, events, flash, pin, run, warnings, word};
use simf_esp32::{EN, Firmware, VDD_INPUT};
use simf_mcu::{Drive, Mcu};

/// Where the programs leave what they found.
const DATA: u32 = 0x3ffb_0000;

fn output(high: bool, strength: u8) -> Drive {
    Drive::Pad {
        out: Some(high),
        strength,
        pull_up: false,
        pull_down: false,
        strong_pull_up: None,
    }
}

// 1: j 1b
const IDLE: &str = "06ffff";

#[test]
fn a_flash_that_cannot_run_says_why() {
    let new = |flash: Vec<u8>| Firmware::new(flash, None).unwrap_err().reason;
    let good = flash(IDLE, 0);
    assert!(Firmware::new(good.clone(), None).is_ok());
    assert!(new(vec![0; (4 << 20) + 1]).contains("the chip's flash is of 4194304"));
    // An application's own `.bin`, without the bootloader and the partitions.
    assert!(new(good[0x1_0000..].to_vec()).contains("no application in its partition table"));
    // The ESP32-C3 is chip 5 (esp_chip_id_t).
    assert!(new(flash(IDLE, 5)).contains("its image names chip 5; the ESP32 is 0"));
    let mut erased = good.clone();
    erased.truncate(0x1_0000);
    assert!(new(erased).contains("no program at 0x10000"));
    let mut long = good;
    long[0x1_001c..0x1_0020].copy_from_slice(&0x0100_0000u32.to_le_bytes());
    assert!(new(long).contains("the program's part 0 goes past the flash's end"));
}

// movi a2, 0x3ff44000
// movi a3, 0x3ff49070
// movi a4, 0x2800
// s32i a4, a3, 0
// movi a5, 1<<18
// s32i a5, a2, 0x24
// 1: s32i a5, a2, 0x08
// movi a6, 98
// loop a6, 2f
// nop
// 2: s32i a5, a2, 0x0c
// j 1b
const BLINK: &str = "060400000040f43f7090f43f002800000000040021fcff31fcff41fcff42630051fcff52620952620262a062768602f0200052620346fbff";

/// GPIO18 through the IO MUX's function 2 and GPIO_OUT, at strength 2 (20 mA), set and
/// cleared: high for the 100 cycles between the two stores.
#[test]
fn a_program_drives_a_pin() {
    let mut c = chip(BLINK);
    let changes = run(&mut c, 100 * US);
    let on: Vec<_> = changes.iter().filter(|k| k.pin == pin(18)).collect();
    let k = on.iter().position(|k| k.drive == output(true, 2)).unwrap();
    assert_eq!(on[k - 1].drive, output(false, 2));
    for pair in on[k..].as_chunks::<2>().0.iter().take(20) {
        assert_eq!(
            [pair[0].drive, pair[1].drive],
            [output(true, 2), output(false, 2)]
        );
        // The store, MOVI, LOOP, 98 NOPs and the next store: 101 instructions apart.
        assert_eq!(pair[1].ticks - pair[0].ticks, 101 * CYCLE);
    }
    assert!(on.len() > 40);
}

// movi a2, 0x3ff44000
// movi a3, 0x3ff49000
// movi a4, 0x2800
// s32i a4, a3, 0x70
// movi a4, 0x2a00
// s32i a4, a3, 0x6c
// movi a5, 1<<18
// s32i a5, a2, 0x24
// 1: l32i a6, a2, 0x3c
// extui a6, a6, 5, 1
// slli a6, a6, 18
// s32i a6, a2, 0x04
// j 1b
const FOLLOWS: &str = "060500000040f43f0090f43f00280000002a00000000040021fbff31fbff41fbff42631c41fbff42631b51faff52620962220f606504e0660162620106fcff";

/// GPIO18 follows what the program reads on GPIO5, a few instructions later.
#[test]
fn a_program_reads_a_pin() {
    let mut c = chip(FOLLOWS);
    c.set_initial_input(pin(5), false);
    run(&mut c, 10 * US);
    assert_eq!(c.drive(pin(18)), output(false, 2));
    c.set_input(pin(5), true, 20 * US);
    let changes = run(&mut c, 30 * US);
    assert_eq!(changes.len(), 1);
    let late = changes[0].ticks - 20 * US;
    assert_eq!(changes[0].drive, output(true, 2));
    assert!((3 * CYCLE..=9 * CYCLE).contains(&late), "{late}");
    // A copy of the chip goes on as the chip does.
    let mut copy = c.clone();
    c.set_input(pin(5), false, 40 * US);
    copy.set_input(pin(5), false, 40 * US);
    assert_eq!(run(&mut c, 60 * US), run(&mut copy, 60 * US));
    assert_eq!(c.drive(pin(18)), output(false, 2));
}

// movi a2, 0x3ff40000
// movi a3, 'O'
// s32i a3, a2, 0
// movi a3, 'K'
// s32i a3, a2, 0
// 1: j 1b
const SENDS: &str = "060100000000f43f21ffff32a04f32620032a04b32620006ffff";

/// Two bytes on UART0, on GPIO1 as the ROM leaves it: 115200 Bd, 8N1, read back from the
/// pin's own edges.
#[test]
fn uart0_sends_its_frames() {
    let mut c = chip(SENDS);
    let changes = run(&mut c, 300 * US);
    let edges: Vec<(u64, bool)> = changes
        .iter()
        .filter(|k| k.pin == pin(1))
        .filter_map(|k| match k.drive {
            Drive::Pad { out: Some(o), .. } => Some((k.ticks, o)),
            _ => None,
        })
        .collect();
    let at = |t: u64| edges.iter().rev().find(|e| e.0 <= t).is_none_or(|e| e.1);
    let start = edges.iter().find(|e| !e.1).unwrap().0;
    let bit = 480e6 / 115_200.0;
    let byte = |from: f64| {
        let read = |k: u32| at((from + (f64::from(k) + 0.5) * bit) as u64);
        assert!(!read(0) && read(9), "start and stop bits: {from} {edges:?}");
        (0..8).fold(0u8, |b, k| b | u8::from(read(k + 1)) << k)
    };
    assert_eq!(byte(start as f64), b'O');
    assert_eq!(byte(start as f64 + 10.0 * bit), b'K');
    assert_eq!(
        events(&mut c),
        [
            "UART0 sends at 115201 baud, 8N1",
            "UART0 sent 0x4f 'O'",
            "UART0 sent 0x4b 'K'",
        ]
    );
}

// movi a2, 0x3ff40000
// 1: l32i a3, a2, 0x1c
// extui a3, a3, 0, 8
// beqz a3, 1b
// l32i a4, a2, 0
// addi a4, a4, 1
// s32i a4, a2, 0
// j 1b
const ECHOES: &str = "060100000000f43f21ffff3222073030741663ff42220042c40142620086faff";

/// A frame on GPIO3 (U0RXD) reaches the program, which sends the next letter back.
#[test]
fn uart0_receives_a_frame() {
    let mut c = chip(ECHOES);
    let bit = 480e6 / 115_200.0;
    // 'A' is 0x41, the lowest bit first.
    let levels = [
        false, true, false, false, false, false, false, true, false, true,
    ];
    for (k, level) in levels.into_iter().enumerate() {
        c.set_input(pin(3), level, 10 * US + (k as f64 * bit) as u64);
    }
    run(&mut c, 300 * US);
    let events = events(&mut c);
    assert!(
        events.contains(&"UART0 received 0x41 'A'".to_string()),
        "{events:?}"
    );
    assert!(
        events.contains(&"UART0 sent 0x42 'B'".to_string()),
        "{events:?}"
    );
}

// j start
// .org 0x340
// movi a8, 0x3ff5f000
// movi a9, 1
// s32i a9, a8, 0xa4
// addi a10, a10, 1
// movi a9, DATA
// s32i a10, a9, 0
// rfe
// start:
// movi a2, VECTORS
// wsr.vecbase a2
// movi a10, 0
// movi a3, 0x3ff5f000
// movi a4, 100
// s32i a4, a3, 0x10
// movi a4, 0
// s32i a4, a3, 0x14
// s32i a4, a3, 0x18
// s32i a4, a3, 0x1c
// s32i a4, a3, 0x20
// movi a4, 1
// s32i a4, a3, 0x98
// movi a5, 0x3ff00104
// movi a4, LINE
// s32i a4, a5, 56
// movi a4, 1<<LINE
// wsr.intenable a4
// movi a4, 0xe00a0c00
// s32i a4, a3, 0
// movi a4, 0x20
// wsr.ps a4
// rsync
// 1: waiti 0
// j 1b
// .set VECTORS, 0x40080000
// .set DATA, 0x3ffb0000
// .set LINE, 9
const ALARM: &str = "46d4000000f0f53f0000fb3f000008400401f03f0900000000020000000c0ae000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000008131ff92a001926829a2ca01912fffa26900003000212dff20e713a2a0003129ff42a06442630442a00042630542630642630742630842a0014263265125ff4125ff42650e4124ff40e4134124ff42630042a02040e61310200000700046feff";
// The same with LINE 6.
const ALARM_ON_6: &str = "46d4000000f0f53f0000fb3f000008400401f03f0600000040000000000c0ae000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000008131ff92a001926829a2ca01912fffa26900003000212dff20e713a2a0003129ff42a06442630442a00042630542630642630742630842a0014263265125ff4125ff42650e4124ff40e4134124ff42630042a02040e61310200000700046feff";

/// Timer 0 of group 0 counts microseconds (80 MHz / 80) and its alarm at 100 interrupts the
/// core once through the matrix's source 14 and interrupt 9, of level 1. The same source on
/// interrupt 6, one of the cores' own, reaches nothing (TRM §8.3.3).
#[test]
fn a_timer_s_alarm_interrupts_through_the_matrix() {
    let mut c = chip(ALARM);
    run(&mut c, 99 * US);
    assert_eq!(word(&c, DATA), 0);
    run(&mut c, 103 * US);
    assert_eq!(word(&c, DATA), 1);
    // It turned itself off: no second one.
    run(&mut c, 500 * US);
    assert_eq!(word(&c, DATA), 1);
    let mut c = chip(ALARM_ON_6);
    run(&mut c, 500 * US);
    assert_eq!(word(&c, DATA), 0);
}

// j start
// .align 4
// other:
// movi a2, 0x3ffb0000
// 1: l32i a3, a2, 4
// addi a3, a3, 1
// memw
// s32i a3, a2, 4
// l32i a4, a2, 0
// beqz a4, 1b
// movi a5, 7
// s32i a5, a2, 8
// 2: j 2b
// .align 4
// start:
// movi a2, 0x3ff00000
// movi a3, 0x40080000 + other
// s32i a3, a2, 0x38
// movi a3, 1
// s32i a3, a2, 0x30
// movi a3, 0
// s32i a3, a2, 0x2c
// s32i a3, a2, 0x34
// movi a6, 0x3ffb0000
// 1: l32i a3, a6, 4
// bltui a3, 128, 1b
// movi a3, 1
// s32i a3, a6, 0
// 2: j 2b
const BOTH: &str = "060300000000fb3f0000f03f140008400608000021fcff32220132c301c0200032620142220016d4fe52a00752620206ffff000021f5ff31f5ff32620e32a00132620c32a00032620b32620d61eeff322601b6e3f932a00132660006ffff";

/// The first core starts the second (DPORT_APPCPU_CTRL), each sees what the other writes.
#[test]
fn two_cores_share_the_memory() {
    let mut c = chip(BOTH);
    run(&mut c, 200 * US);
    assert!(word(&c, DATA + 4) >= 128);
    assert_eq!(word(&c, DATA + 8), 7);
}

// movi a2, 0x3ff42000
// movi a5, 0x3ffb0000
// movi a3, 0x300000
// movi a4, 0x04000000
// or a3, a3, a4
// movi a4, 0x11223344
// s32i a3, a2, 0x04
// s32i a4, a2, 0x80
// movi a6, 1<<25
// s32i a6, a2, 0
// 1: l32i a7, a2, 0
// bnez a7, 1b
// movi a6, 1<<30
// s32i a6, a2, 0
// 2: l32i a7, a2, 0
// bnez a7, 2b
// s32i a4, a2, 0x80
// movi a3, 0x04300004
// s32i a3, a2, 0x04
// movi a6, 1<<25
// s32i a6, a2, 0
// 3: l32i a7, a2, 0
// bnez a7, 3b
// 4: j 4b
const PROGRAMS: &str = "060800000020f43f0000fb3f00003000000000044433221100000002000000400400300421f8ff51f8ff31f8ff41f8ff40332041f8ff32620142622061f7ff6262007222005697ff61f5ff6262007222005697ff42622031f2ff32620161eeff6262007222005697ff06ffff";

/// The flash takes a page program only after WREN (0x06), as its chip does: the first,
/// without it, writes nothing.
#[test]
fn the_flash_is_written_only_when_enabled() {
    let mut c = chip(PROGRAMS);
    run(&mut c, 5000 * US);
    let at = |a: usize| c.flash()[a..a + 4].to_vec();
    assert_eq!(at(0x30_0000), [0xff; 4]);
    assert_eq!(at(0x30_0004), [0x44, 0x33, 0x22, 0x11]);
}

/// EN low for 50 us (tRST) resets the chip, less does not; GPIO0 low as it ends starts the
/// download mode, in which the program does not run.
#[test]
fn en_resets_and_gpio0_chooses_the_mode() {
    let mut c = chip(BLINK);
    // RX0 idles high, as its pull-up makes it.
    c.set_initial_input(pin(3), true);
    run(&mut c, 100 * US);
    c.set_input(EN, false, 200 * US);
    c.set_input(EN, true, 240 * US);
    run(&mut c, 400 * US);
    assert_eq!(events(&mut c), [""; 0], "a glitch");
    c.set_input(EN, false, 500 * US);
    run(&mut c, 560 * US);
    assert!(c.in_reset());
    // The datasheet's IO_MUX table, "At Reset": no pull at 18, one up at 0, one down at 2.
    let pulls = |n: usize| match c.drive(pin(n)) {
        Drive::Pad {
            out: None,
            pull_up,
            pull_down,
            ..
        } => (pull_up, pull_down),
        other => panic!("{other:?}"),
    };
    let held = [18, 0, 2].map(pulls);
    assert_eq!(held, [(false, false), (true, false), (false, true)]);
    assert_eq!(events(&mut c), ["reset: EN low"]);
    c.set_input(EN, true, 700 * US);
    assert!(!run(&mut c, 800 * US).is_empty(), "it runs again");
    assert!(!c.in_reset());
    // Now with BOOT held.
    c.set_input(pin(0), false, 900 * US);
    c.set_input(EN, false, 910 * US);
    c.set_input(EN, true, 1000 * US);
    run(&mut c, 1010 * US);
    assert!(run(&mut c, 1500 * US).is_empty());
    let said = warnings(&mut c).join(" ");
    assert!(said.contains("GPIO0 was low at the reset's end"), "{said}");
}

// movi a2, 0x3ff480d4
// movi a3, 1<<30
// s32i a3, a2, 0
// 1: j 1b
const WATCHES: &str = "06020000d480f43f0000004021feff31feff32620006ffff";

/// VDD under the brown-out detector's level resets the chip if the program turned the
/// detector on (RTC_CNTL_BROWN_OUT_REG's bit 30), and is told of if not.
#[test]
fn a_brown_out_resets_when_the_detector_is_on() {
    let mut c = chip(WATCHES);
    c.set_input(VDD_INPUT, false, 100 * US);
    run(&mut c, 110 * US);
    assert!(c.in_reset());
    assert_eq!(events(&mut c), ["reset: brown-out, VDD below 2.43 V"]);
    c.set_input(VDD_INPUT, true, 200 * US);
    run(&mut c, 210 * US);
    assert!(!c.in_reset());
    let mut c = chip(IDLE);
    c.set_input(VDD_INPUT, false, 100 * US);
    run(&mut c, 110 * US);
    assert!(!c.in_reset());
    assert!(warnings(&mut c)[0].starts_with("VDD fell below 2.43 V"));
}

// movi a10, 0
// movi a11, 0x40080000 + other
// movi a12, 9
// movi a8, 0x4005cfec
// callx8 a8
// movi a8, 0x3ffb0000
// s32i a10, a8, 0
// movi a8, 0x40001234
// callx8 a8
// .align 4
// other:
// .ascii "123456789"
const SUMS: &str = "0604000030000840eccf05400000fb3f34120040a2a000b1fbffc2a00981faffe0080081faffa2680081f9ffe0080000313233343536373839";

/// SimF's own `crc32_le` at the ROM's address (ESP-IDF's esp32.rom.ld), with the check value
/// every CRC-32 is published with; then a function it has not: the run stops, and says
/// which.
#[test]
fn rom_functions_run_by_their_address() {
    let mut c = chip(SUMS);
    let error = c.run(100 * US).unwrap_err().to_string();
    assert_eq!(word(&c, DATA), 0xcbf4_3926, "{error}");
    assert!(
        error.contains("the ROM function with no name in the program (0x40001234)"),
        "{error}"
    );
    assert!(error.contains("which SimF does not have"), "{error}");
}

// movi a2, 0x3ff5e000
// movi a3, 1
// s32i a3, a2, 0
// s32i a3, a2, 4
// movi a2, 0x3ff57000
// s32i a3, a2, 0
// 1: j 1b
const USES: &str = "0602000000e0f53f0070f53f21feff32a00132620032620121fcff32620006ffff";

#[test]
fn what_is_not_modeled_is_told_once() {
    let mut c = chip(USES);
    run(&mut c, 10 * US);
    let said = warnings(&mut c);
    assert_eq!(said.len(), 2, "{said:?}");
    assert!(said[0].starts_with("the program uses MCPWM0, which SimF does not model"));
    assert!(
        said[1].starts_with("the program uses the pulse counter (PCNT), which SimF does not model")
    );
}

/// The code above starts where the bootloader leaves it.
#[test]
fn a_chip_starts_at_the_image_s_entry() {
    assert_eq!(chip(IDLE).cpu(0).pc(), CODE);
}

/// A chip that starts with BOOT held waits for a program, as after a reset.
#[test]
fn boot_held_from_the_start_runs_no_program() {
    let mut c = chip(BLINK);
    c.set_initial_input(pin(0), false);
    assert!(run(&mut c, 100 * US).is_empty());
    let said = warnings(&mut c).join(" ");
    assert!(said.contains("GPIO0 was low at the reset's end"), "{said}");
}

// j start
// .align 4
// other:
// movi a2, 0x3ff44000
// movi a3, 0x3ff49070
// movi a4, 0x2800
// s32i a4, a3, 0
// movi a5, 1<<18
// s32i a5, a2, 0x24
// 1: s32i a5, a2, 0x08
// movi a6, 98
// loop a6, 2f
// nop
// 2: s32i a5, a2, 0x0c
// j 1b
// .align 4
// start:
// movi a2, 0x3ff00000
// movi a3, 0x40080000 + other
// s32i a3, a2, 0x38
// movi a3, 1
// s32i a3, a2, 0x30
// movi a3, 0
// s32i a3, a2, 0x2c
// s32i a3, a2, 0x34
// 3: waiti 0
// j 3b
const TOGGLES: &str = "060600000040f43f7090f43f00280000000004000000f03f200008400609000021f9ff31f9ff41f9ff42630051f9ff52620952620262a062768602f0200052620346fbff21f4ff31f4ff32620e32a00132620c32a00032620b32620d00700046feff";

/// The second core drives a pin while the first sleeps: each change is at the time of the
/// core that makes it.
#[test]
fn a_core_drives_a_pin_while_the_other_sleeps() {
    let mut c = chip(TOGGLES);
    let changes = run(&mut c, 300 * US);
    let on: Vec<_> = changes.iter().filter(|k| k.pin == pin(18)).collect();
    let k = on.iter().position(|k| k.drive == output(true, 2)).unwrap();
    assert!(on.len() > 100);
    for four in on[k..].windows(4) {
        let gaps = [0, 1, 2].map(|k| four[k + 1].ticks - four[k].ticks);
        // High for the 101 instructions of `a_program_drives_a_pin`, low for the jump and
        // the store.
        let (high, low) = (101 * CYCLE, 2 * CYCLE);
        let expected = if four[0].drive == output(true, 2) {
            [high, low, high]
        } else {
            [low, high, low]
        };
        assert_eq!(gaps, expected);
    }
}

// movi a2, 0x50000000
// l32i a3, a2, 0
// addi a3, a3, 1
// s32i a3, a2, 0
// movi a4, 0x3ff480b8
// l32i a5, a4, 0
// addi a5, a5, 1
// s32i a5, a4, 0
// movi a6, 0x3ffb0000
// l32i a7, a6, 0
// addi a7, a7, 1
// s32i a7, a6, 0
// s32i a5, a6, 4
// movi a4, 0x3ff44038
// l32i a5, a4, 0
// s32i a5, a6, 8
// movi a8, 3
// bgeu a3, a8, 2f
// movi a2, 0x3ff48000
// movi a3, 1<<31
// s32i a3, a2, 0
// 2: j 2b
const RESTARTS: &str = "0606000000000050b880f43f0000fb3f3840f43f0080f43f0000008021faff32220032c30132620041f8ff52240052c50152640061f6ff72260072c70172660052660141f3ff52240052660282a00387b30821f0ff31f0ff32620006ffff";

/// What a restart by the program keeps, as a real chip did: the memories where the image
/// has nothing for them, RTC_CNTL's store registers and the strapping pins' levels, so that
/// GPIO0 low by then does not stop it. EN's reset keeps none of them.
#[test]
fn a_program_s_restart_keeps_what_a_real_chip_does() {
    let mut c = chip(RESTARTS);
    c.set_initial_input(pin(3), true);
    c.set_input(pin(0), false, 1);
    run(&mut c, 100 * US);
    assert_eq!(events(&mut c), ["reset: by the program (cause 3)"; 2]);
    // GPIO0 was high at the start: bit 4 of GPIO_STRAPPING.
    let kept = [0, 4, 8].map(|k| word(&c, DATA + k));
    assert_eq!(kept, [3, 3, 0x10]);
    c.set_input(pin(0), true, 101 * US);
    c.set_input(EN, false, 110 * US);
    run(&mut c, 170 * US);
    c.set_input(EN, true, 180 * US);
    run(&mut c, 190 * US);
    assert_eq!([0, 4].map(|k| word(&c, DATA + k)), [3, 3], "from 0 again");
}

// movi a2, 0x3f000000
// wsr a2, 231
// isync
// movi a2, 0x3ff44001
// l32i a3, a2, 0
// j .
const CRASHES: &str = "060200000000003f0140f43f21feff20e71300200021fcff32220006ffff";

/// An address no register has raises an exception; and where its vector has no code either
/// the time goes on, as that raises another without end.
#[test]
fn a_crash_does_not_stop_the_time() {
    let mut c = chip(CRASHES);
    // EXCVADDR.
    let seen: Vec<_> = (1..20)
        .map(|k| {
            run(&mut c, k * CYCLE);
            c.cpu(0).special(238).unwrap()
        })
        .collect();
    assert!(seen.contains(&0x3ff4_4001), "{seen:x?}");
    run(&mut c, 20 * US);
    assert_eq!(c.cpu(0).special(238).unwrap() >> 12, 0x3f000);
}
