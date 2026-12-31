//! The peripherals, by their registers (TRM v5.9).

mod adc;
pub(crate) mod gpio;
mod i2c;
mod ledc;
mod rmt;
mod spi;
mod timg;
mod uart;
mod unit;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use simf_mcu::Drive;

use crate::chip::{TICK_HZ, Ticks};
use crate::memory::Paged;
pub(crate) use adc::{ANALOG, Adc};
use gpio::Signals;
pub(crate) use gpio::{Gpio, mux_offset};
use i2c::I2c;
pub(crate) use ledc::Ledc;
use rmt::Rmt;
pub(crate) use simf_mcu::esp::flash::Flash;
use spi::Spi;
pub(crate) use timg::Timg;
pub(crate) use uart::Uart;
use unit::Unit;

const BASE: u32 = 0x3ff0_0000;

const DPORT: u32 = 0x3ff0_0000;
const UART0: u32 = 0x3ff4_0000;
const SPI1: u32 = 0x3ff4_2000;
const GPIO: u32 = 0x3ff4_4000;
const RTC: u32 = 0x3ff4_8000;
const RTC_IO: u32 = 0x3ff4_8400;
const IO_MUX: u32 = 0x3ff4_9000;
const LEDC: u32 = 0x3ff5_9000;
const SENS: u32 = 0x3ff4_8800;
const UART1: u32 = 0x3ff5_0000;
const EFUSE: u32 = 0x3ff5_a000;
const TIMG0: u32 = 0x3ff5_f000;
const TIMG1: u32 = 0x3ff6_0000;
const UART2: u32 = 0x3ff6_e000;
const I2C0: u32 = 0x3ff5_3000;
const RMT: u32 = 0x3ff5_6000;
const I2C1: u32 = 0x3ff6_7000;
const SPI2: u32 = 0x3ff6_4000;
const SPI3: u32 = 0x3ff6_5000;
const I2S0: u32 = 0x3ff4_f000;
const I2S1: u32 = 0x3ff6_d000;
const RNG: u32 = 0x3ff7_5144;

/// The peripherals SimF does not model, by their first address: their registers only keep
/// what is written (TRM Table 3.3-6).
const UNMODELED: [(u32, &str); 9] = [
    (0x3ff4_c000, "UDMA1"),
    (0x3ff5_4000, "UDMA0"),
    (0x3ff5_7000, "the pulse counter (PCNT)"),
    (0x3ff5_e000, "MCPWM0"),
    (0x3ff6_8000, "the SD card's controller (SDMMC)"),
    (0x3ff6_9000, "the Ethernet controller"),
    (0x3ff6_b000, "TWAI (CAN)"),
    (0x3ff6_c000, "MCPWM1"),
    (0x3ff5_8000, "the SDIO slave"),
];

/// The interrupt sources' numbers (TRM Table 4.3-1).
pub(crate) mod source {
    pub const WIFI_MAC: u32 = 0;
    pub const TG0_T0_LEVEL: u32 = 14;
    pub const TG1_T0_LEVEL: u32 = 18;
    pub const GPIO: u32 = 22;
    pub const FROM_CPU: u32 = 24;
    pub const SPI2: u32 = 30;
    pub const UART0: u32 = 34;
    pub const LEDC: u32 = 43;
    pub const RMT: u32 = 47;
    pub const I2C0: u32 = 49;
}
/// How many sources there are.
const SOURCES: usize = 69;

/// RTC_SLOW_CLK's nominal frequency, the internal RC oscillator's (TRM §7.2.4).
const RTC_SLOW_HZ: u64 = 150_000;

/// The second core's state, as DPORT's APPCPU_CTRL registers set it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AppCpu {
    pub(crate) runs: bool,
    pub(crate) boot: u32,
}

