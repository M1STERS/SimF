//! SimF's versions of the ROM functions programs call: SimF has none of Espressif's ROM.
//! When a core reaches one's address, SimF runs it in one step.
//!
//! The arguments and the result are in the registers the windowed calling convention gives
//! them: before the function's ENTRY they are the caller's a10 on after a CALL8, by
//! PS.CALLINC.

use std::collections::HashMap;
use std::sync::LazyLock;

use simf_xtensa::Cpu;

use crate::chip::{Esp32, TICK_HZ};
use crate::error::Esp32Error;
use crate::peripherals::{Flash, mux_offset};
use crate::soc::{FlashMap, Soc};

/// A function's way to do its work: it reads its arguments from the call and returns the
/// cycles it takes.
type Function = fn(&mut Call) -> Result<u64, Box<Esp32Error>>;

/// The functions SimF has, by name and address: the ESP32's ROM as ESP-IDF v5.5's linker
/// scripts give it (`components/esp_rom/esp32/ld`).
const FUNCTIONS: &[(&str, u32, Function)] = &[
    ("rom_i2c_readReg", 0x4000_4148, |c| {
        let key = (c.arg(0) as u8, c.arg(1) as u8, c.arg(2) as u8);
        let v = c.chip.analog.get(&key).copied().unwrap_or(0);
        c.give(v.into())
    }),
    ("rom_i2c_writeReg", 0x4000_41a4, |c| {
        let key = (c.arg(0) as u8, c.arg(1) as u8, c.arg(2) as u8);
        let v = c.arg(3) as u8;
        c.chip.analog.insert(key, v);
        c.done()
    }),
    // (block, host, register, high bit, low bit)
    ("rom_i2c_readReg_Mask", 0x4000_41c0, |c| {
        let key = (c.arg(0) as u8, c.arg(1) as u8, c.arg(2) as u8);
        let (high, low) = (c.arg(3) & 7, c.arg(4) & 7);
        let v = c.chip.analog.get(&key).copied().unwrap_or(0);
        c.give(u32::from(v) >> low & ((2 << (high - low.min(high))) - 1))
    }),
    ("rom_i2c_writeReg_Mask", 0x4000_41fc, |c| {
        let key = (c.arg(0) as u8, c.arg(1) as u8, c.arg(2) as u8);
        let (high, low, v) = (c.arg(3) & 7, c.arg(4) & 7, c.arg(5));
        let mask = ((2 << (high - low.min(high))) - 1) << low;
        let old = u32::from(c.chip.analog.get(&key).copied().unwrap_or(0));
        let new = old & !mask | v << low & mask;
        c.chip.analog.insert(key, new as u8);
        c.done()
    }),
    // (core, source, interrupt)
    ("intr_matrix_set", 0x4000_681c, |c| {
        let base = if c.arg(0) == 0 {
            0x3ff0_0104
        } else {
            0x3ff0_0218
        };
        let (source, interrupt) = (c.arg(1), c.arg(2));
        // (There are 69 sources.)
        if source < 69 {
            c.register(base + 4 * source, interrupt);
        }
        c.done()
    }),
    ("ets_set_appcpu_boot_addr", 0x4000_689c, |c| {
        let v = c.arg(0);
        c.register(0x3ff0_0038, v);
        c.done()
    }),
    ("ets_write_char_uart", 0x4000_7cf8, |c| {
        let v = c.arg(0) as u8;
        c.print(&[v])
    }),
    ("ets_install_putc1", 0x4000_7d18, |c| {
        c.chip.putc1 = c.arg(0);
        c.done()
    }),
    ("ets_install_uart_printf", 0x4000_7d28, |c| {
        c.chip.putc1 = UART_PUTC;
        c.done()
    }),
    ("ets_install_putc2", 0x4000_7d38, |c| c.done()),
    ("ets_printf", 0x4000_7d54, |c| {
        let text = c.formatted()?;
        c.result(text.len() as u32);
        c.print(&text)
    }),
    ("rtc_get_reset_reason", 0x4000_81d4, |c| {
        let v = c.chip.soc.peripherals.get(0x3ff4_8034);
        c.give(if c.arg(0) == 0 { v & 63 } else { v >> 6 & 63 })
    }),
    ("set_rtc_memory_crc", 0x4000_8208, |c| c.done()),
    ("software_reset", 0x4000_824c, |c| {
        c.chip.soc.peripherals.reset = Some(3);
        c.done()
    }),
    ("software_reset_cpu", 0x4000_8264, |c| {
        let cpu = c.arg(0) as usize & 1;
        c.chip.reset_cpu(cpu, c.core, c.now);
        c.done()
    }),
    ("ets_delay_us", 0x4000_8534, |c| {
        let per_us = c.ticks_per_us();
        Ok(u64::from(c.arg(0)) * u64::from(per_us) + CALL)
    }),
    ("ets_update_cpu_frequency_rom", 0x4000_8550, |c| {
        let v = c.arg(0);
        c.chip.soc.poke_word(TICKS_PER_US[c.core], v);
        c.done()
    }),
    ("ets_get_cpu_frequency", 0x4000_855c, |c| {
        c.give(c.ticks_per_us())
    }),
    ("ets_get_detected_xtal_freq", 0x4000_8588, |c| {
        c.give(40_000_000)
    }),
    ("ets_efuse_get_spiconfig", 0x4000_8658, |c| c.give(0)),
    ("uart_tx_switch", 0x4000_9028, |c| {
        c.chip.console = c.arg(0) as usize & 3;
        c.done()
    }),
    ("uart_tx_one_char", 0x4000_9200, |c| {
        let v = c.arg(0) as u8;
        c.result(0);
        c.print(&[v])
    }),
    ("uart_tx_flush", 0x4000_9258, |c| {
        let unit = c.arg(0) as usize;
        let now = c.now;
        let idle = c
            .chip
            .soc
            .peripherals
            .uart
            .get(unit)
            .map_or(now, |u| u.idle_at(now));
        Ok(idle.saturating_sub(now).div_ceil(c.cycle) + CALL)
    }),
    ("uart_rx_one_char", 0x4000_92d0, |c| {
        // FAIL (1): nothing received. (The program's own driver has the receiver.)
        c.give(1)
    }),
    ("mmu_init", 0x4000_95a4, |c| {
        let core = c.arg(0) as usize & 1;
        c.chip.soc.unmap(core);
        c.done()
    }),
    // (core, process, virtual address, physical address, page size in KB, pages)
    ("cache_flash_mmu_set_rom", 0x4000_95e0, |c| {
        let core = c.arg(0) as usize & 1;
        let (from, to, pages) = (c.arg(2), c.arg(3), c.arg(5));
        let first = FlashMap::index(from);
        for k in 0..pages.min(256) as usize {
            let page = (to / 0x1_0000).wrapping_add(k as u32);
            c.chip.soc.map_page(core, first + k, page);
        }
        c.give(0)
    }),
    ("cache_sram_mmu_set_rom", 0x4000_97f4, |c| c.give(0)),
    ("Cache_Flush_rom", 0x4000_9a14, |c| c.done()),
    ("Cache_Read_Enable_rom", 0x4000_9a84, |c| {
        let r = cache_control(c.arg(0));
        let v = c.chip.soc.peripherals.get(r);
        c.register(r, v | 1 << 3);
        c.done()
    }),
    ("Cache_Read_Disable_rom", 0x4000_9ab8, |c| {
        let r = cache_control(c.arg(0));
        let v = c.chip.soc.peripherals.get(r);
        c.register(r, v & !(1 << 3));
        c.done()
    }),
    // (pad, signal, inverted): GPIO_FUNCn_IN_SEL_CFG, with SIG_IN_SEL set.
    ("gpio_matrix_in", 0x4000_9edc, |c| {
        let (pad, signal, inverted) = (c.arg(0), c.arg(1), c.arg(2));
        if signal < 256 {
            c.register(
                0x3ff4_4130 + 4 * signal,
                pad & 0x3f | (inverted & 1) << 6 | 1 << 7,
            );
        }
        c.done()
    }),
    // (pad, signal, inverted, enable inverted): GPIO_FUNCn_OUT_SEL_CFG and GPIO_ENABLE.
    ("gpio_matrix_out", 0x4000_9f0c, |c| {
        let (pad, signal) = (c.arg(0), c.arg(1));
        if pad < 40 {
            let (inverted, enable_inverted) = (c.arg(2) & 1, c.arg(3) & 1);
            let enable = if pad < 32 { 0x3ff4_4024 } else { 0x3ff4_4030 };
            c.register(enable, 1 << (pad & 31));
            c.register(
                0x3ff4_4530 + 4 * pad,
                signal & 0x1ff | inverted << 9 | enable_inverted << 11,
            );
        }
        c.done()
    }),
    // MCU_SEL = 2, the GPIO function.
    ("gpio_pad_select_gpio", 0x4000_9fdc, |c| {
        c.io_mux(|v| v & !(7 << 12) | 2 << 12)
    }),
    // FUN_WPU without FUN_WPD.
    ("gpio_pad_pullup", 0x4000_a22c, |c| {
        c.io_mux(|v| v & !(1 << 7) | 1 << 8)
    }),
    ("_xtos_set_intlevel", 0x4000_bfdc, |c| {
        let ps = c.cpu().ps();
        let level = c.arg(0) & 15;
        c.cpu_mut().set_ps(ps & !15 | level);
        c.give(ps)
    }),
    // Integer helpers of the compiler's library.
    ("__clzsi2", 0x4000_c7e8, |c| {
        c.give(c.arg(0).leading_zeros())
    }),
    ("__ctzsi2", 0x4000_c7f0, |c| {
        c.give(c.arg(0).trailing_zeros())
    }),
    ("__ffssi2", 0x4000_c804, |c| {
        let v = c.arg(0);
        c.give(if v == 0 { 0 } else { v.trailing_zeros() + 1 })
    }),
    ("__popcountsi2", 0x4000_2ed0, |c| {
        c.give(c.arg(0).count_ones())
    }),
    ("__popcountdi2", 0x4000_2ef8, |c| {
        c.give(c.wide(0).count_ones())
    }),
    ("__paritysi2", 0x4000_2f3c, |c| {
        c.give(c.arg(0).count_ones() & 1)
    }),
    ("__bswapsi2", 0x4006_4ae0, |c| c.give(c.arg(0).swap_bytes())),
    ("__bswapdi2", 0x4006_4b08, |c| {
        c.give_wide(c.wide(0).swap_bytes())
    }),
    ("__mulsi3", 0x4000_c7b0, |c| {
        c.give(c.arg(0).wrapping_mul(c.arg(1)))
    }),
    ("__divsi3", 0x4000_c7b8, |c| {
        let (a, b) = (c.arg(0) as i32, c.arg(1) as i32);
        c.give(a.checked_div(b).unwrap_or(a) as u32)
    }),
    ("__modsi3", 0x4000_c7c0, |c| {
        let (a, b) = (c.arg(0) as i32, c.arg(1) as i32);
        c.give(a.checked_rem(b).unwrap_or(0) as u32)
    }),
    ("__udivsi3", 0x4000_c7c8, |c| {
        c.give(c.arg(0).checked_div(c.arg(1)).unwrap_or(0))
    }),
    ("__umodsi3", 0x4000_c7d0, |c| {
        c.give(c.arg(0).checked_rem(c.arg(1)).unwrap_or(0))
    }),
    ("__umulsidi3", 0x4000_c7d8, |c| {
        c.give_wide(u64::from(c.arg(0)) * u64::from(c.arg(1)))
    }),
    ("__ashldi3", 0x4000_c818, |c| {
        c.give_wide(c.wide(0).unbounded_shl(c.arg(2)))
    }),
    ("__ashrdi3", 0x4000_c830, |c| {
        c.give_wide((c.wide(0) as i64).unbounded_shr(c.arg(2)) as u64)
    }),
    ("__lshrdi3", 0x4000_c84c, |c| {
        c.give_wide(c.wide(0).unbounded_shr(c.arg(2)))
    }),
    ("__muldi3", 0x4000_c9fc, |c| {
        c.give_wide(c.wide(0).wrapping_mul(c.wide(2)))
    }),
    ("__negdi2", 0x4000_ca14, |c| {
        c.give_wide(c.wide(0).wrapping_neg())
    }),
    ("__ffsdi2", 0x4000_ca2c, |c| {
        let v = c.wide(0);
        c.give(if v == 0 { 0 } else { v.trailing_zeros() + 1 })
    }),
    ("__clzdi2", 0x4000_ca50, |c| {
        c.give(c.wide(0).leading_zeros())
    }),
    ("__ctzdi2", 0x4000_ca64, |c| {
        c.give(c.wide(0).trailing_zeros())
    }),
    ("__divdi3", 0x4000_ca84, |c| {
        let (a, b) = (c.wide(0) as i64, c.wide(2) as i64);
        c.give_wide(a.checked_div(b).unwrap_or(a) as u64)?;
        Ok(DIVIDE)
    }),
    ("__moddi3", 0x4000_cd4c, |c| {
        let (a, b) = (c.wide(0) as i64, c.wide(2) as i64);
        c.give_wide(a.checked_rem(b).unwrap_or(0) as u64)?;
        Ok(DIVIDE)
    }),
    ("__udivdi3", 0x4000_cff8, |c| {
        c.give_wide(c.wide(0).checked_div(c.wide(2)).unwrap_or(0))?;
        Ok(DIVIDE)
    }),
    ("__umoddi3", 0x4000_d280, |c| {
        c.give_wide(c.wide(0).checked_rem(c.wide(2)).unwrap_or(0))?;
        Ok(DIVIDE)
    }),
    ("__cmpdi2", 0x4006_3820, |c| {
        c.give(1 + (c.wide(0) as i64).cmp(&(c.wide(2) as i64)) as i32 as u32)
    }),
    ("__ucmpdi2", 0x4006_3840, |c| {
        c.give((1 + c.wide(0).cmp(&c.wide(2)) as i32) as u32)
    }),
    // Floating point: IEEE 754's results.
    ("__negsf2", 0x4000_20c0, |c| c.give(c.arg(0) ^ 1 << 31)),
    ("__addsf3", 0x4000_20e8, |c| {
        c.give_f32(c.single(0) + c.single(1))
    }),
    ("__subsf3", 0x4000_21d0, |c| {
        c.give_f32(c.single(0) - c.single(1))
    }),
    ("__mulsf3", 0x4006_32c8, |c| {
        c.give_f32(c.single(0) * c.single(1))
    }),
    ("__fixsfsi", 0x4000_240c, |c| {
        c.give(c.single(0) as i32 as u32)
    }),
    ("__fixsfdi", 0x4000_244c, |c| {
        c.give_wide(c.single(0) as i64 as u64)
    }),
    ("__fixunssfsi", 0x4000_24ac, |c| c.give(c.single(0) as u32)),
    ("__fixunssfdi", 0x4000_2504, |c| {
        c.give_wide(c.single(0) as u64)
    }),
    ("__adddf3", 0x4000_2590, |c| {
        c.give_f64(c.double(0) + c.double(2))
    }),
    ("__subdf3", 0x4000_26e4, |c| {
        c.give_f64(c.double(0) - c.double(2))
    }),
    ("__muldf3", 0x4006_358c, |c| {
        c.give_f64(c.double(0) * c.double(2))
    }),
    ("__divdf3", 0x4000_2954, |c| {
        c.give_f64(c.double(0) / c.double(2))
    }),
    ("__fixdfsi", 0x4000_2a78, |c| {
        c.give(c.double(0) as i32 as u32)
    }),
    ("__fixdfdi", 0x4000_2ac4, |c| {
        c.give_wide(c.double(0) as i64 as u64)
    }),
    ("__fixunsdfsi", 0x4000_2b30, |c| c.give(c.double(0) as u32)),
    ("__truncdfsf2", 0x4000_2b90, |c| {
        c.give_f32(c.double(0) as f32)
    }),
    ("__extendsfdf2", 0x4000_2c34, |c| {
        c.give_f64(c.single(0).into())
    }),
    ("__floatunsisf", 0x4000_c864, |c| {
        c.give_f32(c.arg(0) as f32)
    }),
    ("__floatsisf", 0x4000_c870, |c| {
        c.give_f32(c.arg(0) as i32 as f32)
    }),
    ("__floatundisf", 0x4000_c8b0, |c| {
        c.give_f32(c.wide(0) as f32)
    }),
    ("__floatdisf", 0x4000_c8c0, |c| {
        c.give_f32(c.wide(0) as i64 as f32)
    }),
    ("__floatunsidf", 0x4000_c938, |c| {
        c.give_f64(c.arg(0).into())
    }),
    ("__floatsidf", 0x4000_c944, |c| {
        c.give_f64((c.arg(0) as i32).into())
    }),
    ("__floatundidf", 0x4000_c978, |c| {
        c.give_f64(c.wide(0) as f64)
    }),
    ("__floatdidf", 0x4000_c988, |c| {
        c.give_f64(c.wide(0) as i64 as f64)
    }),
    ("__negdf2", 0x4006_34a0, |c| c.give_f64(-c.double(0))),
    // Comparisons: libgcc's results, with what each gives for a NaN.
    ("__eqsf2", 0x4006_3374, |c| {
        c.compare(c.single(0).into(), c.single(1).into(), 1)
    }),
    ("__gtsf2", 0x4006_33a0, |c| {
        c.compare(c.single(0).into(), c.single(1).into(), -1)
    }),
    ("__lesf2", 0x4006_33c0, |c| {
        c.compare(c.single(0).into(), c.single(1).into(), 1)
    }),
    ("__gesf2", 0x4006_340c, |c| {
        c.compare(c.single(0).into(), c.single(1).into(), -1)
    }),
    ("__ltsf2", 0x4006_342c, |c| {
        c.compare(c.single(0).into(), c.single(1).into(), 1)
    }),
    ("__unordsf2", 0x4006_3478, |c| {
        c.give((c.single(0).is_nan() || c.single(1).is_nan()).into())
    }),
    ("__eqdf2", 0x4006_36a8, |c| {
        c.compare(c.double(0), c.double(2), 1)
    }),
    ("__gtdf2", 0x4006_36dc, |c| {
        c.compare(c.double(0), c.double(2), -1)
    }),
    ("__ledf2", 0x4006_3704, |c| {
        c.compare(c.double(0), c.double(2), 1)
    }),
    ("__gedf2", 0x4006_3768, |c| {
        c.compare(c.double(0), c.double(2), -1)
    }),
    ("__ltdf2", 0x4006_3790, |c| {
        c.compare(c.double(0), c.double(2), 1)
    }),
    ("__unorddf2", 0x4006_37f4, |c| {
        c.give((c.double(0).is_nan() || c.double(2).is_nan()).into())
    }),
    ("__powidf2", 0x4006_38e4, |c| {
        c.give_f64(c.double(0).powi(c.arg(2) as i32))
    }),
    // (crc, bytes, length)
    ("crc32_le", 0x4005_cfec, |c| {
        let bytes = c.read(c.arg(1), c.arg(2))?;
        let v = crc32(c.arg(0), &bytes);
        c.give(v)?;
        Ok(CALL + 4 * bytes.len() as u64)
    }),
    ("esp_crc8", 0x4005_d144, |c| {
        let bytes = c.read(c.arg(0), c.arg(1))?;
        c.give(crc8(&bytes).into())
    }),
    ("MD5Init", 0x4005_da7c, |c| {
        let mut state = Vec::new();
        for word in [0x6745_2301u32, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476, 0, 0] {
            state.extend(word.to_le_bytes());
        }
        c.write(c.arg(0), &state)?;
        c.done()
    }),
    ("MD5Update", 0x4005_da9c, |c| {
        let bytes = c.read(c.arg(1), c.arg(2))?;
        let context = c.arg(0);
        let mut md5 = Md5::from(&c.read(context, 88)?);
        md5.update(&bytes);
        c.write(context, &md5.bytes())?;
        Ok(CALL + 12 * bytes.len() as u64)
    }),
    // (digest, context)
    ("MD5Final", 0x4005_db1c, |c| {
        let mut md5 = Md5::from(&c.read(c.arg(1), 88)?);
        let digest = md5.finish();
        c.write(c.arg(0), &digest)?;
        c.done()
    }),
    ("esp_rom_spiflash_select_qio_pins", 0x4006_1ddc, |c| {
        c.done()
    }),
    ("esp_rom_spiflash_read_user_cmd", 0x4006_21b0, |c| {
        c.write(c.arg(0), &[0, 0, 0, 0])?;
        c.give(0)
    }),
    ("esp_rom_spiflash_config_clk", 0x4006_2bc8, |c| c.give(0)),
    // (identifier, size, block, sector, page, status mask)
    ("esp_rom_spiflash_config_param", 0x4006_3238, |c| {
        for k in 0..6 {
            let v = c.arg(k);
            c.chip.soc.poke_word(FLASH_CHIP + 4 * k, v);
        }
        c.give(0)
    }),
];

