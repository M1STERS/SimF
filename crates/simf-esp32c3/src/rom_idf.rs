//! The ROM functions that programs made with ESP-IDF call, Arduino sketches among them, as
//! those of [`crate::rom`]: SimF's own versions, at the ROM's addresses.
//!
//! The arguments are in a0 to a7 and then on the stack, a result in a0 (and a1), as the
//! RISC-V calling convention says. Their times are assumptions, as there.

use std::collections::HashMap;
use std::sync::LazyLock;

use simf_mcu::Ticks;
use simf_mcu::esp;
use simf_riscv::{Bus, Hart, Width};

use crate::chip::Esp32c3;
use crate::error::Esp32c3Error;
use crate::map;
use crate::memory::Paged;
use crate::peripherals::UART0_FIFO;

/// A function's way to do its work: it reads its arguments from the call and returns the
/// cycles it takes.
type Function = fn(&mut Call) -> Result<u64, Esp32c3Error>;

/// The functions, by name and address: the ESP32-C3's ROM as ESP-IDF v5.5's linker scripts
/// give it (`components/esp_rom/esp32c3/ld`).
const FUNCTIONS: &[(&str, u32, Function)] = &[
    ("set_rtc_memory_crc", 0x4000_0034, |c| c.done()),
    ("ets_printf", 0x4000_0040, |c| {
        let text = c.formatted()?;
        c.result(text.len() as u32);
        c.print(&text)
    }),
    // SimF's console is UART0, whatever function the program gives for its characters.
    ("ets_install_putc1", 0x4000_0044, |c| c.done()),
    ("ets_install_uart_printf", 0x4000_0048, |c| c.done()),
    ("ets_install_putc2", 0x4000_004c, |c| c.done()),
    ("ets_install_lock", 0x4000_0058, |c| c.done()),
    ("ets_apb_backup_init_lock_func", 0x4000_0060, |c| c.done()),
    ("uart_rx_one_char", 0x4000_0070, |c| {
        // FAIL (1): nothing received. (The program's own driver has the receiver.)
        c.give(1)
    }),
    ("uart_tx_wait_idle", 0x4000_0084, |c| {
        let now = c.now;
        let sent = match c.arg(0) {
            unit @ (0 | 1) => c.chip.soc.peripherals.uart_sent_by(unit as usize, now),
            _ => now,
        };
        Ok(CALL + (sent.max(now) - now).div_ceil(c.cycle))
    }),
    // The flash: SPI1 answers at once, however it is set.
    ("esp_rom_spiflash_wait_idle", 0x4000_010c, |c| c.give(0)),
    ("esp_rom_spiflash_config_param", 0x4000_0134, |c| c.give(0)),
    ("esp_rom_spiflash_select_qio_pins", 0x4000_013c, |c| {
        c.done()
    }),
    ("esp_rom_spiflash_unlock", 0x4000_0140, |c| c.give(0)),
    ("esp_rom_spiflash_config_clk", 0x4000_0150, |c| c.give(0)),
    ("esp_rom_spiflash_config_readmode", 0x4000_0154, |c| {
        c.give(0)
    }),
    // newlib's memory and text (its documentation is the C standard's and POSIX's).
    ("esp_rom_newlib_init_common_mutexes", 0x4000_0350, |c| {
        c.done()
    }),
    ("strcpy", 0x4000_0364, |c| {
        let mut text = c.text(c.arg(1))?;
        text.push(0);
        c.write(c.arg(0), &text)
    }),
    ("strncpy", 0x4000_0368, |c| {
        let n = c.arg(2);
        let text = c.text_of(c.arg(1), n)?;
        let (to, len) = (c.arg(0), text.len() as u32);
        c.write(to, &text)?;
        c.fill(to.wrapping_add(len), 0, n - len)?;
        Ok(CALL + u64::from(n))
    }),
    ("strcmp", 0x4000_036c, |c| c.compare_texts(u32::MAX, |b| b)),
    ("strncmp", 0x4000_0370, |c| c.compare_texts(c.arg(2), |b| b)),
    ("strlen", 0x4000_0374, |c| {
        let n = c.text(c.arg(0))?.len();
        c.give(n as u32)?;
        Ok(CALL + n as u64)
    }),
    ("strstr", 0x4000_0378, |c| c.find_text(|b| b)),
    ("bzero", 0x4000_037c, |c| {
        let n = c.arg(1);
        c.fill(c.arg(0), 0, n)
    }),
    ("isalnum", 0x4000_0388, |c| {
        c.class(|b| b.is_ascii_alphanumeric())
    }),
    ("isalpha", 0x4000_038c, |c| {
        c.class(|b| b.is_ascii_alphabetic())
    }),
    ("isascii", 0x4000_0390, |c| c.give((c.arg(0) < 128).into())),
    ("isblank", 0x4000_0394, |c| {
        c.class(|b| matches!(b, b' ' | b'\t'))
    }),
    ("iscntrl", 0x4000_0398, |c| {
        c.class(|b| b.is_ascii_control())
    }),
    ("isdigit", 0x4000_039c, |c| c.class(|b| b.is_ascii_digit())),
    ("islower", 0x4000_03a0, |c| {
        c.class(|b| b.is_ascii_lowercase())
    }),
    ("isgraph", 0x4000_03a4, |c| {
        c.class(|b| b.is_ascii_graphic())
    }),
    ("isprint", 0x4000_03a8, |c| {
        c.class(|b| matches!(b, b' '..=b'~'))
    }),
    ("ispunct", 0x4000_03ac, |c| {
        c.class(|b| b.is_ascii_punctuation())
    }),
    ("isspace", 0x4000_03b0, |c| {
        c.class(|b| matches!(b, 9..=13 | b' '))
    }),
    ("isupper", 0x4000_03b4, |c| {
        c.class(|b| b.is_ascii_uppercase())
    }),
    ("toupper", 0x4000_03b8, |c| {
        c.letter(|b| b.to_ascii_uppercase())
    }),
    ("tolower", 0x4000_03bc, |c| {
        c.letter(|b| b.to_ascii_lowercase())
    }),
    ("toascii", 0x4000_03c0, |c| c.give(c.arg(0) & 0x7f)),
    ("memccpy", 0x4000_03c4, |c| {
        let (to, from, stop, n) = (c.arg(0), c.arg(1), c.arg(2) as u8, c.arg(3));
        for k in 0..n {
            let b = c.byte(from.wrapping_add(k))?;
            c.write(to.wrapping_add(k), &[b])?;
            if b == stop {
                return c.give(to.wrapping_add(k + 1));
            }
        }
        c.give(0)
    }),
    ("memchr", 0x4000_03c8, |c| {
        let (at, wanted, n) = (c.arg(0), c.arg(1) as u8, c.arg(2));
        for k in 0..n {
            if c.byte(at.wrapping_add(k))? == wanted {
                c.give(at.wrapping_add(k))?;
                return Ok(CALL + u64::from(k));
            }
        }
        c.give(0)?;
        Ok(CALL + u64::from(n))
    }),
    ("memrchr", 0x4000_03cc, |c| {
        let (at, wanted, n) = (c.arg(0), c.arg(1) as u8, c.arg(2));
        for k in (0..n).rev() {
            if c.byte(at.wrapping_add(k))? == wanted {
                return c.give(at.wrapping_add(k));
            }
        }
        c.give(0)
    }),
    ("strcasecmp", 0x4000_03d0, |c| {
        c.compare_texts(u32::MAX, |b| b.to_ascii_lowercase())
    }),
    ("strcasestr", 0x4000_03d4, |c| {
        c.find_text(|b| b.to_ascii_lowercase())
    }),
    ("strcat", 0x4000_03d8, |c| {
        let end = c.arg(0) + c.text(c.arg(0))?.len() as u32;
        let mut more = c.text(c.arg(1))?;
        more.push(0);
        c.write(end, &more)
    }),
    ("strdup", 0x4000_03dc, |c| c.copy_of_text(u32::MAX)),
    ("strchr", 0x4000_03e0, |c| {
        let mut text = c.text(c.arg(0))?;
        text.push(0);
        let wanted = c.arg(1) as u8;
        let k = text.iter().position(|b| *b == wanted);
        c.give(k.map_or(0, |k| c.arg(0) + k as u32))
    }),
    ("strcspn", 0x4000_03e4, |c| c.span(false)),
    ("strcoll", 0x4000_03e8, |c| c.compare_texts(u32::MAX, |b| b)),
    ("strlcat", 0x4000_03ec, |c| {
        let (to, size) = (c.arg(0), c.arg(2));
        let there = c.text_of(to, size)?.len() as u32;
        let from = c.text(c.arg(1))?;
        if there < size {
            let room = (size - there - 1) as usize;
            let mut part = from[..from.len().min(room)].to_vec();
            part.push(0);
            c.write(to + there, &part)?;
        }
        c.give(there + from.len() as u32)
    }),
    ("strlcpy", 0x4000_03f0, |c| {
        let from = c.text(c.arg(1))?;
        if c.arg(2) != 0 {
            let mut part = from[..from.len().min(c.arg(2) as usize - 1)].to_vec();
            part.push(0);
            c.write(c.arg(0), &part)?;
        }
        c.give(from.len() as u32)
    }),
    ("strlwr", 0x4000_03f4, |c| {
        c.change_text(|b| b.to_ascii_lowercase())
    }),
    ("strncasecmp", 0x4000_03f8, |c| {
        c.compare_texts(c.arg(2), |b| b.to_ascii_lowercase())
    }),
    ("strncat", 0x4000_03fc, |c| {
        let end = c.arg(0) + c.text(c.arg(0))?.len() as u32;
        let mut more = c.text_of(c.arg(1), c.arg(2))?;
        more.push(0);
        c.write(end, &more)
    }),
    ("strndup", 0x4000_0400, |c| c.copy_of_text(c.arg(1))),
    ("strnlen", 0x4000_0404, |c| {
        let n = c.text_of(c.arg(0), c.arg(1))?.len();
        c.give(n as u32)
    }),
    ("strrchr", 0x4000_0408, |c| {
        let mut text = c.text(c.arg(0))?;
        text.push(0);
        let wanted = c.arg(1) as u8;
        let k = text.iter().rposition(|b| *b == wanted);
        c.give(k.map_or(0, |k| c.arg(0) + k as u32))
    }),
    ("strsep", 0x4000_040c, |c| {
        let place = c.arg(0);
        let at = c.word(place)?;
        if at == 0 {
            return c.give(0);
        }
        let (text, marks) = (c.text(at)?, c.text(c.arg(1))?);
        let next = match text.iter().position(|b| marks.contains(b)) {
            Some(k) => {
                c.write(at + k as u32, &[0])?;
                at + k as u32 + 1
            }
            None => 0,
        };
        c.write(place, &next.to_le_bytes())?;
        c.give(at)
    }),
    ("strspn", 0x4000_0410, |c| c.span(true)),
    ("strtok_r", 0x4000_0414, |c| {
        let place = c.arg(2);
        let mut at = c.arg(0);
        if at == 0 {
            at = c.word(place)?;
        }
        if at == 0 {
            return c.give(0);
        }
        let (text, marks) = (c.text(at)?, c.text(c.arg(1))?);
        let Some(first) = text.iter().position(|b| !marks.contains(b)) else {
            c.write(place, &[0; 4])?;
            return c.give(0);
        };
        let token = at + first as u32;
        let next = match text[first..].iter().position(|b| marks.contains(b)) {
            Some(k) => {
                c.write(token + k as u32, &[0])?;
                token + k as u32 + 1
            }
            None => 0,
        };
        c.write(place, &next.to_le_bytes())?;
        c.give(token)
    }),
    ("strupr", 0x4000_0418, |c| {
        c.change_text(|b| b.to_ascii_uppercase())
    }),
    // (The buffer's contents are the library's own: ra, sp, then s0 to s11.)
    ("longjmp", 0x4000_041c, |c| {
        let (from, value) = (c.arg(0), c.arg(1));
        for (k, r) in KEPT.into_iter().enumerate() {
            let v = c.word(from + 4 * k as u32)?;
            c.chip.hart.set_x(r, v);
        }
        c.give(value.max(1))
    }),
    ("setjmp", 0x4000_0420, |c| {
        let kept: Vec<u8> = KEPT
            .into_iter()
            .flat_map(|r| c.chip.hart.x(r).to_le_bytes())
            .collect();
        c.write(c.arg(0), &kept)?;
        c.give(0)
    }),
    ("abs", 0x4000_0424, |c| {
        c.give((c.arg(0) as i32).unsigned_abs())
    }),
    ("div", 0x4000_0428, |c| c.divide()),
    ("labs", 0x4000_042c, |c| {
        c.give((c.arg(0) as i32).unsigned_abs())
    }),
    ("ldiv", 0x4000_0430, |c| c.divide()),
    ("qsort", 0x4000_0434, |c| {
        let sort = Sort {
            base: c.arg(0),
            count: c.arg(1),
            size: c.arg(2),
            compare: c.arg(3),
            item: 1,
            low: 0,
            high: 1,
        };
        if sort.size == 0 {
            return c.done();
        }
        c.go_on(Then::Sort(sort))
    }),
    // newlib's, which are the C standard's example and its own; SimF keeps one state for
    // the chip, not one for each task.
    ("rand_r", 0x4000_0438, |c| {
        let place = c.arg(0);
        let mut seed = c.word(place)?;
        if seed == 0 {
            seed = 0x12d5_91c2;
        }
        // Park and Miller's generator, as Schrage computes it.
        let (k, s) = (seed as i32 / 127_773, seed as i32);
        let mut s = 16_807_i32
            .wrapping_mul(s.wrapping_sub(k.wrapping_mul(127_773)))
            .wrapping_sub(2_836_i32.wrapping_mul(k));
        if s < 0 {
            s = s.wrapping_add(0x7fff_ffff);
        }
        c.write(place, &s.to_le_bytes())?;
        c.give(s as u32 & 0x7fff_ffff)
    }),
    ("rand", 0x4000_043c, |c| {
        let next = c
            .chip
            .rom
            .random
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        c.chip.rom.random = next;
        c.give((next >> 32) as u32 & 0x7fff_ffff)
    }),
    ("srand", 0x4000_0440, |c| {
        c.chip.rom.random = c.arg(0).into();
        c.done()
    }),
    ("utoa", 0x4000_0444, |c| c.number_text(false)),
    ("itoa", 0x4000_0448, |c| c.number_text(true)),
    ("atoi", 0x4000_044c, |c| {
        let (v, _) = c.number(c.arg(0), 10, true)?;
        c.give(v)
    }),
    ("atol", 0x4000_0450, |c| {
        let (v, _) = c.number(c.arg(0), 10, true)?;
        c.give(v)
    }),
    ("strtol", 0x4000_0454, |c| c.number_and_end(true)),
    ("strtoul", 0x4000_0458, |c| c.number_and_end(false)),
    // The cache: SimF's flash is read directly, so it only has to say how it is.
    ("Cache_Get_ICache_Line_Size", 0x4000_04b0, |c| c.give(32)),
    ("ROM_Boot_Cache_Init", 0x4000_04c8, |c| c.done()),
    ("Cache_Invalidate_ICache_Items", 0x4000_04cc, |c| c.done()),
    ("Cache_Invalidate_Addr", 0x4000_04d4, |c| c.give(0)),
    ("Cache_Invalidate_ICache_All", 0x4000_04d8, |c| c.done()),
    ("Cache_Suspend_ICache_Autoload", 0x4000_04e4, |c| c.give(0)),
    ("Cache_Resume_ICache_Autoload", 0x4000_04e8, |c| c.done()),
    ("Cache_Disable_ICache", 0x4000_051c, |c| c.give(0)),
    ("Cache_Enable_ICache", 0x4000_0520, |c| c.done()),
    ("Cache_Suspend_ICache", 0x4000_0524, |c| c.give(0)),
    ("Cache_Resume_ICache", 0x4000_0528, |c| c.done()),
    ("Cache_Freeze_ICache_Enable", 0x4000_052c, |c| c.done()),
    ("Cache_Freeze_ICache_Disable", 0x4000_0530, |c| c.done()),
    ("Cache_Set_IDROM_MMU_Size", 0x4000_0548, |c| c.done()),
    ("ets_get_apb_freq", 0x4000_0580, |c| c.give(80_000_000)),
    ("ets_get_xtal_freq", 0x4000_0598, |c| c.give(40_000_000)),
    // (pad, signal, inverted): GPIO_FUNCn_IN_SEL_CFG, with GPIO_SIGn_IN_SEL set (TRM
    // v1.4, Register 5.13).
    ("gpio_matrix_in", 0x4000_05a0, |c| {
        let (pad, signal, inverted) = (c.arg(0), c.arg(1), c.arg(2));
        if signal < 128 {
            let v = pad & 0x1f | (inverted & 1) << 5 | 1 << 6;
            c.register(GPIO + 0x154 + 4 * signal, v)?;
        }
        c.done()
    }),
    // (pad, signal, inverted, enable inverted): GPIO_FUNCn_OUT_SEL_CFG (Register 5.14), and
    // GPIO_ENABLE_W1TS.
    ("gpio_matrix_out", 0x4000_05a4, |c| {
        let (pad, signal) = (c.arg(0), c.arg(1));
        if pad < 22 {
            c.register(GPIO + 0x24, 1 << pad)?;
            let v = signal & 0xff | (c.arg(2) & 1) << 8 | (c.arg(3) & 1) << 10;
            c.register(GPIO + 0x554 + 4 * pad, v)?;
        }
        c.done()
    }),
    // IO_MUX_GPIOn_REG (Register 5.20): FUN_WPD is bit 7, FUN_WPU 8, FUN_IE 9, MCU_SEL
    // from 12, whose 1 is the GPIO function.
    ("gpio_pad_input_disable", 0x4000_05b8, |c| {
        c.pad(|v| v & !(1 << 9))
    }),
    ("gpio_pad_input_enable", 0x4000_05bc, |c| {
        c.pad(|v| v | 1 << 9)
    }),
    ("gpio_pad_pulldown", 0x4000_05c0, |c| {
        c.pad(|v| v & !(1 << 8) | 1 << 7)
    }),
    ("gpio_pad_pullup", 0x4000_05c4, |c| {
        c.pad(|v| v & !(1 << 7) | 1 << 8)
    }),
    ("gpio_pad_select_gpio", 0x4000_05c8, |c| {
        c.pad(|v| v & !(7 << 12) | 1 << 12)
    }),
    // The CPU's interrupts, 1 to 31, in INTERRUPT_CORE0's registers (TRM v1.4 §8.5).
    ("esprv_intc_int_set_priority", 0x4000_05e0, |c| {
        let (n, priority) = (c.arg(0) & 31, c.arg(1));
        c.register(INTERRUPT + 0x114 + 4 * n, priority)?;
        c.done()
    }),
    ("esprv_intc_int_set_threshold", 0x4000_05e4, |c| {
        let v = c.arg(0);
        c.register(INTERRUPT + 0x194, v)?;
        c.done()
    }),
    ("esprv_intc_int_enable", 0x4000_05e8, |c| {
        c.interrupts(|on, mask| on | mask)
    }),
    ("esprv_intc_int_disable", 0x4000_05ec, |c| {
        c.interrupts(|on, mask| on & !mask)
    }),
    ("esprv_intc_int_set_type", 0x4000_05f0, |c| {
        let (n, edge) = (c.arg(0) & 31, c.arg(1) & 1);
        let old = c.load(INTERRUPT + 0x108)?;
        c.register(INTERRUPT + 0x108, old & !(1 << n) | edge << n)?;
        c.done()
    }),
    // (CPU, source, interrupt)
    ("intr_matrix_set", 0x4000_05f4, |c| {
        let (source, interrupt) = (c.arg(1), c.arg(2));
        if source < 62 {
            c.register(INTERRUPT + 4 * source, interrupt)?;
        }
        c.done()
    }),
    // The Bluetooth controller's data in the ROM: SimF answers the controller's functions
    // itself (see [`simf_radio`]).
    ("btdm_controller_rom_data_init", 0x4000_08ec, |c| c.done()),
    ("ets_isr_mask", 0x4000_0608, |c| {
        c.interrupts(|on, mask| on & !mask)
    }),
    ("ets_isr_unmask", 0x4000_060c, |c| {
        c.interrupts(|on, mask| on | mask)
    }),
    ("MD5Init", 0x4000_0614, |c| {
        c.write(c.arg(0), &esp::Md5::default().bytes()[..24])
    }),
    ("MD5Update", 0x4000_0618, |c| {
        let bytes = c.read(c.arg(1), c.arg(2))?;
        let mut md5 = c.md5(c.arg(0))?;
        md5.update(&bytes);
        c.write(c.arg(0), &md5.bytes())?;
        Ok(CALL + 12 * bytes.len() as u64)
    }),
    // (digest, context)
    ("MD5Final", 0x4000_061c, |c| {
        let digest = c.md5(c.arg(1))?.finish();
        c.write(c.arg(0), &digest)
    }),
    // (crc, bytes, length)
    ("crc32_le", 0x4000_0628, |c| {
        let bytes = c.read(c.arg(1), c.arg(2))?;
        c.give(esp::crc32(c.arg(0), &bytes))?;
        Ok(CALL + 4 * bytes.len() as u64)
    }),
    ("esp_crc8", 0x4000_0640, |c| {
        let bytes = c.read(c.arg(0), c.arg(1))?;
        c.give(esp::crc8(&bytes).into())
    }),
    ("ets_jtag_enable_temporarily", 0x4000_067c, |c| c.done()),
    ("ets_efuse_clear_program_registers", 0x4000_06d8, |c| {
        c.done()
    }),
    ("ets_efuse_rs_calculate", 0x4000_06f0, |c| c.done()),
    ("ets_efuse_get_spiconfig", 0x4000_071c, |c| c.give(0)),
    ("ets_efuse_get_wp_pad", 0x4000_072c, |c| c.give(0)),
    // The compiler's library (GCC internals, "The GCC low-level runtime library").
    ("__adddf3", 0x4000_076c, |c| {
        c.give_f64(c.double(0) + c.double(2))
    }),
    ("__addsf3", 0x4000_0770, |c| {
        c.give_f32(c.single(0) + c.single(1))
    }),
    ("__ashldi3", 0x4000_077c, |c| {
        c.give_wide(c.wide(0).unbounded_shl(c.arg(2)))
    }),
    ("__ashrdi3", 0x4000_0780, |c| {
        c.give_wide((c.wide(0) as i64).unbounded_shr(c.arg(2)) as u64)
    }),
    ("__bswapdi2", 0x4000_0784, |c| {
        c.give_wide(c.wide(0).swap_bytes())
    }),
    ("__bswapsi2", 0x4000_0788, |c| c.give(c.arg(0).swap_bytes())),
    ("__clear_cache", 0x4000_078c, |c| c.done()),
    ("__clzdi2", 0x4000_0798, |c| {
        c.give(c.wide(0).leading_zeros())
    }),
    ("__clzsi2", 0x4000_079c, |c| {
        c.give(c.arg(0).leading_zeros())
    }),
    ("__cmpdi2", 0x4000_07a0, |c| {
        c.give((1 + (c.wide(0) as i64).cmp(&(c.wide(2) as i64)) as i32) as u32)
    }),
    ("__ctzdi2", 0x4000_07a4, |c| {
        c.give(c.wide(0).trailing_zeros())
    }),
    ("__ctzsi2", 0x4000_07a8, |c| {
        c.give(c.arg(0).trailing_zeros())
    }),
    ("__divdf3", 0x4000_07b0, |c| {
        c.give_f64(c.double(0) / c.double(2))
    }),
    ("__divsf3", 0x4000_07bc, |c| {
        c.give_f32(c.single(0) / c.single(1))
    }),
    ("__divsi3", 0x4000_07c0, |c| {
        let (a, b) = (c.arg(0) as i32, c.arg(1) as i32);
        c.give(if b == 0 { -1 } else { a.wrapping_div(b) } as u32)
    }),
    ("__eqdf2", 0x4000_07c4, |c| {
        c.compare(c.double(0), c.double(2), 1)
    }),
    ("__eqsf2", 0x4000_07c8, |c| c.compare_singles(1)),
    ("__extendsfdf2", 0x4000_07cc, |c| {
        c.give_f64(c.single(0).into())
    }),
    ("__ffsdi2", 0x4000_07d0, |c| {
        let v = c.wide(0);
        c.give(if v == 0 { 0 } else { v.trailing_zeros() + 1 })
    }),
    ("__ffssi2", 0x4000_07d4, |c| {
        let v = c.arg(0);
        c.give(if v == 0 { 0 } else { v.trailing_zeros() + 1 })
    }),
    ("__fixdfdi", 0x4000_07d8, |c| {
        c.give_wide(c.double(0) as i64 as u64)
    }),
    ("__fixdfsi", 0x4000_07dc, |c| {
        c.give(c.double(0) as i32 as u32)
    }),
    ("__fixsfdi", 0x4000_07e0, |c| {
        c.give_wide(c.single(0) as i64 as u64)
    }),
    ("__fixsfsi", 0x4000_07e4, |c| {
        c.give(c.single(0) as i32 as u32)
    }),
    ("__fixunsdfsi", 0x4000_07e8, |c| c.give(c.double(0) as u32)),
    ("__fixunssfdi", 0x4000_07ec, |c| {
        c.give_wide(c.single(0) as u64)
    }),
    ("__fixunssfsi", 0x4000_07f0, |c| c.give(c.single(0) as u32)),
    ("__floatdidf", 0x4000_07f4, |c| {
        c.give_f64(c.wide(0) as i64 as f64)
    }),
    ("__floatdisf", 0x4000_07f8, |c| {
        c.give_f32(c.wide(0) as i64 as f32)
    }),
    ("__floatsidf", 0x4000_07fc, |c| {
        c.give_f64((c.arg(0) as i32).into())
    }),
    ("__floatsisf", 0x4000_0800, |c| {
        c.give_f32(c.arg(0) as i32 as f32)
    }),
    ("__floatundidf", 0x4000_0804, |c| {
        c.give_f64(c.wide(0) as f64)
    }),
    ("__floatundisf", 0x4000_0808, |c| {
        c.give_f32(c.wide(0) as f32)
    }),
    ("__floatunsidf", 0x4000_080c, |c| {
        c.give_f64(c.arg(0).into())
    }),
    ("__floatunsisf", 0x4000_0810, |c| {
        c.give_f32(c.arg(0) as f32)
    }),
    // Comparisons: what each gives for a NaN is its last argument here.
    ("__gedf2", 0x4000_0818, |c| {
        c.compare(c.double(0), c.double(2), -1)
    }),
    ("__gesf2", 0x4000_081c, |c| c.compare_singles(-1)),
    ("__gtdf2", 0x4000_0820, |c| {
        c.compare(c.double(0), c.double(2), -1)
    }),
    ("__gtsf2", 0x4000_0824, |c| c.compare_singles(-1)),
    ("__ledf2", 0x4000_0828, |c| {
        c.compare(c.double(0), c.double(2), 1)
    }),
    ("__lesf2", 0x4000_082c, |c| c.compare_singles(1)),
    ("__lshrdi3", 0x4000_0830, |c| {
        c.give_wide(c.wide(0).unbounded_shr(c.arg(2)))
    }),
    ("__ltdf2", 0x4000_0834, |c| {
        c.compare(c.double(0), c.double(2), 1)
    }),
    ("__ltsf2", 0x4000_0838, |c| c.compare_singles(1)),
    ("__modsi3", 0x4000_0840, |c| {
        let (a, b) = (c.arg(0) as i32, c.arg(1) as i32);
        c.give(if b == 0 { a } else { a.wrapping_rem(b) } as u32)
    }),
    ("__muldf3", 0x4000_0848, |c| {
        c.give_f64(c.double(0) * c.double(2))
    }),
    ("__mulsf3", 0x4000_0854, |c| {
        c.give_f32(c.single(0) * c.single(1))
    }),
    ("__mulsi3", 0x4000_0858, |c| {
        c.give(c.arg(0).wrapping_mul(c.arg(1)))
    }),
    ("__nedf2", 0x4000_0864, |c| {
        c.compare(c.double(0), c.double(2), 1)
    }),
    ("__negdf2", 0x4000_0868, |c| {
        c.give_wide(c.wide(0) ^ 1 << 63)
    }),
    ("__negdi2", 0x4000_086c, |c| {
        c.give_wide(c.wide(0).wrapping_neg())
    }),
    ("__negsf2", 0x4000_0870, |c| c.give(c.arg(0) ^ 1 << 31)),
    ("__nesf2", 0x4000_087c, |c| c.compare_singles(1)),
    ("__paritysi2", 0x4000_0880, |c| {
        c.give(c.arg(0).count_ones() & 1)
    }),
    ("__popcountdi2", 0x4000_0884, |c| {
        c.give(c.wide(0).count_ones())
    }),
    ("__popcountsi2", 0x4000_0888, |c| {
        c.give(c.arg(0).count_ones())
    }),
    ("__powidf2", 0x4000_088c, |c| {
        c.give_f64(c.double(0).powi(c.arg(2) as i32))
    }),
    ("__powisf2", 0x4000_0890, |c| {
        c.give_f32(c.single(0).powi(c.arg(1) as i32))
    }),
    ("__subdf3", 0x4000_0894, |c| {
        c.give_f64(c.double(0) - c.double(2))
    }),
    ("__subsf3", 0x4000_0898, |c| {
        c.give_f32(c.single(0) - c.single(1))
    }),
    ("__truncdfsf2", 0x4000_08a4, |c| {
        c.give_f32(c.double(0) as f32)
    }),
    ("__ucmpdi2", 0x4000_08a8, |c| {
        c.give((1 + c.wide(0).cmp(&c.wide(2)) as i32) as u32)
    }),
    ("__udivsi3", 0x4000_08b4, |c| {
        c.give(c.arg(0).checked_div(c.arg(1)).unwrap_or(u32::MAX))
    }),
    ("__umodsi3", 0x4000_08c0, |c| {
        c.give(c.arg(0).checked_rem(c.arg(1)).unwrap_or(c.arg(0)))
    }),
    ("__unorddf2", 0x4000_08c4, |c| {
        c.give((c.double(0).is_nan() || c.double(2).is_nan()).into())
    }),
    ("__unordsf2", 0x4000_08c8, |c| {
        c.give((c.single(0).is_nan() || c.single(1).is_nan()).into())
    }),
    // (block, host, register, high bit, low bit), and the value to write.
    ("rom_i2c_readReg_Mask", 0x4000_1958, |c| {
        let (old, mask, low) = c.analog();
        c.give((old & mask) >> low)
    }),
    ("rom_i2c_writeReg_Mask", 0x4000_1960, |c| {
        let (old, mask, low) = c.analog();
        let key = (c.arg(0) as u8, c.arg(1) as u8, c.arg(2) as u8);
        let new = old & !mask | c.arg(5) << low & mask;
        c.chip.soc.peripherals.analog.insert(key, new as u8);
        c.done()
    }),
];

