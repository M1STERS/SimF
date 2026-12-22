//! ADC1's one-shot reads as esp-hal makes them, at 11 dB: GPIO0 raw, GPIO1 with the
//! basic calibration (with a blank eFuse esp-hal measures the offset with the input
//! switched to ground), GPIO4 with the line calibration (with a blank eFuse, against
//! the 1100 mV reference; it gives millivolts). Prints "Init!", then three times, 2 ms
//! apart, "raw <code> basic <code> line <mV>".

#![no_std]
#![no_main]

use esp_backtrace as _;
use esp_hal::{
    analog::adc::{Adc, AdcCalBasic, AdcCalLine, AdcConfig, Attenuation},
    delay::Delay,
    main,
    peripherals::ADC1,
};
use esp_println::println;

esp_bootloader_esp_idf::esp_app_desc!();

#[main]
fn main() -> ! {
    let peripherals = esp_hal::init(esp_hal::Config::default());
    println!("Init!");
    let mut config = AdcConfig::new();
    let mut raw = config.enable_pin(peripherals.GPIO0, Attenuation::_11dB);
    let mut basic =
        config.enable_pin_with_cal::<_, AdcCalBasic<ADC1>>(peripherals.GPIO1, Attenuation::_11dB);
    let mut line =
        config.enable_pin_with_cal::<_, AdcCalLine<ADC1>>(peripherals.GPIO4, Attenuation::_11dB);
    let mut adc = Adc::new(peripherals.ADC1, config);
    let delay = Delay::new();
    for _ in 0..3 {
        let r = loop {
            if let Ok(v) = adc.read_oneshot(&mut raw) {
                break v;
            }
        };
        let b = loop {
            if let Ok(v) = adc.read_oneshot(&mut basic) {
                break v;
            }
        };
        let l = loop {
            if let Ok(v) = adc.read_oneshot(&mut line) {
                break v;
            }
        };
        println!("raw {r} basic {b} line {l}");
        delay.delay_millis(2);
    }
    loop {
        unsafe { core::arch::asm!("wfi") };
    }
}
