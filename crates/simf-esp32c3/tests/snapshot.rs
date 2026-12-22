//! A copy of the chip is a snapshot: memory is shared until either side writes.

mod common;

use common::asm::*;
use common::*;
use simf_esp32c3::Boot;

#[test]
fn a_write_after_a_copy_changes_only_the_side_that_wrote() {
    let mut code = li(5, DATA).to_vec();
    code.push(addi(6, 0, 0x5a));
    code.push(sb(6, 5, 0));
    let mut chip = chip(&code, Boot::Bare);
    retire(&mut chip, 3);
    let snapshot = chip.clone();
    retire(&mut chip, 1);
    assert_eq!(chip.peek(DATA), Some(0x5a));
    assert_eq!(snapshot.peek(DATA), Some(0), "the copy keeps the old byte");
    // Run from the snapshot: the same result.
    let mut again = snapshot.clone();
    retire(&mut again, 1);
    assert_eq!(again.peek(DATA), Some(0x5a));
    assert_eq!(again.now(), chip.now());
    assert_eq!(again.hart(), chip.hart());
}

#[test]
fn rtc_memory_is_copied_on_write_too() {
    let mut code = li(5, RTC).to_vec();
    code.push(addi(6, 0, 1));
    code.push(sw(6, 5, 0));
    let mut chip = chip(&code, Boot::Bare);
    retire(&mut chip, 3);
    let snapshot = chip.clone();
    retire(&mut chip, 1);
    assert_eq!(chip.peek(RTC), Some(1));
    assert_eq!(snapshot.peek(RTC), Some(0));
}
