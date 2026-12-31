//! The state a program starts in, and what `esp_hal::init` changes: the CSRs SimF has, the
//! PMP, the ROM's variables and the registers init touches, printed as `name=value` lines
//! before and after init. Only CSRs the ESP32-C3 has are read (no mie, no mcycle: an
//! absent CSR traps). The CPU GPIO CSRs (0x803–0x805) follow the pins, so they are left out.

#![no_std]
#![no_main]

use esp_backtrace as _;
use esp_hal::main;
use esp_println::println;

esp_bootloader_esp_idf::esp_app_desc!();

macro_rules! csr {
    ($n:literal) => {{
        let v: u32;
        unsafe { core::arch::asm!(concat!("csrr {0}, ", $n), out(reg) v) };
        v
    }};
}

fn word(address: u32) -> u32 {
    unsafe { core::ptr::read_volatile(address as *const u32) }
}

fn byte(address: u32) -> u8 {
    unsafe { core::ptr::read_volatile(address as *const u8) }
}

unsafe extern "C" {
    fn ets_get_cpu_frequency() -> u32;
}

/// The registers init reaches, by name and address (TRM v1.4; eFuse where esp-hal has it).
const REGISTERS: &[(&str, u32)] = &[
    ("SYSTEM_CPU_PER_CONF", 0x600C_0008),
    ("SYSTEM_SYSCLK_CONF", 0x600C_0058),
    ("RTC_CNTL_RESET_STATE", 0x6000_8038),
    ("RTC_CNTL_STORE1", 0x6000_8054),
    ("RTC_CNTL_STORE5", 0x6000_80BC),
    ("RTC_CNTL_WDTCONFIG0", 0x6000_8090),
    ("RTC_CNTL_WDTWPROTECT", 0x6000_80A8),
    ("RTC_CNTL_SWD_CONF", 0x6000_80AC),
    ("RTC_CNTL_SWD_WPROTECT", 0x6000_80B0),
    ("TIMG0_WDTCONFIG0", 0x6001_F048),
    ("TIMG0_WDTWPROTECT", 0x6001_F064),
    ("TIMG0_RTCCALICFG", 0x6001_F068),
    ("TIMG1_WDTCONFIG0", 0x6002_0048),
    ("TIMG1_WDTWPROTECT", 0x6002_0064),
    ("SYSTIMER_CONF", 0x6002_3000),
    ("USB_SERIAL_JTAG_EP1_CONF", 0x6004_3004),
    ("USB_SERIAL_JTAG_INT_RAW", 0x6004_3008),
    ("UART0_CLKDIV", 0x6000_0014),
    ("UART0_STATUS", 0x6000_001C),
    ("UART0_CONF0", 0x6000_0020),
    ("EFUSE_RD_MAC_SPI_SYS_0", 0x6000_8844),
    ("EFUSE_RD_MAC_SPI_SYS_1", 0x6000_8848),
    ("EFUSE_RD_MAC_SPI_SYS_3", 0x6000_8850),
    ("EFUSE_RD_MAC_SPI_SYS_5", 0x6000_8858),
    ("ASSIST_DEBUG_CORE_0_DEBUG_MODE", 0x600C_E098),
];

fn print_state(when: &str) {
    println!("-- {when}");
    println!("mstatus=0x{:08x}", csr!("mstatus"));
    println!("misa=0x{:08x}", csr!("misa"));
    println!("mtvec=0x{:08x}", csr!("mtvec"));
    println!("mcause=0x{:08x}", csr!("mcause"));
    println!("mvendorid=0x{:08x}", csr!("mvendorid"));
    println!("marchid=0x{:08x}", csr!("marchid"));
    println!("mimpid=0x{:08x}", csr!("mimpid"));
    println!("mhartid=0x{:08x}", csr!("mhartid"));
    println!("pmpcfg0=0x{:08x}", csr!("pmpcfg0"));
    println!("pmpcfg1=0x{:08x}", csr!("pmpcfg1"));
    println!("pmpcfg2=0x{:08x}", csr!("pmpcfg2"));
    println!("pmpcfg3=0x{:08x}", csr!("pmpcfg3"));
    let addr = [
        csr!("pmpaddr0"),
        csr!("pmpaddr1"),
        csr!("pmpaddr2"),
        csr!("pmpaddr3"),
        csr!("pmpaddr4"),
        csr!("pmpaddr5"),
        csr!("pmpaddr6"),
        csr!("pmpaddr7"),
        csr!("pmpaddr8"),
        csr!("pmpaddr9"),
        csr!("pmpaddr10"),
        csr!("pmpaddr11"),
        csr!("pmpaddr12"),
        csr!("pmpaddr13"),
        csr!("pmpaddr14"),
        csr!("pmpaddr15"),
    ];
    for (k, a) in addr.iter().enumerate() {
        println!("pmpaddr{k}=0x{a:08x}");
    }
    println!("tselect=0x{:08x}", csr!("0x7a0"));
    println!("tdata1=0x{:08x}", csr!("0x7a1"));
    println!("tdata2=0x{:08x}", csr!("0x7a2"));
    println!("tcontrol=0x{:08x}", csr!("0x7a5"));
    println!("mpcer=0x{:08x}", csr!("0x7e0"));
    println!("mpcmr=0x{:08x}", csr!("0x7e1"));
    println!("g_usb_print=0x{:02x}", byte(0x3FCD_FFD0));
    println!("g_uart_print=0x{:02x}", byte(0x3FCD_FFD1));
    println!("syscall_table_ptr=0x{:08x}", word(0x3FCD_FFE0));
    println!("ets_get_cpu_frequency={}", unsafe {
        ets_get_cpu_frequency()
    });
    for (name, address) in REGISTERS {
        println!("{name}=0x{:08x}", word(*address));
    }
}

#[main]
fn main() -> ! {
    print_state("before init");
    let _peripherals = esp_hal::init(esp_hal::Config::default());
    print_state("after init");
    println!("-- end");
    loop {
        core::hint::spin_loop();
    }
}
