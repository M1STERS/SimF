//! SimF's versions of the ROM functions programs call (Phase 10 Q1: SimF ships none of
//! Espressif's ROM). When the core reaches one's address, SimF runs it in one step:
//! arguments from a0–a3, the result to a0 (and a1), back to ra. Its loads and stores are
//! checked by the PMP as the core's are, in the caller's mode; a fault stops the run,
//! naming the function (on a board the ROM's code would trap there). They reach SRAM1
//! and the flash image through the instruction bus too, which takes the program's own
//! data accesses as aligned words only. It runs whole: an interrupt waits until it
//! returns. Not checked, as no ROM code runs: the triggers (a watchpoint does not see a
//! ROM function's stores) and the PMP's execute permission for the ROM.
//!
//! **Its time** is an assumption, as the TRM gives no instruction timing (O5): 8 cycles
//! for the call and return, plus, for the memory functions, 2 cycles per word (or part
//! of one) copied or compared and 1 per word set; 12 for a 64-bit multiply, 72 for a
//! 64-bit division. `ets_delay_us` is the exception: it lasts n times the ticks per
//! microsecond the program last gave `ets_update_cpu_frequency` CPU cycles (as the ROM's
//! loop counts them), with no call cost: n µs while that rate is the CPU's clock. A
//! delay of 0 still takes a cycle. A reset (EN's, VDD's or a watchdog's) ends the
//! functions' waits where it comes: `ets_delay_us`, `uart_tx_flush`, and
//! `uart_tx_one_char` while UART0's FIFO is full.

use simf_riscv::{Bus, Class, Fault, Hart, Step, StepKind, Width};

use crate::chip::Esp32c3;
use crate::error::Esp32c3Error;
use crate::map;
use crate::soc::Soc;

const MEMSET: u32 = 0x4000_0354;
const MEMCPY: u32 = 0x4000_0358;
const MEMMOVE: u32 = 0x4000_035c;
const MEMCMP: u32 = 0x4000_0360;
const DIVDI3: u32 = 0x4000_07b4;
const MODDI3: u32 = 0x4000_083c;
const MULDI3: u32 = 0x4000_084c;
const UDIVDI3: u32 = 0x4000_08ac;
const UMODDI3: u32 = 0x4000_08bc;
const ETS_DELAY_US: u32 = 0x4000_0050;
const ETS_GET_CPU_FREQUENCY: u32 = 0x4000_0584;
const ETS_UPDATE_CPU_FREQUENCY: u32 = 0x4000_0588;
const RTC_GET_RESET_REASON: u32 = 0x4000_0018;
const UART_TX_ONE_CHAR: u32 = 0x4000_0068;
const UART_TX_FLUSH: u32 = 0x4000_0080;
const ETS_GET_PRINTF_CHANNEL: u32 = 0x4000_058c;
const ROM_I2C_READ_REG: u32 = 0x4000_1954;
const ROM_I2C_WRITE_REG: u32 = 0x4000_195c;
const SOFTWARE_RESET: u32 = 0x4000_0090;
const SOFTWARE_RESET_CPU: u32 = 0x4000_0094;

/// RTC_CNTL_OPTIONS0_REG's bytes that hold SW_SYS_RST (bit 31) and SW_PROCPU_RST (bit 5).
const OPTIONS0_SW_SYS_RST: (u32, u8) = (0x6000_8003, 0x80);
const OPTIONS0_SW_PROCPU_RST: (u32, u8) = (0x6000_8000, 0x20);