/// `g_ticks_per_us_pro` and `g_ticks_per_us_app`: programs write them too.
const TICKS_PER_US: [u32; 2] = [0x3ffe_01e0, 0x3ffe_40f0];
/// `g_rom_flashchip`.
const FLASH_CHIP: u32 = 0x3ffa_e270;
/// The ROM's `ets_write_char_uart`, the console's usual output.
pub(crate) const UART_PUTC: u32 = 0x4000_7cf8;

/// What the ROM and the bootloader leave in the ROM's variables.
pub(crate) fn prepare(soc: &mut Soc) {
    let id = Flash::id();
    let size = soc.flash.len() as u32;
    let chip = [id, size, 0x1_0000, 0x1000, 0x100, 0xffff];
    let mhz = TICK_HZ / soc.peripherals.cpu_cycle() / 1_000_000;
    for address in TICKS_PER_US {
        soc.poke_word(address, mhz as u32);
    }
    for (k, v) in chip.into_iter().enumerate() {
        soc.poke_word(FLASH_CHIP + 4 * k as u32, v);
    }
}

fn cache_control(core: u32) -> u32 {
    if core == 0 { 0x3ff0_0040 } else { 0x3ff0_0058 }
}

/// Cycles of a call and return, and of a 64-bit division: assumptions, as no document
/// gives them.
const CALL: u64 = 8;
const DIVIDE: u64 = 72;

