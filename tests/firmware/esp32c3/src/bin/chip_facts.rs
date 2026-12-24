//! What esp-hal itself says of the chip: its MAC address and revision (from eFuse), and
//! four numbers of its random number generator, which paces its reads by the CPU's cycle
//! counter.

#![no_std]
#![no_main]

use esp_backtrace as _;
use esp_hal::{efuse, main, rng::Rng};
use esp_println::println;

esp_bootloader_esp_idf::esp_app_desc!();

#[main]
fn main() -> ! {
    let _peripherals = esp_hal::init(esp_hal::Config::default());
    println!("mac {}", efuse::base_mac_address());
    let revision = efuse::chip_revision();
    println!("revision v{}.{}", revision.major, revision.minor);
    let rng = Rng::new();
    for _ in 0..4 {
        println!("random {:08x}", rng.random());
    }
    println!("done");
    loop {
        core::hint::spin_loop();
    }
}
