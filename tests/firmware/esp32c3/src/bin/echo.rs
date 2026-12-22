//! A UART echo: UART1 at 115 200 baud, 8N1, TX on GPIO4 and RX on GPIO5 through the GPIO
//! matrix. Prints "Init!", then "Ready", then sends back every byte it receives, in
//! upper case, with blocking reads and writes (the RX FIFO polled, no interrupt).

#![no_std]
#![no_main]

use esp_backtrace as _;
use esp_hal::{
    main,
    uart::{Config, Uart},
};
use esp_println::println;

esp_bootloader_esp_idf::esp_app_desc!();

#[main]
fn main() -> ! {
    let peripherals = esp_hal::init(esp_hal::Config::default());
    println!("Init!");
    let mut uart = Uart::new(peripherals.UART1, Config::default().with_baudrate(115_200))
        .unwrap()
        .with_tx(peripherals.GPIO4)
        .with_rx(peripherals.GPIO5);
    println!("Ready");
    let mut buffer = [0u8; 16];
    loop {
        if let Ok(n) = uart.read(&mut buffer) {
            buffer[..n].make_ascii_uppercase();
            uart.write(&buffer[..n]).unwrap();
        }
    }
}
