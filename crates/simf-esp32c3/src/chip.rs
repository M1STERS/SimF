//! The chip: the core, its bus, and time.

use std::sync::Arc;

use simf_core::{NetworkInput, NetworkOutput};
use simf_mcu::{Change, Drive, Mcu, Ticks};
use simf_riscv::{
    Bus, Class, Config, Hart, Ids, MachineCsrs, Misaligned, Step, StepKind, Timing, TrapVector, csr,
};

use crate::csrs::Csrs;
use crate::driver;
use crate::error::Esp32c3Error;
use crate::firmware::{FLASH_BYTES, Firmware, LoadError};
use crate::map;
use crate::peripherals::{Level, Options, Peripherals, Reset, SERIAL_LINES, Serial, adc};
use crate::soc::{Soc, WholeFlash};
use crate::{rom, rom_idf};

/// Ticks a second: one tick is a period of the 480 MHz PLL, so that 160, 80, 40, 20 and
/// 16 MHz are whole numbers of ticks (3, 6, 12, 24, 30).
pub const TICK_HZ: u64 = 480_000_000;

/// The GPIOs, GPIO0 to GPIO21.
pub const GPIOS: usize = 22;

/// EN (CHIP_EN): the pin after the GPIOs, an input only, and its level the input after
/// theirs.
pub const EN: usize = GPIOS;

/// The pins: the GPIOs, then EN.
pub const PINS: usize = GPIOS + 1;

/// The input that reads VDD against 2.7 V, the brown-out detector's level.
pub const VDD_INPUT: usize = GPIOS + 1;

/// The inputs: the GPIOs' levels, EN's, then VDD's against 2.7 V.
pub const INPUTS: usize = GPIOS + 2;

/// How the chip starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Boot {
    /// As the second-stage bootloader leaves it for the program, which is how a board
    /// starts: the program at its entry, the PMP locked as ESP-IDF's bootloader sets it,
    /// interrupts enabled, the CPU at 80 MHz, the ROM's printing flags set. The program must have an app
    /// descriptor.
    Bootloader,
    /// From reset, with the program already in memory and nothing run before it:
    /// the CPU at 20 MHz (the crystal divided by 2), no PMP
    /// entry set. For bare test programs.
    Bare,
}

/// The ESP32-C3's core (TRM v1.4 chapter 1): RV32IMC with user mode, 16 PMP entries of
/// 4 bytes, mtvec vectored only and aligned to 256 bytes, the TRM's misa and IDs
/// (Registers 1.1–1.6), its machine CSRs (no mie, mip or counters), 8 triggers (§1.7),
/// and misaligned loads and stores done by the hardware as separate parts (erratum
/// CPU-863). One cycle an instruction: the TRM gives no instruction timing.
pub fn core_config() -> Config {
    Config {
        user_mode: true,
        pmp_entries: 16,
        trap_vector: TrapVector::VectoredOnly { align: 256 },
        misaligned: Misaligned::Split,
        ids: Ids {
            vendor: 0x612,
            arch: 0x8000_0001,
            imp: 1,
            hart: 0,
        },
        timing: Timing::default(),
        machine_csrs: MachineCsrs::Esp32c3,
        triggers: 8,
    }
}

/// The 16 PMP entries ESP-IDF's second-stage bootloader leaves, all locked, which bind
/// machine mode too (ESP-IDF v5.5.1, components/esp_hw_support/port/esp32c3/
/// cpu_region_protect.c, with the addresses of soc/esp32c3/include/soc/soc.h): each a
/// TOR region up to `top` with permissions R = 1, W = 2, X = 4, then the last 4 bytes.
const BOOTLOADER_PMP: [(u32, u8); 15] = [
    (0x2000_0000, 0), // below the debug region (SOC_DEBUG_LOW)
    (0x2800_0000, 7), // the debug region
    (0x3C00_0000, 0), // up to DROM
    (0x3FC8_0000, 1), // DROM and the gap after it
    (0x3FCE_0000, 3), // DRAM
    (0x3FF2_0000, 1), // a gap and the mask DROM
    (0x4006_0000, 5), // a gap and the mask IROM
    (0x4037_C000, 0), // up to IRAM
    (0x403E_0000, 7), // IRAM
    (0x4280_0000, 5), // a gap and IROM
    (0x5000_0000, 0), // up to RTC FAST memory
    (0x5000_2000, 7), // RTC FAST memory
    (0x6000_0000, 0), // up to the peripherals
    (0x6010_0000, 3), // the peripherals
    (0xFFFF_FFFF, 0), // the rest, but the last 4 bytes
];

