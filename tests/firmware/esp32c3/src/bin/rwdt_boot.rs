//! The RTC watchdog as the bootloader leaves it: armed for 9 s, a system reset. This
//! program does not call `esp_hal::init` (which turns it off): it prints its start
//! number, counted in RTC FAST memory kept across resets, and the reset cause, then
//! waits in WFI. The watchdog resets the chip 9 s after the start (cause 0x10); at the
//! second start it prints "Done" too.

#![no_std]
#![no_main]

use esp_backtrace as _;
use esp_hal::{main, ram, rtc_cntl::reset_reason, system::Cpu};
use esp_println::println;

esp_bootloader_esp_idf::esp_app_desc!();

#[ram(unstable(rtc_fast, persistent))]
static mut STARTS: u32 = 0;

#[main]
fn main() -> ! {
    let start = unsafe {
        let starts = core::ptr::addr_of_mut!(STARTS);
        starts.write_volatile(starts.read_volatile() + 1);
        starts.read_volatile()
    };
    let reason = reset_reason(Cpu::ProCpu);
    println!(
        "start {start}: {reason:?} (0x{:02x})",
        reason.map_or(0, |r| r as u32)
    );
    if start > 1 {
        println!("Done");
    }
    loop {
        unsafe { core::arch::asm!("wfi") };
    }
}
