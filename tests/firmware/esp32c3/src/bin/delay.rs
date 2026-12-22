//! esp-hal's `Delay`: SYSTIMER's unit 0 count read before and after `delay_millis(1)`,
//! three times, printed as "delay <before> <after>". Then "Done" and a wait for ever.

#![no_std]
#![no_main]

use esp_backtrace as _;
use esp_hal::{
    delay::Delay,
    main,
    timer::systimer::{SystemTimer, Unit},
};
use esp_println::println;

esp_bootloader_esp_idf::esp_app_desc!();

#[main]
fn main() -> ! {
    let _peripherals = esp_hal::init(esp_hal::Config::default());
    println!("Init!");
    let delay = Delay::new();
    for _ in 0..3 {
        let before = SystemTimer::unit_value(Unit::Unit0);
        delay.delay_millis(1);
        let after = SystemTimer::unit_value(Unit::Unit0);
        println!("delay {before} {after}");
    }
    println!("Done");
    loop {
        core::hint::spin_loop();
    }
}
