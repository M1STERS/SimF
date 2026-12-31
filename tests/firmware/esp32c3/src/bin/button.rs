//! A button on GPIO5: an input with the pull-up and a falling-edge interrupt. Its
//! handler toggles GPIO4 (an output, starting low) first, then clears the interrupt and
//! prints "button <n>". Prints "Init!", then "Ready" once listening, then waits in WFI.

#![no_std]
#![no_main]

use core::cell::RefCell;

use critical_section::Mutex;
use esp_backtrace as _;
use esp_hal::{
    gpio::{Event, Input, InputConfig, Io, Level, Output, OutputConfig, Pull},
    handler, main,
};
use esp_println::println;

esp_bootloader_esp_idf::esp_app_desc!();

static BUTTON: Mutex<RefCell<Option<Input<'static>>>> = Mutex::new(RefCell::new(None));
static LED: Mutex<RefCell<Option<Output<'static>>>> = Mutex::new(RefCell::new(None));
static PRESSES: Mutex<RefCell<u32>> = Mutex::new(RefCell::new(0));

#[handler]
fn on_button() {
    let n = critical_section::with(|cs| {
        LED.borrow_ref_mut(cs).as_mut().unwrap().toggle();
        BUTTON
            .borrow_ref_mut(cs)
            .as_mut()
            .unwrap()
            .clear_interrupt();
        let mut presses = PRESSES.borrow_ref_mut(cs);
        *presses += 1;
        *presses
    });
    println!("button {n}");
}

#[main]
fn main() -> ! {
    let peripherals = esp_hal::init(esp_hal::Config::default());
    println!("Init!");
    let mut io = Io::new(peripherals.IO_MUX);
    io.set_interrupt_handler(on_button);
    let led = Output::new(peripherals.GPIO4, Level::Low, OutputConfig::default());
    let mut button = Input::new(
        peripherals.GPIO5,
        InputConfig::default().with_pull(Pull::Up),
    );
    critical_section::with(|cs| {
        button.listen(Event::FallingEdge);
        BUTTON.borrow_ref_mut(cs).replace(button);
        LED.borrow_ref_mut(cs).replace(led);
    });
    println!("Ready");
    loop {
        unsafe { core::arch::asm!("wfi") };
    }
}
