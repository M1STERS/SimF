//! Light sleep three times, each ended by another wake-up source; GPIO4 (an output,
//! starting low) toggles after each wake-up.
//!
//! 1. The timer: a deadline 5 ms on. Prints "timer <µs slept, by the corrected
//!    SYSTIMER> <timer cause>".
//! 2. A button on GPIO6 (pull-up, a low-level interrupt): prints "button <gpio cause>".
//! 3. UART1's RX on GPIO5 at 115 200 baud, three rising edges: prints "uart <uart1
//!    cause> <bytes then in the RX FIFO>".
//!
//! Prints "Init!" first and "done" last.

#![no_std]
#![no_main]

use esp_backtrace as _;
use esp_hal::{
    gpio::{Event, Input, InputConfig, Level, Output, OutputConfig, Pull},
    main,
    rtc_cntl::{
        WakeupSource,
        sleep::{LowPower, RtcSleepConfig},
        wakeup_cause,
    },
    time::{Duration, Instant},
    uart::{Config, Uart, WakeupConfig},
};
use esp_println::println;

esp_bootloader_esp_idf::esp_app_desc!();

#[main]
fn main() -> ! {
    let peripherals = esp_hal::init(esp_hal::Config::default());
    println!("Init!");
    let mut led = Output::new(peripherals.GPIO4, Level::Low, OutputConfig::default());
    let mut low_power = LowPower::new(peripherals.LPWR);

    let start = Instant::now();
    low_power.set_wakeup_deadline(start + Duration::from_millis(5));
    low_power.sleep_light(RtcSleepConfig::default());
    let slept = (Instant::now() - start).as_micros();
    led.toggle();
    low_power.clear_wakeup_deadline();
    println!(
        "timer {slept} {}",
        wakeup_cause().contains(WakeupSource::Timer)
    );

    let mut button = Input::new(
        peripherals.GPIO6,
        InputConfig::default().with_pull(Pull::Up),
    );
    button.listen(Event::LowLevel);
    low_power.sleep_light(RtcSleepConfig::default());
    led.toggle();
    button.unlisten();
    println!("button {}", wakeup_cause().contains(WakeupSource::Gpio));

    let mut uart = Uart::new(peripherals.UART1, Config::default().with_baudrate(115_200))
        .unwrap()
        .with_rx(peripherals.GPIO5);
    uart.enable_wakeup(&WakeupConfig::default().with_rising_edges(3))
        .unwrap();
    low_power.sleep_light(RtcSleepConfig::default());
    led.toggle();
    uart.disable_wakeup();
    let pending = uart.read_ready();
    println!(
        "uart {} {pending}",
        wakeup_cause().contains(WakeupSource::Uart1)
    );
    println!("done");
    loop {
        unsafe { core::arch::asm!("wfi") };
    }
}
