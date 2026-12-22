//! The watchdogs' and the software resets: at each start it
//! prints its start number, counted in RTC FAST memory kept across resets, and the reset
//! cause (esp-hal's `reset_reason`, from the ROM's `rtc_get_reset_reason`). Start 1:
//! TIMG0's watchdog, stage 0 a core reset after 10 ms, fed three times 5 ms apart, then
//! left to bite: cause 0x07. Start 2: `software_reset_cpu`, cause 0x0C. Start 3:
//! `software_reset`, cause 0x03. Start 4: "Done".

#![no_std]
#![no_main]

use esp_backtrace as _;
use esp_hal::{
    main, ram,
    rtc_cntl::reset_reason,
    system::{Cpu, software_reset, software_reset_cpu},
    time::{Duration, Instant},
    timer::timg::{MwdtStage, TimerGroup},
};
use esp_println::println;

esp_bootloader_esp_idf::esp_app_desc!();

#[ram(unstable(rtc_fast, persistent))]
static mut STARTS: u32 = 0;

fn wait_ms(ms: u64) {
    let now = Instant::now();
    while now.elapsed().as_millis() < ms {}
}

#[main]
fn main() -> ! {
    let peripherals = esp_hal::init(esp_hal::Config::default());
    let start = unsafe {
        let starts = core::ptr::addr_of_mut!(STARTS);
        starts.write_volatile(starts.read_volatile() + 1);
        starts.read_volatile()
    };
    let reason = reset_reason(Cpu::ProCpu);
    println!(
        "start {start}: {reason:?} (0x{:02x})",
        reason.map_or(0, |r| r as u32)
    );
    match start {
        1 => {
            let mut wdt = TimerGroup::new(peripherals.TIMG0).wdt;
            wdt.set_timeout(MwdtStage::Stage0, Duration::from_millis(10));
            wdt.enable();
            for k in 1..=3 {
                wait_ms(5);
                wdt.feed();
                println!("fed {k}");
            }
            println!("not fed");
        }
        2 => {
            println!("software_reset_cpu");
            software_reset_cpu(Cpu::ProCpu);
        }
        3 => {
            println!("software_reset");
            software_reset();
        }
        _ => println!("Done"),
    }
    loop {
        core::hint::spin_loop();
    }
}
