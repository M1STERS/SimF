//! Everything around the cores: the memories on their buses and the peripherals.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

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
    entries: [[u32; 256]; 2],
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

/// How many bytes of code memory are watched together (see [`Code`]).
const LINE: u32 = 64;
/// The lines of SRAM 0, then those of RTC FAST memory.
const SRAM0_LINES: u32 = (map::SRAM0.end - map::SRAM0.start) / LINE;
const LINES: usize = (SRAM0_LINES + (map::RTC_FAST_I.end - map::RTC_FAST_I.start) / LINE) as usize;
/// How many stores to watched lines, in all, before no other line is watched. Past it, a
/// program that keeps data among its code has that code read again at each instruction, and
/// the code it loads later too.
const PATIENCE: u32 = 1000;

/// What the memories that hold code have in them, as numbers ([`Bus::code_version`]). A number
/// is never used again, by any chip: the same one means the same code.
#[derive(Debug, Clone)]
struct Code {
    /// As each core sees them: the same number while both see the same pages of the flash.
    versions: [u64; 2],
    /// The lines of RAM whose code the cores may keep: a store to one makes new numbers.
    kept: [u64; LINES.div_ceil(64)],
    patience: u32,
}

impl Code {
    fn new() -> Self {
        Code {
            versions: [fresh(); 2],
            kept: [0; LINES.div_ceil(64)],
            patience: PATIENCE,
        }
    }

    fn is_kept(&self, line: u32) -> bool {
        self.kept[line as usize / 64] >> (line % 64) & 1 != 0
    }

    /// Watches a line from now on; false if it is not to be. (A new number: another copy of
    /// the chip with the old one does not watch it.)
    fn keep(&mut self, line: u32) -> bool {
        if self.is_kept(line) {
            return true;
        }
        if self.patience == 0 {
            return false;
        }
        self.kept[line as usize / 64] |= 1 << (line % 64);
        self.changed();
        true
    }

    /// A store changes a line.
    #[inline(always)]
    fn stored(&mut self, line: u32) {
        if self.is_kept(line) {
            self.kept[line as usize / 64] &= !(1 << (line % 64));
            self.patience = self.patience.saturating_sub(1);
            self.changed();
        }
    }

    #[cold]
    fn changed(&mut self) {
        let same = self.versions[0] == self.versions[1];
        self.versions[0] = fresh();
        self.versions[1] = if same { self.versions[0] } else { fresh() };
    }
}

/// A number no chip has had.
fn fresh() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Relaxed)
}

/// The line of an offset of SRAM 0, and of one of RTC FAST memory.
fn sram0_line(offset: u32) -> u32 {
    offset / LINE
}
fn rtc_line(offset: u32) -> u32 {
    SRAM0_LINES + offset / LINE
}

#[derive(Debug, Clone)]
pub(crate) struct Soc {
    /// SRAM 2 and SRAM 1, by their place on the data bus.
    dram: Paged,
    /// (Programs seldom write it: the chip's copies share its list of pages too.)
    sram0: Arc<Paged>,
    rtc_fast: Paged,
    rtc_slow: Paged,
    pub(crate) flash: Arc<Vec<u8>>,
    mmu: FlashMap,
    code: Code,
    /// Whether the cores keep the code they read (see [`Bus::code_version`]).
    pub(crate) keeps_code: bool,
    pub(crate) peripherals: Peripherals,
    /// The core on the bus: 0 PRO_CPU, 1 APP_CPU.
    pub(crate) core: usize,
    /// This instruction may reach the peripherals: the chip is at the core's time.
    pub(crate) armed: bool,
    /// While a core runs: up to when it may reach the peripherals without waiting for its
    /// turn, as nothing else happens before.
    pub(crate) turns: Turns,
    /// The radio's libraries in the program, at which the cores stop.
    pub(crate) radio: Arc<simf_radio::Functions>,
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
    /// A chip's memories, empty, and its peripherals, with nothing of the flash mapped.
    pub(crate) fn new(flash: Arc<Vec<u8>>, peripherals: Peripherals) -> Self {
        Soc {
            dram: Paged::new(map::DRAM.end as usize - map::DRAM.start as usize),
            sram0: Arc::new(Paged::new(
                map::SRAM0.end as usize - map::SRAM0.start as usize,
            )),
            rtc_fast: Paged::new(0x2000),
            rtc_slow: Paged::new(0x2000),
            flash,
            mmu: FlashMap::new(),
            code: Code::new(),
            keeps_code: true,
            peripherals,
            core: 0,
            armed: false,
            turns: Turns::default(),
            radio: Arc::default(),
        }
    }

