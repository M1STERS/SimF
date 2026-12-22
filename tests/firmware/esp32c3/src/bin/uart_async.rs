//! An async UART echo on embassy (esp-rtos as in `embassy`): UART1 at 9 600 baud, 8N1,
//! TX on GPIO4 and RX on GPIO5. Each `read_async` waits on the RX interrupts
//! (RXFIFO_FULL at its threshold, or RXFIFO_TOUT 10 bit times after the last byte),
//! prints "got <n>" and sends the bytes back in upper case. Prints "Init!", then "Ready".

#![no_std]
#![no_main]

use embassy_executor::Spawner;
use esp_backtrace as _;
use esp_hal::{
    timer::timg::TimerGroup,
    uart::{Config, Uart},
};
use esp_println::println;

esp_bootloader_esp_idf::esp_app_desc!();

#[esp_hal::main]
async fn main(_spawner: Spawner) {
    let peripherals = esp_hal::init(esp_hal::Config::default());
    println!("Init!");
    let timg0 = TimerGroup::new(peripherals.TIMG0);
    esp_rtos::start(timg0.timer0, peripherals.FROM_CPU_INTR0);
    let mut uart = Uart::new(peripherals.UART1, Config::default().with_baudrate(9_600))
        .unwrap()
        .with_tx(peripherals.GPIO4)
        .with_rx(peripherals.GPIO5)
        .into_async();
    println!("Ready");
    let mut buffer = [0u8; 32];
    loop {
        match uart.read_async(&mut buffer).await {
            Ok(n) => {
                println!("got {n}");
                buffer[..n].make_ascii_uppercase();
                uart.write_async(&buffer[..n]).await.unwrap();
            }
            Err(e) => println!("error {e:?}"),
        }
    }
}