/// The ROM's variables `g_usb_print` and `g_uart_print` (esp-rom-sys 0.1.5,
/// esp32c3.rom.ld).
const G_USB_PRINT: u32 = 0x3FCD_FFD0;
const G_UART_PRINT: u32 = 0x3FCD_FFD1;
/// The ROM's stack, which the bootloader starts a program on (ESP-IDF's `soc.h`,
/// SOC_ROM_STACK_START).
const STACK: u32 = 0x3FCD_E710;
/// mstatus.MIE.
const MSTATUS_MIE: u32 = 1 << 3;
/// mtvec after a reset: base 0, MODE 1 (vectored, the only mode the C3 has); see
/// `Hart::reset`.
const MTVEC_AT_RESET: u32 = 1;

/// The boot modes the strapping pins select at a chip reset (TRM v1.4 Table 7.2-1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BootMode {
    /// GPIO9 high: the ROM boots from the SPI flash, and the program runs.
    Spi,
    /// GPIO9 low, GPIO8 high: the ROM's loader on UART0 and USB-Serial-JTAG.
    JointDownload,
    /// GPIO9, GPIO8 and GPIO3 low, GPIO2 high: the ROM's loader on SPI.
    SpiDownload,
    /// GPIO9, GPIO8 and GPIO2 low: "can trigger unexpected behavior" (note 4).
    Invalid,
    /// GPIO9 and GPIO8 low, GPIO3 and GPIO2 high, a pattern the table does not list
    /// (§7.1: such a pattern "may trigger unexpected behavior").
    Undocumented,
}

impl BootMode {
    /// The mode of the strapping pins' levels.
    fn of(gpio9: bool, gpio8: bool, gpio3: bool, gpio2: bool) -> BootMode {
        match (gpio9, gpio8, gpio3, gpio2) {
            (true, ..) => BootMode::Spi,
            (false, true, ..) => BootMode::JointDownload,
            (false, false, false, true) => BootMode::SpiDownload,
            (false, false, true, true) => BootMode::Undocumented,
            (false, false, _, false) => BootMode::Invalid,
        }
    }

    /// The event of a boot that does not run the program, and its warning.
    fn stop(self) -> Option<(&'static str, &'static str)> {
        match self {
            BootMode::Spi => None,
            BootMode::JointDownload => Some((
                "boot: joint download mode, GPIO9 low at reset",
                "GPIO9 was low and GPIO8 high at the chip's reset, which starts the ROM's \
                 joint download mode (TRM Table 7.2-1), as holding a board's BOOT button \
                 does: the program does not run, and SimF does not model the ROM's loader",
            )),
            BootMode::SpiDownload => Some((
                "boot: SPI download mode, GPIO9, GPIO8 and GPIO3 low and GPIO2 high at reset",
                "GPIO9, GPIO8 and GPIO3 were low and GPIO2 high at the chip's reset, which \
                 starts the ROM's SPI download mode (TRM Table 7.2-1): the program does not \
                 run, and SimF does not model the ROM's loader",
            )),
            BootMode::Invalid => Some((
                "boot: invalid strapping, GPIO9, GPIO8 and GPIO2 low at reset",
                "GPIO9, GPIO8 and GPIO2 were low at the chip's reset, an invalid \
                 combination that \"can trigger unexpected behavior\" (TRM Table 7.2-1): \
                 SimF does not run the program",
            )),
            BootMode::Undocumented => Some((
                "boot: undocumented strapping, GPIO9 and GPIO8 low, GPIO3 and GPIO2 high at \
                 reset",
                "GPIO9 and GPIO8 were low and GPIO3 and GPIO2 high at the chip's reset, a \
                 pattern TRM Table 7.2-1 does not list (\"it may trigger unexpected \
                 behavior\", §7.1): SimF does not run the program",
            )),
        }
    }
}

/// pmpcfg's lock bit and address modes.
const PMP_L: u8 = 0x80;
const PMP_TOR: u8 = 1 << 3;
const PMP_NA4: u8 = 2 << 3;

/// An ESP32-C3 running a program. A copy is a snapshot: memory is shared until written.
#[derive(Debug, Clone)]
pub struct Esp32c3 {
    pub(crate) hart: Hart,
    pub(crate) soc: Soc,
    pub(crate) now: Ticks,
    /// Ticks a CPU cycle.
    pub(crate) cycle: Ticks,
    /// The ROM's CPU ticks a microsecond (`ets_update_cpu_frequency`), which
    /// `ets_delay_us` counts.
    pub(crate) rom_ticks_per_us: u32,
    /// What else the ROM's functions keep.
    pub(crate) rom: rom_idf::State,
    firmware: Arc<Firmware>,
    boot: Boot,
    options: Options,
    /// What each pad drives.
    drives: [Drive; GPIOS],
    /// The pads' changes not yet taken.
    changes: Vec<Change>,
    /// The boot mode the strapping pins latched at the chip's reset; `None` before its
    /// first step, which latches them.
    mode: Option<BootMode>,
    /// Held in reset by EN or VDD: the reset that restarts it when both are up (a chip
    /// reset, from power-on on).
    pub(crate) held: Option<Reset>,
    /// Where EN's and VDD's resets are not looked for yet: the tick after the last step's
    /// start (one that came during an instruction acts at its end).
    pub(crate) checked: Ticks,
    /// The radio's driver, if the program has it.
    pub(crate) driver: Option<Box<simf_radio::Driver>>,
    /// Where the driver's functions under way return, by the stack each left the program.
    pub(crate) driver_returns: std::collections::BTreeMap<u32, u32>,
    /// Whether [`Mcu::run`] uses the fast path ([`crate::fast`]), and how many
    /// instructions ran there.
    pub(crate) fast: bool,
    pub(crate) fast_instructions: u64,
}