const GPIO: u32 = 0x6000_4000;
const IO_MUX: u32 = 0x6000_9000;
const INTERRUPT: u32 = 0x600C_2000;

/// `syscall_table_ptr`: the program's table of functions for the library.
const SYSTEM_CALLS: u32 = 0x3fcd_ffe0;

/// `rom_spiflash_legacy_data`: the address of what the ROM keeps of the flash (ESP-IDF's
/// `rom/spi_flash.h`, esp_rom_spiflash_legacy_data_t), its identifier first.
const FLASH_DATA: u32 = 0x3fcd_fff0;
/// Where SimF keeps it: in the ROM's memory, where no name is.
const FLASH_CHIP: u32 = 0x3fcd_f700;

/// What the ROM and the bootloader leave in the ROM's variables.
pub(crate) fn prepare(sram: &mut Paged, flash_size: u32) {
    let chip = [
        esp::flash::Flash::id(),
        flash_size,
        0x1_0000,
        0x1000,
        0x100,
        0xffff,
    ];
    let mut word = |at: u32, v: u32| sram.store(at - map::SRAM1_DBUS.start, Width::Word, v);
    word(FLASH_DATA, FLASH_CHIP);
    for (k, v) in chip.into_iter().enumerate() {
        word(FLASH_CHIP + 4 * k as u32, v);
    }
}