    /// Takes what a program's restart leaves of `old`. (Before any code is kept.)
    pub(crate) fn outlive(&mut self, old: &Soc) {
        self.dram = old.dram.clone();
        self.sram0 = old.sram0.clone();
        self.rtc_fast = old.rtc_fast.clone();
        self.rtc_slow = old.rtc_slow.clone();
        self.peripherals.outlive(&old.peripherals);
    }

    /// The MMU shows `core` the flash's page by entry `k` as `value` says, from now on.
    pub(crate) fn map_page(&mut self, core: usize, k: usize, value: u32) {
        if let Some(entry) = self.mmu.entries[core & 1].get_mut(k)
            && *entry != value
        {
            *entry = value;
            self.code.versions[0] = fresh();
            self.code.versions[1] = if self.mmu.entries[0] == self.mmu.entries[1] {
                self.code.versions[0]
            } else {
                fresh()
            };
        }
    }

    /// The MMU shows `core` nothing of the flash.
    pub(crate) fn unmap(&mut self, core: usize) {
        for k in 0..256 {
            self.map_page(core, k, INVALID);
        }
    }

    /// Keeps the code of `size` bytes from `address` on, as the program's image has it there.
    pub(crate) fn keep_code(&mut self, address: u32, size: usize) {
        for line in (address & !(LINE - 1)..address + size as u32).step_by(LINE as usize) {
            self.watch(line);
        }
    }

    /// Watches the line of the code at `address`, if it is in RAM; false if it is not to be
    /// kept.
    fn watch(&mut self, address: u32) -> bool {
        if let Some(o) = map::SRAM0.offset(address) {
            self.code.keep(sram0_line(o))
        } else if let Some(o) = map::RTC_FAST_I.offset(address) {
            self.code.keep(rtc_line(o))
        } else {
            true
        }
    }

    /// A program's or the ROM's store to a register, at the peripherals' time.
    pub(crate) fn store_register(&mut self, address: u32, value: u32) {
        self.peripherals.store(address, value, &mut self.flash);
        // SPI1's CMD with a command that may write the flash.
        if address == 0x3ff4_2000 && value & (1 << 18 | 0xf << 22) != 0 {
            self.code.changed();
        }
    }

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
        if map::DROM.contains(address) || map::IROM.contains(address) {
            if map::IROM.contains(address) {
                word_only(width)?;
            }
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
            self.code.stored(sram0_line(o));
            Arc::make_mut(&mut self.sram0).store(o, width, value);
        } else if map::SRAM1_I.contains(address) {
            word_only(width)?;
            self.dram.store(map::sram1_offset(address), width, value);
        } else if let Some(o) = map::RTC_SLOW.offset(address) {
            self.rtc_slow.store(o, width, value);
        } else if let Some(o) = map::RTC_FAST_D.offset(address) {
            self.code.stored(rtc_line(o));
            self.rtc_fast.store(o, width, value);
        } else if let Some(o) = map::RTC_FAST_I.offset(address) {
            word_only(width)?;
            self.code.stored(rtc_line(o));
            self.rtc_fast.store(o, width, value);
        } else if let Some(address) = peripheral(address) {
            if !self.armed {
                return Err(Fault::Later);
            }
            if (0x3ff1_0000..0x3ff1_4000).contains(&address) {
                let table = (address >> 13 & 1) as usize;
                self.map_page(table, ((address as usize & 0x1fff) / 4) & 255, value);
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
            self.store_register(address & !3, value);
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
            self.code.stored(sram0_line(o));
            Arc::make_mut(&mut self.sram0).set_byte(o, value);
        } else if let Some(o) = map::RTC_SLOW.offset(address) {
            self.rtc_slow.set_byte(o, value);
        } else if let Some(o) = map::RTC_FAST_D.offset(address) {
            self.code.stored(rtc_line(o));
            self.rtc_fast.set_byte(o, value);
        } else if let Some(o) = map::RTC_FAST_I.offset(address) {
            self.code.stored(rtc_line(o));
            self.rtc_fast.set_byte(o, value);
        } else {
            return false;
        }
        true
    }

