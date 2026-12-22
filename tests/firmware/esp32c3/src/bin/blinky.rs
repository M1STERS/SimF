//! GPIO4 an output, starting high, toggled after every `delay_millis(500)` of esp-hal's
//! `Delay`, for ever.

#![no_std]
#![no_main]

use esp_backtrace as _;
use esp_hal::{
    delay::Delay,
    gpio::{Level, Output, OutputConfig},
    main,
};

esp_bootloader_esp_idf::esp_app_desc!();

#[main]
fn main() -> ! {
    let peripherals = esp_hal::init(esp_hal::Config::default());
    let mut led = Output::new(peripherals.GPIO4, Level::High, OutputConfig::default());
    let delay = Delay::new();
    loop {
        delay.delay_millis(500);
        led.toggle();
    }
}
