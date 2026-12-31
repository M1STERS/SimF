//! An SPI master: SPI2 at 1 MHz, SCK on GPIO4, MOSI on GPIO5, MISO on GPIO10 and CS on
//! GPIO1 through the GPIO matrix, esp-hal's blocking full-duplex driver, in the mode the
//! circuit sets (CPHA from GPIO6, CPOL from GPIO7, read once). After 2 ms it exchanges
//! 11 22 33 44, then 55 66, and prints what it received each time.

#![no_std]
#![no_main]

use esp_backtrace as _;
use esp_hal::{
    delay::Delay,
    gpio::{Input, InputConfig},
    main,
    spi::{
        Mode,
        master::{Config, Spi},
    },
    time::Rate,
};
use esp_println::println;

esp_bootloader_esp_idf::esp_app_desc!();

#[main]
fn main() -> ! {
    let peripherals = esp_hal::init(esp_hal::Config::default());
    println!("Init!");
    let cpha = Input::new(peripherals.GPIO6, InputConfig::default()).is_high();
    let cpol = Input::new(peripherals.GPIO7, InputConfig::default()).is_high();
    let (mode, n) = match (cpol, cpha) {
        (false, false) => (Mode::_0, 0),
        (false, true) => (Mode::_1, 1),
        (true, false) => (Mode::_2, 2),
        (true, true) => (Mode::_3, 3),
    };
    let config = Config::default()
        .with_frequency(Rate::from_mhz(1))
        .with_mode(mode);
    let mut spi = Spi::new(peripherals.SPI2, config)
        .unwrap()
        .with_sck(peripherals.GPIO4)
        .with_mosi(peripherals.GPIO5)
        .with_miso(peripherals.GPIO10)
        .with_cs(peripherals.GPIO1);
    Delay::new().delay_millis(2);
    let mut four = [0x11, 0x22, 0x33, 0x44];
    spi.transfer(&mut four).unwrap();
    println!(
        "mode {} got {:02x} {:02x} {:02x} {:02x}",
        n, four[0], four[1], four[2], four[3]
    );
    let mut two = [0x55, 0x66];
    spi.transfer(&mut two).unwrap();
    println!("got {:02x} {:02x}", two[0], two[1]);
    loop {}
}
