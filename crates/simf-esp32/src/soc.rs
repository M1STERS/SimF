//! Everything around the cores: the memories on their buses and the peripherals.

use std::sync::Arc;

use simf_xtensa::{Bus, Fault, Width};

use crate::chip::Ticks;
use crate::error::Esp32Error;
use crate::map;
use crate::memory::Paged;
use crate::peripherals::Peripherals;

/// The size of a page the flash cache's MMU maps.
const PAGE: u32 = 0x1_0000;

/// The MMU table's entries that are not mapped (bit 8 marks them invalid).
const INVALID: u32 = 1 << 8;

/// The two tables of the flash cache's MMU (DPORT's 0x3ff1_0000 and 0x3ff1_2000): which
/// 64 KB page of the flash each 64 KB page of the windows shows.
#[derive(Debug, Clone)]
pub(crate) struct FlashMap {
    pub(crate) entries: [[u32; 256]; 2],
}

impl FlashMap {
    pub(crate) fn new() -> Self {
        FlashMap {
            entries: [[INVALID; 256]; 2],
        }
    }

    /// The table's entry for an address of a flash window.
    #[inline(always)]
    pub(crate) fn index(address: u32) -> usize {
        if map::DROM.contains(address) {
            ((address - map::DROM.start) / PAGE) as usize
        } else {
            // 0x4000_0000 and up: 64 to 255, by the address's bits 23:16.
            (64 + ((address & 0x00ff_ffff) / PAGE)) as usize & 255
        }
    }