/// The chip's own CSRs as the program finds them: after the ROM, or from reset.
fn start_csrs(boot: Boot) -> Csrs {
    match boot {
        Boot::Bootloader => Csrs::after_rom(),
        Boot::Bare => Csrs::default(),
    }
}

impl Esp32c3 {
    /// [`TICK_HZ`].
    pub const TICK_HZ: u64 = TICK_HZ;

    /// A chip that runs `firmware`, started as `boot` says, with the default
    /// [`Options`].
    pub fn new(firmware: &Firmware, boot: Boot) -> Result<Esp32c3, LoadError> {
        Esp32c3::with_options(firmware, boot, Options::default())
    }

    /// A chip that runs `firmware`, started as `boot` says, among what `options` says.
    pub fn with_options(
        firmware: &Firmware,
        boot: Boot,
        options: Options,
    ) -> Result<Esp32c3, LoadError> {
        if boot == Boot::Bootloader && !firmware.has_app_descriptor() {
            return Err(LoadError {
                path: firmware.path.clone(),
                reason: "the program has no app descriptor, which the bootloader needs: add \
                         `esp_bootloader_esp_idf::esp_app_desc!();` to it"
                    .into(),
            });
        }
        let mut hart = Hart::new(core_config());
        hart.reset(firmware.entry());
        if boot == Boot::Bootloader {
            set_bootloader_pmp(&mut hart);
            // Interrupts enabled, as the ROM and the bootloader leave them; the controller's sources start disabled.
            hart.set_csr(csr::MSTATUS, MSTATUS_MIE);
        }
        if firmware.whole.is_some() {
            hart.set_x(2, STACK);
        }
        // The clocks as the boot leaves them: from reset, XTAL_CLK / 2, 20 MHz (TRM v1.4
        // §6.2.4.1: "By default, the CPU clock is sourced from XTAL_CLK with a divider
        // of 2, i.e. the CPU clock is 20 MHz"); after the bootloader, 80 MHz.
        let mut peripherals = Peripherals::new(&options, boot);
        if firmware.whole.is_some() {
            peripherals.set_idf();
        }
        let drives = peripherals.drives(0, 0, 0);
        peripherals.set_reset_levels(&drives);
        let cycle = peripherals.clocks.cycle();
        let mut sram = firmware.sram.clone();
        if boot == Boot::Bootloader {
            set_print_flags(&mut sram);
            if firmware.whole.is_some() {
                rom_idf::prepare(&mut sram, FLASH_BYTES as u32);
            }
        }
        let cpu_mhz = TICK_HZ / cycle / 1_000_000;
        let soc = Soc {
            sram,
            rtc: firmware.rtc.clone(),
            irom: Arc::clone(&firmware.irom),
            drom: Arc::clone(&firmware.drom),
            whole: firmware
                .whole
                .as_ref()
                .map(|w| Box::new(WholeFlash::new(w))),
            peripherals,
            csrs: start_csrs(boot),
            pc: hart.pc(),
            now: 0,
            touched: false,
        };
        Ok(Esp32c3 {
            hart,
            soc,
            now: 0,
            cycle,
            rom_ticks_per_us: cpu_mhz as u32,
            rom: Default::default(),
            firmware: Arc::new(firmware.clone()),
            boot,
            options,
            drives,
            changes: Vec::new(),
            mode: None,
            held: Some(Reset::CHIP),
            checked: 0,
            driver: driver::of(&firmware.driver),
            driver_returns: Default::default(),
            fast: true,
            fast_instructions: 0,
        })
    }

    /// The boot mode of the strapping pins: as latched, or before the first step as they
    /// read now.
    fn boot_mode(&self) -> BootMode {
        self.mode.unwrap_or_else(|| {
            let level = |n| self.soc.peripherals.pad_level(n, self.now);
            BootMode::of(level(9), level(8), level(3), level(2))
        })
    }

    /// Whether the chip waits in a download mode for ever instead of running the
    /// program: only after [`Boot::Bootloader`], since a bare start has no ROM before the
    /// program.
    fn downloading(&self) -> bool {
        self.boot == Boot::Bootloader && self.boot_mode() != BootMode::Spi
    }