/// A call of a ROM function, by the core `core`.
pub(crate) struct Call<'a> {
    pub(crate) chip: &'a mut Esp32,
    core: usize,
    now: u64,
    cycle: u64,
    /// The first register of the function's window, in the caller's.
    window: u8,
    /// The caller's stack pointer, before the call.
    stack: u32,
}

impl Call<'_> {
    fn cpu(&self) -> &Cpu {
        &self.chip.cpus[self.core]
    }

    fn ticks_per_us(&self) -> u32 {
        self.chip
            .soc
            .peek_word(TICKS_PER_US[self.core])
            .unwrap_or(0)
    }

    fn cpu_mut(&mut self) -> &mut Cpu {
        &mut self.chip.cpus[self.core]
    }

    /// Argument `k`: a2 to a7, then the caller's stack.
    fn arg(&self, k: u32) -> u32 {
        if k < 6 {
            self.cpu().a(self.window + 2 + k as u8)
        } else {
            self.chip
                .soc
                .peek_word(self.stack + 4 * (k - 6))
                .unwrap_or(0)
        }
    }

    /// Arguments `k` and `k + 1` as one of 64 bits.
    fn wide(&self, k: u32) -> u64 {
        u64::from(self.arg(k)) | u64::from(self.arg(k + 1)) << 32
    }

    fn single(&self, k: u32) -> f32 {
        f32::from_bits(self.arg(k))
    }

    fn double(&self, k: u32) -> f64 {
        f64::from_bits(self.wide(k))
    }

    fn result(&mut self, value: u32) {
        let a2 = self.window + 2;
        self.cpu_mut().set_a(a2, value);
    }

    fn done(&self) -> Result<u64, Box<Esp32Error>> {
        Ok(CALL)
    }

    fn give(&mut self, value: u32) -> Result<u64, Box<Esp32Error>> {
        self.result(value);
        Ok(CALL)
    }

    fn give_wide(&mut self, value: u64) -> Result<u64, Box<Esp32Error>> {
        self.result(value as u32);
        let a3 = self.window + 3;
        self.cpu_mut().set_a(a3, (value >> 32) as u32);
        Ok(2 * CALL)
    }

    /// (The compiler's library gives the default NaN.)
    fn give_f32(&mut self, value: f32) -> Result<u64, Box<Esp32Error>> {
        let bits = if value.is_nan() {
            0x7fc0_0000
        } else {
            value.to_bits()
        };
        self.give(bits)?;
        Ok(4 * CALL)
    }

    fn give_f64(&mut self, value: f64) -> Result<u64, Box<Esp32Error>> {
        let bits = if value.is_nan() {
            0x7ff8 << 48
        } else {
            value.to_bits()
        };
        self.give_wide(bits)?;
        Ok(6 * CALL)
    }

    fn compare(&mut self, a: f64, b: f64, unordered: i32) -> Result<u64, Box<Esp32Error>> {
        let v = a.partial_cmp(&b).map_or(unordered, |o| o as i32);
        self.give(v as u32)
    }

    fn register(&mut self, address: u32, value: u32) {
        let soc = &mut self.chip.soc;
        soc.set_now(self.now);
        soc.store_register(address, value);
    }

    fn io_mux(&mut self, change: impl Fn(u32) -> u32) -> Result<u64, Box<Esp32Error>> {
        if let Some(offset) = mux_offset(self.arg(0) as usize) {
            let address = 0x3ff4_9000 + offset;
            let old = self.chip.soc.peripherals.gpio.mux_load(offset);
            self.register(address, change(old));
        }
        self.done()
    }

    fn read(&self, from: u32, count: u32) -> Result<Vec<u8>, Box<Esp32Error>> {
        (0..count)
            .map(|k| {
                let address = from.wrapping_add(k);
                self.chip
                    .soc
                    .peek(address)
                    .ok_or_else(|| Box::new(Esp32Error::RomArgument { address }))
            })
            .collect()
    }

    fn write(&mut self, to: u32, bytes: &[u8]) -> Result<(), Box<Esp32Error>> {
        for (k, b) in bytes.iter().enumerate() {
            let address = to.wrapping_add(k as u32);
            if !self.chip.soc.poke(address, *b) {
                return Err(Box::new(Esp32Error::RomArgument { address }));
            }
        }
        Ok(())
    }

    /// Sends bytes through the console's UART, waiting while its FIFO is full.
    fn print(&mut self, bytes: &[u8]) -> Result<u64, Box<Esp32Error>> {
        let unit = self.chip.console;
        let start = self.now;
        let mut now = start;
        let mut send = |byte: u8, chip: &mut Esp32| {
            if let Some(uart) = chip.soc.peripherals.uart.get_mut(unit) {
                uart.advance(start);
                uart.print(byte, start);
                now = uart.room_at(start);
            }
        };
        for &b in bytes {
            if b == b'\n' {
                send(b'\r', self.chip);
            }
            send(b, self.chip);
        }
        self.chip.soc.peripherals.dirty = true;
        Ok(CALL + bytes.len() as u64 * CALL + (now - start).div_ceil(self.cycle))
    }

    /// `ets_printf`'s text: %d, %i, %u, %x, %X, %p, %c, %s and %%, with a width, 0 and -.
    fn formatted(&self) -> Result<Vec<u8>, Box<Esp32Error>> {
        let string = |mut at: u32, most: usize| {
            let mut out = Vec::new();
            while out.len() < most {
                match self.chip.soc.peek(at) {
                    Some(0) => break,
                    Some(b) => out.push(b),
                    None => return Err(Box::new(Esp32Error::RomArgument { address: at })),
                }
                at = at.wrapping_add(1);
            }
            Ok(out)
        };
        let format = string(self.arg(0), 4096)?;
        let mut out = Vec::new();
        let mut next = 1;
        let mut chars = format.into_iter().peekable();
        while let Some(c) = chars.next() {
            if c != b'%' {
                out.push(c);
                continue;
            }
            let (mut left, mut zero, mut width, mut wide) = (false, false, 0usize, 0);
            let mut precision: Option<usize> = None;
            let done = loop {
                let Some(c) = chars.next() else { break None };
                match c {
                    b'-' => left = true,
                    b'0' if width == 0 && precision.is_none() => zero = true,
                    b'0'..=b'9' => {
                        let digit = usize::from(c - b'0');
                        match &mut precision {
                            // (No line is longer; a program that crashes may ask for more.)
                            Some(p) => *p = (*p * 10 + digit).min(4096),
                            None => width = (width * 10 + digit).min(4096),
                        }
                    }
                    b'.' => precision = Some(0),
                    b'l' => wide += 1,
                    b'h' | b'z' | b'+' | b' ' | b'#' => {}
                    _ => break Some(c),
                }
            };
            let mut take = || {
                if wide > 1 {
                    // A 64-bit argument starts at an even register.
                    next += next % 2;
                    next += 2;
                    self.wide(next - 2)
                } else {
                    next += 1;
                    self.arg(next - 1).into()
                }
            };
            let text = match done {
                Some(b'd' | b'i') => {
                    let v = take();
                    let v = if wide > 1 {
                        v as i64
                    } else {
                        i64::from(v as i32)
                    };
                    v.to_string().into_bytes()
                }
                Some(b'u') => take().to_string().into_bytes(),
                Some(b'x') => format!("{:x}", take()).into_bytes(),
                Some(b'X') => format!("{:X}", take()).into_bytes(),
                Some(b'p') => format!("0x{:x}", take()).into_bytes(),
                Some(b'c') => vec![take() as u8],
                Some(b's') => string(take() as u32, precision.unwrap_or(4096))?,
                Some(b'%') => vec![b'%'],
                Some(other) => vec![b'%', other],
                None => Vec::new(),
            };
            let pad = width.saturating_sub(text.len());
            if left {
                out.extend(text);
                out.extend(std::iter::repeat_n(b' ', pad));
            } else {
                out.extend(std::iter::repeat_n(if zero { b'0' } else { b' ' }, pad));
                out.extend(text);
            }
        }
        Ok(out)
    }
}