#[derive(Debug, Clone)]
pub(crate) struct Peripherals {
    pub(crate) now: Ticks,
    /// Every register as last written.
    kept: Arc<Paged>,
    pub(crate) timg: [Unit<Timg>; 2],
    pub(crate) uart: [Unit<Uart>; 3],
    pub(crate) i2c: [Unit<I2c>; 2],
    spi: [Unit<Spi>; 2],
    rmt: Unit<Rmt>,
    pub(crate) flash: Flash,
    random: u64,
    pub(crate) gpio: Unit<Gpio>,
    pub(crate) ledc: Unit<Ledc>,
    pub(crate) adc: Adc,
    /// Wi-Fi's interrupt and Bluetooth's: whether each is asked for, or from when.
    radio: [(bool, Option<Ticks>); 2],
    /// What to warn of, each once a run, and what happened.
    pub(crate) warnings: Vec<(Ticks, String)>,
    pub(crate) told: Arc<BTreeSet<String>>,
    pub(crate) events: Vec<(Ticks, String)>,
    /// Something changed that the chip must look at: interrupts, clocks, the other core.
    pub(crate) dirty: bool,
    /// A reset the program asked for.
    pub(crate) reset: Option<u8>,
    /// Registers read or written that nothing models, with how often: for development.
    pub(crate) unknown: Arc<BTreeMap<(u32, bool), u32>>,
    /// Whether a register of `kept` was written since [`look`](Self::look), and what it saw.
    written: bool,
    seen: Seen,
}

/// What the peripherals show the rest of the chip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Seen {
    /// Their outputs, for the pads.
    signals: Signals,
    /// The sources that ask each core for an interrupt.
    status: [u128; 2],
    /// Each core's interrupt lines.
    pub(crate) lines: [u32; 2],
    /// Ticks a CPU cycle.
    pub(crate) cycle: Ticks,
    pub(crate) app: AppCpu,
}

/// The cores' internal interrupts: 6, 7, 11, 15, 16 and 29.
const INTERNAL: u32 = 1 << 6 | 1 << 7 | 1 << 11 | 1 << 15 | 1 << 16 | 1 << 29;

impl Peripherals {
    /// After a reset by `reason`, with the pads at `level` in the circuit.
    pub(crate) fn new(reason: u8, level: u64, mac: [u8; 6]) -> Self {
        let mut p = Peripherals {
            now: 0,
            kept: Arc::new(Paged::new(0x8_0000)),
            timg: Default::default(),
            uart: Default::default(),
            i2c: Default::default(),
            spi: Default::default(),
            rmt: Unit::default(),
            flash: Flash::new(&simf_mcu::esp::flash::ESP32),
            gpio: Unit::new(Gpio::new(level)),
            ledc: Unit::new(Ledc::new()),
            adc: Adc::default(),
            radio: [(false, None); 2],
            warnings: Vec::new(),
            told: Arc::default(),
            events: Vec::new(),
            random: 0x9e37_79b9_7f4a_7c15,
            dirty: true,
            reset: None,
            unknown: Arc::default(),
            written: true,
            seen: Seen {
                signals: Signals::default(),
                status: [0; 2],
                lines: [0; 2],
                cycle: 1,
                app: AppCpu {
                    runs: false,
                    boot: 0,
                },
            },
        };
        // Reset values that the start-up reads (TRM's register tables).
        for (address, value) in [
            // DPORT: APPCPU held in reset; every interrupt source on interrupt 16.
            (DPORT + 0x02c, 1),
            // RTC_CNTL_RESET_STATE: both cores' reason, vectors in the ROM.
            (
                RTC + 0x34,
                u32::from(reason) | u32::from(reason) << 6 | 3 << 12,
            ),
            // The crystal's frequency as the bootloader stores it, in MHz, twice.
            (RTC + 0xb0, 40 | 40 << 16),
            // RTC_CNTL_CLK_CONF: SOC_CLK_SEL = PLL.
            (RTC + 0x70, 1 << 27),
            // APB_CTRL_DATE: bit 31 is a part of the chip's revision.
            (0x3ff6_607c, 0x9604_2000),
            // CPUPERIOD_SEL.
            (DPORT + 0x3c, 0),
        ] {
            p.set(address, value);
        }
        for k in 0..SOURCES as u32 {
            p.set(DPORT + 0x104 + 4 * k, 16);
            p.set(DPORT + 0x218 + 4 * k, 16);
        }
        p.efuses(mac);
        p.gpio.latch_strap();
        p
    }

