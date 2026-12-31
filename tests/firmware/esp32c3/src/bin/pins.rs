//! The pads' configurations in turn, each printed, then held for `delay_millis(1)`:
//! - GPIO_STRAPPING, printed as "strap=0x<bits>";
//! - GPIO6 driving high at esp-hal's 5, 10, 20 and 40 mA (FUN_DRV codes 0 to 3);
//! - GPIO7 open drain, low, then released;
//! - GPIO10 an input with the pull-down.
//!
//! Then "Done" and a wait in WFI for ever.

#![no_std]
#![no_main]

use esp_backtrace as _;
use esp_hal::{
    delay::Delay,
    gpio::{DriveMode, DriveStrength, Input, InputConfig, Level, Output, OutputConfig, Pull},
    main,
};
use esp_println::println;

esp_bootloader_esp_idf::esp_app_desc!();

/// GPIO_STRAPPING (TRM v1.4 GPIO_STRAP_REG, Register 5.8): GPIO base 0x6000_4000, offset 0x38.
const GPIO_STRAP: usize = 0x6000_4038;

#[main]
fn main() -> ! {
    let peripherals = esp_hal::init(esp_hal::Config::default());
    let strap = unsafe { core::ptr::read_volatile(GPIO_STRAP as *const u32) };
    println!("strap=0x{strap:x}");
    let delay = Delay::new();

    let strength = |s| OutputConfig::default().with_drive_strength(s);
    let mut out = Output::new(
        peripherals.GPIO6,
        Level::High,
        strength(DriveStrength::_5mA),
    );
    println!("strength 5mA");
    delay.delay_millis(1);
    for (s, name) in [
        (DriveStrength::_10mA, "10mA"),
        (DriveStrength::_20mA, "20mA"),
        (DriveStrength::_40mA, "40mA"),
    ] {
        out.apply_config(&strength(s));
        println!("strength {name}");
        delay.delay_millis(1);
    }

    let mut open_drain = Output::new(
        peripherals.GPIO7,
        Level::Low,
        OutputConfig::default().with_drive_mode(DriveMode::OpenDrain),
    );
    println!("open drain low");
    delay.delay_millis(1);
    open_drain.set_high();
    println!("open drain released");
    delay.delay_millis(1);

    let _pulled = Input::new(
        peripherals.GPIO10,
        InputConfig::default().with_pull(Pull::Down),
    );
    println!("pull-down");
    delay.delay_millis(1);

    println!("Done");
    loop {
        unsafe { core::arch::asm!("wfi") };
    }
}
