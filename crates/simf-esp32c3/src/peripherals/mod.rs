//! The peripherals' registers (0x6000_0000 to 0x600D_0FFF). What SimF models answers as
//! the TRM says; every other register keeps what the program wrote (0 at first) and is
//! warned of once, naming its peripheral (as the ATmega328P's unmodeled peripherals,
//! 7d).
//!
//! Modeled in 10c1, as far as esp-hal's init and printing need (E11–E13):
//!
//! - **The CPU's clock** ([`clocks`]): SYSTEM's SYSCLK_CONF and CPU_PER_CONF.
//! - **SYSTIMER's counters** ([`systimer`]).
//! - **USB-Serial-JTAG's serial side** ([`usb`]).
//! - **The timer groups** ([`timg`]): the RTC slow clock calibration; **RTC_CNTL**
//!   ([`rtc`]): the scratch registers.
//! - **eFuse** ([`efuse`]): the image the controller loads at boot, read only.
//! - **The RNG**: a deterministic generator from [`Options::seed`].
//! - **ASSIST_DEBUG**: no debugger attached.
//!
//! Modeled in 10c2:
//!
//! - **The interrupt matrix and the CPU's interrupt controller** ([`intmtx`]), and
//!   **SYSTEM's FROM_CPU_INTR0–3** (Registers 16.13–16.16): bit 0 of each holds its
//!   source (50–53) high until the program clears it (§16.3.3).
//! - **SYSTIMER's alarms** ([`systimer`]), sources 37–39.
//! - **The timer groups' T0** ([`timg_t0`]), sources 32 and 34.
//! - **The watchdogs** ([`wdt`]): each timer group's MWDT ([`timg_wdt`]) and RTC_CNTL's
//!   RWDT ([`rtc`]) count their four stages and interrupt or reset the chip; the super
//!   watchdog is not run (warned of if the program stops its auto feed).
//! - **Resets** ([`reset`]): a watchdog's or the program's reset (RTC_CNTL OPTIONS0, or
//!   the ROM's software_reset and software_reset_cpu) restarts the chip at its level:
//!   a CPU reset keeps the peripherals, a core reset rebuilds the digital ones, a system
//!   reset RTC_CNTL too. RAM is kept; the cause is RTC_CNTL's RESET_STATE.
//!
//! Modeled in 10d:
//!
//! - **GPIO, the GPIO matrix and the IO MUX** ([`gpio`], [`io_mux`]): what each pad
//!   drives and reads, the CPU's dedicated GPIO CSRs through the matrix, and the pads'
//!   interrupts, source 16. A core or system reset rebuilds them (§6.1.3, "digital
//!   GPIOs"); a CPU reset keeps them.
//!
//! Modeled in 10d2:
//!
//! - **EN and VDD** ([`power`]), and RTC_CNTL's BROWN_OUT ([`rtc`]): for the chip to hold
//!   and reset itself, and for the brown-out interrupt (source 27).
//!
//! Modeled in 10e:
//!
//! - **UART0 and UART1** ([`uart`]): frames on the pins both ways, the FIFOs, the
//!   interrupts (sources 21 and 22). A peripheral's output that changes between two
//!   instructions changes its pad at its own tick.
//! - **The LED PWM** ([`ledc`], source 23) and **ADC1 and ADC2** ([`adc`], source 43).
//! - **The I2C controller** ([`i2c`], source 29), a master or a slave, and **SPI2** ([`spi2`], source 19).
//! - **The RTC timer, its alarm and light sleep** ([`rtc`], [`Timers`]): what stops and
//!   what goes on while the chip sleeps, and what wakes it.
//!
//! Modeled in 15a and 15c:
//!
//! - **The GDMA** ([`gdma`], sources 44–46), with SPI2 and from memory to memory.
//! - **The remote control peripheral** ([`rmt`], source 28), with its reset in SYSTEM's
//!   PERIP_RST_EN0 ([`clocks`]).

pub(crate) mod adc;
mod clocks;
mod efuse;
mod gdma;
mod gpio;
mod i2c;
mod intmtx;
mod io_mux;
mod ledc;
mod power;
mod reset;
mod rmt;
mod rtc;
mod spi2;
mod systimer;
mod timg;
mod timg_t0;
mod timg_wdt;
mod uart;
mod usb;
mod wdt;

use std::collections::{BTreeMap, BTreeSet};

use simf_mcu::{Drive, SerialEvent, Ticks};
use simf_riscv::Width;

use crate::chip::{Boot, GPIOS};
use crate::map;
use crate::memory::Paged;

pub(crate) use clocks::{Clocks, Rate};
pub(crate) use intmtx::describe_source;
pub(crate) use reset::{Level, Reset};

/// UART0's FIFO register, UART_FIFO_REG at offset 0 (TRM v1.4 §26.7, Register 26.1).
pub(crate) const UART0_FIFO: u32 = uart::BASE[0];

/// RNG_DATA_REG (TRM v1.4 §24.5).
const RNG_DATA: u32 = 0x6002_60B0;

/// SYSTEM_CPU_INTR_FROM_CPU_0_REG (Register 16.13); 1–3 follow, 4 bytes apart.
const FROM_CPU: u32 = 0x600C_0028;
/// FROM_CPU_INTR0's source number (Table 8.3-1, SW_INTR_0).
const FROM_CPU_SOURCE: u32 = 50;
/// SYSTIMER_TARGET0's source number; TARGET1 and TARGET2 follow (Table 8.3-1).
const SYSTIMER_SOURCE: u32 = 37;
/// TG0_T0_INTR's and TG1_T0_INTR's source numbers (Table 8.3-1); each group's
/// TGn_WDT_INTR follows its T0's.
const TIMG_T0_SOURCE: [u32; 2] = [32, 34];
/// RTC_CORE_INTR's source number (Table 8.3-1).
const RTC_SOURCE: u32 = 27;
/// GPIO_PROCPU_INTR's source number (Table 8.3-1).
const GPIO_SOURCE: u32 = 16;
/// USB_SERIAL_JTAG_CONF0_REG's offset (Register 30.2).
const USB_CONF0: u32 = 0x18;

/// The PMS registers (Table 3.3-3).
const PMS: u32 = 0x600C_1000;

/// ASSIST_DEBUG_CORE_0_DEBUG_MODE_REG (Register 17.31): 0, no debugger.
const DEBUG_MODE: u32 = 0x600C_E098;

/// A serial output the chip prints to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Serial {
    /// UART0.
    Uart0,
    /// UART1.
    Uart1,
    /// The USB-Serial-JTAG's serial port, as a host reads it.
    UsbSerialJtag,
}

/// What is around the chip, chosen when it is made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Options {
    /// Whether a USB host is connected to the USB-Serial-JTAG (a DevKit plugged into a
    /// PC): it sends a frame every millisecond and reads at once what the chip sends.
    /// With none, esp-println prints to UART0.
    pub usb: bool,
    /// The MAC address in eFuse.
    pub mac: [u8; 6],
    /// The RNG's seed.
    pub seed: u64,
}

