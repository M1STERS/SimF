//! The timers' alarms through esp-hal, each interrupt printing SYSTIMER's unit 0 count as
//! its handler starts: TIMG0's timer 0 one-shot after 100 µs ("oneshot <scheduled>
//! <count>"), then periodic every 200 µs, three times ("timg <count>"), then SYSTIMER's
//! comparator 1 periodic every 300 µs, three times ("systimer <count>"). Main waits in
//! WFI between them. Then "Done" and a wait for ever.

#![no_std]
#![no_main]

use core::cell::RefCell;

use critical_section::Mutex;
use esp_backtrace as _;
use esp_hal::{
    Blocking, handler,
    interrupt::Priority,
    main,
    time::Duration,
    timer::{
        OneShotTimer, PeriodicTimer,
        systimer::{SystemTimer, Unit},
        timg::TimerGroup,
    },
};
use esp_println::println;

esp_bootloader_esp_idf::esp_app_desc!();

static ONESHOT: Mutex<RefCell<Option<OneShotTimer<'static, Blocking>>>> =
    Mutex::new(RefCell::new(None));
static PERIODIC: Mutex<RefCell<Option<PeriodicTimer<'static, Blocking>>>> =
    Mutex::new(RefCell::new(None));
/// The counts the handlers read, and how many there are.
static COUNTS: Mutex<RefCell<([u64; 8], usize)>> = Mutex::new(RefCell::new(([0; 8], 0)));

fn record() {
    let now = SystemTimer::unit_value(Unit::Unit0);
    critical_section::with(|cs| {
        let mut c = COUNTS.borrow_ref_mut(cs);
        let n = c.1;
        c.0[n] = now;
        c.1 = n + 1;
    });
}

fn recorded() -> usize {
    critical_section::with(|cs| COUNTS.borrow_ref(cs).1)
}

#[handler(priority = Priority::Priority1)]
fn oneshot() {
    record();
    critical_section::with(|cs| {
        ONESHOT
            .borrow_ref_mut(cs)
            .as_mut()
            .unwrap()
            .clear_interrupt()
    });
}

#[handler(priority = Priority::Priority1)]
fn periodic() {
    record();
    critical_section::with(|cs| {
        PERIODIC
            .borrow_ref_mut(cs)
            .as_mut()
            .unwrap()
            .clear_interrupt()
    });
}

fn wait_for(n: usize) {
    while recorded() < n {
        unsafe { core::arch::asm!("wfi") };
    }
}

#[main]
fn main() -> ! {
    let peripherals = esp_hal::init(esp_hal::Config::default());
    println!("Init!");
    let timg0 = TimerGroup::new(peripherals.TIMG0);
    let systimer = SystemTimer::new(peripherals.SYSTIMER);

    // The same timer, used one-shot first and periodic after.
    let mut timer = OneShotTimer::new(unsafe { timg0.timer0.clone_unchecked() });
    timer.set_interrupt_handler(oneshot);
    timer.listen();
    let scheduled = SystemTimer::unit_value(Unit::Unit0);
    timer.schedule(Duration::from_micros(100)).unwrap();
    critical_section::with(|cs| ONESHOT.borrow_ref_mut(cs).replace(timer));
    wait_for(1);
    critical_section::with(|cs| ONESHOT.borrow_ref_mut(cs).take().unwrap().stop());

    let mut timer = PeriodicTimer::new(timg0.timer0);
    timer.set_interrupt_handler(periodic);
    timer.listen();
    timer.start(Duration::from_micros(200)).unwrap();
    critical_section::with(|cs| PERIODIC.borrow_ref_mut(cs).replace(timer));
    wait_for(4);
    critical_section::with(|cs| {
        let mut t = PERIODIC.borrow_ref_mut(cs).take().unwrap();
        t.cancel().unwrap();
    });

    let mut timer = PeriodicTimer::new(systimer.alarm1);
    timer.set_interrupt_handler(periodic);
    timer.listen();
    timer.start(Duration::from_micros(300)).unwrap();
    critical_section::with(|cs| PERIODIC.borrow_ref_mut(cs).replace(timer));
    wait_for(7);
    critical_section::with(|cs| {
        let mut t = PERIODIC.borrow_ref_mut(cs).take().unwrap();
        t.cancel().unwrap();
    });

    let (counts, _) = critical_section::with(|cs| *COUNTS.borrow_ref(cs));
    println!("oneshot {scheduled} {}", counts[0]);
    for c in &counts[1..4] {
        println!("timg {c}");
    }
    for c in &counts[4..7] {
        println!("systimer {c}");
    }
    println!("Done");
    loop {
        core::hint::spin_loop();
    }
}