/// `ets_rom_layout_p`, a word of the ROM: the address of what the ROM says of its own memory
/// (ESP-IDF's `rom/rom_layout.h`, ets_rom_layout_t).
const LAYOUT: u32 = 0x3ff1_fffc;
/// Where SimF keeps it, at the start of the ROM's data.
const LAYOUT_AT: u32 = map::ROM1_DBUS.start;
/// Its second word, where the memory the ROM reserves starts, which a program's heap ends
/// at. No document gives it: this is what is commonly seen, below every name of the
/// ROM's scripts.
const RESERVED: u32 = 0x3fcd_f060;

/// A word of the ROM's data, of those SimF has. (The rest of the table is of the Bluetooth
/// and Wi-Fi libraries' memory, which SimF does not use: empty.)
pub(crate) fn data(address: u32) -> Option<u32> {
    match address {
        LAYOUT => Some(LAYOUT_AT),
        LAYOUT_AT..=0x3ff0_00ff => Some(if address == LAYOUT_AT + 4 {
            RESERVED
        } else {
            0
        }),
        _ => None,
    }
}

/// ra, sp, s0, s1, and s2 to s11.
const KEPT: [usize; 14] = [1, 2, 8, 9, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27];

const CALL: u64 = 8;

/// Where a function the ROM calls returns to SimF: an address the ROM does not use.
pub(crate) const BACK: u32 = 0x4005_FFC0;
/// The stack a function that calls back takes.
const FRAME: u32 = 32;

