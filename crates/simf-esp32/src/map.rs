//! The ESP32's memory map (TRM v5.9 §3.3, Tables 3.3-1 to 3.3-6).

/// Addresses from `start` up to `end` (not included).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Region {
    /// The first address.
    pub start: u32,
    /// The address after the last.
    pub end: u32,
}

impl Region {
    /// Whether `address` is inside.
    #[inline(always)]
    pub fn contains(&self, address: u32) -> bool {
        address.wrapping_sub(self.start) < self.end - self.start
    }

    /// The distance of `address` from the start, if it is inside.
    #[inline(always)]
    pub fn offset(&self, address: u32) -> Option<u32> {
        let offset = address.wrapping_sub(self.start);
        (offset < self.end - self.start).then_some(offset)
    }
}

const fn region(start: u32, end: u32) -> Region {
    Region { start, end }
}

/// The flash through the data cache.
pub const DROM: Region = region(0x3f40_0000, 0x3f80_0000);
/// The peripherals.
pub const PERIPHERALS: Region = region(0x3ff0_0000, 0x3ff8_0000);
/// RTC FAST memory on the data bus (PRO_CPU only).
pub const RTC_FAST_D: Region = region(0x3ff8_0000, 0x3ff8_2000);
/// ROM 1 on the data bus.
pub const ROM1: Region = region(0x3ff9_0000, 0x3ffa_0000);
/// SRAM 2 then SRAM 1, on the data bus.
pub const DRAM: Region = region(0x3ffa_e000, 0x4000_0000);
/// ROM 0 and ROM 1 on the instruction bus.
pub const ROM: Region = region(0x4000_0000, 0x4007_0000);
/// SRAM 0 (its first 64 KB are the two caches).
pub const SRAM0: Region = region(0x4007_0000, 0x400a_0000);
/// SRAM 1 on the instruction bus: its words in reverse order.
pub const SRAM1_I: Region = region(0x400a_0000, 0x400c_0000);
/// RTC FAST memory on the instruction bus.
pub const RTC_FAST_I: Region = region(0x400c_0000, 0x400c_2000);
/// The flash through the instruction cache (the first pages of its window are the
/// memories above).
pub const IROM: Region = region(0x400c_2000, 0x40c0_0000);
/// RTC SLOW memory.
pub const RTC_SLOW: Region = region(0x5000_0000, 0x5000_2000);
/// The peripherals' other address, on the AHB bus.
pub const PERIPHERALS_AHB: Region = region(0x6000_0000, 0x6004_0000);

/// The offset in [`DRAM`] of an address of [`SRAM1_I`] of a word.
pub fn sram1_offset(word: u32) -> u32 {
    (0x400b_fffc - word) + (0x3ffe_0000 - DRAM.start)
}
