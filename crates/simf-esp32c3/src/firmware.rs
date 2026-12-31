//! A program for the chip, from an ELF: its segments placed where the second-stage
//! bootloader puts them, its entry point, the app descriptor, and the names the ELF
//! gives the ROM's functions.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use simf_mcu::esp::Image;
use simf_riscv::{Elf, ElfError};

use crate::driver;
use crate::map::{self, Region};
use crate::memory::Paged;

/// An ELF the chip cannot run: what is wrong, and the file when it was read from one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadError {
    /// The file.
    pub path: Option<PathBuf>,
    /// What is wrong.
    pub reason: String,
}

impl LoadError {
    fn new(reason: String) -> Self {
        LoadError { path: None, reason }
    }
}

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.path {
            Some(path) => write!(f, "{}: {}", path.display(), self.reason),
            None => f.write_str(&self.reason),
        }
    }
}

impl std::error::Error for LoadError {}

impl From<ElfError> for LoadError {
    fn from(e: ElfError) -> Self {
        LoadError {
            path: e.path,
            reason: e.reason,
        }
    }
}

/// esp_app_desc_t's magic word, its first field (ESP-IDF `esp_app_desc.h`,
/// ESP_APP_DESC_MAGIC_WORD), which esp-bootloader-esp-idf's `esp_app_desc!()` writes.
pub const APP_DESC_MAGIC: u32 = 0xABCD_5432;

/// The flash-mapped bytes of one window (IROM or DROM), from its start.
#[derive(Debug, Default)]
pub(crate) struct Flash {
    pub(crate) bytes: Vec<u8>,
}

/// The flash of the ESP32-C3-MINI-1 modules: 4 MB (module datasheet, §1.1).
pub const FLASH_BYTES: usize = 4 << 20;

/// The whole flash of a program made with ESP-IDF, and what the bootloader finds in it.
#[derive(Debug, Clone)]
pub(crate) struct Whole {
    pub(crate) flash: Arc<Vec<u8>>,
    pub(crate) image: Image,
}

/// A program, ready to load: shared by every chip that runs it.
#[derive(Debug, Clone)]
pub struct Firmware {
    /// The file it was read from, for errors.
    pub(crate) path: Option<PathBuf>,
    entry: u32,
    pub(crate) sram: Paged,
    pub(crate) rtc: Paged,
    pub(crate) irom: Arc<Flash>,
    pub(crate) drom: Arc<Flash>,
    pub(crate) whole: Option<Whole>,
    rom_names: Arc<BTreeMap<u32, String>>,
    /// The radio driver's functions, by address (see [`crate::driver`]).
    pub(crate) driver: Arc<simf_radio::Functions>,
    symbols: bool,
    app_descriptor: bool,
    /// The bytes the segments load into RAM: in RTC FAST memory (or SRAM1), by offset
    /// and length.
    loads: Arc<Vec<(bool, u32, u32)>>,
}

/// Where a segment may go, with the name its errors use.
const MEMORIES: [(Region, &str); 5] = [
    (map::SRAM1_IBUS, "SRAM1 (instruction bus)"),
    (map::SRAM1_DBUS, "SRAM1 (data bus)"),
    (map::RTC_FAST, "RTC FAST memory"),
    (map::IROM, "flash through IROM"),
    (map::DROM, "flash through DROM"),
];

impl Firmware {
    /// Reads an ELF file.
    pub fn read(path: &Path) -> Result<Firmware, LoadError> {
        let elf = Elf::read(path)?;
        let mut firmware = Firmware::from_elf(&elf).map_err(|mut e| {
            e.path = Some(path.to_path_buf());
            e
        })?;
        firmware.path = Some(path.to_path_buf());
        Ok(firmware)
    }

