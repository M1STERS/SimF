//! Calls a ROM function SimF does not have (`ets_efuse_get_uart_print_control`, at the address
//! esp-rom-sys's linker script gives it): SimF stops there, naming it.

#![no_std]
#![no_main]

use esp_backtrace as _;
use esp_hal::main;

esp_bootloader_esp_idf::esp_app_desc!();

unsafe extern "C" {
    fn ets_efuse_get_uart_print_control() -> u32;
}

#[main]
fn main() -> ! {
    let _peripherals = esp_hal::init(esp_hal::Config::default());
    esp_println::println!("Init!");
    // SAFETY: a ROM function with no arguments, which only reads eFuse.
    let v = unsafe { ets_efuse_get_uart_print_control() };
    esp_println::println!("print_control={:08x}", v);
    loop {
        core::hint::spin_loop();
    }
}
