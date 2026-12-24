//! An I2C master for the slaves at 0x55: esp-hal's `peripheral/i2c` example and
//! `i2c_slave_async`. I2C0 at 100 kHz, SDA on GPIO4 and SCL on GPIO5, open drain with the
//! circuit's pull-ups, the longest bus timeout (a slave holds SCL while its program
//! prints). After 50 ms, 40 ms apart (a slave's program must be listening again):
//! writes 1, 32 and 60 bytes, reads 21 bytes, 5 and 24, writes to 0x50, where nobody
//! answers, and writes one byte more; it prints each result.

#![no_std]
#![no_main]

use esp_backtrace as _;
use esp_hal::{
    delay::Delay,
    i2c::master::{BusTimeout, Config, I2c},
    main,
};
use esp_println::println;

esp_bootloader_esp_idf::esp_app_desc!();

#[main]
fn main() -> ! {
    let peripherals = esp_hal::init(esp_hal::Config::default());
    let mut i2c = I2c::new(
        peripherals.I2C0,
        Config::default().with_timeout(BusTimeout::Maximum),
    )
    .unwrap()
    .with_sda(peripherals.GPIO4)
    .with_scl(peripherals.GPIO5);
    let delay = Delay::new();
    let mut bytes = [0u8; 60];
    for (k, b) in bytes.iter_mut().enumerate() {
        *b = k as u8 + 1;
    }
    delay.delay_millis(50);
    for n in [1, 32, 60] {
        println!("write {n}: {:?}", i2c.write(0x55u8, &bytes[..n]));
        delay.delay_millis(40);
    }
    for n in [21, 5, 24] {
        let mut answer = [0u8; 24];
        let result = i2c.read(0x55u8, &mut answer[..n]);
        println!("read {n}: {result:?} {:02x?}", &answer[..n]);
        delay.delay_millis(40);
    }
    println!("0x50: {:?}", i2c.write(0x50u8, &[1]));
    delay.delay_millis(40);
    println!("write 1: {:?}", i2c.write(0x55u8, &[9]));
    loop {
        unsafe { core::arch::asm!("wfi") };
    }
}