/// Whether the ROM function at `address` depends on the core's registers and memory only, and
/// changes nothing but the registers: `ets_delay_us`, `ets_get_cpu_frequency`,
/// `_xtos_set_intlevel` and the compiler's helpers.
pub(crate) fn is_plain(address: u32) -> bool {
    matches!(
        address,
        0x4000_8534
            | 0x4000_855c
            | 0x4000_bfdc
            | 0x4000_20c0..=0x4000_2f3c
            | 0x4000_c7b0..=0x4000_d280
            | 0x4006_32c8..=0x4006_4b08
    ) && find(address).is_some()
}

/// The function at `address`.
fn find(address: u32) -> Option<Function> {
    static BY_ADDRESS: LazyLock<HashMap<u32, Function>> =
        LazyLock::new(|| FUNCTIONS.iter().map(|f| (f.1, f.2)).collect());
    BY_ADDRESS.get(&address).copied()
}

/// Runs the ROM function at the core's program counter and returns to its caller: its
/// cycles.
pub(crate) fn call(chip: &mut Esp32, core: usize) -> Result<u64, Box<Esp32Error>> {
    let cpu = &chip.cpus[core];
    let pc = cpu.pc();
    let window = 4 * cpu.callinc();
    let (back, stack) = (cpu.a(window), cpu.a(1));
    if let Some(k) = SYSTEM_CALL_ENTRIES.iter().position(|e| e.0 == pc) {
        chip.cpus[core].set_pc(SYSTEM_CALLS + 40 * k as u32 + 4);
        return Ok(1);
    }
    let Some(function) = find(pc) else {
        let name = chip.firmware.rom_name(pc).map(str::to_string);
        let from = back & 0x3fff_ffff | pc & 0xc000_0000;
        return Err(Box::new(Esp32Error::RomFunction {
            pc,
            name,
            from,
            caller: chip.firmware.symbol(from),
        }));
    };
    let (now, cycle) = (chip.times[core], chip.cycle);
    let mut call = Call {
        chip,
        core,
        now,
        cycle,
        window,
        stack,
    };
    let cycles = function(&mut call)?;
    let cpu = &mut chip.cpus[core];
    let to = if window == 0 {
        back
    } else {
        back & 0x3fff_ffff | pc & 0xc000_0000
    };
    cpu.set_pc(to);
    Ok(cycles)
}

