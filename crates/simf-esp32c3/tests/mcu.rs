//! The chip behind simf-mcu's `Mcu` trait: its time base, `run`, `next_step`, events, and
//! a copy taken mid-run giving the same run.

mod common;

use common::asm::*;
use common::*;
use simf_esp32c3::{Boot, Esp32c3, GPIOS, Serial, TICK_HZ};
use simf_mcu::{Change, Drive, Mcu, Ticks};

/// Prints 'A', 'B', 'C', … through UART0's FIFO for ever: `sw`, `addi`, `j` = 3 cycles a
/// byte.
fn printer() -> Vec<u32> {
    let mut code = li(5, 0x6000_0000).to_vec();
    code.push(addi(6, 0, 0x41));
    code.push(sw(6, 5, 0));
    code.push(addi(6, 6, 1));
    code.push(jal(0, -8));
    code
}

fn events(chip: &mut Esp32c3) -> Vec<(Ticks, String)> {
    let mut out = Vec::new();
    chip.take_events(&mut out);
    out
}

#[test]
fn the_time_base_is_the_480_mhz_pll() {
    let chip = chip(&printer(), Boot::Bare);
    assert_eq!(TICK_HZ, 480_000_000);
    assert_eq!(chip.tick(), 1.0 / 480e6);
    // The scheduler's step: one cycle at 160 MHz, the fastest CPU clock.
    assert_eq!(Mcu::cycle(&chip), 3);
    assert_eq!(chip.pins(), GPIOS + 1, "and EN");
    assert_eq!(GPIOS, 22);
    assert_eq!(
        chip.inputs(),
        GPIOS + 2,
        "each pin is read, and VDD's level"
    );
}

#[test]
fn run_goes_to_the_first_instruction_boundary_at_or_after_until() {
    // Bare: 20 MHz, 24 ticks a cycle. 100 ticks is 4 cycles and a part: the run ends
    // after the 5th, at 120. (Nothing changes a pin, which would end it sooner.)
    let mut chip = chip(&[addi(0, 0, 0), addi(0, 0, 0), jal(0, -8)], Boot::Bare);
    chip.run(100).unwrap();
    assert_eq!(Mcu::now(&chip), 120);
    assert_eq!(chip.next_step(), Some(120));
    chip.run(120).unwrap();
    assert_eq!(Mcu::now(&chip), 120, "already there: nothing runs");
}

#[test]
fn each_byte_sent_is_an_event_at_its_start_bit() {
    let mut chip = chip(&printer(), Boot::Bootloader);
    // 80 MHz: 6 ticks a cycle. li (2) and addi run first; the first sw is the 4th
    // instruction, starting at 3 × 6, and its frame starts there. The bootloader's
    // 115 200 baud (CLKDIV 347 + 3/16 of the crystal, 12 ticks) makes a frame
    // ⌊20 · 5555 / 32⌋ = 3471 crystal cycles, 41 652 ticks; the next bytes wait in the
    // FIFO and start at each frame's end.
    let frame = 41_652;
    let end = 18 + 3 * frame;
    while Mcu::now(&chip) <= end {
        chip.run(end + 1).unwrap();
    }
    let got: Vec<_> = events(&mut chip)
        .into_iter()
        .filter(|(_, e)| e.starts_with("UART0 sent"))
        .collect();
    assert_eq!(
        got,
        vec![
            (18, "UART0 sent 0x41 'A'".to_string()),
            (18 + frame, "UART0 sent 0x42 'B'".to_string()),
            (18 + 2 * frame, "UART0 sent 0x43 'C'".to_string()),
            (18 + 3 * frame, "UART0 sent 0x44 'D'".to_string()),
        ]
    );
    assert!(events(&mut chip).is_empty(), "taken once");
    let mut bytes = Vec::new();
    chip.take_serial(Serial::Uart0, &mut bytes);
    assert_eq!(bytes, b"ABCD");
}

#[test]
fn a_copy_taken_mid_run_runs_the_same() {
    let mut chip = chip(&printer(), Boot::Bootloader);
    chip.run(1_000).unwrap();
    let mut copy = chip.clone();
    chip.run(5_000).unwrap();
    copy.run(5_000).unwrap();
    assert_eq!(events(&mut chip), events(&mut copy));
    assert_eq!(chip.hart(), copy.hart());
    assert_eq!(Mcu::now(&chip), Mcu::now(&copy));
}

#[test]
fn a_wait_in_wfi_has_no_next_step_and_runs_to_until() {
    let code = [WFI, addi(6, 0, 1)];
    let mut chip = chip(&code, Boot::Bare);
    chip.run(1).unwrap();
    assert!(chip.hart().waiting());
    assert_eq!(chip.next_step(), None, "nothing wakes it yet");
    // Time still passes, to the first cycle boundary at or after `until`.
    chip.run(1_000).unwrap();
    assert_eq!(Mcu::now(&chip), 1_008);
    assert_eq!(chip.hart().x(6), 0, "still waiting");
}