    /// Where in the flash `address` is.
    #[inline(always)]
    fn offset(&self, core: usize, address: u32) -> Option<usize> {
        let entry = self.entries[core & 1][Self::index(address) & 255];
        (entry & INVALID == 0).then(|| (entry * PAGE + address % PAGE) as usize)
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Soc {
    /// SRAM 2 and SRAM 1, by their place on the data bus.
    pub(crate) dram: Paged,
    pub(crate) sram0: Paged,
    pub(crate) rtc_fast: Paged,
    pub(crate) rtc_slow: Paged,
    pub(crate) flash: Arc<Vec<u8>>,
    pub(crate) mmu: FlashMap,
    pub(crate) peripherals: Peripherals,
    /// The core on the bus: 0 PRO_CPU, 1 APP_CPU.
    pub(crate) core: usize,
    /// This instruction may reach the peripherals: the chip is at the core's time.
    pub(crate) armed: bool,
    /// While a core runs: up to when it may reach the peripherals without waiting for its
    /// turn, as nothing else happens before.
    pub(crate) turns: Turns,
}

/// See [`Soc::turns`].
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Turns {
    /// The core's cycle and time at the start of its run, and a cycle's ticks.
    pub(crate) cycle: u64,
    pub(crate) time: Ticks,
    pub(crate) ticks: Ticks,
    /// The first time at which it must wait.
    pub(crate) end: Ticks,
}

type Result<T> = std::result::Result<T, Fault<Box<Esp32Error>>>;

#[inline(always)]
fn bytes(from: &[u8], at: usize, width: Width) -> Option<u32> {
    let n = width.bytes() as usize;
    let mut word = [0; 4];
    word[..n].copy_from_slice(from.get(at..at + n)?);
    Some(u32::from_le_bytes(word))
}

/// The instruction bus's memories take whole words only (LoadStoreErrorCause).
fn word_only(width: Width) -> Result<()> {
    if width == Width::Word {
        Ok(())
    } else {
        Err(Fault::Refused)
    }
}

impl Soc {
    /// A load that is not aligned or not from data memory.
    #[inline(never)]
    fn load_slow(&mut self, address: u32, width: Width) -> Result<u32> {
        if !address.is_multiple_of(width.bytes()) {
            // The hardware splits it, in memory; no register takes a part of an access (an
            // assumption: the manuals do not say what one does).
            if peripheral(address & !3).is_some() {
                return Err(Fault::Refused);
            }
            let mut value = 0;
            for k in 0..width.bytes() {
                value |= self.load(address.wrapping_add(k), Width::Byte)? << (8 * k);
            }
            return Ok(value);
        }
        if let Some(o) = map::SRAM0.offset(address) {
            word_only(width)?;
            return Ok(self.sram0.load(o, width));
        }
        if map::SRAM1_I.contains(address) {
            word_only(width)?;
            return Ok(self.dram.load(map::sram1_offset(address), width));
        }
        if let Some(o) = map::RTC_SLOW.offset(address) {
            return Ok(self.rtc_slow.load(o, width));
        }
        if let Some(o) = map::RTC_FAST_D.offset(address) {
            return Ok(self.rtc_fast.load(o, width));
        }
        if let Some(o) = map::RTC_FAST_I.offset(address) {
            word_only(width)?;
            return Ok(self.rtc_fast.load(o, width));
        }
        if map::IROM.contains(address) {
            word_only(width)?;
            let at = self.mmu.offset(self.core, address);
            return at
                .and_then(|at| bytes(&self.flash, at, width))
                .ok_or(Fault::Prohibited);
        }
        let part = |word: u32| word >> (8 * (address & 3)) & u32::MAX >> (32 - 8 * width.bytes());
        if map::ROM1.contains(address) || map::ROM.contains(address) {
            return crate::rom::data(address & !3)
                .map(part)
                .ok_or_else(|| Fault::Stop(Box::new(Esp32Error::RomData { address })));
        }
        if let Some(address) = peripheral(address) {
            if !self.armed {
                return Err(Fault::Later);
            }
            // (Their registers are words; a narrower access takes its part of one.)
            if (0x3ff1_0000..0x3ff1_4000).contains(&address) {
                let table = (address >> 13 & 1) as usize;
                return Ok(self.mmu.entries[table][((address as usize & 0x1fff) / 4) & 255]);
            }
            return Ok(part(self.peripherals.load(address & !3)));
        }
        Err(Fault::Prohibited)
    }

    #[inline(never)]
    fn store_slow(&mut self, address: u32, width: Width, value: u32) -> Result<()> {
        if !address.is_multiple_of(width.bytes()) {
            if peripheral(address & !3).is_some() {
                return Err(Fault::Refused);
            }
            for k in 0..width.bytes() {
                self.store(address.wrapping_add(k), Width::Byte, value >> (8 * k))?;
            }
            return Ok(());
        }
        if let Some(o) = map::SRAM0.offset(address) {
            word_only(width)?;
            self.sram0.store(o, width, value);
        } else if map::SRAM1_I.contains(address) {
            word_only(width)?;
            self.dram.store(map::sram1_offset(address), width, value);
        } else if let Some(o) = map::RTC_SLOW.offset(address) {
            self.rtc_slow.store(o, width, value);
        } else if let Some(o) = map::RTC_FAST_D.offset(address) {
            self.rtc_fast.store(o, width, value);
        } else if let Some(o) = map::RTC_FAST_I.offset(address) {
            word_only(width)?;
            self.rtc_fast.store(o, width, value);
        } else if let Some(address) = peripheral(address) {
            if !self.armed {
                return Err(Fault::Later);
            }
            if (0x3ff1_0000..0x3ff1_4000).contains(&address) {
                let table = (address >> 13 & 1) as usize;
                self.mmu.entries[table][((address as usize & 0x1fff) / 4) & 255] = value;
                return Ok(());
            }
            let value = if width == Width::Word {
                value
            } else {
                let shift = 8 * (address & 3);
                let mask = u32::MAX >> (32 - 8 * width.bytes()) << shift;
                let old = self.peripherals.load(address & !3);
                old & !mask | value << shift & mask
            };
            self.peripherals.store(address & !3, value, &mut self.flash);
        } else {
            return Err(Fault::Prohibited);
        }
        Ok(())
    }

    /// A byte as a function of the ROM would read it, without side effects.
    pub(crate) fn peek(&self, address: u32) -> Option<u8> {
        if let Some(o) = map::DRAM.offset(address) {
            return Some(self.dram.byte(o));
        }
        if let Some(o) = map::SRAM0.offset(address) {
            return Some(self.sram0.byte(o));
        }
        if let Some(o) = map::RTC_SLOW.offset(address) {
            return Some(self.rtc_slow.byte(o));
        }
        if let Some(o) = map::RTC_FAST_D.offset(address) {
            return Some(self.rtc_fast.byte(o));
        }
        if let Some(o) = map::RTC_FAST_I.offset(address) {
            return Some(self.rtc_fast.byte(o));
        }
        if map::DROM.contains(address) || map::IROM.contains(address) {
            return self
                .flash
                .get(self.mmu.offset(self.core, address)?)
                .copied();
        }
        crate::rom::data(address & !3).map(|w| (w >> (8 * (address & 3))) as u8)
    }

    pub(crate) fn peek_word(&self, address: u32) -> Option<u32> {
        let mut word = [0; 4];
        for (k, b) in word.iter_mut().enumerate() {
            *b = self.peek(address.wrapping_add(k as u32))?;
        }
        Some(u32::from_le_bytes(word))
    }

    /// Writes a byte of RAM; false elsewhere.
    pub(crate) fn poke(&mut self, address: u32, value: u8) -> bool {
        if let Some(o) = map::DRAM.offset(address) {
            self.dram.set_byte(o, value);
        } else if let Some(o) = map::SRAM0.offset(address) {
            self.sram0.set_byte(o, value);
        } else if let Some(o) = map::RTC_SLOW.offset(address) {
            self.rtc_slow.set_byte(o, value);
        } else if let Some(o) = map::RTC_FAST_D.offset(address) {
            self.rtc_fast.set_byte(o, value);
        } else if let Some(o) = map::RTC_FAST_I.offset(address) {
            self.rtc_fast.set_byte(o, value);
        } else {
            return false;
        }
        true
    }

    pub(crate) fn poke_word(&mut self, address: u32, value: u32) -> bool {
        (0..4).all(|k| self.poke(address.wrapping_add(k), (value >> (8 * k)) as u8))
    }

    /// The time of what the peripherals do next.
    pub(crate) fn set_now(&mut self, now: Ticks) {
        self.peripherals.now = now;
    }
}

/// An address of the peripherals' space, as on the data bus.
fn peripheral(address: u32) -> Option<u32> {
    if map::PERIPHERALS.contains(address) {
        return Some(address);
    }
    let o = map::PERIPHERALS_AHB.offset(address)?;
    Some(0x3ff4_0000 + o)
}

impl Bus for Soc {
    type Error = Box<Esp32Error>;

    fn turn(&mut self, cycle: u64) -> bool {
        let Turns {
            cycle: first,
            time,
            ticks,
            end,
        } = self.turns;
        let now = time + (cycle - first) * ticks;
        if self.armed || now >= end {
            return false;
        }
        self.set_now(now);
        self.armed = true;
        true
    }

    fn after(&mut self) -> bool {
        self.armed = false;
        self.peripherals.dirty || self.peripherals.reset.is_some()
    }

    #[inline(always)]
    fn code(&self, address: u32) -> Option<u32> {
        if let Some(o) = map::SRAM0.offset(address) {
            return self.sram0.code(o);
        }
        if map::IROM.contains(address) {
            let at = self.mmu.offset(self.core, address)?;
            let bytes = self.flash.get(at..at + 4)?;
            return Some(u32::from_le_bytes(bytes.try_into().ok()?));
        }
        if let Some(o) = map::RTC_FAST_I.offset(address) {
            return self.rtc_fast.code(o);
        }
        crate::rom::code(address)
    }

    #[inline(always)]
    fn load(&mut self, address: u32, width: Width) -> Result<u32> {
        if address.is_multiple_of(width.bytes()) {
            if let Some(o) = map::DRAM.offset(address) {
                return Ok(self.dram.load(o, width));
            }
            if map::DROM.contains(address) {
                let at = self.mmu.offset(self.core, address);
                return at
                    .and_then(|at| bytes(&self.flash, at, width))
                    .ok_or(Fault::Prohibited);
            }
        }
        self.load_slow(address, width)
    }

    #[inline(always)]
    fn store(&mut self, address: u32, width: Width, value: u32) -> Result<()> {
        if address.is_multiple_of(width.bytes())
            && let Some(o) = map::DRAM.offset(address)
        {
            self.dram.store(o, width, value);
            return Ok(());
        }
        self.store_slow(address, width, value)
    }
}