/// The functions SimF has, by name and address: the ESP32-C3's ROM (ECO3, revision v0.3
/// on) as esp-rom-sys 0.1.5's linker scripts give it (`ld/esp32c3/rom/`).
const FUNCTIONS: &[(&str, u32)] = &[
    ("memset", MEMSET),
    ("memcpy", MEMCPY),
    ("memmove", MEMMOVE),
    ("memcmp", MEMCMP),
    ("__divdi3", DIVDI3),
    ("__moddi3", MODDI3),
    ("__muldi3", MULDI3),
    ("__udivdi3", UDIVDI3),
    ("__umoddi3", UMODDI3),
    ("ets_delay_us", ETS_DELAY_US),
    ("ets_get_cpu_frequency", ETS_GET_CPU_FREQUENCY),
    ("ets_update_cpu_frequency", ETS_UPDATE_CPU_FREQUENCY),
    ("rtc_get_reset_reason", RTC_GET_RESET_REASON),
    ("software_reset", SOFTWARE_RESET),
    ("software_reset_cpu", SOFTWARE_RESET_CPU),
    ("uart_tx_one_char", UART_TX_ONE_CHAR),
    ("uart_tx_flush", UART_TX_FLUSH),
    ("ets_get_printf_channel", ETS_GET_PRINTF_CHANNEL),
    ("rom_i2c_readReg", ROM_I2C_READ_REG),
    ("rom_i2c_writeReg", ROM_I2C_WRITE_REG),
];

/// The ROM functions SimF has: name and address.
pub fn rom_functions() -> &'static [(&'static str, u32)] {
    FUNCTIONS
}

/// Cycles of a call and return.
const CALL: u64 = 8;
const MULTIPLY: u64 = 12;
const DIVIDE: u64 = 72;

const A0: usize = 10;
const A1: usize = 11;
const A2: usize = 12;
const A3: usize = 13;

/// Bytes through the bus, checked by the PMP, on behalf of `function`.
struct Memory<'a> {
    hart: &'a Hart,
    soc: &'a mut Soc,
    function: &'static str,
}

impl Memory<'_> {
    fn fault(&self, address: u32, write: bool) -> Esp32c3Error {
        Esp32c3Error::RomFault {
            function: self.function,
            address,
            write,
        }
    }

    fn read(&mut self, address: u32) -> Result<u8, Esp32c3Error> {
        if !self.hart.data_allowed(address, 1, false) {
            return Err(self.fault(address, false));
        }
        // The instruction bus takes the program's data accesses as aligned words only;
        // the ROM's own accesses through it (SRAM1, the flash image) are taken as its
        // code would make them (an assumption: SimF does not run the ROM's code).
        if map::SRAM1_IBUS.contains(address) || map::IROM.contains(address) {
            return self.soc.peek(address).ok_or(self.fault(address, false));
        }
        match self.soc.load(address, Width::Byte) {
            Ok(v) => Ok(v as u8),
            Err(Fault::Access) => Err(self.fault(address, false)),
            Err(Fault::Stop(e)) => Err(*e),
        }
    }

    fn write(&mut self, address: u32, value: u8) -> Result<(), Esp32c3Error> {
        if !self.hart.data_allowed(address, 1, true) {
            return Err(self.fault(address, true));
        }
        if map::SRAM1_IBUS.contains(address) {
            self.soc.poke(address, value);
            return Ok(());
        }
        match self.soc.store(address, Width::Byte, u32::from(value)) {
            Ok(()) => Ok(()),
            Err(Fault::Access) => Err(self.fault(address, true)),
            Err(Fault::Stop(e)) => Err(*e),
        }
    }

    fn read_all(&mut self, from: u32, n: u32) -> Result<Vec<u8>, Esp32c3Error> {
        (0..n).map(|k| self.read(from.wrapping_add(k))).collect()
    }

    fn write_all(&mut self, to: u32, bytes: &[u8]) -> Result<(), Esp32c3Error> {
        for (k, b) in bytes.iter().enumerate() {
            self.write(to.wrapping_add(k as u32), *b)?;
        }
        Ok(())
    }
}

/// Words (or parts of one) in `n` bytes.
fn words(n: u32) -> u64 {
    u64::from(n.div_ceil(4))
}