    /// The chip's reset (power-on): latches the strapping pins and tells of a boot that
    /// does not run the program.
    fn chip_reset(&mut self) {
        let mode = self.boot_mode();
        self.mode = Some(mode);
        self.soc.peripherals.latch_strap(self.now);
        if self.boot == Boot::Bootloader
            && let Some((event, warning)) = mode.stop()
        {
            self.soc.peripherals.events.push((self.now, event.into()));
            self.soc.peripherals.tell(self.now, warning.into());
        }
    }

    /// Looks again at what the pads drive, after a register they depend on was written:
    /// each one that changed is a change at `now`.
    fn update_drives(&mut self) {
        self.update_drives_at(self.now);
    }

    /// Looks again at what the pads drive, if something they depend on changed: each one
    /// that changed is a change at `at`.
    fn update_drives_at(&mut self, at: Ticks) {
        if !std::mem::take(&mut self.soc.peripherals.pins_dirty) {
            return;
        }
        let (out, oen) = self.soc.csrs.gpio();
        let drives = self.soc.peripherals.drives(at, out, oen);
        for (pin, (new, old)) in drives.iter().zip(&mut self.drives).enumerate() {
            if new != old {
                *old = *new;
                self.changes.push(Change {
                    ticks: at,
                    pin,
                    drive: *new,
                });
            }
        }
    }

    /// Runs the timers' events due by `until`: a peripheral's output that changes, a
    /// UART's TXD, changes its pad at its own tick. Inside an instruction that wrote a
    /// register the pads depend on, they are looked at once, at its end (D4), with the
    /// peripherals' changes in it.
    pub(crate) fn advance(&mut self, until: Ticks) {
        let written = self.soc.peripherals.pins_dirty;
        while let Some(t) = self.soc.peripherals.advance(until, &mut self.soc.sram) {
            if !written {
                self.update_drives_at(t);
            }
        }
    }

    /// Of a wait of `cycles` from now, those up to the first reset that comes inside it, by
    /// EN, VDD or a watchdog: the chip then stops at the end of the cycle the reset falls
    /// in, as it does after an instruction. The events before it are run.
    pub(crate) fn wait_to_a_reset(&mut self, cycles: u64) -> u64 {
        let end = self.now.saturating_add(cycles.saturating_mul(self.cycle));
        let mut until = end;
        if let Some((t, _, _)) = self.power_reset(self.checked) {
            until = until.min(t);
        }
        self.advance(until.saturating_sub(1));
        if let Some((t, _)) = self.soc.peripherals.reset {
            until = until.min(t);
        }
        if until == end {
            return cycles;
        }
        (until - self.now).div_ceil(self.cycle).max(1)
    }

    /// Restarts the chip after `reset`, at the time now: the peripherals as its level
    /// says, the core at the program's entry from its reset state, the program's
    /// segments loaded again into the memory, which keeps the rest; after
    /// [`Boot::Bootloader`], what the ROM and the bootloader leave, again.
    fn restart(&mut self, reset: Reset) {
        self.radio_off();
        let (options, boot) = (self.options, self.boot);
        self.soc.peripherals.reset(self.now, reset, &options, boot);
        self.hart.reset(self.firmware.entry());
        if reset.level() == Level::Chip {
            // The memory is lost (§6.1.1) and the strapping pins are latched again.
            self.soc.sram = self.firmware.sram.clone();
            self.soc.rtc = self.firmware.rtc.clone();
            self.mode = None;
        } else {
            self.firmware
                .load_again(&mut self.soc.sram, &mut self.soc.rtc);
        }
        if boot == Boot::Bootloader {
            set_bootloader_pmp(&mut self.hart);
            self.hart.set_csr(csr::MSTATUS, MSTATUS_MIE);
            set_print_flags(&mut self.soc.sram);
        }
        if let (Some(flash), Some(whole)) = (&mut self.soc.whole, &self.firmware.whole) {
            flash.map(whole);
            self.hart.set_x(2, STACK);
            rom_idf::prepare(&mut self.soc.sram, FLASH_BYTES as u32);
        }
        self.rom = Default::default();
        self.cycle = self.soc.peripherals.clocks.cycle();
        self.rom_ticks_per_us = (TICK_HZ / self.cycle / 1_000_000) as u32;
        self.soc.csrs = start_csrs(boot);
        // The CPU's dedicated GPIO CSRs are reset with it.
        self.soc.peripherals.pins_dirty = true;
    }

    /// The core.
    pub fn hart(&self) -> &Hart {
        &self.hart
    }

    /// The core, to change: for tests, and for a debugger.
    pub fn hart_mut(&mut self) -> &mut Hart {
        &mut self.hart
    }

    /// The time it has run to, in ticks of [`TICK_HZ`].
    pub fn now(&self) -> Ticks {
        self.now
    }

    /// The CPU's clock frequency.
    pub fn cpu_hz(&self) -> u64 {
        TICK_HZ / self.cycle
    }

    /// Ticks a CPU cycle.
    pub fn cycle_ticks(&self) -> Ticks {
        self.cycle
    }

