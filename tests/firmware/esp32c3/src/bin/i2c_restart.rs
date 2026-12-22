//! An I2C master that reads a device's register with a repeated START: I2C0 at 100 kHz
//! on GPIO4 (SDA) and GPIO5 (SCL), as in `i2c.rs`. After 2 ms it writes 1, 2, 3 to the
//! device at 0x42, writes 7 and reads two bytes in one transfer (esp-hal's
//! `write_read`: no STOP between them), then writes 9; it prints each result.

#![no_std]
#![no_main]

use esp_backtrace as _;
use esp_hal::{
    delay::Delay,
    i2c::master::{Config, I2c},
    main,
};
use esp_println::println;

esp_bootloader_esp_idf::esp_app_desc!();

#[main]
fn main() -> ! {
    let peripherals = esp_hal::init(esp_hal::Config::default());
    println!("Init!");
    let mut i2c = I2c::new(peripherals.I2C0, Config::default())
        .unwrap()
        .with_sda(peripherals.GPIO4)
        .with_scl(peripherals.GPIO5);
    Delay::new().delay_millis(2);
    match i2c.write(0x42u8, &[1, 2, 3]) {
        Ok(()) => println!("write ok"),
        Err(e) => println!("write {:?}", e),
    }
    let mut two = [0u8; 2];
    match i2c.write_read(0x42u8, &[7], &mut two) {
        Ok(()) => println!("read {:02x} {:02x}", two[0], two[1]),
        Err(e) => println!("read {:?}", e),
    }
    match i2c.write(0x42u8, &[9]) {
        Ok(()) => println!("write ok"),
        Err(e) => println!("write {:?}", e),
    }
    loop {}
}