impl Default for Options {
    /// A host connected; a locally administered MAC address, 02:00:00:00:00:01; seed 0.
    fn default() -> Self {
        Options {
            usb: true,
            mac: [0x02, 0, 0, 0, 0, 0x01],
            seed: 0,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Peripherals {
    /// Registers SimF does not model: what was written, by word address.
    unmodeled: BTreeMap<u32, u32>,
    /// The registers warned of.
    warned: BTreeSet<u32>,
    /// The program was made with ESP-IDF, which sets registers of every module: only the
    /// modules a sketch would miss are warned of, each once.
    idf: bool,
    /// The warnings of the models given, so that each is given once.
    told: BTreeSet<String>,
    pub(crate) warnings: Vec<(Ticks, String)>,
    pub(crate) events: Vec<(Ticks, String)>,
    /// The analog registers the ROM's internal-I2C functions reach, by (block, host
    /// id, register).
    pub(crate) analog: BTreeMap<(u8, u8, u8), u8>,
    pub(crate) clocks: Clocks,
    /// A new CPU cycle in ticks, for the chip to take after the step that set it.
    pub(crate) new_cycle: Option<Ticks>,
    timers: Timers,
    /// The bytes the USB host read, not yet taken.
    pub(crate) usb_out: Vec<u8>,
    efuse: efuse::Efuse,
    rng: u64,
    intmtx: intmtx::Matrix,
    /// FROM_CPU_INTR0–3's bit 0, by number.
    from_cpu: u8,
    /// The timers' next event, kept up to date by [`Peripherals::refresh`].
    next_event: Option<Ticks>,
    /// A reset a watchdog or a write started, and when: for the chip to carry out.
    pub(crate) reset: Option<(Ticks, Reset)>,
    /// A register a pad's drive depends on was written: for the chip to look again.
    pub(crate) pins_dirty: bool,
}

/// Whether an access to a peripheral changes nothing but what the program reads back
/// there: a load from SYSTIMER, or a word stored in its UNITx_OP, which latches a count.
/// `stored` is a store's width.
pub(crate) fn keeps_quiet(address: u32, stored: Option<Width>) -> bool {
    match stored {
        None => address & !0xfff == systimer::BASE,
        Some(width) => width == Width::Word && systimer::is_op(address),
    }
}

/// The modules SimF does not model that a sketch uses for something of its own: UHCI0, TWAI,
/// I2S, AES, SHA, RSA, the digital signature and HMAC.
const MISSED: [u32; 8] = [
    0x6001_4000,
    0x6002_B000,
    0x6002_D000,
    0x6003_A000,
    0x6003_B000,
    0x6003_C000,
    0x6003_D000,
    0x6003_E000,
];

/// Bits of `width` at the byte offset `shift` of a word.
pub(crate) fn part(word: u32, address: u32, width: Width) -> u32 {
    let shift = 8 * (address & 3);
    let mask = match width {
        Width::Byte => 0xff,
        Width::Half => 0xffff,
        Width::Word => return word,
    };
    word >> shift & mask
}

pub(crate) fn merge(word: u32, address: u32, width: Width, value: u32) -> u32 {
    let shift = 8 * (address & 3);
    let mask: u32 = match width {
        Width::Byte => 0xff,
        Width::Half => 0xffff,
        Width::Word => return value,
    };
    word & !(mask << shift) | (value & mask) << shift
}

/// What raises events in time: SYSTIMER, the timer groups, RTC_CNTL, the pads' inputs
/// (GPIO), the UARTs, the LEDC, the RMT, the ADCs, the I2C controller, SPI2, the GDMA, the
/// USB-Serial-JTAG, and VDD through the brown-out detector.
#[derive(Debug, Clone)]
struct Timers {
    systimer: systimer::Systimer,
    timg: [timg::Timg; 2],
    rtc: rtc::RtcCntl,
    gpio: gpio::Gpio,
    uart: [uart::Uart; 2],
    ledc: ledc::Ledc,
    rmt: rmt::Rmt,
    i2c: i2c::I2c,
    spi2: spi2::Spi2,
    gdma: gdma::Gdma,
    adc: adc::Adc,
    usb: usb::UsbSerialJtag,
    /// The Wi-Fi driver's interrupt: whether its line is high, and when it next rises.
    /// Wi-Fi's and Bluetooth's: whether it asks for its interrupt, or from when.
    radio: [(bool, Option<Ticks>); 2],
    /// EN and VDD, which lie outside the chip: kept at every reset.
    power: power::Power,
    /// A peripheral's output signal changed in the last [`Timers::fire`].
    outputs_changed: bool,
    /// The UARTs' bytes sent and not yet taken, and the events their bytes make.
    serial: [Vec<u8>; 2],
    log: Vec<(Ticks, String)>,
    /// Warnings the events gave.
    warnings: Vec<(Ticks, String)>,
    /// In light sleep: the core and the crystal's and PLL's clocks stopped.
    asleep: bool,
}

/// The wake-up sources SimF models, by WAKEUP_ENA's bits (Table 9.4-2): GPIO, the RTC
/// timer, UART0 and UART1.
const GPIO_WAKE: u32 = 1 << 2;
const TIMER_WAKE: u32 = 1 << 3;
const UART_WAKE: [u32; 2] = [1 << 6, 1 << 7];
const MODELED_WAKE: u32 = GPIO_WAKE | TIMER_WAKE | UART_WAKE[0] | UART_WAKE[1];

/// The RMT receivers' input signals.
fn rmt_lines(gpio: &gpio::Gpio) -> [gpio::InputLine<'_>; rmt::PAIRS] {
    std::array::from_fn(|n| gpio.signal_line(rmt::SIGNAL + n, false))
}

impl Timers {
    /// The sources' levels they drive, by source number.
    fn levels(&self, now: Ticks) -> u64 {
        let group = |n: usize| u64::from(self.timg[n].int_st() & 3) << TIMG_T0_SOURCE[n];
        u64::from(self.radio[0].0)
            | u64::from(self.radio[1].0) << simf_radio::RWBLE[1]
            | u64::from(self.systimer.int_st()) << SYSTIMER_SOURCE
            | group(0)
            | group(1)
            | u64::from(self.rtc.int_st() != 0) << RTC_SOURCE
            | u64::from(self.gpio.pcpu_int() != 0) << GPIO_SOURCE
            | u64::from(self.uart[0].int_st() != 0) << uart::SOURCE[0]
            | u64::from(self.uart[1].int_st() != 0) << uart::SOURCE[1]
            | u64::from(self.ledc.int_st() != 0) << ledc::SOURCE
            | u64::from(self.rmt.int_st() != 0) << rmt::SOURCE
            | u64::from(self.adc.int_st() != 0) << adc::SOURCE
            | u64::from(self.i2c.int_st() != 0) << i2c::SOURCE
            | u64::from(self.spi2.int_st() != 0) << spi2::SOURCE
            | u64::from(self.usb.int_st(now) != 0) << usb::SOURCE
            | (0..gdma::CHANNELS)
                .map(|n| u64::from(self.gdma.int_st(n) != 0) << (gdma::SOURCE + n as u32))
                .sum::<u64>()
    }

    /// Their next event, if any.
    fn next_event(&self) -> Option<Ticks> {
        [
            self.systimer.next_event(),
            self.timg[0].next_event(),
            self.timg[1].next_event(),
            self.rtc.next_event(),
            self.gpio.next_event(),
            self.uart[0].next_event(&self.gpio.rx_line(0)),
            self.uart[1].next_event(&self.gpio.rx_line(1)),
            self.ledc.next_event(),
            self.rmt.next_event(&rmt_lines(&self.gpio)),
            self.adc.next_event(),
            self.i2c.next_event(
                &self.gpio.signal_line(i2c::SCL, true),
                &self.gpio.signal_line(i2c::SDA, true),
            ),
            self.spi2.next_event(),
            self.gdma.next_event(),
            self.usb.next_event().filter(|_| !self.asleep),
            self.radio[0].1,
            self.radio[1].1,
            self.power
                .next_event()
                .filter(|_| self.rtc.brown_out_enabled()),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    /// Fires the events due at `at`; the reset a watchdog starts, if one does. Of
    /// resets on one tick, the strongest is carried out (it resets what the others
    /// would), and of equal ones the first of TIMG0's, TIMG1's and the RTC watchdog's.
    /// Without the memory the GDMA does nothing: its event stays the next.
    fn fire(&mut self, at: Ticks, sram: Option<&mut Paged>) -> Option<Reset> {
        self.systimer.fire(at);
        for radio in &mut self.radio {
            if radio.1.is_some_and(|t| t <= at) {
                *radio = (true, None);
            }
        }
        self.gpio.fire(at);
        for n in 0..2 {
            let fired = self.uart[n].fire(at, &self.gpio.rx_line(n));
            self.outputs_changed |= fired.output;
            let name = ["UART0", "UART1"][n];
            if let Some(framing) = fired.framing {
                self.log.push((at, framing.event(name)));
            }
            for &byte in &fired.sent {
                self.log
                    .push((at, format!("{name} sent {}", describe(byte))));
            }
            for &byte in &fired.received {
                self.log
                    .push((at, format!("{name} received {}", describe(byte))));
            }
            self.serial[n].extend(fired.sent);
        }
        self.outputs_changed |= self.ledc.fire(at);
        self.outputs_changed |= self.rmt.fire(at, &rmt_lines(&self.gpio));
        self.adc.fire(at);
        let scl = self.gpio.signal_line(i2c::SCL, true);
        let sda = self.gpio.signal_line(i2c::SDA, true);
        let fired = self.i2c.fire(at, &scl, &sda);
        self.outputs_changed |= fired.output;
        self.log.extend(fired.log.into_iter().map(|e| (at, e)));
        self.warnings
            .extend(fired.warnings.into_iter().map(|w| (at, w)));
        let miso = self.gpio.signal_line(spi2::MISO, false);
        let fired = self.spi2.fire(at, &miso, &mut self.gdma);
        self.outputs_changed |= fired.output;
        self.log.extend(fired.log.into_iter().map(|e| (at, e)));
        if let Some(sram) = sram {
            self.gdma.fire(at, sram);
        }
        if !self.asleep {
            for byte in self.usb.fire(at) {
                let words = format!("USB Serial/JTAG received {}", describe(byte));
                self.log.push((at, words));
            }
        }
        if self.rtc.brown_out_enabled() && self.power.detect(at) {
            self.rtc.brown_out();
        }
        let resets = [
            self.timg[0].fire(at),
            self.timg[1].fire(at),
            self.rtc.fire(at),
        ];
        if self.asleep {
            let cause = self.asserted() & self.rtc.wake_sources();
            if cause != 0 {
                self.wake(at, cause);
            }
        }
        resets
            .into_iter()
            .flatten()
            .reduce(|a, b| if b.level() > a.level() { b } else { a })
    }
}

impl Timers {
    /// The modeled wake-up sources asserted now: a pad at its wake level, the alarm
    /// fired, a UART's rising edges counted.
    fn asserted(&self) -> u32 {
        let on = |b: bool, bit: u32| if b { bit } else { 0 };
        on(self.gpio.wake_pads() != 0, GPIO_WAKE)
            | on(self.rtc.alarm_fired(), TIMER_WAKE)
            | on(self.uart[0].wakes(), UART_WAKE[0])
            | on(self.uart[1].wakes(), UART_WAKE[1])
    }

    /// SLEEP_EN set at `now` (§9.4): a source of SLEEP_REJECT_ENA asserted rejects the
    /// sleep (LIGHT_SLP_REJECT_EN set) and the core runs on. A UART never rejects one: it
    /// counts its edges only from the sleep's start, so it is never asserted here. Else
    /// the core stops, and so do the clocks from the crystal and the PLL: SYSTIMER, the
    /// timer groups, the LEDC and the RMT hold their counts, an I2C slave sees
    /// nothing of its lines, and the UARTs' receivers count their
    /// lines' rising edges instead of receiving; the RTC watchdog holds its count if
    /// PAUSE_IN_SLP is set. RTC_CNTL's timer and alarm and the GPIO's pads go on. A
    /// source of WAKEUP_ENA asserted ends the sleep, at once if it already is. The
    /// warnings to give.
    fn start_sleep(&mut self, now: Ticks) -> Vec<String> {
        let asserted = self.asserted();
        let reject = asserted & self.rtc.light_reject_sources();
        if reject != 0 {
            self.rtc.reject(reject);
            return Vec::new();
        }
        let mut warnings = Vec::new();
        let wake = self.rtc.wake_sources();
        if wake & MODELED_WAKE == 0 {
            warnings.push(
                "the chip went into light sleep with no wake-up source SimF models \
                 enabled in WAKEUP_ENA (GPIO, the RTC timer, UART0, UART1): it sleeps \
                 until a reset"
                    .to_string(),
            );
        }
        if wake & !MODELED_WAKE != 0 {
            warnings.push(format!(
                "the program enabled light-sleep wake-up sources SimF does not model \
                 (WAKEUP_ENA 0x{:x}): they never wake the chip",
                wake & !MODELED_WAKE
            ));
        }
        if wake & GPIO_WAKE != 0 {
            let edges = self.gpio.edge_wake_pads();
            for n in (0..crate::chip::GPIOS).filter(|n| edges >> n & 1 != 0) {
                warnings.push(format!(
                    "GPIO{n} has WAKEUP_ENABLE with an edge interrupt type: SimF wakes \
                     the chip from light sleep only on a level type (4 or 5), as ESP-IDF \
                     allows only those (the TRM does not say)"
                ));
            }
        }
        let busy = [
            (self.uart[0].sending(), "UART0 was sending"),
            (self.uart[1].sending(), "UART1 was sending"),
            (self.i2c.busy(), "I2C0 was in a transfer"),
            (self.spi2.busy(), "SPI2 was in a transfer"),
            (self.gdma.busy(), "the GDMA was moving data"),
            (self.adc.busy(), "the ADC was converting"),
        ];
        for (_, what) in busy.into_iter().filter(|b| b.0) {
            warnings.push(format!(
                "the chip went into light sleep while {what}: SimF lets it finish as if \
                 its clock ran"
            ));
        }
        self.systimer.stop_clock(now);
        for timg in &mut self.timg {
            timg.stop(now);
        }
        warnings.extend(self.ledc.stop(now));
        self.rmt.stop(now);
        self.i2c.sleep(now);
        for uart in &mut self.uart {
            uart.sleep(now);
        }
        self.rtc.sleep(now);
        self.asleep = true;
        if asserted & wake != 0 {
            self.wake(now, asserted & wake);
        }
        warnings
    }

    /// The sources `cause` end the light sleep at `at`: the clocks run again from there,
    /// the cycles in between lost, and the core with them (the wake-up's latency is not
    /// modeled: the TRM gives none).
    fn wake(&mut self, at: Ticks, cause: u32) {
        self.rtc.woke(at, cause);
        self.restart_clocks(at);
    }

    /// A reset at `now` ends a light sleep too (an assumption: the TRM does not say what
    /// a CPU reset does to one), with no wake-up cause.
    fn end_sleep(&mut self, now: Ticks) {
        self.rtc.cancel_sleep(now);
        if self.asleep {
            self.restart_clocks(now);
        }
    }

    /// The clocks the sleep stopped run again from `at`.
    fn restart_clocks(&mut self, at: Ticks) {
        self.systimer.start_clock(at);
        for timg in &mut self.timg {
            timg.start(at);
        }
        self.ledc.start(at);
        self.rmt.start(at);
        self.i2c.woke(at);
        for uart in &mut self.uart {
            uart.woke(at);
        }
        self.usb.runs_from(at);
        self.asleep = false;
    }
}

/// How many of the timers' events [`Peripherals::next_wake`] runs ahead.
const WAKE_EVENTS: usize = 64;

/// splitmix64's step: a well-mixed 64-bit number from a counter.
fn splitmix64(x: u64) -> u64 {
    let mut z = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// The sources' levels, by source number, from what drives them.
fn levels(from_cpu: u8, timers: &Timers, now: Ticks) -> u64 {
    u64::from(from_cpu) << FROM_CPU_SOURCE | timers.levels(now)
}

impl Peripherals {
    pub(crate) fn new(options: &Options, boot: Boot) -> Self {
        let delay_sel = efuse::Efuse::new(options.mac).wdt_delay_sel();
        let rtc = match boot {
            Boot::Bootloader => rtc::RtcCntl::bootloader(delay_sel, 0),
            Boot::Bare => rtc::RtcCntl::reset(delay_sel),
        };
        let mut peripherals = Peripherals::digital(options, boot, rtc, 0);
        // The bootloader's RTC watchdog counts from the start.
        peripherals.refresh(0);
        peripherals
    }

    /// The digital parts as power-on (at 0) or a core reset at `now` leaves them, and
    /// after [`Boot::Bootloader`] the bootloader; the RTC domain `rtc`.
    fn digital(options: &Options, boot: Boot, rtc: rtc::RtcCntl, now: Ticks) -> Self {
        let clocks = match boot {
            Boot::Bootloader => Clocks::bootloader(),
            Boot::Bare => Clocks::reset(),
        };
        let apb = clocks.apb();
        let mut timg0 = timg::Timg::reset(0, apb, now);
        let mut uart0 = uart::Uart::reset(0, apb, now);
        if boot == Boot::Bootloader {
            timg0.boot();
            uart0.boot();
        }
        Peripherals {
            unmodeled: BTreeMap::new(),
            idf: false,
            warned: BTreeSet::new(),
            told: BTreeSet::new(),
            warnings: Vec::new(),
            events: Vec::new(),
            analog: BTreeMap::new(),
            clocks,
            new_cycle: None,
            timers: Timers {
                systimer: systimer::Systimer::reset(now),
                timg: [timg0, timg::Timg::reset(1, apb, now)],
                rtc,
                gpio: gpio::Gpio::reset(apb, now),
                uart: [uart0, uart::Uart::reset(1, apb, now)],
                ledc: ledc::Ledc::reset(apb),
                rmt: rmt::Rmt::reset(apb),
                i2c: i2c::I2c::reset(),
                spi2: spi2::Spi2::reset(),
                gdma: gdma::Gdma::reset(apb),
                adc: adc::Adc::reset(apb, adc::Inputs::Zero),
                usb: usb::UsbSerialJtag::new(options.usb, now),
                radio: [(false, None); 2],
                power: power::Power::default(),
                outputs_changed: false,
                serial: Default::default(),
                log: Vec::new(),
                warnings: Vec::new(),
                asleep: false,
            },
            usb_out: Vec::new(),
            efuse: efuse::Efuse::new(options.mac),
            rng: options.seed,
            intmtx: intmtx::Matrix::default(),
            from_cpu: 0,
            next_event: None,
            reset: None,
            pins_dirty: false,
        }
    }

    /// Carries out `reset` at `now` as its level says (§6.1), and records its cause.
    /// After [`Boot::Bootloader`] the bootloader's state is applied again. What lies
    /// outside the chip (the bytes sent and not yet taken, the warnings and events), the
    /// analog registers and the RNG's sequence go on.
    pub(crate) fn reset(&mut self, now: Ticks, reset: Reset, options: &Options, boot: Boot) {
        match reset.level() {
            Level::Cpu => {
                if self.idf {
                    // (An ESP-IDF program starts with interrupts let in, and routes none
                    // before it is ready: boards restart so, from which SimF takes that the
                    // ROM or the bootloader clears the controller. No document says it.)
                    self.intmtx = intmtx::Matrix::for_idf();
                    // So too the locks of the memory's protection (PMS), which such a
                    // program must find open.
                    self.unmodeled.retain(|word, _| word & !0xfff != PMS);
                }
                if boot == Boot::Bootloader {
                    self.clocks = self.clocks.booted_again();
                    let apb = self.clocks.apb();
                    for timg in &mut self.timers.timg {
                        timg.clock_applied(now, apb);
                    }
                    self.timers.gpio.clock_applied(now, apb);
                    for uart in &mut self.timers.uart {
                        uart.clock_applied(apb);
                    }
                    self.timers.ledc.clock_applied(apb, now);
                    self.timers.rmt.clock_applied(apb, now);
                    self.timers.gdma.clock_applied(apb);
                    self.timers.adc.clock_applied(apb);
                    self.timers.timg[0].boot();
                    self.timers.rtc.boot(now);
                }
                self.timers.end_sleep(now);
            }
            level => {
                let mut rtc = match level {
                    Level::System | Level::Chip => {
                        let mut rtc = rtc::RtcCntl::reset(self.efuse.wdt_delay_sel());
                        if level == Level::Chip {
                            rtc.power_up(now);
                        } else {
                            rtc.keep_timer(&self.timers.rtc);
                        }
                        rtc
                    }
                    _ => self.timers.rtc.clone(),
                };
                rtc.cancel_sleep(now);
                if boot == Boot::Bootloader {
                    rtc.boot(now);
                }
                let mut fresh = Peripherals::digital(options, boot, rtc, now);
                fresh.warned = std::mem::take(&mut self.warned);
                fresh.told = std::mem::take(&mut self.told);
                fresh.warnings = std::mem::take(&mut self.warnings);
                fresh.events = std::mem::take(&mut self.events);
                fresh.timers.serial = std::mem::take(&mut self.timers.serial);
                fresh.timers.adc.inputs = std::mem::take(&mut self.timers.adc.inputs);
                fresh.usb_out = std::mem::take(&mut self.usb_out);
                fresh.timers.usb.keep_from(&mut self.timers.usb);
                fresh.analog = std::mem::take(&mut self.analog);
                fresh.rng = self.rng;
                fresh.timers.gpio.keep_from(&mut self.timers.gpio);
                fresh.timers.power = std::mem::take(&mut self.timers.power);
                if matches!(level, Level::System | Level::Chip) {
                    // The detector is RTC_CNTL's, reset with it.
                    fresh.timers.power.detector_off(now);
                }
                fresh.pins_dirty = true;
                if self.idf {
                    fresh.set_idf();
                }
                if level == Level::Core {
                    // RTC_CNTL's registers SimF does not model keep what they held.
                    fresh.unmodeled = std::mem::take(&mut self.unmodeled);
                    fresh.unmodeled.retain(|word, _| {
                        word & !0xfff == rtc::BASE && !map::EFUSE.contains(*word)
                    });
                }
                *self = fresh;
            }
        }
        self.timers.rtc.set_cause(reset);
        self.new_cycle = None;
        self.reset = None;
        self.refresh(now);
    }

    /// A reset started at `at`, for the chip to carry out; told of as an event. The first
    /// one started wins.
    fn start_reset(&mut self, at: Ticks, reset: Reset) {
        if self.reset.is_none() {
            self.reset = Some((at, reset));
            self.events.push((at, reset.event()));
        }
    }

    /// Gives a model's warning, once.
    pub(crate) fn tell(&mut self, now: Ticks, warning: String) {
        if self.told.insert(warning.clone()) {
            self.warnings.push((now, warning));
        }
    }

    pub(crate) fn load(&mut self, now: Ticks, address: u32, width: Width) -> u32 {
        let word = address & !3;
        if word == RNG_DATA {
            // Each read draws the next number (§24.4: without an ADC or RC_FAST_CLK on,
            // the chip's own numbers are pseudo-random too).
            self.rng = self.rng.wrapping_add(1);
            return part((splitmix64(self.rng) >> 32) as u32, address, width);
        }
        let value = match self.read(now, word) {
            Some(v) => v,
            None => self.unmodeled(now, word, None),
        };
        // A read of a UART's FIFO register takes its oldest byte (Register 26.1).
        if let Some(n) = uart::BASE.iter().position(|&b| b == word) {
            self.timers.uart[n].pop();
            self.refresh(now);
        }
        // So does a read of the USB-Serial-JTAG's (Register 30.1).
        if word == usb::BASE + usb::EP1 {
            self.timers.usb.pop(now);
            self.refresh(now);
        }
        // So does a read of the I2C controller's DATA (Register 28.21).
        if word == i2c::BASE + i2c::DATA {
            self.timers.i2c.pop();
            self.refresh(now);
        }
        // And of the RMT's CHnDATA the next word of its block.
        if (rmt::BASE..rmt::BASE + 16).contains(&word) {
            self.timers.rmt.pop(word - rmt::BASE);
        }
        part(value, address, width)
    }

    pub(crate) fn store(&mut self, now: Ticks, address: u32, width: Width, value: u32) {
        let word = address & !3;
        if word == RNG_DATA {
            return; // read only
        }
        if keeps_quiet(address, Some(width)) {
            // What a program polling the time does most: no source changes.
            self.timers.systimer.write(now, word & 0xfff, value);
            return;
        }
        let Some(old) = self.read(now, word) else {
            let old = self.unmodeled.get(&word).copied().unwrap_or(0);
            self.unmodeled(now, word, Some(merge(old, address, width, value)));
            return;
        };
        // A FIFO takes the byte of a store at its offset 0 only: the bits above are
        // reserved (Registers 26.1, 30.1).
        let byte = (address & 3 == 0).then_some(value as u8);
        self.write(now, word, merge(old, address, width, value), byte);
    }

    /// A modeled register's value, without side effects; None if SimF does not model it.
    fn read(&mut self, now: Ticks, word: u32) -> Option<u32> {
        let offset = word & 0xfff;
        match word & !0xfff {
            b if uart::BASE.contains(&b) => {
                let n = usize::from(b == uart::BASE[1]);
                let line = self.timers.gpio.rx_line(n);
                self.timers.uart[n].read(now, offset, &line)
            }
            clocks::BASE if (FROM_CPU..FROM_CPU + 16).contains(&word) => {
                Some(u32::from(self.from_cpu >> ((word - FROM_CPU) / 4) & 1))
            }
            clocks::BASE => self.clocks.read(offset),
            systimer::BASE => self.timers.systimer.read(now, offset),
            ledc::BASE => self.timers.ledc.read(now, offset),
            rmt::BASE => self.timers.rmt.read(offset),
            i2c::BASE => self.timers.i2c.read(offset),
            spi2::BASE => self.timers.spi2.read(offset),
            gdma::BASE => self.timers.gdma.read(offset),
            adc::BASE => self.timers.adc.read(offset),
            usb::BASE => self.timers.usb.read(now, offset),
            timg::TIMG0 => self.timers.timg[0].read(now, offset),
            timg::TIMG1 => self.timers.timg[1].read(now, offset),
            _ if map::EFUSE.contains(word) => self.efuse.read(word),
            rtc::BASE => {
                let det = offset == rtc::BROWN_OUT && self.timers.power.vdd_low(now);
                let det = if det { rtc::BROWN_OUT_DET } else { 0 };
                self.timers.rtc.read(offset).map(|v| v | det)
            }
            intmtx::BASE => self.intmtx.read(offset),
            gpio::BASE => self.timers.gpio.read(now, offset),
            io_mux::BASE => self.timers.gpio.mux.read(offset),
            _ if word == DEBUG_MODE => Some(0),
            _ => None,
        }
    }

    /// A store to a modeled register: `value` merged with what it held, `byte` the
    /// store's byte at offset 0, if it had one.
    fn write(&mut self, now: Ticks, word: u32, value: u32, byte: Option<u8>) {
        let offset = word & 0xfff;
        let reset_bit = match word & !0xfff {
            rmt::BASE => Some(clocks::RMT_RST),
            i2c::BASE => Some(clocks::I2C_RST),
            spi2::BASE => Some(clocks::SPI2_RST),
            gdma::BASE => Some(clocks::DMA_RST),
            adc::BASE => Some(clocks::SARADC_RST),
            _ => None,
        };
        if reset_bit.is_some_and(|bit| self.clocks.in_reset(bit)) {
            // Held in reset. The GDMA is so from the start, which is easily forgotten.
            if word & !0xfff == gdma::BASE {
                self.tell(
                    now,
                    "the program wrote to the GDMA's registers while SYSTEM_DMA_RST holds it \
                     in reset, as it does from the start: nothing is written"
                        .to_string(),
                );
            }
            return;
        }
        match word & !0xfff {
            b if uart::BASE.contains(&b) => {
                let n = usize::from(b == uart::BASE[1]);
                let written = self.timers.uart[n].write(now, offset, value, byte);
                for warning in written.warnings {
                    self.tell(now, warning);
                }
                self.pins_dirty |= written.pins;
            }
            clocks::BASE if (FROM_CPU..FROM_CPU + 16).contains(&word) => {
                let bit = 1 << ((word - FROM_CPU) / 4);
                if value & 1 != 0 {
                    self.from_cpu |= bit;
                } else {
                    self.from_cpu &= !bit;
                }
            }
            clocks::BASE => {
                if self.clocks.write(offset, value) {
                    self.clock_changed(now);
                }
                if offset == clocks::PERIP_RST_EN0 {
                    if self.clocks.in_reset(clocks::RMT_RST) {
                        self.timers.rmt.system_reset(now);
                    }
                    if self.clocks.in_reset(clocks::I2C_RST) {
                        self.timers.i2c = i2c::I2c::reset();
                        self.pins_dirty = true;
                    }
                    if self.clocks.in_reset(clocks::SARADC_RST) {
                        self.timers.adc.system_reset();
                    }
                    if self.clocks.in_reset(clocks::SPI2_RST) {
                        self.timers.spi2.system_reset(now);
                    }
                }
                if offset == clocks::PERIP_RST_EN1 && self.clocks.in_reset(clocks::DMA_RST) {
                    self.timers.gdma = gdma::Gdma::reset(self.clocks.apb());
                }
            }
            systimer::BASE => self.timers.systimer.write(now, offset, value),
            i2c::BASE => {
                for warning in self.timers.i2c.write(now, offset, value) {
                    self.tell(now, warning);
                }
                // A reset of its state machine lets the lines go at once.
                self.pins_dirty |= self.timers.i2c.moved();
            }
            spi2::BASE => {
                // Its output changes are planned at their ticks, the store's own for
                // a transfer's first and for MISC's.
                let timers = &mut self.timers;
                for warning in timers.spi2.write(now, offset, value, &timers.gdma) {
                    self.tell(now, warning);
                }
            }
            gdma::BASE => {
                for warning in self.timers.gdma.write(now, offset, value) {
                    self.tell(now, warning);
                }
            }
            ledc::BASE => {
                for warning in self.timers.ledc.write(now, offset, value).warnings {
                    self.tell(now, warning);
                }
            }
            rmt::BASE => {
                for warning in self.timers.rmt.write(now, offset, value) {
                    self.tell(now, warning);
                }
            }
            adc::BASE => {
                let cal = self.analog.get(&adc::CAL_REGISTER).copied().unwrap_or(0);
                for warning in self.timers.adc.write(now, offset, value, cal) {
                    self.tell(now, warning);
                }
            }
            usb::BASE => {
                let (events, out) = (&mut self.events, &mut self.usb_out);
                self.timers.usb.write(now, offset, value, byte, events, out);
                self.pins_dirty |= offset == USB_CONF0;
            }
            gpio::BASE => {
                // A line this store moves, by its routing, moves now.
                self.settle_lines(now);
                if gpio::ROUTES.contains(&offset) {
                    self.timers.rmt.routed(now);
                }
                let rx = self.timers.gpio.rx_pad(1);
                for warning in self.timers.gpio.write(now, offset, value) {
                    self.tell(now, warning);
                }
                // UART1 has no pin of its own: a window that types into it learns it here.
                let uses = self.timers.gpio.rx_pad(1);
                if uses != rx {
                    let on = uses.map_or("no pin".to_string(), |pad| format!("GPIO{pad}"));
                    self.events.push((now, format!("UART1 receives on {on}")));
                }
                self.pins_dirty = true;
            }
            io_mux::BASE => {
                self.settle_lines(now);
                for warning in self.timers.gpio.write_mux(offset, value) {
                    self.tell(now, warning);
                }
                self.pins_dirty = true;
            }
            timg::TIMG0 | timg::TIMG1 => {
                let n = usize::from(word & !0xfff == timg::TIMG1);
                let name = ["TIMG0", "TIMG1"][n];
                match self.timers.timg[n].write(now, offset, value) {
                    Some(timg::Notice::DividerChanged) => self.tell(
                        now,
                        format!(
                            "the program changed {name}'s timer 0 divider while it counts, \
                             which the TRM says gives an unpredictable result (§11.2.1): \
                             SimF divides by the new divider at once"
                        ),
                    ),
                    None => {}
                }
            }
            // Its image is read only.
            _ if map::EFUSE.contains(word) => {}
            rtc::BASE => match self.timers.rtc.write(now, offset, value) {
                Some(rtc::Notice::Reset(reset)) => self.start_reset(now, reset),
                Some(rtc::Notice::SuperWatchdog) => self.tell(
                    now,
                    "the program cleared the super watchdog's SWD_AUTO_FEED_EN without \
                     setting SWD_DISABLE, which SimF does not run (the TRM gives no exact \
                     timeout, §12.2.3): it never resets the chip"
                        .to_string(),
                ),
                Some(rtc::Notice::Sleep) => {
                    for warning in self.timers.start_sleep(now) {
                        self.tell(now, warning);
                    }
                }
                Some(rtc::Notice::BrownOut { waits }) => {
                    if !self.timers.rtc.brown_out_enabled() {
                        self.timers.power.detector_off(now);
                    }
                    if waits != 0 {
                        self.tell(
                            now,
                            // Without the number, so that it is told once.
                            "the program set the brown-out detector to reset the chip \
                             after RST_WAIT cycles, of a clock the TRM does not name: SimF \
                             resets it at once"
                                .into(),
                        );
                    }
                }
                None => {}
            },
            intmtx::BASE => {
                let levels = self.levels(now);
                self.intmtx.set_levels(now, levels);
                for warning in self.intmtx.write(now, offset, value) {
                    self.tell(now, warning);
                }
            }
            // ASSIST_DEBUG's register is read only.
            _ => {}
        }
        // A write may have changed a source.
        self.refresh(now);
    }

    /// The interrupt sources' levels at `now`, by source number.
    fn levels(&self, now: Ticks) -> u64 {
        levels(self.from_cpu, &self.timers, now)
    }

    /// Gives the matrix the sources' levels from `now` on, and finds the timers' next
    /// event.
    pub(crate) fn refresh(&mut self, now: Ticks) {
        let levels = self.levels(now);
        self.intmtx.set_levels(now, levels);
        self.next_event = self.timers.next_event();
    }

    /// Runs the timers' events due by `now`, each at its own time, until one starts a
    /// reset or changes a peripheral's output signal: then the tick it did that at, for
    /// the chip to look at the pads there and call again. `sram` is the chip's memory, for
    /// the GDMA.
    pub(crate) fn advance(&mut self, now: Ticks, sram: &mut Paged) -> Option<Ticks> {
        while self.reset.is_none() {
            let Some(t) = self.next_event.filter(|t| *t <= now) else {
                break;
            };
            if let Some(reset) = self.timers.fire(t, Some(sram)) {
                self.start_reset(t, reset);
            }
            self.events.append(&mut self.timers.log);
            for (at, warning) in std::mem::take(&mut self.timers.warnings) {
                self.tell(at, warning);
            }
            self.refresh(t);
            if std::mem::take(&mut self.timers.outputs_changed) {
                self.pins_dirty = true;
                return Some(t);
            }
        }
        if self.reset.is_none() {
            self.timers.power.settle(now);
            self.settle_lines(now);
        }
        None
    }

    /// What the pins' interrupts, the I2C controller and the UARTs' receivers did not see on
    /// their lines before `now`, they do not look at any more.
    fn settle_lines(&mut self, now: Ticks) {
        self.timers.gpio.settle(now);
        self.timers.i2c.settle(now);
        for uart in &mut self.timers.uart {
            uart.settle(now);
        }
    }

    /// The instruction ends at `end`, the events before it run: what it wrote to the IO MUX
    /// changes what the pads read there.
    pub(crate) fn instruction_ended(&mut self, end: Ticks) {
        if self.timers.gpio.apply_mux(end) {
            self.settle_lines(end);
            self.timers.rmt.routed(end);
            self.refresh(end);
        }
    }

    /// Where the ADC's conversions read their voltages from.
    pub(crate) fn set_adc_inputs(&mut self, inputs: adc::Inputs) {
        self.timers.adc.inputs = inputs;
    }

    /// The instant whose voltages the ADC needs from the circuit, if any.
    pub(crate) fn sample_needed(&self) -> Option<Ticks> {
        self.timers.adc.sample_needed()
    }

    /// The circuit's voltages at `at`, for the ADC's sample.
    pub(crate) fn set_sample(&mut self, at: Ticks, volts: &[f64]) {
        self.timers.adc.set_sample(at, volts);
        self.next_event = self.timers.next_event();
    }

    /// Whether a USB host is connected.
    pub(crate) fn usb_connected(&self) -> bool {
        self.timers.usb.connected()
    }

    /// `bytes` typed on the USB host at `at`.
    pub(crate) fn usb_typed(&mut self, bytes: &[u8], at: Ticks) {
        self.timers.usb.typed(bytes, at);
        self.next_event = self.timers.next_event();
    }

    /// The chip's own address, from its eFuses.
    pub(crate) fn mac(&self) -> [u8; 6] {
        self.efuse.mac()
    }

    /// The radio's interrupts from `now` on: each high from `next`, low before.
    pub(crate) fn set_radio(&mut self, now: Ticks, next: [Option<Ticks>; 2]) {
        self.timers.radio = next.map(|next| match next {
            Some(t) if t <= now => (true, None),
            _ => (false, next),
        });
        self.refresh(now);
    }

    /// Interrupt `which` of the radio's rises at `at` too, if it is not high by then.
    pub(crate) fn expect_radio(&mut self, which: usize, at: Ticks) {
        if let (false, next) = self.timers.radio[which] {
            self.timers.radio[which].1 = Some(next.map_or(at, |t| t.min(at)));
            self.next_event = self.timers.next_event();
        }
    }

    /// Pushes the bytes UART `n` sent since the last call.
    pub(crate) fn take_serial(&mut self, n: usize, out: &mut Vec<u8>) {
        out.append(&mut self.timers.serial[n]);
    }

    /// The bytes waiting in UART `n`'s TX FIFO.
    pub(crate) fn uart_pending(&self, n: usize) -> Vec<u8> {
        self.timers.uart[n].pending()
    }

    /// When UART `n`'s TX FIFO next has room, from `now`.
    pub(crate) fn uart_room(&self, n: usize, now: Ticks) -> Ticks {
        self.timers.uart[n].room(now)
    }

    /// When UART `n` has sent what it was given by `now`.
    pub(crate) fn uart_sent_by(&self, n: usize, now: Ticks) -> Ticks {
        self.timers.uart[n].sent_by(now)
    }

    /// When an interrupt becomes due or a reset comes, counting those the timers' events
    /// will raise: the events are run on a copy of the timers and the matrix. If
    /// [`WAKE_EVENTS`] events raise none, the last one's time, so that the chip looks
    /// again from there; so too at the GDMA's first access to memory, which the copy does
    /// not have.
    pub(crate) fn next_wake(&self) -> Option<Ticks> {
        if let Some((t, _)) = self.reset {
            return Some(t);
        }
        // Asleep, no interrupt wakes the core: only the events, one of which may end
        // the sleep.
        if self.timers.asleep {
            return self.next_event;
        }
        let latency = self.latency();
        let mut wake = self.intmtx.next_due(latency);
        let mut next = self.next_event;
        let mut copy: Option<(Timers, intmtx::Matrix)> = None;
        for _ in 0..WAKE_EVENTS {
            let t = match (wake, next) {
                (_, None) => return wake,
                (Some(w), Some(t)) if w <= t => return wake,
                (_, Some(t)) => t,
            };
            let gdma = copy.as_ref().map_or(&self.timers.gdma, |c| &c.0.gdma);
            if gdma.next_event() == Some(t) {
                return Some(t);
            }
            let (timers, intmtx) =
                copy.get_or_insert_with(|| (self.timers.clone(), self.intmtx.clone()));
            if timers.fire(t, None).is_some() || timers.outputs_changed {
                return Some(t);
            }
            intmtx.set_levels(t, levels(self.from_cpu, timers, t));
            wake = intmtx.next_due(latency);
            next = timers.next_event();
        }
        match (wake, next) {
            (Some(w), Some(t)) => Some(w.min(t)),
            (w, t) => w.or(t),
        }
    }

    /// The next instant something happens by itself, if any.
    pub(crate) fn next_event(&self) -> Option<Ticks> {
        self.next_event
    }

    /// Whether an interrupt is deliverable, now or after the controller's latency.
    pub(crate) fn interrupting(&self) -> bool {
        self.intmtx.next_due(0).is_some()
    }

    /// Whether the chip is in light sleep: its core runs nothing.
    pub(crate) fn asleep(&self) -> bool {
        self.timers.asleep
    }

    /// The CPU's new clock, applied by the chip at `now`, the end of the step that wrote
    /// it, the timers' events due by then run: APB_CLK changes with it, and the timers
    /// counting it are re-based.
    pub(crate) fn clock_applied(&mut self, now: Ticks) {
        let apb = self.clocks.apb();
        for timg in &mut self.timers.timg {
            timg.clock_applied(now, apb);
        }
        self.timers.gpio.clock_applied(now, apb);
        for uart in &mut self.timers.uart {
            uart.clock_applied(apb);
        }
        self.timers.ledc.clock_applied(apb, now);
        self.timers.rmt.clock_applied(apb, now);
        self.timers.gdma.clock_applied(apb);
        self.timers.adc.clock_applied(apb);
        self.refresh(now);
    }

    /// The reset a brown-out gives now, as RTC_CNTL_BROWN_OUT_REG says, if any.
    pub(crate) fn brown_out_reset(&self) -> Option<Reset> {
        self.timers.rtc.brown_out_reset()
    }

    /// EN and VDD.
    pub(crate) fn power(&self) -> &power::Power {
        &self.timers.power
    }

    /// EN's level (`vdd` false) or VDD's against 2.7 V, from before the start.
    pub(crate) fn set_initial_power(&mut self, vdd: bool, high: bool) {
        self.timers.power.set_initial(vdd, high);
        self.next_event = self.timers.next_event();
    }

    /// EN's level or VDD's from `at` on.
    pub(crate) fn set_power(&mut self, vdd: bool, high: bool, at: Ticks) {
        self.timers.power.set(vdd, high, at);
        self.next_event = self.timers.next_event();
    }

    /// Forgets EN's and VDD's changes that nothing reads from `cut` on.
    pub(crate) fn prune_power(&mut self, cut: Ticks) {
        self.timers.power.prune(cut);
    }

    /// Pad `n`'s level in the circuit from before the start.
    pub(crate) fn set_initial_input(&mut self, n: usize, high: bool) {
        self.timers.gpio.set_initial_input(n, high);
        self.next_event = self.timers.next_event();
    }

    /// Pad `n`'s level in the circuit from `at` on.
    pub(crate) fn set_input(&mut self, n: usize, high: bool, at: Ticks) {
        self.timers.gpio.set_input(n, high, at);
        self.next_event = self.timers.next_event();
    }

    /// Each pad's level, when the circuit gives none, from before the start: what the pad
    /// drives itself after the reset (`drives`), its output, else high with the USB
    /// pull-up (2.2 kΩ against the pad's 45 kΩ pull-down) or only the pad's pull-up on,
    /// else low.
    pub(crate) fn set_reset_levels(&mut self, drives: &[Drive; GPIOS]) {
        for (n, drive) in drives.iter().enumerate() {
            let high = match *drive {
                Drive::Pad {
                    out: Some(level), ..
                } => level,
                Drive::Pad {
                    pull_up,
                    pull_down,
                    strong_pull_up,
                    ..
                } => strong_pull_up.is_some() || pull_up && !pull_down,
                _ => false,
            };
            self.set_initial_input(n, high);
        }
    }

    /// Forgets the pads' levels before `now` that nothing reads any more.
    pub(crate) fn settle_inputs(&mut self, now: Ticks) {
        self.timers.gpio.settle(now);
    }

    /// Pad `n`'s level in the circuit at `now`.
    pub(crate) fn pad_level(&self, n: usize, now: Ticks) -> bool {
        self.timers.gpio.pad_level(n, now)
    }

    /// Latches the strapping pins at a chip reset at `now`.
    pub(crate) fn latch_strap(&mut self, now: Ticks) {
        self.timers.gpio.latch_strap(now);
    }

    /// The CPU's `cpu_gpio_in` CSR at `now`.
    pub(crate) fn cpu_gpio_in(&self, now: Ticks) -> u32 {
        self.timers.gpio.cpu_gpio_in(now)
    }

    /// What each pad drives, with the CPU's dedicated GPIO outputs and enables; the
    /// signals SimF does not drive are warned of, once each.
    pub(crate) fn drives(&mut self, now: Ticks, cpu_out: u32, cpu_oen: u32) -> [Drive; GPIOS] {
        let usb = self.timers.usb.conf0;
        let mut signals = gpio::Signals::default();
        for (n, uart) in self.timers.uart.iter().enumerate() {
            signals.set(uart::SIGNAL[n], uart.txd());
        }
        for n in 0..ledc::CHANNELS {
            signals.set(ledc::SIGNAL + n, self.timers.ledc.level(n));
        }
        for n in 0..rmt::PAIRS {
            signals.set(rmt::SIGNAL + n, self.timers.rmt.level(n));
        }
        for s in [i2c::SCL, i2c::SDA] {
            signals.set(s, self.timers.i2c.level(s));
        }
        for s in [spi2::CLK, spi2::MOSI]
            .into_iter()
            .chain(spi2::CS0..spi2::CS0 + spi2::CS)
        {
            if let Some(level) = self.timers.spi2.level(s) {
                signals.set(s, level);
            }
        }
        let mut warnings = Vec::new();
        let drives = std::array::from_fn(|n| {
            let (drive, warning) = self.timers.gpio.drive(n, usb, cpu_out, cpu_oen, &signals);
            warnings.extend(warning);
            drive
        });
        for warning in warnings {
            self.tell(now, warning);
        }
        drives
    }

    /// The controller's latency in ticks at the CPU's clock.
    fn latency(&self) -> Ticks {
        intmtx::LATENCY_CYCLES * self.clocks.cycle()
    }

    /// The cause of the last reset (Table 6.1-1).
    pub(crate) fn reset_cause(&self) -> u8 {
        self.timers.rtc.cause()
    }

    /// The CPU interrupt offered to the core at `now`, if any (§1.5).
    pub(crate) fn interrupt(&self, now: Ticks) -> Option<u32> {
        self.intmtx.interrupt(now, self.latency())
    }

    /// The sources behind CPU interrupt `n`, for an error that names them.
    pub(crate) fn sources_of(&self, n: u32) -> Vec<u32> {
        self.intmtx.sources_of(n)
    }

    /// The CPU's clock after a write to SYSTEM's clock registers.
    fn clock_changed(&mut self, now: Ticks) {
        let cycle = self.clocks.cycle();
        match self.clocks.rate() {
            Rate::Exact(ticks) => {
                if ticks != cycle {
                    self.new_cycle = Some(ticks);
                }
            }
            Rate::Near { ticks, what } => {
                self.new_cycle = Some(ticks);
                let mhz = crate::chip::TICK_HZ as f64 / ticks as f64 / 1e6;
                self.tell(
                    now,
                    format!(
                        "the CPU clock is {what}, which SimF runs at {mhz:.2} MHz ({ticks} \
                         ticks of 480 MHz a cycle)"
                    ),
                );
            }
            Rate::Reserved(what) => {
                let mhz = crate::chip::TICK_HZ / cycle / 1_000_000;
                self.tell(
                    now,
                    format!(
                        "the program set {what}, which the TRM's Table 6.2-2 does not \
                         have: SimF keeps the CPU at {mhz} MHz"
                    ),
                );
            }
        }
        if let Some(ticks) = self.new_cycle {
            self.clocks.set_cycle(ticks);
        }
    }

    /// The program is one made with ESP-IDF, as an Arduino sketch is.
    pub(crate) fn set_idf(&mut self) {
        self.idf = true;
        self.intmtx = intmtx::Matrix::for_idf();
    }

    /// Reads (`write` None) or writes an unmodeled register, warning the first time.
    fn unmodeled(&mut self, now: Ticks, word: u32, write: Option<u32>) -> u32 {
        if self.idf {
            let module = word & !0xfff;
            if MISSED.contains(&module) && self.warned.insert(module) {
                let name = map::peripheral(module).unwrap_or("a peripheral");
                self.warnings.push((
                    now,
                    format!("the program uses {name}, which SimF does not model"),
                ));
            }
        } else if self.warned.insert(word) {
            let what = match map::peripheral(word) {
                Some(name) => format!("{name} at 0x{word:08x}, which SimF does not model"),
                None => format!("the reserved peripheral address 0x{word:08x}"),
            };
            let sentence = match write {
                Some(v) => format!("the program wrote 0x{v:x} to {what}"),
                None => {
                    format!("the program read {what} (it reads what was last written, 0 at first)")
                }
            };
            self.warnings.push((now, sentence));
        }
        match write {
            Some(v) => {
                self.unmodeled.insert(word, v);
                v
            }
            None => self.unmodeled.get(&word).copied().unwrap_or(0),
        }
    }
}

/// The chip's serial lines as its events name them: `UART0 sent 0x48 'H'`.
pub const SERIAL_LINES: [&str; 3] = ["USB Serial/JTAG", "UART0", "UART1"];

/// What an event of a byte sent or received on one of the chip's serial lines says
/// (`X1:chip UART0 sent 0x68 'h'`); `None` for any other event. The one reader of the
/// texts the lines write (with `describe`), kept beside them so that the two cannot
/// drift apart.
pub fn serial_event(words: &str) -> Option<SerialEvent<'_>> {
    SerialEvent::read(words, &SERIAL_LINES)
}

/// The GPIO an event says UART1 now receives on (`X1:chip UART1 receives on GPIO5`), and
/// who (`X1:chip`), the GPIO being `None` for `… on no pin`; `None` for any other event.
/// Beside the text it reads, as [`serial_event`].
pub fn uart1_receives(words: &str) -> Option<(&str, Option<usize>)> {
    let (who, on) = words.split_once("UART1 receives on ")?;
    let pad = match on {
        "no pin" => None,
        _ => Some(on.strip_prefix("GPIO")?.parse().ok()?),
    };
    Some((who.trim_end(), pad))
}

/// A byte as an event shows it, as the ATmega328P's USART0 does: `0x48 'H'`, `0x0a '\n'`,
/// or `0x00` alone when it has no printable form.
pub(crate) fn describe(byte: u8) -> String {
    let shown = match byte {
        b'\n' => Some("\\n".to_string()),
        b'\r' => Some("\\r".to_string()),
        b'\t' => Some("\\t".to_string()),
        b'\'' => Some("\\'".to_string()),
        b'\\' => Some("\\\\".to_string()),
        c @ 0x20..=0x7e => Some((c as char).to_string()),
        _ => None,
    };
    match shown {
        Some(s) => format!("0x{byte:02x} '{s}'"),
        None => format!("0x{byte:02x}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_serial_event_is_read_back_as_it_was_written() {
        for line in SERIAL_LINES {
            for byte in 0..=255u8 {
                let sent = format!("X1:c3:chip {line} sent {}", describe(byte));
                assert_eq!(
                    serial_event(&sent),
                    Some(SerialEvent {
                        who: "X1:c3:chip",
                        line,
                        sent: true,
                        byte
                    }),
                    "{sent}"
                );
                let received = format!("{line} received {}", describe(byte));
                assert_eq!(
                    serial_event(&received),
                    Some(SerialEvent {
                        who: "",
                        line,
                        sent: false,
                        byte
                    }),
                    "{received}"
                );
            }
        }
        // Other events, and the ATmega328P's USART0, are not the C3's lines.
        for other in [
            "X1:chip USART0 sent 0x41 'A'",
            "X1:chip SPI2 sent 0x12, received 0x34",
            "X1:chip UART0 sent 0x4",
            "X1:chip UART0 sent 0x141",
            "X1:chip UART2 sent 0x41 'A'",
            "X1:chip I2C master wrote 0x84, got ACK",
            "",
        ] {
            assert_eq!(serial_event(other), None, "{other}");
        }
    }

    /// TIME_LOW0 after a TIME_UPDATE at `t`.
    fn rtc_time(p: &mut Peripherals, t: Ticks) -> u32 {
        p.store(t, 0x6000_800C, Width::Word, 1 << 31);
        p.load(t, 0x6000_8010, Width::Word)
    }

    #[test]
    fn the_rtc_timer_counts_from_power_up_and_only_a_chip_reset_restarts_it() {
        let options = Options::default();
        let mut p = Peripherals::new(&options, Boot::Bare);
        // 480 000 ticks are 1 ms: 136 cycles of RC_SLOW_CLK.
        assert_eq!(rtc_time(&mut p, 480_000), 136);
        // A system reset keeps it counting.
        p.reset(480_000, Reset::RWDT_SYSTEM, &options, Boot::Bare);
        assert_eq!(rtc_time(&mut p, 960_000), 272);
        // A chip reset powers it up again: it counts from 0 at the reset.
        p.reset(960_000, Reset::CHIP, &options, Boot::Bare);
        assert_eq!(rtc_time(&mut p, 1_440_000), 136);
    }
}