    /// A byte of memory (SRAM1 on either bus, RTC FAST memory, the flash image), without
    /// side effects; `None` elsewhere.
    pub fn peek(&self, address: u32) -> Option<u8> {
        self.soc.peek(address)
    }

    /// Writes bytes of RAM (SRAM1 on either bus, RTC FAST memory) directly, without
    /// side effects: for tests and a debugger.
    ///
    /// # Panics
    ///
    /// If a byte falls outside RAM.
    pub fn poke(&mut self, address: u32, bytes: &[u8]) {
        for (k, b) in bytes.iter().enumerate() {
            let at = address.wrapping_add(k as u32);
            assert!(self.soc.poke(at, *b), "0x{at:08x} is not RAM");
        }
    }

    /// Reads a word through the data bus now, as a debugger would, with the read's effects;
    /// `None` where the bus gives none.
    pub fn load_word(&mut self, address: u32) -> Option<u32> {
        self.soc.now = self.now;
        self.soc.load(address, simf_riscv::Width::Word).ok()
    }

    /// Writes a word through the data bus now, as a debugger would: to RAM, or to a
    /// peripheral's register with its effects (a pad that changes changes now). False
    /// where the data bus takes no word: nothing is written.
    pub fn store_word(&mut self, address: u32, value: u32) -> bool {
        self.soc.now = self.now;
        if self
            .soc
            .store(address, simf_riscv::Width::Word, value)
            .is_err()
        {
            return false;
        }
        self.soc.peripherals.instruction_ended(self.now);
        self.update_drives();
        true
    }

    /// The program that runs.
    pub fn firmware(&self) -> &Firmware {
        &self.firmware
    }

    /// Runs one step: the instruction at the program counter (or an interrupt, or a
    /// wait), or, at a ROM function's address, SimF's version of that function. Time
    /// advances by its cycles.
    pub fn step(&mut self) -> Result<Step, Esp32c3Error> {
        if !self.powered() {
            return Ok(Step {
                cycles: 0,
                kind: StepKind::Waiting,
                class: Class::default(),
            });
        }
        if self.mode.is_none() {
            self.chip_reset();
        }
        if self.downloading() {
            // Nothing runs: SimF does not model the ROM's loader. The pads' levels given
            // so far are read by nothing: forgotten, so they do not pile up.
            self.soc.peripherals.settle_inputs(self.now);
            return Ok(Step {
                cycles: 0,
                kind: StepKind::Waiting,
                class: Class::default(),
            });
        }
        self.soc.now = self.now;
        // The timers' events due by now, before the core looks for an interrupt.
        self.advance(self.now);
        // A reset started restarts the chip, which then runs its first step.
        if let Some((_, reset)) = self.soc.peripherals.reset {
            self.restart(reset);
            self.update_drives();
        }
        // In light sleep the core runs nothing until a wake-up source ends it.
        if self.soc.peripherals.asleep() {
            return Ok(Step {
                cycles: 0,
                kind: StepKind::Waiting,
                class: Class::default(),
            });
        }
        let pc = self.hart.pc();
        self.soc.pc = pc;
        let (step, cycles) = if map::ROM_IBUS.contains(pc) || self.at_driver(pc) {
            self.call(pc)?
        } else {
            let step = self.hart.step(&mut self.soc).map_err(|e| *e)?;
            // After the bootloader, an interrupt while mtvec holds its reset value
            // would go where the ROM's and the bootloader's vector is on a board: SimF
            // has neither, so the run stops (10c2's R1).
            if let StepKind::Interrupt(n) = step.kind
                && self.boot == Boot::Bootloader
                && self.hart.csr(csr::MTVEC) == Some(MTVEC_AT_RESET)
            {
                return Err(Esp32c3Error::InterruptWithoutVector {
                    pc,
                    interrupt: n,
                    sources: self.soc.peripherals.sources_of(n),
                });
            }
            (step, u64::from(step.cycles))
        };
        self.now = self.now.saturating_add(cycles.saturating_mul(self.cycle));
        self.soc.csrs.count_step(&step, cycles);
        self.instruction_ended();
        Ok(step)
    }

    /// Runs the function SimF has at `pc`, the radio driver's or the ROM's. Either runs
    /// whole: an interrupt waits until it returns.
    #[inline(never)]
    fn call(&mut self, pc: u32) -> Result<(Step, u64), Esp32c3Error> {
        match self.driver_step(pc) {
            Some(step) => step,
            None => rom::call(self, pc),
        }
    }

    /// What follows an instruction (or several that touched nothing but the core and
    /// memory until the last), which ended now.
    pub(crate) fn instruction_ended(&mut self) {
        // The events inside the instruction, at their ticks; then what a store or a CSR
        // write changes, at the instruction's end.
        self.advance(self.now.saturating_sub(1));
        if self.soc.peripherals.pins_dirty {
            self.soc.peripherals.instruction_ended(self.now);
        }
        self.update_drives();
        // A write to SYSTEM's clock registers changes the rate from the next step on.
        if let Some(cycle) = self.soc.peripherals.new_cycle.take() {
            self.cycle = cycle;
            self.advance(self.now);
            self.soc.peripherals.clock_applied(self.now);
        }
    }

