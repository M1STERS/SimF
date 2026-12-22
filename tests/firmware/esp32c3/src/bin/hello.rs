//! esp-hal's hello_world, shortened for tests: after "Init!", "Bing!" three times, 10 ms
//! apart by SYSTIMER (esp-hal's `Instant`), then "Done" and a wait for ever.

#![no_std]
#![no_main]

use esp_backtrace as _;
use esp_hal::{main, time::Instant};

esp_bootloader_esp_idf::esp_app_desc!();

#[main]
fn main() -> ! {
    let _peripherals = esp_hal::init(esp_hal::Config::default());
    esp_println::println!("Init!");
    for _ in 0..3 {
        esp_println::println!("Bing!");
        let now = Instant::now();
        while now.elapsed().as_millis() < 10 {}
    }
    esp_println::println!("Done");
    loop {
        core::hint::spin_loop();
    }
}