/// The ROM's `open`, `close`, `read` and `write` call back into the program: they take the
/// task's `struct _reent` from `syscall_table_ptr_pro->__getreent()` and give it to the
/// table's function with their arguments. So they are small programs of SimF's own, one
/// block for each:
///
/// ```text
///         .literal table, 0x3ffae024
///         entry   a1, 32
///         l32r    a8, table
///         l32i    a8, a8, 0
///         l32i    a8, a8, 0
///         callx8  a8
///         mov     a11, a2
///         mov     a12, a3
///         mov     a13, a4
///         l32r    a8, table
///         l32i    a8, a8, 0
///         l32i    a8, a8, 4 * index
///         callx8  a8
///         mov     a2, a10
///         retw
/// ```
const SYSTEM_CALL: [u8; 40] = [
    0x24,
    0xe0,
    0xfa,
    0x3f,
    0x36,
    0x41,
    0x00,
    0x81,
    0xfe,
    0xff,
    0x88,
    0x08,
    0x88,
    0x08,
    0xe0,
    0x08,
    0x00,
    0xbd,
    0x02,
    0xcd,
    0x03,
    0xdd,
    0x04,
    0x81,
    0xfa,
    0xff,
    0x88,
    0x08,
    0x82,
    0x28,
    SYSTEM_CALL_INDEX,
    0xe0,
    0x08,
    0x00,
    0x2d,
    0x0a,
    0x1d,
    0xf0,
    0,
    0,
];
/// A mark no table index has.
const SYSTEM_CALL_INDEX: u8 = 0xff;

