//! The RTC watchdog's stages: at each start it prints its start number, counted in RTC FAST memory kept across resets,
//! and the reset cause. Start 1: the RTC watchdog enabled, stage 0 an interrupt after
//! 20 ms (polled: it prints when the interrupt is set, in µs), stage 1 a core reset 30 ms
//! later: cause 0x09. Start 2: "Done".

#![no_std]
#![no_main]

use esp_backtrace as _;
use esp_hal::{
    main, ram,
    rtc_cntl::{Rtc, RwdtStage, RwdtStageAction, reset_reason},
    system::Cpu,
    time::{Duration, Instant},
};
use esp_println::println;

esp_bootloader_esp_idf::esp_app_desc!();

#[ram(unstable(rtc_fast, persistent))]
static mut STARTS: u32 = 0;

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
    if start == 1 {
        let mut rtc = Rtc::new(peripherals.RTC_TIMER);
        let enabled = Instant::now();
        rtc.rwdt.enable();
        rtc.rwdt
            .set_timeout(RwdtStage::Stage0, Duration::from_millis(20));
        rtc.rwdt
            .set_timeout(RwdtStage::Stage1, Duration::from_millis(30));
        rtc.rwdt.listen();
        rtc.rwdt
            .set_stage_action(RwdtStage::Stage1, RwdtStageAction::ResetCore);
        while !rtc.rwdt.is_interrupt_set() {}
        println!("interrupt at {} us", enabled.elapsed().as_micros());
        rtc.rwdt.clear_interrupt();
    } else {
        println!("Done");
    }
    loop {
        core::hint::spin_loop();
    }
}
