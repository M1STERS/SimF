//! Blink, button and Serial on an ESP32-C3 DevKit: the LED on GPIO4 changes every
//! 500 ms and each change prints "blink <n>"; pressing BOOT (GPIO9, low while pressed)
//! prints "button". Everything waits on embassy's timers and the pin's interrupt, so
//! the chip sleeps (WFI) between them.

#![no_std]
#![no_main]

use embassy_executor::Spawner;
use embassy_time::{Duration, Timer};
use esp_backtrace as _;
use esp_hal::gpio::{Input, InputConfig, Level, Output, OutputConfig, Pull};
use esp_hal::timer::timg::TimerGroup;
use esp_println::println;

esp_bootloader_esp_idf::esp_app_desc!();

/// Prints "button" each time BOOT is pressed.
#[embassy_executor::task]
async fn button(mut boot: Input<'static>) {
    loop {
        boot.wait_for_falling_edge().await;
        println!("button");
    }
}

#[esp_hal::main]
async fn main(spawner: Spawner) {
    let peripherals = esp_hal::init(esp_hal::Config::default());
    let timg0 = TimerGroup::new(peripherals.TIMG0);
    esp_rtos::start(timg0.timer0, peripherals.FROM_CPU_INTR0);
    println!("Hello from the ESP32-C3");

    let boot = Input::new(peripherals.GPIO9, InputConfig::default().with_pull(Pull::Up));
    spawner.spawn(button(boot).unwrap());

    let mut led = Output::new(peripherals.GPIO4, Level::Low, OutputConfig::default());
    let mut n: u32 = 0;
    loop {
        Timer::after(Duration::from_millis(500)).await;
        led.toggle();
        n += 1;
        println!("blink {n}");
    }
}
