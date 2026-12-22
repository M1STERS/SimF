//! A UART0 echo, for the window's Serial monitor: UART0 at 115 200 baud, 8N1, on its own
//! pins (TX GPIO21, RX GPIO20, the DevKit's USB-to-UART bridge). Says "Ready", then
//! sends back every byte it receives, in upper case, with blocking reads and writes.

#![no_std]
#![no_main]

use esp_backtrace as _;
use esp_hal::{
    main,
    uart::{Config, Uart},
};

esp_bootloader_esp_idf::esp_app_desc!();

#[main]
fn main() -> ! {
    let peripherals = esp_hal::init(esp_hal::Config::default());
    let mut uart = Uart::new(peripherals.UART0, Config::default().with_baudrate(115_200))
        .unwrap()
        .with_tx(peripherals.GPIO21)
        .with_rx(peripherals.GPIO20);
    uart.write(b"Ready\n").unwrap();
    let mut buffer = [0u8; 16];
    loop {
        if let Ok(n) = uart.read(&mut buffer) {
            buffer[..n].make_ascii_uppercase();
            uart.write(&buffer[..n]).unwrap();
        }
    }
}