/// The state the ROM's functions keep, that no memory of the program shows.
#[derive(Debug, Clone)]
pub(crate) struct State {
    random: u64,
    /// The functions waiting for one of the program's, by the stack pointer they left it,
    /// with the address each returns to.
    waiting: HashMap<u32, (Then, u32)>,
}

impl Default for State {
    fn default() -> Self {
        State {
            // srand(1), the C standard's start.
            random: 1,
            waiting: HashMap::new(),
        }
    }
}

/// How a function goes on when the program's returns.
#[derive(Debug, Clone)]
enum Then {
    Sort(Sort),
    /// `strdup`: the task's `struct _reent` for the memory asked, then that memory.
    Reent(Vec<u8>),
    Copy(Vec<u8>),
}

/// `qsort`, by insertion: the items before `item` are in order, and its place is between
/// `low` and `high`.
#[derive(Debug, Clone)]
struct Sort {
    base: u32,
    count: u32,
    size: u32,
    compare: u32,
    item: u32,
    low: u32,
    high: u32,
}

impl Sort {
    fn at(&self, k: u32) -> u32 {
        self.base.wrapping_add(k.wrapping_mul(self.size))
    }

    fn middle(&self) -> u32 {
        self.low + (self.high - self.low) / 2
    }
}

/// A call of a ROM function.
struct Call<'a> {
    chip: &'a mut Esp32c3,
    name: &'static str,
    now: Ticks,
    cycle: Ticks,
    /// Where it goes on, if not in its caller.
    to: Option<u32>,
}