    /// Reads a program made with ESP-IDF, as an Arduino sketch is: the whole flash from
    /// `flash` (a merged `.bin`, from address 0 on), and its ELF, whose names SimF finds the
    /// radio's libraries by.
    pub fn read_flash(flash: &Path, elf: &Path) -> Result<Firmware, LoadError> {
        let with_path = |reason: String| LoadError {
            path: Some(flash.to_path_buf()),
            reason,
        };
        let bytes = std::fs::read(flash).map_err(|e| with_path(e.to_string()))?;
        let mut firmware = Firmware::from_flash(bytes, &Elf::read(elf)?).map_err(|mut e| {
            e.path = Some(flash.to_path_buf());
            e
        })?;
        firmware.path = Some(flash.to_path_buf());
        Ok(firmware)
    }

    /// A program made with ESP-IDF: the flash's contents, from address 0 on (shorter than
    /// the flash: the rest is erased), and its ELF.
    pub fn from_flash(mut flash: Vec<u8>, elf: &Elf) -> Result<Firmware, LoadError> {
        if flash.len() > FLASH_BYTES {
            return Err(LoadError::new(format!(
                "a flash image of {} bytes; the chip's flash is of {FLASH_BYTES}",
                flash.len()
            )));
        }
        flash.resize(FLASH_BYTES, 0xff);
        // esp_chip_id_t: the ESP32-C3 is 5.
        let image = Image::find(&flash, 5, "ESP32-C3").map_err(LoadError::new)?;
        let mut firmware = Firmware::from_elf(elf)?;
        if image.entry != firmware.entry {
            return Err(LoadError::new(
                "the flash image and the ELF are of different programs".into(),
            ));
        }
        for at in firmware.driver.addresses() {
            for part in &image.parts {
                let offset = at.wrapping_sub(part.address) as usize;
                if offset < part.size
                    && let Some(first) = flash.get_mut(part.at + offset..part.at + offset + 2)
                {
                    first.copy_from_slice(&driver::STOP);
                }
            }
        }
        firmware.app_descriptor = true;
        firmware.whole = Some(Whole {
            flash: Arc::new(flash),
            image,
        });
        Ok(firmware)
    }

