//! An I2C master: I2C0 at 100 kHz (esp-hal's default), SDA on GPIO4 and SCL on GPIO5
//! through the GPIO matrix, open drain with the circuit's pull-ups, esp-hal's blocking
//! driver. After 2 ms it writes 1, 2, 3 to the device at 0x42, reads three bytes back,
//! writes 7 and reads two bytes, writes to 0x50 (where no device answers), then writes
//! 9 to 0x42 again; it prints each result.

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
    let mut three = [0u8; 3];
    match i2c.read(0x42u8, &mut three) {
        Ok(()) => println!("read {:02x} {:02x} {:02x}", three[0], three[1], three[2]),
        Err(e) => println!("read {:?}", e),
    }
    match i2c.write(0x42u8, &[7]) {
        Ok(()) => println!("write ok"),
        Err(e) => println!("write {:?}", e),
    }
    let mut two = [0u8; 2];
    match i2c.read(0x42u8, &mut two) {
        Ok(()) => println!("read {:02x} {:02x}", two[0], two[1]),
        Err(e) => println!("read {:?}", e),
    }
    match i2c.write(0x50u8, &[0]) {
        Ok(()) => println!("0x50 ok"),
        Err(e) => println!("0x50 {:?}", e),
    }
    match i2c.write(0x42u8, &[9]) {
        Ok(()) => println!("write ok"),
        Err(e) => println!("write {:?}", e),
    }
    loop {}
}
