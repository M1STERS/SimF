//! The interrupt controller's order, as esp-hal uses it: each line names what ran. A
//! SYSTIMER alarm at priority 1 raises software interrupts 2 (priority 3) and 1
//! (priority 2) together, so they run when it returns, the higher priority first; a run
//! level of 2 holds back software interrupt 1 until it is lowered; software interrupts 3
//! and 1, both priority 2 (one CPU interrupt), run in esp-hal's order of their sources.
//! Then "Done" and a wait for ever.

#![no_std]
#![no_main]

use core::cell::RefCell;

use critical_section::Mutex;
use esp_backtrace as _;
use esp_hal::{
    handler,
    interrupt::{ElevatedRunLevel, Priority, RunLevel, software::SoftwareInterrupt},
    main,
    time::Duration,
    timer::{OneShotTimer, systimer::SystemTimer},
};
use esp_println::println;

esp_bootloader_esp_idf::esp_app_desc!();

static SW1: Mutex<RefCell<Option<SoftwareInterrupt<'static, 1>>>> =
    Mutex::new(RefCell::new(None));
static SW2: Mutex<RefCell<Option<SoftwareInterrupt<'static, 2>>>> =
    Mutex::new(RefCell::new(None));
static SW3: Mutex<RefCell<Option<SoftwareInterrupt<'static, 3>>>> =
    Mutex::new(RefCell::new(None));
static ALARM: Mutex<RefCell<Option<OneShotTimer<'static, esp_hal::Blocking>>>> =
    Mutex::new(RefCell::new(None));
static ALARMS: Mutex<RefCell<u32>> = Mutex::new(RefCell::new(0));

#[handler(priority = Priority::Priority1)]
fn alarm() {
    critical_section::with(|cs| {
        if let Some(a) = ALARM.borrow_ref_mut(cs).as_mut() {
            a.clear_interrupt();
        }
        *ALARMS.borrow_ref_mut(cs) += 1;
    });
    println!("alarm: raising 2 and 1");
    // Both raised with interrupts off: they wait for this handler to return.
    critical_section::with(|cs| {
        SW2.borrow_ref(cs).as_ref().unwrap().raise();
        SW1.borrow_ref(cs).as_ref().unwrap().raise();
    });
    println!("alarm: returns");
}

#[handler(priority = Priority::Priority2)]
fn sw1() {
    critical_section::with(|cs| SW1.borrow_ref(cs).as_ref().unwrap().reset());
    println!("software 1 (priority 2)");
}

#[handler(priority = Priority::Priority3)]
fn sw2() {
    critical_section::with(|cs| SW2.borrow_ref(cs).as_ref().unwrap().reset());
    println!("software 2 (priority 3)");
}

#[handler(priority = Priority::Priority2)]
fn sw3() {
    critical_section::with(|cs| SW3.borrow_ref(cs).as_ref().unwrap().reset());
    println!("software 3 (priority 2)");
}

#[main]
fn main() -> ! {
    let peripherals = esp_hal::init(esp_hal::Config::default());
    println!("Init!");

    let mut sw1_int = SoftwareInterrupt::new(peripherals.FROM_CPU_INTR1);
    let mut sw2_int = SoftwareInterrupt::new(peripherals.FROM_CPU_INTR2);
    let mut sw3_int = SoftwareInterrupt::new(peripherals.FROM_CPU_INTR3);
    sw1_int.set_interrupt_handler(sw1);
    sw2_int.set_interrupt_handler(sw2);
    sw3_int.set_interrupt_handler(sw3);
    let systimer = SystemTimer::new(peripherals.SYSTIMER);
    let mut timer = OneShotTimer::new(systimer.alarm0);
    timer.set_interrupt_handler(alarm);
    timer.listen();
    critical_section::with(|cs| {
        SW1.borrow_ref_mut(cs).replace(sw1_int);
        SW2.borrow_ref_mut(cs).replace(sw2_int);
        SW3.borrow_ref_mut(cs).replace(sw3_int);
        ALARM.borrow_ref_mut(cs).replace(timer);
    });

    // 1: the alarm and the two it raises.
    critical_section::with(|cs| {
        ALARM
            .borrow_ref_mut(cs)
            .as_mut()
            .unwrap()
            .schedule(Duration::from_millis(1))
            .unwrap();
    });
    while critical_section::with(|cs| *ALARMS.borrow_ref(cs)) == 0 {}
    println!("main: after the alarm");

    // 2: a run level of 2 holds a priority-2 interrupt back.
    let before = unsafe { RunLevel::change(RunLevel::Interrupt(ElevatedRunLevel::Level2)) };
    critical_section::with(|cs| SW1.borrow_ref(cs).as_ref().unwrap().raise());
    println!("main: raised 1 at run level 2");
    unsafe { RunLevel::change(before) };
    println!("main: run level lowered");

    // 3: two at one priority, raised together.
    critical_section::with(|cs| {
        SW3.borrow_ref(cs).as_ref().unwrap().raise();
        SW1.borrow_ref(cs).as_ref().unwrap().raise();
    });
    println!("Done");
    loop {
        core::hint::spin_loop();
    }
}