/// Copies GPIO5's level to GPIO4 for ever: GPIO4 a GPIO output (IO_MUX function 1,
/// ENABLE), then `lw` GPIO_IN, `srli`, `andi`, `sw` GPIO_OUT, `j`: 5 cycles a pass.
fn echo() -> Vec<u32> {
    const GPIO: u32 = 0x6000_4000;
    const IO_MUX_GPIO4: u32 = 0x6000_9000 + 0x04 + 4 * 4;
    let mut code = li(5, GPIO).to_vec();
    code.extend(li(28, IO_MUX_GPIO4));
    code.extend(li(6, 1 << 12));
    code.push(sw(6, 28, 0));
    code.push(addi(6, 0, 1 << 4));
    code.push(sw(6, 5, 0x24));
    code.push(lw(7, 5, 0x3C));
    code.push(srli(7, 7, 1));
    code.push(andi(7, 7, 1 << 4));
    code.push(sw(7, 5, 0x04));
    code.push(jal(0, -16));
    code
}

/// Runs to `until`, through every stop at a change, and takes the changes.
fn run_to(chip: &mut Esp32c3, until: Ticks) -> Vec<Change> {
    while Mcu::now(chip) < until {
        chip.run(until).unwrap();
    }
    let mut out = Vec::new();
    chip.take_changes(&mut out);
    out
}

/// GPIO4's drives in `changes`: (tick, output level).
fn gpio4(changes: &[Change]) -> Vec<(Ticks, Option<bool>)> {
    changes
        .iter()
        .filter(|c| c.pin == 4)
        .map(|c| match c.drive {
            Drive::Pad { out, .. } => (c.ticks, out),
            d => panic!("{d:?}"),
        })
        .collect()
}

#[test]
fn an_input_given_to_a_snapshot_behind_the_run_gives_the_changes_of_a_run_that_knew_it() {
    const SNAP: Ticks = 1_000;
    const EDGE: Ticks = 2_000;
    const END: Ticks = 10_000;
    // The run that knew the input from the start.
    let mut known = chip(&echo(), Boot::Bare);
    known.set_input(5, true, EDGE);
    let before = run_to(&mut known, SNAP);
    let want = run_to(&mut known, END);
    // The run that went ahead without it, from a snapshot taken before the edge.
    let mut ahead = chip(&echo(), Boot::Bare);
    assert_eq!(run_to(&mut ahead, SNAP), before);
    let mut snapshot = ahead.clone();
    let wrong = run_to(&mut ahead, END);
    assert!(
        gpio4(&wrong).iter().all(|&(_, out)| out == Some(false)),
        "without the input GPIO4 stays low: {wrong:?}"
    );
    // The scheduler goes back to the snapshot and gives the input there.
    snapshot.set_input(5, true, EDGE);
    let got = run_to(&mut snapshot, END);
    assert_eq!(got, want);
    // GPIO4 follows at the end of the pass whose `lw` starts at or after the edge: the
    // passes start every 5 cycles (120 ticks) after the 9 set-up instructions.
    let lw = |k: Ticks| 9 * 24 + k * 120;
    let k = (EDGE - lw(0)).div_ceil(120);
    assert_eq!(gpio4(&got), [(lw(k) + 4 * 24, Some(true))]);
}

#[test]
fn inputs_given_out_of_order_across_pins_and_replaced_at_one_tick_are_read_as_given() {
    // GPIO5's changes given after a later change of another pin: one at 2_000 that is
    // replaced at the same tick (no edge there), then high at 3_000.
    let mut a = chip(&echo(), Boot::Bare);
    a.set_input(6, true, 4_000);
    a.set_input(5, true, 2_000);
    a.set_input(5, false, 2_000);
    a.set_input(5, true, 3_000);
    let mut b = chip(&echo(), Boot::Bare);
    b.set_input(5, true, 3_000);
    let (ga, gb) = (run_to(&mut a, 10_000), run_to(&mut b, 10_000));
    assert_eq!(gpio4(&ga), gpio4(&gb));
    assert_eq!(gpio4(&ga).last().unwrap().1, Some(true));
    assert!(gpio4(&ga).last().unwrap().0 > 3_000);
}

#[test]
fn a_stop_is_the_runs_error() {
    // A jump into the ROM where SimF has no function.
    let mut code = li(5, 0x4003_0000).to_vec();
    code.push(jalr(1, 5, 0));
    let mut chip = chip(&code, Boot::Bare);
    let e = chip.run(10_000).unwrap_err();
    assert!(e.to_string().contains("0x40030000"), "{e}");
}
