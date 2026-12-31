//! Everything around the core: the memories on their buses and the peripherals, as the
//! core's [`Bus`].

use std::sync::Arc;

use simf_mcu::Ticks;
use simf_mcu::esp::flash;
use simf_riscv::{Bus, Fault, Width};

use crate::csrs::{CPU_GPIO_IN, CPU_GPIO_OEN, CPU_GPIO_OUT, Csrs};
use crate::error::Esp32c3Error;
use crate::firmware::{Flash, Whole};
use crate::map;
use crate::memory::Paged;
use crate::peripherals::{Peripherals, keeps_quiet, merge};

/// The size of a page the flash cache's MMU maps.
const PAGE: u32 = 0x1_0000;
/// The MMU table's entries that are not mapped (ESP-IDF's `ext_mem_defs.h`,
/// SOC_MMU_INVALID).
const INVALID: u32 = 1 << 8;
/// The table, which the TRM leaves out: 128 entries, the same for both buses (ESP-IDF's
/// `reg_base.h`, DR_REG_MMU_TABLE).
const MMU: map::Region = map::Region {
    start: 0x600C_5000,
    end: 0x600C_5200,
};
/// SPI1's registers.
const SPI1: map::Region = map::Region {
    start: 0x6000_2000,
    end: 0x6000_2100,
};

/// The flash of a program that reaches all of it, not its own image alone: its contents,
/// the cache's view of them and the controller that changes them.
#[derive(Debug, Clone)]
pub(crate) struct WholeFlash {
    pub(crate) bytes: Arc<Vec<u8>>,
    entries: [u32; 128],
    controller: flash::Flash,
}

impl WholeFlash {
    /// As the bootloader leaves it: the program's parts mapped.
    pub(crate) fn new(whole: &Whole) -> Self {
        let mut flash = WholeFlash {
            bytes: Arc::clone(&whole.flash),
            entries: [INVALID; 128],
            controller: flash::Flash::new(&flash::ESP32C3),
        };
        flash.map(whole);
        flash
    }

    /// The bootloader maps the program again after a reset: the contents stay.
    pub(crate) fn map(&mut self, whole: &Whole) {
        self.entries = [INVALID; 128];
        self.controller = flash::Flash::new(&flash::ESP32C3);
        for part in &whole.image.parts {
            let window = map::IROM.contains(part.address) || map::DROM.contains(part.address);
            if !window || part.size == 0 {
                continue;
            }
            let first = part.address / PAGE;
            for page in first..=(part.address + part.size as u32 - 1) / PAGE {
                let entry = part.at as u32 / PAGE + page - first;
                self.entries[(page & 127) as usize] = entry;
            }
        }
    }

    /// `N` bytes at an offset in a window, if they are mapped.
    #[inline]
    fn read<const N: usize>(&self, offset: u32) -> Option<[u8; N]> {
        let entry = self.entries[((offset / PAGE) & 127) as usize];
        if entry & INVALID != 0 {
            return None;
        }
        let at = (entry * PAGE + offset % PAGE) as usize;
        self.bytes.get(at..at + N)?.try_into().ok()
    }

    fn load(&self, offset: u32, width: Width) -> Option<u32> {
        Some(match width {
            Width::Byte => self.read::<1>(offset)?[0].into(),
            Width::Half => u16::from_le_bytes(self.read(offset)?).into(),
            Width::Word => u32::from_le_bytes(self.read(offset)?),
        })
    }

    /// A register of the MMU's or of SPI1's, which take words only.
    fn register(&self, address: u32) -> Option<u32> {
        if let Some(o) = MMU.offset(address) {
            return Some(self.entries[(o / 4) as usize]);
        }
        Some(self.controller.load(SPI1.offset(address)? & !3))
    }