    /// Takes what a program's restart leaves of `old`: RTC_CNTL's store registers, where
    /// ESP-IDF keeps the reason of a panic, and the strapping pins' levels.
    pub(crate) fn outlive(&mut self, old: &Peripherals) {
        for offset in (0x4c..0x5c).chain(0xb0..0xc0).step_by(4) {
            self.set(RTC + offset, old.get(RTC + offset));
        }
        self.gpio.strap = old.gpio.strap;
    }

    /// The eFuses of a chip of revision v3.1 in the ESP32-D0WD-V3's package, with this MAC
    /// address and an ADC reference of 1100 mV.
    pub(crate) fn efuses(&mut self, mac: [u8; 6]) {
        let crc = simf_mcu::esp::crc8(&mac);
        let low = u32::from_be_bytes([mac[2], mac[3], mac[4], mac[5]]);
        let high = u32::from(crc) << 16 | u32::from(mac[0]) << 8 | u32::from(mac[1]);
        self.set(EFUSE + 0x04, low);
        self.set(EFUSE + 0x08, high);
        // BLK0_RDATA3: CHIP_VER_REV1 (bit 15), CHIP_VER_PKG = 1 (the D0WD).
        self.set(EFUSE + 0x0c, 1 << 15 | 1 << 9);
        // BLK0_RDATA4: ADC_VREF (bits 12:8: a sign and four bits of 7 mV), the calibration's
        // 1100 mV with nothing to add, which 0 would mean is not there.
        self.set(EFUSE + 0x10, 0x10 << 8);
        // BLK0_RDATA5: CHIP_VER_REV2 (bit 20), WAFER_VERSION_MINOR (bits 25:24) = 1.
        self.set(EFUSE + 0x14, 1 << 20 | 1 << 24);
    }

    pub(crate) fn get(&self, address: u32) -> u32 {
        self.kept.load(address - BASE, simf_xtensa::Width::Word)
    }

    pub(crate) fn set(&mut self, address: u32, value: u32) {
        self.written = true;
        let kept = Arc::make_mut(&mut self.kept);
        kept.store(address - BASE, simf_xtensa::Width::Word, value);
    }

    fn note(&mut self, address: u32, write: bool) {
        *Arc::make_mut(&mut self.unknown)
            .entry((address, write))
            .or_default() += 1;
    }

    /// Ticks a CPU cycle.
    pub(crate) fn cpu_cycle(&self) -> Ticks {
        // RTC_CNTL_CLK_CONF's SOC_CLK_SEL and DPORT_CPU_PER_CONF's CPUPERIOD_SEL (TRM
        // Table 7.2-2).
        let mhz = match self.get(RTC + 0x70) >> 27 & 3 {
            1 => match self.get(DPORT + 0x3c) & 3 {
                0 => 80,
                1 => 160,
                _ => 240,
            },
            // The crystal, divided by SYSCON_SYSCLK_CONF's PRE_DIV_CNT + 1.
            0 => 40 / (u64::from(self.get(0x3ff6_6000) & 0x3ff) + 1).max(1),
            2 => 8,
            _ => 80,
        };
        TICK_HZ / 1_000_000 / mhz.max(1)
    }

    pub(crate) fn app_cpu(&self) -> AppCpu {
        let get = |o: u32| self.get(DPORT + o);
        AppCpu {
            runs: get(0x2c) & 1 == 0 && get(0x30) & 1 != 0 && get(0x34) & 1 == 0,
            boot: get(0x38),
        }
    }

    /// RTC_TIME's count now.
    fn rtc_time(&self) -> u64 {
        self.now / (TICK_HZ / RTC_SLOW_HZ)
    }

