//! Embassy on esp-rtos, as esp-hal's embassy_hello_world starts it (TIMG0's timer 0 for
//! the alarm, FROM_CPU_INTR0 for the scheduler): `Timer::after(10 ms)` three times, each
//! wake-up printing embassy's `Instant` in µs ("tick <µs>"); then 20 s asleep, which a
//! watchdog left on would cut short ("slept <µs>"). Then "Done" and a wait for ever.

#![no_std]
#![no_main]

use embassy_executor::Spawner;
use embassy_time::{Duration, Instant, Timer};
use esp_backtrace as _;
use esp_hal::timer::timg::TimerGroup;
use esp_println::println;

esp_bootloader_esp_idf::esp_app_desc!();

#[esp_hal::main]
async fn main(_spawner: Spawner) {
    let peripherals = esp_hal::init(esp_hal::Config::default());
    println!("Init!");
    let timg0 = TimerGroup::new(peripherals.TIMG0);
    esp_rtos::start(timg0.timer0, peripherals.FROM_CPU_INTR0);

    for _ in 0..3 {
        Timer::after(Duration::from_millis(10)).await;
        println!("tick {}", Instant::now().as_micros());
    }
    let before = Instant::now();
    Timer::after(Duration::from_secs(20)).await;
    println!("slept {}", before.elapsed().as_micros());
    println!("Done");
    loop {
        Timer::after(Duration::from_secs(3600)).await;
    }
}
