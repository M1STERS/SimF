//! A battery monitor on an ESP32-C3 DevKit: the chip measures a lithium cell and tells its level
//! by Bluetooth as "SimF battery", with the standard Battery Service that phones know, and its
//! voltage as a value of its own.
//!
//! The cell is played by the knob, from 3.0 to 4.2 V. Two equal resistors halve that for GPIO3,
//! which takes 3.3 V at the most. The LED on GPIO4 is lit while something is connected; the one
//! on GPIO5 blinks when the cell is almost empty.

#![no_std]
#![no_main]

use core::cell::Cell;
use core::fmt::Write;

use embassy_executor::Spawner;
use embassy_futures::join::join3;
use embassy_futures::select::{Either, select};
use embassy_time::{Duration, Timer};
use esp_backtrace as _;
use esp_hal::Blocking;
use esp_hal::analog::adc::{Adc, AdcCalCurve, AdcConfig, AdcPin, Attenuation};
use esp_hal::gpio::{Level, Output, OutputConfig};
use esp_hal::peripherals::{ADC1, GPIO3};
use esp_hal::ram;
use esp_hal::timer::timg::TimerGroup;
use esp_println::println;
use esp_radio::ble::controller::BleConnector;
use trouble_host::prelude::*;

esp_bootloader_esp_idf::esp_app_desc!();

const NAME: &str = "SimF battery";

/// Under this level the cell is almost empty, in percent.
const LOW: u8 = 15;

/// What a usual lithium cell is worth at rest: millivolts and percent, roughly.
const CURVE: [(u32, u32); 12] = [
    (3000, 0),
    (3450, 5),
    (3680, 10),
    (3740, 20),
    (3770, 30),
    (3790, 40),
    (3820, 50),
    (3870, 60),
    (3920, 70),
    (3980, 80),
    (4060, 90),
    (4200, 100),
];

/// The level of a cell at `mv`, on straight lines between the points of [`CURVE`].
fn percent(mv: u32) -> u8 {
    for pair in CURVE.windows(2) {
        let ((v0, p0), (v1, p1)) = (pair[0], pair[1]);
        if mv < v1 {
            return (p0 + mv.saturating_sub(v0) * (p1 - p0) / (v1 - v0)) as u8;
        }
    }
    100
}

/// The standard service of a battery, with its level in percent.
#[gatt_service(uuid = service::BATTERY)]
struct Battery {
    #[characteristic(uuid = characteristic::BATTERY_LEVEL, read, notify, value = 0)]
    level: u8,
}

/// A service of our own (its numbers are drawn at random), with the voltage as text.
#[gatt_service(uuid = "3f6b0001-2d41-4c57-8a0e-97c1d25e6b40")]
struct Measured {
    #[descriptor(uuid = "2901", read, value = "Voltage")]
    #[characteristic(uuid = "3f6b0002-2d41-4c57-8a0e-97c1d25e6b40", read, notify)]
    voltage: HeaplessString<8>,
}

#[gatt_server]
struct Server {
    battery: Battery,
    measured: Measured,
}

/// The pin that measures the cell, with the factory's calibration: it reads millivolts.
struct Probe {
    adc: Adc<'static, ADC1<'static>, Blocking>,
    pin: AdcPin<GPIO3<'static>, ADC1<'static>, AdcCalCurve<ADC1<'static>>>,
}

impl Probe {
    /// The cell's voltage: twice the pin's. An average, as real readings are noisy.
    fn millivolts(&mut self) -> u32 {
        let mut sum = 0;
        for _ in 0..16 {
            sum += loop {
                if let Ok(mv) = self.adc.read_oneshot(&mut self.pin) {
                    break u32::from(mv);
                }
            };
        }
        2 * sum / 16
    }
}