const A0: usize = 10;

impl Call<'_> {
    fn hart(&self) -> &Hart {
        &self.chip.hart
    }

    fn arg(&self, k: u32) -> u32 {
        if k < 8 {
            self.hart().x(A0 + k as usize)
        } else {
            let at = self.hart().x(2) + 4 * (k - 8);
            self.word(at).unwrap_or(0)
        }
    }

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
        self.chip.hart.set_x(A0, value);
    }

    fn done(&self) -> Result<u64, Esp32c3Error> {
        Ok(CALL)
    }

    fn give(&mut self, value: u32) -> Result<u64, Esp32c3Error> {
        self.result(value);
        Ok(CALL)
    }

    fn give_wide(&mut self, value: u64) -> Result<u64, Esp32c3Error> {
        self.result(value as u32);
        self.chip.hart.set_x(A0 + 1, (value >> 32) as u32);
        Ok(2 * CALL)
    }

    /// (The compiler's library gives the default NaN.)
    fn give_f32(&mut self, value: f32) -> Result<u64, Esp32c3Error> {
        self.give(if value.is_nan() {
            0x7fc0_0000
        } else {
            value.to_bits()
        })?;
        Ok(4 * CALL)
    }

    fn give_f64(&mut self, value: f64) -> Result<u64, Esp32c3Error> {
        self.give_wide(if value.is_nan() {
            0x7ff8 << 48
        } else {
            value.to_bits()
        })?;
        Ok(6 * CALL)
    }

    fn compare(&mut self, a: f64, b: f64, unordered: i32) -> Result<u64, Esp32c3Error> {
        let v = a.partial_cmp(&b).map_or(unordered, |o| o as i32);
        self.give(v as u32)
    }

    fn compare_singles(&mut self, unordered: i32) -> Result<u64, Esp32c3Error> {
        self.compare(self.single(0).into(), self.single(1).into(), unordered)
    }

    /// Quotient and remainder, in a0 and a1.
    fn divide(&mut self) -> Result<u64, Esp32c3Error> {
        let (a, b) = (self.arg(0) as i32, self.arg(1) as i32);
        let (q, r) = match b {
            0 => (-1, a),
            b => (a.wrapping_div(b), a.wrapping_rem(b)),
        };
        self.give_wide(u64::from(q as u32) | u64::from(r as u32) << 32)
    }

    fn fault(&self, address: u32, write: bool) -> Esp32c3Error {
        Esp32c3Error::RomFault {
            function: self.name,
            address,
            write,
        }
    }

    fn byte(&self, at: u32) -> Result<u8, Esp32c3Error> {
        if !self.hart().data_allowed(at, 1, false) {
            return Err(self.fault(at, false));
        }
        self.chip.soc.peek(at).ok_or_else(|| self.fault(at, false))
    }

    fn read(&self, from: u32, count: u32) -> Result<Vec<u8>, Esp32c3Error> {
        (0..count)
            .map(|k| self.byte(from.wrapping_add(k)))
            .collect()
    }

    fn word(&self, at: u32) -> Result<u32, Esp32c3Error> {
        let bytes = self.read(at, 4)?;
        Ok(u32::from_le_bytes(std::array::from_fn(|k| bytes[k])))
    }

    fn write(&mut self, to: u32, bytes: &[u8]) -> Result<u64, Esp32c3Error> {
        for (k, b) in bytes.iter().enumerate() {
            let at = to.wrapping_add(k as u32);
            if !self.hart().data_allowed(at, 1, true) || !self.chip.soc.poke(at, *b) {
                return Err(self.fault(at, true));
            }
        }
        Ok(CALL + bytes.len() as u64)
    }

    fn fill(&mut self, to: u32, value: u8, count: u32) -> Result<u64, Esp32c3Error> {
        for k in 0..count {
            self.write(to.wrapping_add(k), &[value])?;
        }
        Ok(CALL + u64::from(count.div_ceil(4)))
    }

    /// The text at `at`, up to its end or `most` bytes.
    fn text_of(&self, at: u32, most: u32) -> Result<Vec<u8>, Esp32c3Error> {
        let mut out = Vec::new();
        while (out.len() as u32) < most {
            match self.byte(at.wrapping_add(out.len() as u32))? {
                0 => break,
                b => out.push(b),
            }
        }
        Ok(out)
    }

    fn text(&self, at: u32) -> Result<Vec<u8>, Esp32c3Error> {
        self.text_of(at, u32::MAX)
    }

    /// The difference of the first bytes of two texts that differ, as `change` sees them.
    fn compare_texts(&mut self, most: u32, change: fn(u8) -> u8) -> Result<u64, Esp32c3Error> {
        for k in 0..most {
            let a = change(self.byte(self.arg(0).wrapping_add(k))?);
            let b = change(self.byte(self.arg(1).wrapping_add(k))?);
            if a != b || a == 0 {
                self.give((i32::from(a) - i32::from(b)) as u32)?;
                return Ok(CALL + 2 * u64::from(k));
            }
        }
        self.give(0)?;
        Ok(CALL + 2 * u64::from(most))
    }

    fn find_text(&mut self, change: fn(u8) -> u8) -> Result<u64, Esp32c3Error> {
        let see = |text: Vec<u8>| -> Vec<u8> { text.into_iter().map(change).collect() };
        let (text, wanted) = (see(self.text(self.arg(0))?), see(self.text(self.arg(1))?));
        let found = if wanted.is_empty() {
            Some(0)
        } else {
            text.windows(wanted.len()).position(|w| w == wanted)
        };
        self.give(found.map_or(0, |k| self.arg(0) + k as u32))?;
        Ok(CALL + 2 * text.len() as u64)
    }

    fn change_text(&mut self, change: fn(u8) -> u8) -> Result<u64, Esp32c3Error> {
        let text: Vec<u8> = self.text(self.arg(0))?.into_iter().map(change).collect();
        self.write(self.arg(0), &text)
    }

    /// How many bytes at the start of a text are among others (`inside`), or are not.
    fn span(&mut self, inside: bool) -> Result<u64, Esp32c3Error> {
        let (text, set) = (self.text(self.arg(0))?, self.text(self.arg(1))?);
        let n = text
            .iter()
            .take_while(|b| set.contains(b) == inside)
            .count();
        self.give(n as u32)
    }

    fn class(&mut self, is: fn(u8) -> bool) -> Result<u64, Esp32c3Error> {
        let v = u8::try_from(self.arg(0)).is_ok_and(is);
        self.give(v.into())
    }

    fn letter(&mut self, change: fn(u8) -> u8) -> Result<u64, Esp32c3Error> {
        let v = self.arg(0);
        self.give(u8::try_from(v).map_or(v, |b| change(b).into()))
    }

    /// `utoa` and `itoa`: a sign only in base 10.
    fn number_text(&mut self, signed: bool) -> Result<u64, Esp32c3Error> {
        let (value, to, base) = (self.arg(0), self.arg(1), self.arg(2));
        if !(2..=36).contains(&base) {
            self.write(to, &[0])?;
            return self.give(0);
        }
        let negative = signed && base == 10 && (value as i32) < 0;
        let mut left = if negative {
            value.wrapping_neg()
        } else {
            value
        };
        let mut text = vec![0];
        loop {
            text.push(char::from_digit(left % base, base).unwrap_or('0') as u8);
            left /= base;
            if left == 0 {
                break;
            }
        }
        if negative {
            text.push(b'-');
        }
        text.reverse();
        self.write(to, &text)?;
        self.give(to)?;
        Ok(CALL + 40 * text.len() as u64)
    }

    /// The number at the start of a text (C standard, `strtol`), and its length there; 0
    /// if there is none. Too large, it is the largest.
    fn number(&self, at: u32, base: u32, signed: bool) -> Result<(u32, u32), Esp32c3Error> {
        let text = self.text(at)?;
        let mut k = text
            .iter()
            .take_while(|b| matches!(b, 9..=13 | b' '))
            .count();
        let negative = text.get(k) == Some(&b'-');
        if matches!(text.get(k), Some(b'-' | b'+')) {
            k += 1;
        }
        let digit = |k: usize, base: u32| text.get(k).and_then(|b| char::from(*b).to_digit(base));
        let hex = text.get(k) == Some(&b'0')
            && matches!(text.get(k + 1), Some(b'x' | b'X'))
            && digit(k + 2, 16).is_some();
        let base = match base {
            0 | 16 if hex => {
                k += 2;
                16
            }
            0 if text.get(k) == Some(&b'0') => 8,
            0 => 10,
            base => base,
        };
        if !(2..=36).contains(&base) {
            return Ok((0, 0));
        }
        let first = k;
        let mut v = 0u64;
        while let Some(d) = digit(k, base) {
            v = (v * u64::from(base) + u64::from(d)).min(1 << 40);
            k += 1;
        }
        if k == first {
            return Ok((0, 0));
        }
        let v = match (signed, negative) {
            (true, false) => v.min(0x7fff_ffff) as u32,
            (true, true) => (v.min(0x8000_0000) as u32).wrapping_neg(),
            (false, _) if v > 0xffff_ffff => u32::MAX,
            (false, true) => (v as u32).wrapping_neg(),
            (false, false) => v as u32,
        };
        Ok((v, k as u32))
    }

    fn number_and_end(&mut self, signed: bool) -> Result<u64, Esp32c3Error> {
        let (at, end) = (self.arg(0), self.arg(1));
        let (v, length) = self.number(at, self.arg(2), signed)?;
        if end != 0 {
            self.write(end, &(at + length).to_le_bytes())?;
        }
        self.give(v)?;
        Ok(CALL + 8 * u64::from(length))
    }

    fn md5(&self, context: u32) -> Result<esp::Md5, Esp32c3Error> {
        let bytes = self.read(context, 88)?;
        Ok(esp::Md5::from_bytes(&std::array::from_fn(|k| bytes[k])))
    }

    /// An analog register's value, the mask of the bits asked for and the lowest.
    fn analog(&self) -> (u32, u32, u32) {
        let key = (self.arg(0) as u8, self.arg(1) as u8, self.arg(2) as u8);
        let (high, low) = (self.arg(3) & 7, self.arg(4) & 7);
        let old = self.chip.soc.peripherals.analog.get(&key).copied();
        let mask = ((2 << (high - low.min(high))) - 1) << low;
        (old.unwrap_or(0).into(), mask, low)
    }

    fn load(&mut self, address: u32) -> Result<u32, Esp32c3Error> {
        self.chip.soc.now = self.now;
        self.chip
            .soc
            .load(address, Width::Word)
            .map_err(|_| self.fault(address, false))
    }

    fn register(&mut self, address: u32, value: u32) -> Result<(), Esp32c3Error> {
        self.chip.soc.now = self.now;
        self.chip
            .soc
            .store(address, Width::Word, value)
            .map_err(|_| self.fault(address, true))
    }

    fn pad(&mut self, change: fn(u32) -> u32) -> Result<u64, Esp32c3Error> {
        let pad = self.arg(0);
        if pad < 22 {
            let address = IO_MUX + 4 + 4 * pad;
            let old = self.load(address)?;
            self.register(address, change(old))?;
        }
        self.done()
    }

    /// INTERRUPT_CORE0_CPU_INT_ENABLE_REG, with a0's mask.
    fn interrupts(&mut self, change: fn(u32, u32) -> u32) -> Result<u64, Esp32c3Error> {
        let mask = self.arg(0);
        let old = self.load(INTERRUPT + 0x104)?;
        self.register(INTERRUPT + 0x104, change(old, mask))?;
        self.done()
    }

    fn formatted(&self) -> Result<Vec<u8>, Esp32c3Error> {
        esp::printf(|k| self.arg(k), |at| self.chip.soc.peek(at))
            .map_err(|address| self.fault(address, false))
    }

    /// Sends bytes through UART0, waiting while its FIFO is full.
    fn print(&mut self, bytes: &[u8]) -> Result<u64, Esp32c3Error> {
        let start = self.now;
        let mut at = start;
        let ends = bytes.iter().flat_map(|b| match b {
            b'\n' => vec![b'\r', b'\n'],
            b => vec![*b],
        });
        for b in ends {
            let room = self.chip.soc.peripherals.uart_room(0, at);
            if room > at {
                let wait = (room - start).div_ceil(self.cycle);
                let until = self.chip.wait_to_a_reset(wait);
                if until < wait {
                    // The reset comes first.
                    return Ok(until);
                }
                at = start + wait * self.cycle;
                self.chip.advance(at);
            }
            self.chip.soc.now = at;
            let stored = self.chip.soc.store(UART0_FIFO, Width::Byte, b.into());
            self.chip.soc.now = start;
            stored.map_err(|_| self.fault(UART0_FIFO, true))?;
        }
        Ok(CALL * (1 + bytes.len() as u64) + (at - start) / self.cycle)
    }

    /// `strdup` and `strndup`: the memory comes from the program's `malloc`, through its
    /// table of functions.
    fn copy_of_text(&mut self, most: u32) -> Result<u64, Esp32c3Error> {
        let mut text = self.text_of(self.arg(0), most)?;
        text.push(0);
        let function = self.system_call(0)?;
        self.ask(function, [0; 2], Then::Reent(text))
    }

    /// The function `k` of the program's table (`struct syscall_stub_table`).
    fn system_call(&self, k: u32) -> Result<u32, Esp32c3Error> {
        self.word(self.word(SYSTEM_CALLS)? + 4 * k)
    }

    /// Calls the program's `function`, to go on with `then` when it returns.
    fn ask(&mut self, function: u32, args: [u32; 2], then: Then) -> Result<u64, Esp32c3Error> {
        let sp = self.hart().x(2).wrapping_sub(FRAME);
        let back = self.hart().x(1);
        let hart = &mut self.chip.hart;
        hart.set_x(2, sp);
        hart.set_x(1, BACK);
        for (k, v) in args.into_iter().enumerate() {
            hart.set_x(A0 + k, v);
        }
        self.chip.rom.waiting.insert(sp, (then, back));
        self.to = Some(function);
        self.done()
    }

    fn go_on(&mut self, then: Then) -> Result<u64, Esp32c3Error> {
        let result = self.arg(0);
        match then {
            Then::Reent(text) => {
                let function = self.system_call(1)?;
                self.ask(function, [result, text.len() as u32], Then::Copy(text))
            }
            Then::Copy(text) => {
                if result != 0 {
                    self.write(result, &text)?;
                }
                self.give(result)
            }
            Then::Sort(mut s) => loop {
                if s.item >= s.count {
                    return self.done();
                }
                if s.low < s.high {
                    let args = [s.at(s.item), s.at(s.middle())];
                    let compare = s.compare;
                    return self.ask(compare, args, Then::Sort(s));
                }
                // Its place is found: the items from there on move one up.
                let moved = s.read_range(self, s.low, s.item)?;
                let item = s.read_range(self, s.item, s.item + 1)?;
                self.write(s.at(s.low), &item)?;
                self.write(s.at(s.low + 1), &moved)?;
                s.item += 1;
                (s.low, s.high) = (0, s.item);
            },
        }
    }
}