/// Where they are: addresses the ROM does not use.
const SYSTEM_CALLS: u32 = 0x4006_8000;

/// Their addresses in the ROM, and their places in `struct syscall_stub_table`.
const SYSTEM_CALL_ENTRIES: [(u32, u8); 4] = [
    (0x4000_1778, 19), // close
    (0x4000_178c, 20), // open
    (0x4000_17dc, 23), // read
    (0x4000_181c, 21), // write
];

/// Four bytes of those programs.
pub(crate) fn code(address: u32) -> Option<u32> {
    let at = address.checked_sub(SYSTEM_CALLS)? as usize;
    let byte = |at: usize| {
        let &(_, index) = SYSTEM_CALL_ENTRIES.get(at / 40)?;
        Some(match SYSTEM_CALL[at % 40] {
            SYSTEM_CALL_INDEX if at % 40 == 30 => index,
            other => other,
        })
    };
    let first = byte(at)?;
    let rest = |k| byte(at + k).unwrap_or(0);
    Some(u32::from_le_bytes([first, rest(1), rest(2), rest(3)]))
}

/// A word of the ROM's tables that programs read.
pub(crate) fn data(address: u32) -> Option<u32> {
    if address >= SYSTEM_CALLS {
        return code(address);
    }
    // `__ctype_ptr__` points to `_ctype_`, newlib's table of the C locale: a byte for EOF,
    // then one a character.
    const CTYPE: u32 = 0x3ff9_6354;
    match address {
        0x3ff9_6350 => Some(CTYPE),
        CTYPE..0x3ff9_6458 => {
            let byte = |k: u32| match (address - CTYPE + k).checked_sub(1) {
                Some(c @ 0..=255) => ctype(c as u8),
                _ => 0,
            };
            Some(u32::from_le_bytes([byte(0), byte(1), byte(2), byte(3)]))
        }
        // `__mb_cur_max`.
        0x3ff9_6530 => Some(1),
        _ => None,
    }
}