    pub(crate) fn poke_word(&mut self, address: u32, value: u32) -> bool {
        (0..4).all(|k| self.poke(address.wrapping_add(k), (value >> (8 * k)) as u8))
    }

    /// Whether an access changed something the chip must look at before its cores go on.
    pub(crate) fn wants_a_look(&self) -> bool {
        self.peripherals.dirty || self.peripherals.reset.is_some()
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

    fn hooked(&self, address: u32) -> bool {
        crate::radio::hooked(&self.radio, address)
    }

    fn after(&mut self) -> bool {
        self.armed = false;
        self.wants_a_look()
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
        crate::rom::code(address).or_else(|| crate::radio::code(address))
    }

    #[inline(always)]
    fn code_version(&self) -> Option<u64> {
        self.keeps_code.then(|| self.code.versions[self.core & 1])
    }

    fn kept_code(&mut self, address: u32) -> Option<u32> {
        // (An instruction may lie across two lines.)
        if !self.watch(address) || !self.watch(address + 3) {
            return None;
        }
        self.code(address)
    }

    fn constant(&self, address: u32) -> Option<u32> {
        if let Some(o) = map::SRAM0.offset(address) {
            return self
                .code
                .is_kept(sram0_line(o))
                .then(|| self.sram0.load(o, Width::Word));
        }
        map::IROM.contains(address).then_some(())?;
        bytes(
            &self.flash,
            self.mmu.offset(self.core, address)?,
            Width::Word,
        )
    }

    #[inline(always)]
    fn quick_load(&self, address: u32, width: Width) -> Option<u32> {
        if !address.is_multiple_of(width.bytes()) {
            return None;
        }
        if let Some(o) = map::DRAM.offset(address) {
            return Some(self.dram.load(o, width));
        }
        if map::DROM.contains(address) {
            let at = self.mmu.offset(self.core, address)?;
            return bytes(&self.flash, at, width);
        }
        None
    }

    #[inline(always)]
    fn quick_store(&mut self, address: u32, width: Width, value: u32) -> bool {
        if address.is_multiple_of(width.bytes())
            && let Some(o) = map::DRAM.offset(address)
        {
            self.dram.store(o, width, value);
            return true;
        }
        false
    }

    #[inline(always)]
    fn load(&mut self, address: u32, width: Width) -> Result<u32> {
        if let Some(value) = self.quick_load(address, width) {
            return Ok(value);
        }
        self.load_slow(address, width)
    }

    #[inline(always)]
    fn store(&mut self, address: u32, width: Width, value: u32) -> Result<()> {
        if self.quick_store(address, width, value) {
            return Ok(());
        }
        self.store_slow(address, width, value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const IRAM: u32 = 0x4008_0100;
    const RTC_I: u32 = 0x400c_0100;
    /// The same bytes on the data bus.
    const RTC_D: u32 = 0x3ff8_0100;
    const IROM: u32 = 0x400d_0000;
    const MMU: [u32; 2] = [0x3ff1_0000, 0x3ff1_2000];
    const SPI1_CMD: u32 = 0x3ff4_2000;

    fn soc() -> Soc {
        // Each page of the flash is full of its own number.
        let flash = (0..4 * PAGE).map(|k| (k / PAGE) as u8 + 1).collect();
        let mut soc = Soc::new(Arc::new(flash), Peripherals::new(1, 0, [2, 0, 0, 0, 0, 0]));
        soc.armed = true;
        for core in 0..2 {
            soc.map_page(core, FlashMap::index(IROM), 1);
        }
        soc
    }

    /// Whether code kept at `address` by `core` is read again once `change` has been.
    fn read_again(core: usize, address: u32, change: impl Fn(&mut Soc)) -> bool {
        let mut soc = soc();
        soc.core = core;
        assert!(soc.kept_code(address).is_some(), "{address:x}");
        let before = soc.code_version().unwrap();
        change(&mut soc);
        soc.core = core;
        soc.code_version().unwrap() != before
    }

    #[test]
    fn code_that_changes_is_read_again() {
        let word = |at: u32| move |soc: &mut Soc| soc.store(at, Width::Word, 5).unwrap();
        for (core, table) in MMU.into_iter().enumerate() {
            // By a store, on either bus, in the middle of an instruction or in its last byte,
            // which may be in the line after.
            assert!(read_again(core, IRAM, word(IRAM)));
            assert!(read_again(core, 0x4008_013e, word(0x4008_0140)));
            assert!(read_again(core, RTC_I, word(RTC_I)));
            assert!(read_again(core, RTC_I, word(RTC_D)));
            assert!(read_again(core, RTC_I, |soc| {
                soc.store(RTC_D + 1, Width::Byte, 5).unwrap();
            }));
            // By a function of the ROM.
            for at in [IRAM, RTC_I, RTC_D] {
                let code = if at == IRAM { IRAM } else { RTC_I };
                assert!(read_again(core, code, |soc| assert!(soc.poke(at, 5))));
            }
            // By another page of the flash, or by a command to it: a page program, a sector
            // erase and a block erase (SPI_CMD_REG's bits 25, 24 and 23).
            let entry = 4 * FlashMap::index(IROM) as u32;
            assert!(read_again(core, IROM, word(table + entry)));
            for bit in 23..=25 {
                assert!(read_again(core, IROM, |soc| {
                    soc.store(SPI1_CMD, Width::Word, 1 << bit).unwrap();
                }));
            }
            // Not by stores elsewhere: it would be read again all the time.
            for at in [IRAM + 0x80, RTC_D + 0x80, 0x3ffb_0000, 0x3ff4_4008] {
                for code in [IRAM, RTC_I, IROM] {
                    assert!(!read_again(core, code, word(at)), "{code:x} {at:x}");
                }
            }
        }
    }

    #[test]
    fn cores_that_see_other_pages_do_not_share_code() {
        let mut soc = soc();
        let versions = |soc: &mut Soc| {
            [0, 1].map(|core| {
                soc.core = core;
                (soc.kept_code(IROM).unwrap() & 0xff, soc.code_version())
            })
        };
        let [pro, app] = versions(&mut soc);
        assert_eq!((pro.0, pro), (2, app));
        soc.map_page(1, FlashMap::index(IROM), 2);
        let [pro, app] = versions(&mut soc);
        assert_eq!((pro.0, app.0), (2, 3));
        assert_ne!(pro.1, app.1);
        // Nor after a store to code, which both may keep.
        soc.kept_code(IRAM).unwrap();
        soc.store(IRAM, Width::Word, 5).unwrap();
        let [pro, app] = versions(&mut soc);
        assert_ne!(pro.1, app.1);
    }

    #[test]
    fn a_part_of_the_image_is_watched_to_its_end() {
        let mut soc = soc();
        soc.keep_code(0x4008_013c, 8);
        let lines = [0x4008_0100, 0x4008_0140, 0x4008_0180]
            .map(|at| soc.code.is_kept(sram0_line(at - map::SRAM0.start)));
        assert_eq!(lines, [true, true, false]);
    }
}
