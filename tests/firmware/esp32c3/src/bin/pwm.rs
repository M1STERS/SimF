//! The LED PWM controller as esp-hal drives it: LEDC timer 0 at 5 kHz with 10 bits from
//! the APB clock (80 MHz: a divider of 15 + 160/256), channel 0 on GPIO4 at 25 % duty.
//! Prints "Init!", then "duty 25"; 10 ms later sets 75 % and prints "duty 75"; then
//! waits for ever.

#![no_std]
#![no_main]

use esp_backtrace as _;
use esp_hal::{
    delay::Delay,
    gpio::DriveMode,
    ledc::{
        LSGlobalClkSource, Ledc, LowSpeed,
        channel::{self, ChannelIFace},
        timer::{self, TimerIFace},
    },
    main,
    time::Rate,
};
use esp_println::println;

esp_bootloader_esp_idf::esp_app_desc!();

#[main]
fn main() -> ! {
    let peripherals = esp_hal::init(esp_hal::Config::default());
    println!("Init!");
    let mut ledc = Ledc::new(peripherals.LEDC);
    ledc.set_global_slow_clock(LSGlobalClkSource::APBClk);
    let mut timer0 = ledc.timer::<LowSpeed>(timer::Number::Timer0);
    timer0
        .configure(timer::config::Config {
            duty: timer::config::Duty::Duty10Bit,
            clock_source: timer::LSClockSource::APBClk,
            frequency: Rate::from_khz(5),
        })
        .unwrap();
    let mut channel0 = ledc.channel(channel::Number::Channel0, peripherals.GPIO4);
    channel0
        .configure(channel::config::Config {
            timer: &timer0,
            duty_pct: 25,
            drive_mode: DriveMode::PushPull,
        })
        .unwrap();
    println!("duty 25");
    Delay::new().delay_millis(10);
    channel0.set_duty(75).unwrap();
    println!("duty 75");
    loop {
        unsafe { core::arch::asm!("wfi") };
    }
}