    pub(crate) fn load(&mut self, address: u32) -> u32 {
        let offset = address & 0xfff;
        match address & !0xfff {
            UART0 => return self.uart[0].load(offset, self.now),
            UART1 => return self.uart[1].load(offset, self.now),
            UART2 => return self.uart[2].load(offset, self.now),
            RMT => return self.rmt.load(offset),
            I2C0 => return self.i2c[0].load(offset),
            I2C1 => return self.i2c[1].load(offset),
            SPI2 => return self.spi[0].load(offset),
            SPI3 => return self.spi[1].load(offset),
            TIMG0 => return self.timg[0].load(offset, self.now),
            TIMG1 => return self.timg[1].load(offset, self.now),
            SPI1 => {
                return self.flash.load(offset);
            }
            DPORT => match offset {
                // PRO_CACHE_CTRL, APP_CACHE_CTRL: CACHE_FLUSH_DONE follows its request.
                0x040 | 0x058 => {
                    let v = self.get(address);
                    return if v & 1 << 4 != 0 {
                        v | 1 << 5
                    } else {
                        v & !(1 << 5)
                    };
                }
                // PRO_DCACHE_DBUG0 and APP_DCACHE_DBUG0: the cache's state machine is idle
                // (1 in bits 18:7).
                0x3f0 | 0x418 => return 1 << 7,
                0x0ec..=0x100 => {
                    let k = (offset - 0xec) / 4;
                    let status = self.status((k / 3) as usize);
                    return (status >> (32 * (k % 3))) as u32;
                }
                _ => {}
            },
            RTC if (RTC_IO..RTC_IO + 0x100).contains(&address) => {
                return self.gpio.rtc_load(address - RTC_IO);
            }
            RTC if address < SENS => match offset {
                // RTC_CNTL_TIME_UPDATE: TIME_VALID.
                0x00c => return 1 << 30,
                0x010 => return self.get(address),
                0x040 | 0x044 => return 0,
                // LOW_POWER_ST: the slow clock runs, the domains are on.
                0x0c0 => return 1 << 19 | 1 << 27,
                _ => {}
            },
            RTC if (0x800..0xc00).contains(&offset) => {
                if let Some(v) = self.adc.load(offset - 0x800) {
                    return v;
                }
            }
            GPIO => {
                if let Some(v) = self.gpio.load(offset) {
                    return v;
                }
            }
            IO_MUX => return self.gpio.mux_load(offset),
            LEDC => return self.ledc.load(offset, self.now),
            _ if address == RNG => {
                // Any stream does: the hardware's is noise (xorshift64*).
                self.random ^= self.random >> 12;
                self.random ^= self.random << 25;
                self.random ^= self.random >> 27;
                return (self.random.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 32) as u32;
            }
            _ => {}
        }
        self.note(address, false);
        self.get(address)
    }