    /// Whether the chip runs its program: its reset is done, and not into a download
    /// mode.
    pub(crate) fn running(&self) -> bool {
        self.held.is_none() && self.mode.is_some() && !self.downloading()
    }

    /// Pushes the bytes `port` sent since the last call.
    pub fn take_serial(&mut self, port: Serial, out: &mut Vec<u8>) {
        match port {
            Serial::Uart0 => self.soc.peripherals.take_serial(0, out),
            Serial::Uart1 => self.soc.peripherals.take_serial(1, out),
            Serial::UsbSerialJtag => out.append(&mut self.soc.peripherals.usb_out),
        }
    }

    /// On its own, the voltages the ADCs read: `source` gives GPIO0–5's, against the chip's
    /// GND, at a tick, which a conversion asks for at its end. Without one it reads 0 V.
    pub fn set_analog_source(
        &mut self,
        source: impl Fn(Ticks) -> [f64; 6] + Send + Sync + 'static,
    ) {
        self.soc
            .peripherals
            .set_adc_inputs(adc::Inputs::Source(std::sync::Arc::new(source)));
    }

    /// In a circuit: the ADCs' samples come from it. A conversion's end is then an instant
    /// whose voltages the chip asks for ([`Mcu::sample_needed`]): it runs no instruction
    /// from there until it has them ([`Mcu::set_sample`], [`electrical::wiring`]'s
    /// analog nodes).
    ///
    /// [`electrical::wiring`]: crate::electrical::wiring
    pub fn sample_from_circuit(&mut self) {
        self.soc.peripherals.set_adc_inputs(adc::Inputs::Circuit);
    }

    /// The bytes waiting in `port`'s TX FIFO, not sent yet, oldest first: what a debugger
    /// would see in it (none for the USB-Serial-JTAG, whose host reads at once).
    pub fn serial_pending(&self, port: Serial) -> Vec<u8> {
        match port {
            Serial::Uart0 => self.soc.peripherals.uart_pending(0),
            Serial::Uart1 => self.soc.peripherals.uart_pending(1),
            Serial::UsbSerialJtag => Vec::new(),
        }
    }

    /// When the core in WFI must look again: when an interrupt becomes due, which wakes
    /// it, counting those the timers' events will raise, when a peripheral's output
    /// changes, or when EN or VDD resets the chip.
    fn wake(&self) -> Option<Ticks> {
        let power = self.power_event();
        if self.held.is_some() || self.downloading() {
            return power;
        }
        [self.soc.peripherals.next_wake(), power, self.sample_due()]
            .into_iter()
            .flatten()
            .min()
    }

    /// The ADC's sample the circuit must give before the chip runs on past it.
    pub(crate) fn sample_due(&self) -> Option<Ticks> {
        self.soc.peripherals.sample_needed()
    }

    /// Held, when EN and VDD let the chip go; running, when one of them resets it.
    fn power_event(&self) -> Option<Ticks> {
        match self.held {
            Some(_) => self.soc.peripherals.power().release(self.now),
            None => self.power_reset(self.checked).map(|(t, _, _)| t),
        }
    }

    /// The first reset by EN or VDD at or after `from`, while running: when, which, and
    /// its event's name. EN low for tRST is a chip reset; VDD below 2.7 V resets as
    /// BROWN_OUT says now, if it does.
    fn power_reset(&self, from: Ticks) -> Option<(Ticks, Reset, &'static str)> {
        let power = self.soc.peripherals.power();
        let en = power
            .en_reset(from)
            .map(|t| (t, Reset::CHIP, "chip reset, EN low"));
        let vdd = self.soc.peripherals.brown_out_reset().and_then(|reset| {
            let name = if reset == Reset::CHIP {
                "brown-out chip reset"
            } else {
                "brown-out system reset"
            };
            power.vdd_drop(from).map(|t| (t, reset, name))
        });
        match (en, vdd) {
            (Some(a), Some(b)) => Some(if b.0 < a.0 { b } else { a }),
            (a, b) => a.or(b),
        }
    }