/// Runs the ROM function at `pc`, or stops naming it. Returns the step and its cycles
/// (a long `ets_delay_us` may exceed what a step's `u32` holds).
pub(crate) fn call(chip: &mut Esp32c3, pc: u32) -> Result<(Step, u64), Esp32c3Error> {
    let Some(&(function, _)) = FUNCTIONS.iter().find(|(_, a)| *a == pc) else {
        if let Some(result) = crate::rom_idf::call(chip, pc) {
            return result.map(|cycles| retired(cycles.max(1)));
        }
        if !chip.firmware().has_symbols() {
            return Err(Esp32c3Error::NoSymbols { pc });
        }
        return Err(Esp32c3Error::RomFunction {
            pc,
            name: chip.firmware().rom_name(pc).map(str::to_string),
        });
    };
    let ticks_per_us = chip.rom_ticks_per_us;
    let (cycle, start) = (chip.cycle_ticks(), chip.now());
    // uart_tx_one_char waits while UART0's TX FIFO is full: the events up to the write
    // run first, so that the FIFO has room then.
    let mut wait = 0;
    if pc == UART_TX_ONE_CHAR {
        let room = chip.hart_and_soc().1.peripherals.uart_room(0, start);
        if room > start {
            wait = (room - start).div_ceil(cycle);
            let until = chip.wait_to_a_reset(wait);
            if until < wait {
                // The reset comes first: the byte is never written.
                return Ok(retired(until));
            }
            chip.advance(start + wait * cycle);
        }
    }
    let (hart, soc) = chip.hart_and_soc();
    let arg = |r: usize| hart.x(r);
    let (a0, a1, a2, a3) = (arg(A0), arg(A1), arg(A2), arg(A3));
    let wide = |lo: usize| u64::from(hart.x(lo)) | u64::from(hart.x(lo + 1)) << 32;
    let (x, y) = (wide(A0), wide(A2));
    // (a0, a1) after the call; None leaves the register as it was.
    let mut result: (Option<u32>, Option<u32>) = (None, None);
    let mut set_ticks = None;
    let mut memory = Memory {
        hart,
        soc,
        function,
    };
    let cycles = match pc {
        MEMSET => {
            // Byte by byte, with no buffer: a length of -1 faults at the end of memory.
            for k in 0..a2 {
                memory.write(a0.wrapping_add(k), a1 as u8)?;
            }
            result.0 = Some(a0);
            CALL + words(a2)
        }
        MEMCPY | MEMMOVE => {
            // The source is read whole before anything is written, so an overlap
            // copies as memmove must (memcpy's overlap is undefined).
            let bytes = memory.read_all(a1, a2)?;
            memory.write_all(a0, &bytes)?;
            result.0 = Some(a0);
            CALL + 2 * words(a2)
        }
        MEMCMP => {
            // newlib's: the difference of the first unequal bytes, as unsigned chars.
            let mut diff = 0i32;
            let mut compared = 0;
            for k in 0..a2 {
                let p = memory.read(a0.wrapping_add(k))?;
                let q = memory.read(a1.wrapping_add(k))?;
                compared = k + 1;
                if p != q {
                    diff = i32::from(p) - i32::from(q);
                    break;
                }
            }
            result.0 = Some(diff as u32);
            CALL + 2 * words(compared)
        }
        // RV32M's results for division by zero and overflow, extended to 64 bits (C
        // leaves them undefined).
        UDIVDI3 => {
            result = split(x.checked_div(y).unwrap_or(u64::MAX));
            CALL + DIVIDE
        }
        UMODDI3 => {
            result = split(x.checked_rem(y).unwrap_or(x));
            CALL + DIVIDE
        }
        DIVDI3 => {
            let (x, y) = (x as i64, y as i64);
            let q = if y == 0 { -1 } else { x.wrapping_div(y) };
            result = split(q as u64);
            CALL + DIVIDE
        }
        MODDI3 => {
            let (x, y) = (x as i64, y as i64);
            let r = if y == 0 { x } else { x.wrapping_rem(y) };
            result = split(r as u64);
            CALL + DIVIDE
        }
        MULDI3 => {
            result = split(x.wrapping_mul(y));
            CALL + MULTIPLY
        }
        // At least a cycle: a delay of nothing still passes time.
        ETS_DELAY_US => (u64::from(a0) * u64::from(ticks_per_us)).max(1),
        ETS_GET_CPU_FREQUENCY => {
            result.0 = Some(ticks_per_us);
            CALL
        }
        ETS_UPDATE_CPU_FREQUENCY => {
            set_ticks = Some(a0);
            CALL
        }
        // The cause of the last reset, whichever CPU is asked of (the chip has one).
        RTC_GET_RESET_REASON => {
            result.0 = Some(u32::from(memory.soc.peripherals.reset_cause()));
            CALL
        }
        // As the ROM's code does, through RTC_CNTL_OPTIONS0_REG: the reset starts, and
        // the chip restarts at its next step (the function never returns on a board).
        // The CPU number is not looked at: the chip has one.
        SOFTWARE_RESET | SOFTWARE_RESET_CPU => {
            let (address, bit) = if pc == SOFTWARE_RESET {
                OPTIONS0_SW_SYS_RST
            } else {
                OPTIONS0_SW_PROCPU_RST
            };
            let old = memory.read(address)?;
            memory.write(address, old | bit)?;
            CALL
        }
        UART_TX_ONE_CHAR => {
            // To the printf channel, UART0 (see ETS_GET_PRINTF_CHANNEL), through its FIFO
            // as the ROM's code would write it, once it has room; it returns OK.
            memory.soc.now = start + wait * cycle;
            let written = memory.write(crate::peripherals::UART0_FIFO, a0 as u8);
            memory.soc.now = start;
            written?;
            result.0 = Some(0);
            CALL + wait
        }
        // Waits until UART0 or UART1 (channel 0 or 1) has sent its bytes; the other
        // channels (USB-Serial-JTAG's is 3) have nothing to wait for in SimF.
        UART_TX_FLUSH => {
            let sent = match a0 {
                0 | 1 => memory.soc.peripherals.uart_sent_by(a0 as usize, start),
                _ => start,
            };
            CALL + (sent - start).div_ceil(cycle)
        }
        // Channel 0, UART0.
        ETS_GET_PRINTF_CHANNEL => {
            result.0 = Some(0);
            CALL
        }
        // The analog registers behind the internal I2C master (the BBPLL, the SAR ADC's
        // calibration...): uint8_t arguments, a byte each, keeping what was written (0 at
        // first). Their effects are not modeled: the CPU's clock is what SYSTEM's
        // registers select.
        ROM_I2C_READ_REG => {
            let key = (a0 as u8, a1 as u8, a2 as u8);
            let value = memory
                .soc
                .peripherals
                .analog
                .get(&key)
                .copied()
                .unwrap_or(0);
            result.0 = Some(u32::from(value));
            CALL
        }
        ROM_I2C_WRITE_REG => {
            let key = (a0 as u8, a1 as u8, a2 as u8);
            memory.soc.peripherals.analog.insert(key, a3 as u8);
            CALL
        }
        _ => unreachable!("every function of the table runs"),
    };
    let (hart, _) = chip.hart_and_soc();
    if let Some(v) = result.0 {
        hart.set_x(A0, v);
    }
    if let Some(v) = result.1 {
        hart.set_x(A1, v);
    }
    let ra = hart.x(1);
    hart.set_pc(ra);
    if let Some(t) = set_ticks {
        chip.rom_ticks_per_us = t;
    }
    let cycles = if matches!(pc, ETS_DELAY_US | UART_TX_FLUSH) {
        chip.wait_to_a_reset(cycles)
    } else {
        cycles
    };
    Ok(retired(cycles))
}

/// A step of `cycles`, and them whole.
fn retired(cycles: u64) -> (Step, u64) {
    let step = Step {
        cycles: u32::try_from(cycles).unwrap_or(u32::MAX),
        kind: StepKind::Retired,
        class: Class::default(),
    };
    (step, cycles)
}

/// A 64-bit result in (a0, a1).
fn split(v: u64) -> (Option<u32>, Option<u32>) {
    (Some(v as u32), Some((v >> 32) as u32))
}