    pub(crate) fn store(&mut self, address: u32, value: u32, flash: &mut Arc<Vec<u8>>) {
        let offset = address & 0xfff;
        // (Reading a timer starts with a write that changes nothing else.)
        self.dirty |= !(matches!(address & !0xfff, TIMG0 | TIMG1) && Timg::latches(offset));
        match address & !0xfff {
            UART0 => return self.uart[0].store(offset, value, self.now),
            UART1 => return self.uart[1].store(offset, value, self.now),
            UART2 => return self.uart[2].store(offset, value, self.now),
            RMT => return self.rmt.store(offset, value, self.now),
            I2C0 => return self.i2c_store(0, offset, value),
            I2C1 => return self.i2c_store(1, offset, value),
            SPI2 => return self.spi_store(0, offset, value),
            SPI3 => return self.spi_store(1, offset, value),
            TIMG0 => return self.timg[0].store(offset, value, self.now),
            TIMG1 => return self.timg[1].store(offset, value, self.now),
            SPI1 => return self.flash.store(offset, value, flash),
            GPIO => {
                if self.gpio.store(offset, value) {
                    self.follow_lines();
                    return;
                }
            }
            DPORT if offset == 0xc4 => {
                // PERIP_RST_EN: the bits of SPI2, I2C0, SPI3, I2C1 and the RMT.
                for (n, bits) in [1 << 6 | 1 << 7, 1 << 16 | 1 << 18].into_iter().enumerate() {
                    if value & bits & (1 << 6 | 1 << 16) != 0 {
                        *self.spi[n] = Spi::default();
                    }
                    if value & bits & (1 << 7 | 1 << 18) != 0 {
                        *self.i2c[n] = I2c::default();
                    }
                }
                if value & 1 << 9 != 0 {
                    *self.rmt = Rmt::default();
                }
                self.follow_lines();
            }
            IO_MUX => {
                if self.gpio.mux_store(offset, value) {
                    self.follow_lines();
                    return;
                }
            }
            LEDC => return self.ledc.store(offset, value, self.now),
            RTC if (RTC_IO..RTC_IO + 0x100).contains(&address) => {
                if matches!(address - RTC_IO, 0x84 | 0x88) && value & 1 << 18 != 0 {
                    let n = if address - RTC_IO == 0x84 { 25 } else { 26 };
                    self.tell(format!(
                        "the program turned on the digital-to-analog converter of GPIO{n}, \
                         which SimF does not model: the pin drives nothing"
                    ));
                }
                return self.gpio.rtc_store(address - RTC_IO, value);
            }
            RTC if (0x800..0xc00).contains(&offset) => {
                // SAR_TOUCH_ENABLE's TOUCH_PAD_WORKEN.
                if offset == 0x88c && value & 0x3ff != 0 {
                    self.tell(
                        "the program reads touch pads, which SimF does not model: each reads as \
                         if nothing touched it"
                            .into(),
                    );
                }
                if self.adc.store(offset - 0x800, value, self.now) {
                    return;
                }
            }
            RTC if address < SENS => match offset {
                0x000 => {
                    if value & 1 << 31 != 0 {
                        self.reset = Some(3);
                    }
                }
                // STATE0's SLEEP_EN.
                0x018 if value & 1 << 31 != 0 => self.tell(
                    "the program puts the chip to sleep, which SimF does not model: it stays \
                     awake"
                        .into(),
                ),
                0x00c => {
                    // TIME_UPDATE latches the time.
                    let time = self.rtc_time();
                    self.set(RTC + 0x10, time as u32);
                    self.set(RTC + 0x14, (time >> 32) as u32 & 0xffff);
                }
                _ => {}
            },
            // I2Sn_CONF's TX_START and RX_START (ESP-IDF's start-up writes the others).
            I2S0 | I2S1 if offset == 0x08 && value & 3 << 4 != 0 => {
                let n = u32::from(address & !0xfff == I2S1);
                self.tell(format!(
                    "the program starts I2S{n}, which SimF does not model: nothing happens"
                ));
            }
            block => {
                if let Some((_, name)) = UNMODELED.iter().find(|(at, _)| *at == block) {
                    self.tell(format!(
                        "the program uses {name}, which SimF does not model: its registers keep \
                         what the program writes and nothing else happens"
                    ));
                }
            }
        }
        self.note(address, true);
        self.set(address, value);
    }

    fn i2c_store(&mut self, n: usize, offset: u32, value: u32) {
        self.i2c[n].store(offset, value, self.now);
        self.i2c_said(n);
    }

    fn i2c_said(&mut self, n: usize) {
        if self.i2c[n].warnings.is_empty() && self.i2c[n].events.is_empty() {
            return;
        }
        for warning in std::mem::take(&mut self.i2c[n].warnings) {
            self.tell(warning);
        }
        for (at, what) in std::mem::take(&mut self.i2c[n].events) {
            self.events.push((at, format!("I2C{n} {what}")));
        }
    }

    fn spi_store(&mut self, n: usize, offset: u32, value: u32) {
        self.spi[n].store(offset, value, self.now);
        for warning in std::mem::take(&mut self.spi[n].warnings) {
            self.tell(warning);
        }
    }

    /// Gives a warning, once.
    pub(crate) fn tell(&mut self, warning: String) {
        if !self.told.contains(&warning) {
            Arc::make_mut(&mut self.told).insert(warning.clone());
            self.warnings.push((self.now, warning));
        }
    }

    /// The UARTs, the I2C and the SPI controllers see their lines as they are now.
    pub(crate) fn follow_lines(&mut self) {
        // U0RXD, U1RXD, U2RXD: the matrix's signals and the IO MUX's functions.
        for (k, (signal, direct)) in [(14, (3, 0)), (17, (9, 4)), (198, (16, 4))]
            .into_iter()
            .enumerate()
        {
            let level = self.gpio.input(signal, direct);
            if self.uart[k].hears(level) {
                self.uart[k].rxd(level, self.now);
            }
        }
        for (k, scl) in [29, 95].into_iter().enumerate() {
            // (No pad has them by the IO MUX.)
            let [scl, sda] = [scl, scl + 1].map(|s| self.gpio.input(s, (0, 8)));
            if self.i2c[k].hears(scl, sda) {
                self.i2c[k].lines(scl, sda, self.now);
            }
        }
        for n in 0..rmt::CHANNELS {
            let level = self.gpio.input(rmt::IN + n, (0, 8));
            if self.rmt.hears(n, level) {
                self.rmt.line(n, level, self.now);
            }
        }
        // HSPIQ and VSPIQ.
        for (k, (signal, direct)) in [(9, (12, 1)), (64, (19, 1))].into_iter().enumerate() {
            let level = self.gpio.input(signal, direct);
            if self.spi[k].miso != level {
                self.spi[k].miso = level;
            }
        }
    }