/// newlib's classes: upper 1, lower 2, digit 4, space 8, punctuation 16, control 32,
/// hexadecimal letter 64, blank 128.
fn ctype(c: u8) -> u8 {
    let mut v = 0;
    if c.is_ascii_uppercase() {
        v |= 1;
    }
    if c.is_ascii_lowercase() {
        v |= 2;
    }
    if c.is_ascii_digit() {
        v |= 4;
    }
    if matches!(c, 9..=13 | b' ') {
        v |= 8;
    }
    if c.is_ascii_punctuation() {
        v |= 16;
    }
    if c.is_ascii_control() {
        v |= 32;
    }
    if c.is_ascii_hexdigit() && !c.is_ascii_digit() {
        v |= 64;
    }
    if c == b' ' {
        v |= 128;
    }
    v
}

/// The CRC-8 of the eFuses' MAC address: polynomial 0x31, its bits reversed.
pub(crate) fn crc8(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0, |crc, b| {
        (0..8).fold(
            crc ^ b,
            |c, _| if c & 1 != 0 { c >> 1 ^ 0x8c } else { c >> 1 },
        )
    })
}

/// The ROM's `crc32_le`: the usual reflected CRC-32, inverted before and after.
pub(crate) fn crc32(crc: u32, bytes: &[u8]) -> u32 {
    !bytes.iter().fold(!crc, |crc, b| {
        (0..8).fold(crc ^ u32::from(*b), |c, _| {
            if c & 1 != 0 {
                c >> 1 ^ 0xedb8_8320
            } else {
                c >> 1
            }
        })
    })
}

