//! The DevKit's RGB LED (an SK68XXMINI-HS on GPIO8) as esp-hal drives it: with the RMT,
//! through esp-hal-smartled. Red, green and blue at 6 % in turn, first with the SK68XX's
//! timing, then with the WS2812's and the WS2812B's, which the LED takes too; each
//! colour is told of on the serial port as its frame ends, and stays 4 ms.

#![no_std]
#![no_main]

use esp_backtrace as _;
use esp_hal::{delay::Delay, main, rmt::Rmt, time::Rate};
use esp_hal_smartled::{
    RmtSmartLeds, SK68XX_TIMING, WS2812_TIMING, WS2812B_TIMING, buffer_size, color_order::Grb,
};
use esp_println::println;
use smart_leds_trait::{RGB8, SmartLedsWrite};

esp_bootloader_esp_idf::esp_app_desc!();

#[main]
fn main() -> ! {
    let peripherals = esp_hal::init(esp_hal::Config::default());
    println!("Init!");
    let rate = Rate::from_mhz(80);
    let rmt = Rmt::new(peripherals.RMT, rate).unwrap();
    let mut led = RmtSmartLeds::<{ buffer_size::<RGB8>(1) }, _, RGB8, Grb>::new(
        SK68XX_TIMING,
        rmt.channel0,
        peripherals.GPIO8,
        rate,
    )
    .unwrap();
    let delay = Delay::new();
    for (name, timing) in [
        ("SK68XX", SK68XX_TIMING),
        ("WS2812", WS2812_TIMING),
        ("WS2812B", WS2812B_TIMING),
    ] {
        led.set_timing(timing).unwrap();
        for (color, rgb) in [
            ("red", RGB8::new(16, 0, 0)),
            ("green", RGB8::new(0, 16, 0)),
            ("blue", RGB8::new(0, 0, 16)),
        ] {
            led.write([rgb]).unwrap();
            println!("{name} {color}");
            delay.delay_millis(4);
        }
    }
    println!("done");
    loop {
        unsafe { core::arch::asm!("wfi") };
    }
}