    /// Pad `n` is at `high` from now on.
    pub(crate) fn set_level(&mut self, n: usize, high: bool) {
        self.gpio.set_level(n, high);
        self.follow_lines();
        self.dirty = true;
    }

    /// The peripherals' outputs, for the pads.
    fn signals(&self) -> Signals {
        let mut signals = Signals::default();
        // U0TXD, U1TXD, U2TXD.
        for (k, s) in [14, 17, 198].into_iter().enumerate() {
            signals.set(s, self.uart[k].txd(self.now));
        }
        for (k, scl) in [29, 95].into_iter().enumerate() {
            signals.set(scl, self.i2c[k].scl);
            signals.set(scl + 1, self.i2c[k].sda);
        }
        // The clock, D and the three chip selects.
        for (k, [clock, d, cs0, cs1, cs2]) in [[8, 10, 11, 61, 62], [63, 65, 68, 69, 70]]
            .into_iter()
            .enumerate()
        {
            let lines = self.spi[k].lines(self.now);
            signals.set(clock, lines.clock);
            signals.set(d, lines.mosi);
            for (signal, level) in [cs0, cs1, cs2].into_iter().zip(lines.select) {
                signals.set(signal, level);
            }
        }
        for n in 0..rmt::CHANNELS {
            signals.set(rmt::OUT + n, self.rmt.output(n, self.now));
        }
        let pwm = self.ledc.outputs();
        for n in 0..ledc::CHANNELS {
            signals.set(ledc::SIGNAL + n, pwm >> n & 1 != 0);
        }
        signals
    }

    /// The sources that ask a core for an interrupt now.
    fn status(&self, core: usize) -> u128 {
        let mut status = 0u128;
        for (k, first) in [source::TG0_T0_LEVEL, source::TG1_T0_LEVEL]
            .into_iter()
            .enumerate()
        {
            status |= u128::from(self.timg[k].requests()) << first;
        }
        for (k, uart) in self.uart.iter().enumerate() {
            status |= u128::from(uart.requests(self.now)) << (source::UART0 + k as u32);
        }
        status |= u128::from(self.rmt.requests()) << source::RMT;
        for k in 0..2 {
            status |= u128::from(self.spi[k].requests()) << (source::SPI2 + k as u32);
            status |= u128::from(self.i2c[k].requests()) << (source::I2C0 + k as u32);
        }
        status |= u128::from(self.radio[0].0) << source::WIFI_MAC;
        status |= u128::from(self.radio[1].0) << simf_radio::RWBLE[0];
        status |= u128::from(self.gpio.requests(core)) << source::GPIO;
        status |= u128::from(self.ledc.requests()) << source::LEDC;
        for k in 0..4 {
            let asked = self.get(DPORT + 0xdc + 4 * k) & 1;
            status |= u128::from(asked) << (source::FROM_CPU + k);
        }
        status
    }

    /// Each core's interrupt lines, through the interrupt matrix. The cores' internal
    /// interrupts are not connected to it: a source mapped to one is off (TRM §8.3.3).
    pub(crate) fn lines(&self) -> [u32; 2] {
        [(0, 0x104), (1, 0x218)].map(|(core, map)| {
            let mut left = self.status(core);
            let mut lines = 0;
            while left != 0 {
                let source = left.trailing_zeros();
                left &= left - 1;
                lines |= 1 << (self.get(DPORT + map + 4 * source) & 31);
            }
            lines & !INTERNAL
        })
    }