    /// Carries out EN's and VDD's resets and releases due by now: whether the chip runs.
    /// A reset holds it at the end of the instruction it fell in, with its pads in their
    /// reset state, until EN and VDD are both up; there it restarts, its first
    /// instruction at the release (10d plan, D10).
    fn powered(&mut self) -> bool {
        if let Some(reset) = self.held {
            let power = self.soc.peripherals.power();
            if !power.up(self.now) {
                self.soc.peripherals.settle_inputs(self.now);
                // Held, EN's reset is looked for from `checked` at the release.
                self.soc.peripherals.prune_power(self.checked.min(self.now));
                return false;
            }
            // EN low long enough while held makes any reset a chip reset.
            let reset = if power.en_reset(self.checked).is_some_and(|t| t <= self.now) {
                Reset::CHIP
            } else {
                reset
            };
            self.held = None;
            // Released at power-on from tick 0, the chip is as made.
            if self.now > 0 {
                self.restart(reset);
                self.update_drives();
            }
            self.checked = self.now;
        }
        if let Some((at, reset, name)) = self.power_reset(self.checked)
            && at <= self.now
        {
            self.hold(reset, name);
            return false;
        }
        if self.soc.peripherals.brown_out_reset().is_none()
            && self
                .soc
                .peripherals
                .power()
                .vdd_drop(self.checked)
                .is_some_and(|t| t <= self.now)
        {
            self.soc.peripherals.tell(
                self.now,
                "VDD fell below 2.7 V, the brown-out detector's level, with no brown-out \
                 reset enabled in RTC_CNTL_BROWN_OUT_REG: SimF runs the chip on, as above 2.7 V"
                    .into(),
            );
        }
        self.checked = self.now + 1;
        self.soc.peripherals.prune_power(self.now);
        true
    }

    /// Holds the chip in reset from now, by `reset`, told of as `name`: its pads drive
    /// their reset state.
    fn hold(&mut self, reset: Reset, name: &str) {
        self.held = Some(reset);
        self.radio_off();
        self.checked = self.now + 1;
        self.soc.peripherals.events.push((
            self.now,
            format!("reset: {name} (cause 0x{:02x})", reset.cause()),
        ));
        let drives = Peripherals::new(&self.options, self.boot).drives(self.now, 0, 0);
        for (pin, (new, old)) in drives.iter().zip(&mut self.drives).enumerate() {
            if new != old {
                *old = *new;
                self.changes.push(Change {
                    ticks: self.now,
                    pin,
                    drive: *new,
                });
            }
        }
    }

    pub(crate) fn hart_and_soc(&mut self) -> (&mut Hart, &mut crate::soc::Soc) {
        (&mut self.hart, &mut self.soc)
    }
}

/// The ROM's flags for printing (esp-rom-sys's esp32c3.rom.ld), to USB-Serial-JTAG and
/// to UART0: both set, as Espressif's ROM leaves them.
fn set_print_flags(sram: &mut crate::memory::Paged) {
    for flag in [G_USB_PRINT, G_UART_PRINT] {
        let offset = map::SRAM1_DBUS.offset(flag).expect("in DRAM");
        sram.set_byte(offset, 1);
    }
}

fn set_bootloader_pmp(hart: &mut Hart) {
    let mut cfg = [0u8; 16];
    for (n, (top, perms)) in BOOTLOADER_PMP.iter().enumerate() {
        hart.set_csr(csr::PMPADDR0 + n as u16, top >> 2);
        cfg[n] = PMP_L | PMP_TOR | perms;
    }
    hart.set_csr(csr::PMPADDR0 + 15, 0xFFFF_FFFF >> 2);
    cfg[15] = PMP_L | PMP_NA4;
    for i in 0..4 {
        let word = u32::from_le_bytes([cfg[4 * i], cfg[4 * i + 1], cfg[4 * i + 2], cfg[4 * i + 3]]);
        hart.set_csr(csr::PMPCFG0 + i as u16, word);
    }
}

impl Mcu for Esp32c3 {
    type Error = Esp32c3Error;

    fn tick(&self) -> f64 {
        1.0 / TICK_HZ as f64
    }

    /// 160 MHz, the fastest CPU clock.
    fn cycle(&self) -> Ticks {
        TICK_HZ / 160_000_000
    }

    /// GPIO0 to GPIO21, then [`EN`].
    fn pins(&self) -> usize {
        PINS
    }

    /// The pads' levels, GPIO0 to GPIO21, then EN's, then VDD's against 2.7 V
    /// ([`VDD_INPUT`]).
    fn inputs(&self) -> usize {
        INPUTS
    }

    fn now(&self) -> Ticks {
        self.now
    }

    fn earliest_input(&self) -> Ticks {
        self.now
    }

    /// Held by EN or VDD; the chip's other resets do not hold it.
    fn in_reset(&self) -> bool {
        self.held.is_some()
    }

    /// While it waits in WFI: when an interrupt becomes due (which wakes it), if one will;
    /// in a download mode, never; either way, or held in reset, when EN or VDD resets or
    /// releases it.
    fn next_step(&self) -> Option<Ticks> {
        if self.held.is_some() {
            let release = self.soc.peripherals.power().release(self.now)?;
            // A board that latches a download mode there waits for EN's next reset.
            let latches = self.held == Some(Reset::CHIP) || self.mode.is_none();
            let level = |n| self.soc.peripherals.pad_level(n, release);
            let mode = match self.mode {
                Some(mode) if !latches => mode,
                _ => BootMode::of(level(9), level(8), level(3), level(2)),
            };
            if self.boot == Boot::Bootloader && mode != BootMode::Spi {
                return self.power_reset(release).map(|(t, _, _)| t);
            }
            return Some(release);
        }
        if self.downloading() {
            return self.power_event().map(|t| t.max(self.now));
        }
        // Stopped at a sample it does not have: that instant is its next step.
        if let Some(s) = self.sample_due().filter(|&s| s <= self.now) {
            return Some(s);
        }
        if !self.hart.waiting() && !self.soc.peripherals.asleep() {
            return Some(self.now);
        }
        self.wake().map(|t| t.max(self.now))
    }