impl Sort {
    fn read_range(&self, call: &Call, from: u32, to: u32) -> Result<Vec<u8>, Esp32c3Error> {
        call.read(self.at(from), (to - from) * self.size)
    }
}

fn find(address: u32) -> Option<(&'static str, Function)> {
    static BY_ADDRESS: LazyLock<HashMap<u32, (&'static str, Function)>> =
        LazyLock::new(|| FUNCTIONS.iter().map(|f| (f.1, (f.0, f.2))).collect());
    BY_ADDRESS.get(&address).copied()
}

/// Runs the function at `pc`, if there is one, or goes on with the one that waited for the
/// program there: its cycles.
pub(crate) fn call(chip: &mut Esp32c3, pc: u32) -> Option<Result<u64, Esp32c3Error>> {
    let (now, cycle) = (chip.now(), chip.cycle_ticks());
    let mut call = Call {
        chip,
        name: "",
        now,
        cycle,
        to: None,
    };
    let result = if pc == BACK {
        let sp = call.hart().x(2);
        let (then, back) = call.chip.rom.waiting.remove(&sp)?;
        call.name = "qsort or strdup";
        let hart = &mut call.chip.hart;
        hart.set_x(2, sp.wrapping_add(FRAME));
        hart.set_x(1, back);
        let then = match then {
            Then::Sort(mut s) => {
                // Below the middle one, or not (equal ones keep their order).
                let middle = s.middle();
                if (call.arg(0) as i32) < 0 {
                    s.high = middle;
                } else {
                    s.low = middle + 1;
                }
                Then::Sort(s)
            }
            other => other,
        };
        call.go_on(then)
    } else {
        let (name, function) = find(pc)?;
        call.name = name;
        function(&mut call)
    };
    let to = call.to;
    Some(result.inspect(|_| {
        let back = to.unwrap_or(chip.hart.x(1));
        chip.hart.set_pc(back);
    }))
}

const _: () = assert!(map::ROM_IBUS.end > BACK);

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    /// Each function has its own name and its own place among the ROM's jumps, which are 4
    /// bytes long and end before 0x4000_2000 (`esp32c3.rom*.ld`).
    #[test]
    fn no_two_functions_share_a_name_or_an_address() {
        let names: BTreeSet<_> = FUNCTIONS.iter().map(|f| f.0).collect();
        let addresses: BTreeSet<_> = FUNCTIONS.iter().map(|f| f.1).collect();
        assert_eq!(names.len(), FUNCTIONS.len());
        assert_eq!(addresses.len(), FUNCTIONS.len());
        let place = |a: &u32| a.is_multiple_of(4) && (0x4000_0000..0x4000_2000).contains(a);
        assert!(addresses.iter().all(place));
    }
}