    /// Sees what the peripherals show now, only what may have changed; and whether the pads
    /// may drive something else.
    pub(crate) fn look(&mut self) -> (Seen, bool) {
        let now = self.now;
        // (Each is asked, or it would stay news.)
        let pads = self.gpio.was_touched();
        let mut units = false;
        for t in &mut self.timg {
            units |= t.news(now);
        }
        for u in &mut self.uart {
            units |= u.news(now);
        }
        for i in &mut self.i2c {
            units |= i.news(now);
        }
        for s in &mut self.spi {
            units |= s.news(now);
        }
        units |= self.rmt.news(now);
        units |= self.ledc.news(now);
        let written = std::mem::take(&mut self.written);
        let old = self.seen.signals;
        if units {
            self.seen.signals = self.signals();
        }
        if written {
            self.seen.cycle = self.cpu_cycle();
            self.seen.app = self.app_cpu();
        }
        if units || pads || written {
            let status = [0, 1].map(|core| self.status(core));
            if written || status != self.seen.status {
                self.seen.status = status;
                self.seen.lines = self.lines();
            }
        }
        debug_assert_eq!(self.seen, self.look_at_all());
        (self.seen, pads || self.seen.signals != old)
    }

    /// The same, each asked again: what [`look`](Self::look) must agree with.
    fn look_at_all(&self) -> Seen {
        Seen {
            signals: self.signals(),
            status: [0, 1].map(|core| self.status(core)),
            lines: self.lines(),
            cycle: self.cpu_cycle(),
            app: self.app_cpu(),
        }
    }

    /// What pad `n` drives, by the outputs as last seen.
    pub(crate) fn drive(&self, n: usize) -> Drive {
        self.gpio.drive(n, &self.seen.signals)
    }

    /// When a peripheral next does something by itself.
    pub(crate) fn next_event(&self) -> Option<Ticks> {
        let now = self.now;
        let mut first = self.ledc.next(now).min(self.rmt.next(now));
        for (_, next) in self.radio {
            first = first.min(next.unwrap_or(Ticks::MAX));
        }
        for t in &self.timg {
            first = first.min(t.next(now));
        }
        for u in &self.uart {
            first = first.min(u.next(now));
        }
        for i in &self.i2c {
            first = first.min(i.next(now));
        }
        for s in &self.spi {
            first = first.min(s.next(now));
        }
        (first < Ticks::MAX).then_some(first)
    }

    /// The radio asks for each of its interrupts from `next` on (now, if that is past), or
    /// does not.
    pub(crate) fn set_radio(&mut self, next: [Option<Ticks>; 2]) {
        self.radio = next.map(|next| {
            let asks = next.is_some_and(|t| t <= self.now);
            (asks, next.filter(|_| !asks))
        });
        // (Not a register, but what [`look`](Self::look) sees of it changes as with one.)
        self.written = true;
        self.dirty = true;
    }

    /// Keeps each peripheral's next event, so that [`next_event`](Self::next_event) need not
    /// ask again.
    pub(crate) fn plan(&mut self) {
        let now = self.now;
        for t in &mut self.timg {
            t.plan(now);
        }
        for u in &mut self.uart {
            u.plan(now);
        }
        for i in &mut self.i2c {
            i.plan(now);
        }
        for s in &mut self.spi {
            s.plan(now);
        }
        self.rmt.plan(now);
        self.ledc.plan(now);
    }

    /// Everything due by now.
    pub(crate) fn advance(&mut self) {
        let now = self.now;
        for t in &mut self.timg {
            if t.acts(now) {
                t.advance(now);
            }
        }
        if self.ledc.acts(now) {
            self.ledc.advance(now);
        }
        for u in &mut self.uart {
            if u.acts(now) {
                u.advance(now);
            }
        }
        if self.rmt.acts(now) {
            self.rmt.advance(now);
        }
        for s in &mut self.spi {
            if s.acts(now) {
                s.advance(now);
            }
        }
        if self.radio.iter().any(|(_, t)| t.is_some_and(|t| t <= now)) {
            // (One that asks already goes on.)
            self.set_radio(self.radio.map(|(asks, t)| t.or(asks.then_some(now))));
        }
        for n in 0..2 {
            if self.i2c[n].acts(now) {
                self.i2c[n].advance(now);
                self.i2c_said(n);
            }
        }
        self.dirty = true;
    }
}