    /// The program in `elf`. Each segment's bytes go to the memory its address is in:
    /// SRAM1 (on either bus), RTC FAST memory, or the flash windows IROM and DROM, as the
    /// bootloader's MMU maps them. Only the file's bytes are written; memory starts zero,
    /// so a segment's bytes past its file size are zero too, and a NOLOAD placeholder
    /// that covers memory another segment fills through the other bus leaves it alone.
    pub fn from_elf(elf: &Elf) -> Result<Firmware, LoadError> {
        let mut sram = Paged::new(map::SRAM1_DBUS.len() as usize);
        let mut rtc = Paged::new(map::RTC_FAST.len() as usize);
        let mut irom = Flash::default();
        let mut drom = Flash::default();
        let mut loads = Vec::new();
        for s in elf.segments.iter().filter(|s| s.mem_size > 0) {
            let at = s.vaddr;
            let what = || format!("the segment at 0x{at:08x} ({} bytes)", s.mem_size);
            if map::SRAM0.contains(at) {
                return Err(LoadError::new(format!(
                    "{} lies in SRAM0, which the bootloader leaves as the instruction cache \
                     (ESP32-C3 TRM §3.3.2)",
                    what()
                )));
            }
            let Some((region, name)) = MEMORIES.iter().find(|(r, _)| r.contains(at)) else {
                return Err(LoadError::new(format!(
                    "{} lies outside the ESP32-C3's memories",
                    what()
                )));
            };
            let offset = at - region.start;
            if u64::from(offset) + u64::from(s.mem_size) > u64::from(region.len()) {
                return Err(LoadError::new(format!(
                    "{} runs past the end of {name} at 0x{:08x}",
                    what(),
                    region.end
                )));
            }
            match region.start {
                s0 if s0 == map::SRAM1_IBUS.start || s0 == map::SRAM1_DBUS.start => {
                    sram.write(offset, &s.data);
                    loads.push((false, offset, s.data.len() as u32));
                }
                s0 if s0 == map::RTC_FAST.start => {
                    rtc.write(offset, &s.data);
                    loads.push((true, offset, s.data.len() as u32));
                }
                s0 => {
                    let flash = if s0 == map::IROM.start {
                        &mut irom
                    } else {
                        &mut drom
                    };
                    let end = (offset + s.mem_size) as usize;
                    if flash.bytes.len() < end {
                        flash.bytes.resize(end, 0);
                    }
                    let o = offset as usize;
                    flash.bytes[o..o + s.data.len()].copy_from_slice(&s.data);
                }
            }
        }
        let entry = elf.entry;
        let runs = map::SRAM1_IBUS.contains(entry)
            || map::RTC_FAST.contains(entry)
            || map::IROM
                .offset(entry)
                .is_some_and(|o| (o as usize) < irom.bytes.len());
        if !runs {
            return Err(LoadError::new(format!(
                "the entry point 0x{entry:08x} is not in memory that runs code: SRAM1 on the \
                 instruction bus, RTC FAST memory, or the program's flash through IROM"
            )));
        }
        // The app descriptor opens the image's first DROM segment (esp-hal's linker script
        // puts `.flash.appdesc` first, at DROM + 0x20).
        let app_descriptor = elf
            .segments
            .iter()
            .filter(|s| map::DROM.contains(s.vaddr) && s.data.len() >= 4)
            .min_by_key(|s| s.vaddr)
            .is_some_and(|s| {
                u32::from_le_bytes([s.data[0], s.data[1], s.data[2], s.data[3]]) == APP_DESC_MAGIC
            });
        let mut rom_names = BTreeMap::new();
        for sym in &elf.symbols {
            if sym.absolute && map::ROM_IBUS.contains(sym.value) {
                rom_names
                    .entry(sym.value)
                    .or_insert_with(|| sym.name.clone());
            }
        }
        let driver = driver::functions(elf);
        for at in driver.addresses() {
            if let Some(o) = map::SRAM1_IBUS.offset(at) {
                sram.write(o, &driver::STOP);
            } else if let Some(o) = map::IROM.offset(at) {
                let o = o as usize;
                if let Some(first) = irom.bytes.get_mut(o..o + 2) {
                    first.copy_from_slice(&driver::STOP);
                }
            }
        }
        Ok(Firmware {
            path: None,
            entry,
            sram,
            rtc,
            irom: Arc::new(irom),
            drom: Arc::new(drom),
            whole: None,
            rom_names: Arc::new(rom_names),
            driver: Arc::new(driver),
            symbols: !elf.symbols.is_empty(),
            app_descriptor,
            loads: Arc::new(loads),
        })
    }

    /// Loads the segments' bytes into SRAM1 and RTC FAST memory again, as a restart
    /// does; the rest of the memory keeps what it holds (a `.bss`, a NOLOAD section).
    pub(crate) fn load_again(&self, sram: &mut Paged, rtc: &mut Paged) {
        for &(in_rtc, offset, len) in self.loads.iter() {
            let (from, to) = if in_rtc {
                (&self.rtc, &mut *rtc)
            } else {
                (&self.sram, &mut *sram)
            };
            for o in offset..offset + len {
                to.set_byte(o, from.byte(o));
            }
        }
    }

    /// Where the program starts.
    pub fn entry(&self) -> u32 {
        self.entry
    }

    /// Whether it has an app descriptor (`esp_app_desc!()`), as the bootloader requires.
    pub fn has_app_descriptor(&self) -> bool {
        self.app_descriptor
    }

    /// Whether the ELF has symbols (it was not stripped).
    pub fn has_symbols(&self) -> bool {
        self.symbols
    }

    /// The name the ELF gives the ROM function at `address`: its absolute symbols there
    /// (esp-rom-sys's linker scripts define all the ROM's functions), the first if
    /// several share it.
    pub fn rom_name(&self, address: u32) -> Option<&str> {
        self.rom_names.get(&address).map(String::as_str)
    }
}