    fn set_register(&mut self, address: u32, value: u32) -> bool {
        if let Some(o) = MMU.offset(address) {
            self.entries[(o / 4) as usize] = value & 0x1ff;
        } else if let Some(o) = SPI1.offset(address) {
            self.controller.store(o & !3, value, &mut self.bytes);
        } else {
            return false;
        }
        true
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Soc {
    /// SRAM1, by its offset (the same on both buses).
    pub(crate) sram: Paged,
    pub(crate) rtc: Paged,
    pub(crate) irom: Arc<Flash>,
    pub(crate) drom: Arc<Flash>,
    /// In place of those two, for a program made with ESP-IDF.
    pub(crate) whole: Option<Box<WholeFlash>>,
    pub(crate) peripherals: Peripherals,
    pub(crate) csrs: Csrs,
    /// The instruction running, for errors.
    pub(crate) pc: u32,
    /// When it started, for events.
    pub(crate) now: Ticks,
    /// The program reached a peripheral beyond what the fast path keeps to itself (see
    /// [`crate::fast`]).
    pub(crate) touched: bool,
}

/// (The error is boxed so that each access's result fits two registers.)
type Result<T> = std::result::Result<T, Fault<Box<Esp32c3Error>>>;

/// A load from flash-mapped memory: beyond the image nothing is mapped (an access fault).
fn image(flash: &Flash, offset: u32, width: Width) -> Result<u32> {
    let o = offset as usize;
    let n = width.bytes() as usize;
    let bytes = flash.bytes.get(o..o + n).ok_or(Fault::Access)?;
    let mut word = [0; 4];
    word[..n].copy_from_slice(bytes);
    Ok(u32::from_le_bytes(word))
}

impl Soc {
    /// The instruction bus takes stores, and loads from the flash image, only as aligned
    /// words (TRM §3.3.1).
    fn word_only(&self, address: u32, width: Width, write: bool) -> Result<()> {
        if width == Width::Word {
            return Ok(());
        }
        Err(Fault::Stop(Box::new(Esp32c3Error::InstructionBus {
            pc: self.pc,
            address,
            bytes: width.bytes(),
            write,
        })))
    }

    fn rom_data(&self, address: u32) -> Fault<Box<Esp32c3Error>> {
        Fault::Stop(Box::new(Esp32c3Error::RomData {
            pc: self.pc,
            address,
        }))
    }

    /// A byte of memory as the program would read it, without side effects: SRAM1 on
    /// either bus, RTC FAST memory, the flash image. `None` elsewhere.
    pub(crate) fn peek(&self, address: u32) -> Option<u8> {
        if let Some(o) = map::SRAM1_DBUS
            .offset(address)
            .or_else(|| map::SRAM1_IBUS.offset(address))
        {
            return Some(self.sram.byte(o));
        }
        if let Some(o) = map::RTC_FAST.offset(address) {
            return Some(self.rtc.byte(o));
        }
        if let Some(whole) = &self.whole {
            let window = map::IROM.offset(address).or(map::DROM.offset(address))?;
            return whole.read::<1>(window).map(|b| b[0]);
        }
        let image = |f: &Flash, o: u32| f.bytes.get(o as usize).copied();
        if let Some(o) = map::IROM.offset(address) {
            return image(&self.irom, o);
        }
        if let Some(o) = map::DROM.offset(address) {
            return image(&self.drom, o);
        }
        None
    }

    /// A load from a flash window.
    fn window(&self, flash: &Flash, offset: u32, width: Width) -> Result<u32> {
        match &self.whole {
            Some(whole) => whole.load(offset, width).ok_or(Fault::Access),
            None => image(flash, offset, width),
        }
    }

    /// Writes a byte of RAM (SRAM1 on either bus, RTC FAST memory) without side effects;
    /// false elsewhere.
    pub(crate) fn poke(&mut self, address: u32, value: u8) -> bool {
        if let Some(o) = map::SRAM1_DBUS
            .offset(address)
            .or_else(|| map::SRAM1_IBUS.offset(address))
        {
            self.sram.set_byte(o, value);
            return true;
        }
        if let Some(o) = map::RTC_FAST.offset(address) {
            self.rtc.set_byte(o, value);
            return true;
        }
        false
    }
}

impl Bus for Soc {
    type Error = Box<Esp32c3Error>;

    fn has_csr(&self, csr: u16) -> bool {
        Csrs::has(csr)
    }

    fn csr_read(&mut self, csr: u16) -> u32 {
        if csr == CPU_GPIO_IN {
            // The pads through the matrix, at the instruction's start.
            return self.peripherals.cpu_gpio_in(self.now);
        }
        self.csrs.read(csr)
    }

    fn csr_write(&mut self, csr: u16, value: u32) -> bool {
        if matches!(csr, CPU_GPIO_OEN | CPU_GPIO_OUT) {
            self.peripherals.pins_dirty = true;
        }
        self.csrs.write(csr, value)
    }

    /// The interrupt controller's choice at the step's start (TRM §1.5).
    fn interrupt(&mut self) -> Option<u32> {
        self.peripherals.interrupt(self.now)
    }

    fn fetch(&mut self, address: u32) -> Result<u16> {
        if let Some(o) = map::SRAM1_IBUS.offset(address) {
            return Ok(self.sram.load(o, Width::Half) as u16);
        }
        if let Some(o) = map::RTC_FAST.offset(address) {
            return Ok(self.rtc.load(o, Width::Half) as u16);
        }
        if let Some(o) = map::IROM.offset(address) {
            return self.window(&self.irom, o, Width::Half).map(|v| v as u16);
        }
        // The data bus cannot fetch; SRAM0 is the cache; the ROM's code is SimF's own
        // functions, run before the core fetches; the rest is reserved.
        Err(Fault::Access)
    }

    fn code(&self, address: u32) -> Option<u32> {
        if let Some(o) = map::IROM.offset(address) {
            if let Some(whole) = &self.whole {
                return whole.read(o).map(u32::from_le_bytes);
            }
            let o = o as usize;
            let bytes = self.irom.bytes.get(o..o + 4)?;
            return Some(u32::from_le_bytes(bytes.try_into().ok()?));
        }
        if let Some(o) = map::SRAM1_IBUS.offset(address) {
            return self.sram.code(o);
        }
        self.rtc.code(map::RTC_FAST.offset(address)?)
    }

    fn load(&mut self, address: u32, width: Width) -> Result<u32> {
        if let Some(o) = map::SRAM1_DBUS.offset(address) {
            return Ok(self.sram.load(o, width));
        }
        if let Some(o) = map::SRAM1_IBUS.offset(address) {
            // The TRM says the bus takes data "only in 4-byte aligned manner" (§3.3.1), and
            // not what a narrower load gives; esp-hal reads its interrupt tables, in
            // `.rwtext`, a byte at a time on every interrupt, on the chip.
            return Ok(self.sram.load(o, width));
        }
        if let Some(o) = map::RTC_FAST.offset(address) {
            return Ok(self.rtc.load(o, width));
        }
        if let Some(o) = map::DROM.offset(address) {
            return self.window(&self.drom, o, width);
        }
        if let Some(o) = map::IROM.offset(address) {
            self.word_only(address, width, false)?;
            return self.window(&self.irom, o, width);
        }
        if self.whole.is_some()
            && let Some(v) = crate::rom_idf::data(address & !3)
        {
            return Ok(crate::peripherals::part(v, address, width));
        }
        if map::ROM_IBUS.contains(address) || map::ROM1_DBUS.contains(address) {
            return Err(self.rom_data(address));
        }
        if map::PERIPHERALS.contains(address) {
            if let Some(v) = self.whole.as_ref().and_then(|w| w.register(address)) {
                return Ok(crate::peripherals::part(v, address, width));
            }
            self.touched |= !keeps_quiet(address, None);
            return Ok(self.peripherals.load(self.now, address, width));
        }
        Err(Fault::Access)
    }

    fn store(&mut self, address: u32, width: Width, value: u32) -> Result<()> {
        if let Some(o) = map::SRAM1_DBUS.offset(address) {
            self.sram.store(o, width, value);
            return Ok(());
        }
        if let Some(o) = map::SRAM1_IBUS.offset(address) {
            self.word_only(address, width, true)?;
            self.sram.store(o, width, value);
            return Ok(());
        }
        if let Some(o) = map::RTC_FAST.offset(address) {
            self.rtc.store(o, width, value);
            return Ok(());
        }
        if map::PERIPHERALS.contains(address) {
            if let Some(whole) = &mut self.whole
                && let Some(old) = whole.register(address)
            {
                whole.set_register(address, merge(old, address, width, value));
                return Ok(());
            }
            self.touched |= !keeps_quiet(address, Some(width));
            self.peripherals.store(self.now, address, width, value);
            return Ok(());
        }
        // The flash windows are read only through the cache; the ROM cannot be written;
        // the rest is reserved.
        Err(Fault::Access)
    }
}