#[esp_hal::main]
async fn main(_spawner: Spawner) {
    let peripherals = esp_hal::init(esp_hal::Config::default());
    // The memory Bluetooth takes its buffers from.
    esp_alloc::heap_allocator!(#[ram(reclaimed)] size: 64 * 1024);
    let timg0 = TimerGroup::new(peripherals.TIMG0);
    esp_rtos::start(timg0.timer0, peripherals.FROM_CPU_INTR0);

    let mut led = Output::new(peripherals.GPIO4, Level::Low, OutputConfig::default());
    let mut config = AdcConfig::new();
    let pin = config.enable_pin_with_cal(peripherals.GPIO3, Attenuation::_11dB);
    let adc = Adc::new(peripherals.ADC1, config);
    let mut probe = Probe { adc, pin };
    let mut warning = Output::new(peripherals.GPIO5, Level::Low, OutputConfig::default());
    // Measured by one task and told by the other: millivolts.
    let cell = Cell::new(probe.millivolts());

    let radio = BleConnector::new(peripherals.BT, Default::default()).unwrap();
    let controller: ExternalController<_, 1> = ExternalController::new(radio);
    // One connection, and the two channels each one has: security and the values.
    let mut resources: HostResources<_, DefaultPacketPool, 1, 2> = HostResources::new();
    let stack = trouble_host::new(controller, &mut resources).build();
    let mut runner = stack.runner();
    let mut peripheral = stack.peripheral();
    let server = Server::new_with_config(GapConfig::Peripheral(PeripheralConfig {
        name: NAME,
        appearance: &appearance::power_device::GENERIC_POWER_DEVICE,
    }))
    .unwrap();

    let mut data = [0; 31];
    let len = AdStructure::encode_slice(
        &[
            AdStructure::Flags(LE_GENERAL_DISCOVERABLE | BR_EDR_NOT_SUPPORTED),
            AdStructure::CompleteServiceUuids16(&[service::BATTERY.into()]),
            AdStructure::CompleteLocalName(NAME.as_bytes()),
        ],
        &mut data,
    )
    .unwrap();

    let measure = async {
        loop {
            let mv = probe.millivolts();
            // (A change of a few millivolts is the converter's, not the cell's.)
            if mv.abs_diff(cell.get()) > 4 {
                cell.set(mv);
            }
            if percent(cell.get()) < LOW {
                warning.toggle();
            } else {
                warning.set_low();
            }
            Timer::after(Duration::from_millis(200)).await;
        }
    };
    let tell = async {
        loop {
            println!("Bluetooth name: {NAME}");
            let data = Advertisement::ConnectableScannableUndirected {
                adv_data: &data[..len],
                scan_data: &[],
            };
            let waiting = peripheral.advertise(&Default::default(), data).await;
            let connection = waiting.unwrap().accept().await.unwrap();
            let connection = connection.with_attribute_server(&server).unwrap();
            println!("connected");
            led.set_high();
            // Who connects reads the level, or is told of each change.
            let mut told = None;
            loop {
                match select(connection.next(), Timer::after(Duration::from_millis(200))).await {
                    Either::First(GattConnectionEvent::Disconnected { .. }) => break,
                    Either::First(GattConnectionEvent::Gatt { event }) => {
                        if let Ok(answer) = event.accept() {
                            answer.send().await;
                        }
                    }
                    Either::First(_) => {}
                    Either::Second(()) => {
                        let mv = cell.get();
                        if told != Some(mv) {
                            told = Some(mv);
                            let level = percent(mv);
                            let mut text = HeaplessString::new();
                            let _ = write!(text, "{}.{:02} V", mv / 1000, mv % 1000 / 10);
                            println!("{text}, {level} %");
                            // (Nobody may have asked to be told: that is no error.)
                            let _ = server.battery.level.notify(&connection, &level, true).await;
                            let _ = server.measured.voltage.notify(&connection, &text, true).await;
                        }
                    }
                }
            }
            println!("disconnected");
            led.set_low();
        }
    };
    // The host works beside the rest.
    let (end, (), ()) = join3(runner.run(), measure, tell).await;
    end.unwrap();
}
