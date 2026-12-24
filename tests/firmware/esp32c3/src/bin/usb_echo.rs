//! A USB Serial/JTAG echo, for the window's Serial monitor: says "Ready", then sends back
//! every byte the computer sends, in upper case, with blocking reads and writes.

#![no_std]
#![no_main]

use esp_backtrace as _;
use esp_hal::{main, usb::usb_serial_jtag::UsbSerialJtag};

esp_bootloader_esp_idf::esp_app_desc!();

#[main]
fn main() -> ! {
    let peripherals = esp_hal::init(esp_hal::Config::default());
    let mut usb = UsbSerialJtag::new(peripherals.USB_DEVICE);
    usb.write(b"Ready\n").unwrap();
    usb.flush_tx().unwrap();
    loop {
        let Ok(byte) = usb.read_byte() else {
            continue;
        };
        usb.write(&[byte.to_ascii_uppercase()]).unwrap();
        // A line at a time, or what is there.
        usb.flush_tx().unwrap();
    }
}