/// MD5 (RFC 1321), its state as the ROM's MD5Context holds it: the digest so far, the
/// count of bits, the block being filled.
struct Md5 {
    state: [u32; 4],
    bits: u64,
    block: [u8; 64],
}

impl Md5 {
    fn from(bytes: &[u8]) -> Self {
        let word = |k: usize| u32::from_le_bytes(std::array::from_fn(|n| bytes[4 * k + n]));
        Md5 {
            state: std::array::from_fn(word),
            bits: u64::from(word(4)) | u64::from(word(5)) << 32,
            block: std::array::from_fn(|k| bytes[24 + k]),
        }
    }

    fn bytes(&self) -> Vec<u8> {
        let mut out: Vec<u8> = self.state.iter().flat_map(|w| w.to_le_bytes()).collect();
        out.extend(self.bits.to_le_bytes());
        out.extend(self.block);
        out
    }

    fn update(&mut self, bytes: &[u8]) {
        for &b in bytes {
            let at = (self.bits / 8 % 64) as usize;
            self.block[at] = b;
            self.bits = self.bits.wrapping_add(8);
            if at == 63 {
                self.compress();
            }
        }
    }

    fn finish(&mut self) -> [u8; 16] {
        let bits = self.bits;
        self.update(&[0x80]);
        while self.bits / 8 % 64 != 56 {
            self.update(&[0]);
        }
        self.update(&bits.to_le_bytes());
        let mut out = [0; 16];
        for (part, w) in out.chunks_mut(4).zip(self.state) {
            part.copy_from_slice(&w.to_le_bytes());
        }
        out
    }

    fn compress(&mut self) {
        const SHIFTS: [[u32; 4]; 4] = [
            [7, 12, 17, 22],
            [5, 9, 14, 20],
            [4, 11, 16, 23],
            [6, 10, 15, 21],
        ];
        let m: [u32; 16] = std::array::from_fn(|k| {
            u32::from_le_bytes(std::array::from_fn(|n| self.block[4 * k + n]))
        });
        let [mut a, mut b, mut c, mut d] = self.state;
        for k in 0..64usize {
            let (f, g) = match k / 16 {
                0 => (b & c | !b & d, k),
                1 => (d & b | !d & c, (5 * k + 1) % 16),
                2 => (b ^ c ^ d, (3 * k + 5) % 16),
                _ => (c ^ (b | !d), 7 * k % 16),
            };
            // floor(2^32 · |sin(k + 1)|).
            let constant = ((k as f64 + 1.0).sin().abs() * 4_294_967_296.0) as u32;
            let sum = a.wrapping_add(f).wrapping_add(constant).wrapping_add(m[g]);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(sum.rotate_left(SHIFTS[k / 16][k % 4]));
        }
        for (s, v) in self.state.iter_mut().zip([a, b, c, d]) {
            *s = s.wrapping_add(v);
        }
    }
}
