//! An I2C slave at 0x55 by esp-hal's async driver, under embassy: SDA on GPIO2, SCL on
//! GPIO3. It prints the bytes of each write, and answers each read with "Hello from C3"
//! (13 bytes) 3 ms late, SCL held meanwhile by the clock stretching.

#![no_std]
#![no_main]

use embassy_executor::Spawner;
use embassy_time::{Duration, Timer};
use esp_backtrace as _;
use esp_hal::{
    i2c::slave::{Command, Config, I2cSlave},
    timer::timg::TimerGroup,
};
use esp_println::println;

esp_bootloader_esp_idf::esp_app_desc!();

#[esp_hal::main]
async fn main(_spawner: Spawner) {
    let peripherals = esp_hal::init(esp_hal::Config::default());
    let timg0 = TimerGroup::new(peripherals.TIMG0);
    esp_rtos::start(timg0.timer0, peripherals.FROM_CPU_INTR0);
    let mut slave = I2cSlave::new(peripherals.I2C0, Config::new(0x55))
        .unwrap()
        .with_sda(peripherals.GPIO2)
        .with_scl(peripherals.GPIO3)
        .into_async();
    println!("listening");
    let mut buffer = [0u8; 64];
    loop {
        match slave.listen_async(&mut buffer).await {
            Ok(Command::Write(n)) => println!("written {:02x?}", &buffer[..n]),
            Ok(Command::Read) => {
                Timer::after(Duration::from_millis(3)).await;
                let status = slave.respond_to_read_async(b"Hello from C3").await;
                println!("read {status:?}");
            }
            Err(e) => println!("error {e:?}"),
        }
    }
}