    fn run(&mut self, until: Ticks) -> Result<(), Esp32c3Error> {
        while self.now < until {
            if self.held.is_some() {
                // To the release exactly, if it comes by `until`.
                match self.soc.peripherals.power().release(self.now) {
                    Some(t) if t < until => self.now = t,
                    _ => {
                        self.now = until;
                        self.soc.peripherals.settle_inputs(until);
                        self.soc.peripherals.prune_power(self.checked.min(until));
                        return Ok(());
                    }
                }
            }
            if self.sample_due().is_some_and(|s| s <= self.now) {
                return Ok(());
            }
            let changes = self.changes.len();
            if self.fast && self.run_fast(until)? {
                if self.changes.len() > changes {
                    return Ok(());
                }
                continue;
            }
            let step = self.step()?;
            if self.changes.len() > changes {
                return Ok(());
            }
            if self.held.is_some() {
                continue;
            }
            if step.kind == StepKind::Waiting {
                // Time passes to the first CPU cycle at or after `until`, or at or after
                // the wake-up, if that is sooner.
                let to = self.wake().map_or(until, |w| w.clamp(self.now, until));
                let cycles = (to - self.now).div_ceil(self.cycle).max(1);
                self.now = self.now.saturating_add(cycles.saturating_mul(self.cycle));
                // A core in light sleep has no clock: it counts no idle cycles.
                if !self.soc.peripherals.asleep() {
                    self.soc.csrs.count_idle(cycles);
                }
                // A peripheral's output that changed meanwhile, at its tick (in a download
                // mode nothing runs).
                if !self.downloading() {
                    self.advance(self.now);
                    if self.changes.len() > changes {
                        return Ok(());
                    }
                }
            }
        }
        Ok(())
    }

    fn set_initial_input(&mut self, input: usize, high: bool) {
        match input {
            EN | VDD_INPUT => {
                let vdd = input == VDD_INPUT;
                self.soc.peripherals.set_initial_power(vdd, high);
            }
            _ => self.soc.peripherals.set_initial_input(input, high),
        }
    }

    fn set_input(&mut self, input: usize, high: bool, at: Ticks) {
        match input {
            EN | VDD_INPUT => self.soc.peripherals.set_power(input == VDD_INPUT, high, at),
            _ => self.soc.peripherals.set_input(input, high, at),
        }
    }

    /// The USB Serial/JTAG controller, with a computer on it. A UART receives by its pin.
    fn takes_bytes(&self, port: &str) -> Result<(), String> {
        if port != SERIAL_LINES[0] {
            return Err(format!("{port} receives by its pin, not from a computer"));
        }
        if !self.soc.peripherals.usb_connected() {
            return Err("no computer is connected to its USB port".to_string());
        }
        Ok(())
    }

    fn send_bytes(&mut self, port: &str, bytes: &[u8], at: Ticks) {
        if self.takes_bytes(port).is_ok() {
            self.soc.peripherals.usb_typed(bytes, at);
        }
    }

    /// Wi-Fi, if the program has its driver.
    fn takes_network(&self) -> Result<(), String> {
        self.has_radio()
    }

    fn send_network(&mut self, input: &NetworkInput, at: Ticks) {
        self.network_input(input.clone(), at);
    }

    fn take_network(&mut self, out: &mut Vec<(Ticks, NetworkOutput)>) {
        self.network_output(out);
    }

    fn take_changes(&mut self, out: &mut Vec<Change>) {
        out.append(&mut self.changes);
    }

    /// The end of an ADC conversion in a circuit ([`Esp32c3::sample_from_circuit`]).
    fn sample_needed(&self) -> Option<Ticks> {
        self.sample_due()
    }

    /// GPIO0–5's voltages and the chip's GND's, at the instant asked for.
    fn set_sample(&mut self, at: Ticks, volts: &[f64]) {
        self.soc.peripherals.set_sample(at, volts);
    }

    fn take_warnings(&mut self, out: &mut Vec<(Ticks, String)>) {
        out.append(&mut self.soc.peripherals.warnings);
    }

    fn take_events(&mut self, out: &mut Vec<(Ticks, String)>) {
        out.append(&mut self.soc.peripherals.events);
    }

    /// EN is an input with no pull (the datasheet names no internal pull on CHIP_EN).
    fn drive(&self, pin: usize) -> Drive {
        match pin {
            EN => Drive::Input { pull_up: false },
            _ => self.drives[pin],
        }
    }
}
