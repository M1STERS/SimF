//! A program for the chip: the flash's whole contents, as Espressif's tools merge the
//! bootloader, the partition table and the program, and the names its ELF gives addresses.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use simf_riscv::{Elf, SymbolKind};

use crate::map;

/// The flash of the ESP32-WROOM-32 modules: 4 MB (module datasheet, §1.1).
pub const FLASH_BYTES: usize = 4 << 20;

/// Where the partition table is in the flash (ESP-IDF's default).
const PARTITIONS: usize = 0x8000;

/// A program the chip cannot run: what is wrong, and the file when it was read from one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadError {
    /// The file.
    pub path: Option<PathBuf>,
    /// What is wrong.
    pub reason: String,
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

pub(crate) fn wrong(reason: impl Into<String>) -> LoadError {
    LoadError {
        path: None,
        reason: reason.into(),
    }
}

/// One part of a program's image: where the bootloader puts it, and where it is in the flash.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Part {
    pub(crate) address: u32,
    pub(crate) at: usize,
    pub(crate) size: usize,
}

/// A program, ready to load: shared by every chip that runs it.
#[derive(Debug, Clone)]
pub struct Firmware {
    pub(crate) flash: Arc<Vec<u8>>,
    /// The functions and the ROM's names, by address.
    names: Arc<BTreeMap<u32, String>>,
}

impl Firmware {
    /// Reads the whole flash from `flash` (a merged `.bin`, from address 0 on), and the
    /// names from the ELF `elf`, if given: they only make messages clearer.
    pub fn read(flash: &Path, elf: Option<&Path>) -> Result<Self, LoadError> {
        let with_path = |path: &Path, reason: String| LoadError {
            path: Some(path.to_path_buf()),
            reason,
        };
        let bytes = std::fs::read(flash).map_err(|e| with_path(flash, e.to_string()))?;
        let elf = match elf {
            Some(path) => Some(Elf::read_xtensa(path).map_err(|e| with_path(path, e.reason))?),
            None => None,
        };
        Self::new(bytes, elf.as_ref()).map_err(|e| with_path(flash, e.reason))
    }

    /// From the flash's contents, from address 0 on (shorter than the flash: the rest is
    /// erased), and the program's ELF, if there is one.
    pub fn new(mut flash: Vec<u8>, elf: Option<&Elf>) -> Result<Self, LoadError> {
        if flash.len() > FLASH_BYTES {
            return Err(wrong(format!(
                "a flash image of {} bytes; the chip's flash is of {FLASH_BYTES}",
                flash.len()
            )));
        }
        flash.resize(FLASH_BYTES, 0xff);
        program(&flash)?;
        let mut names = BTreeMap::new();
        for s in elf.into_iter().flat_map(|e| &e.symbols) {
            let code = s.kind == SymbolKind::Function || map::ROM.contains(s.value);
            if code && !s.name.is_empty() {
                names.entry(s.value).or_insert_with(|| s.name.clone());
            }
        }
        Ok(Firmware {
            flash: Arc::new(flash),
            names: Arc::new(names),
        })
    }

    /// The name of the ROM's function at `address`.
    pub(crate) fn rom_name(&self, address: u32) -> Option<&str> {
        self.names.get(&address).map(String::as_str)
    }

    /// Whether the program has a function of this name, as far as its ELF tells.
    pub(crate) fn has(&self, name: &str) -> bool {
        self.names.values().any(|n| n == name)
    }

    /// The function at or before `address`, with the distance: `loop+0x12`.
    pub fn symbol(&self, address: u32) -> Option<String> {
        let (at, name) = self.names.range(..=address).next_back()?;
        Some(format!("{name}+0x{:x}", address - at))
    }
}

fn word(flash: &[u8], at: usize) -> Option<u32> {
    let bytes = flash.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes(bytes.try_into().ok()?))
}

/// The program the bootloader starts from this flash: the image of the first application
/// partition. Its entry point and its parts.
///
/// The partition table has entries of 32 bytes, each with 0x50AA first, then its type (0:
/// an application), its subtype, its offset and its size (ESP-IDF v5.5, "Partition
/// Tables"). An image has a header of 24 bytes, then each part's address, size and bytes
/// ("App Image Format").
pub(crate) fn program(flash: &[u8]) -> Result<(u32, Vec<Part>), LoadError> {
    let base = (0..95)
        .map(|k| PARTITIONS + 32 * k)
        .take_while(|&at| flash.get(at..at + 2) == Some(&[0xaa, 0x50]))
        .find(|&at| flash[at + 2] == 0)
        .and_then(|at| word(flash, at + 4))
        .ok_or_else(|| {
            wrong(
                "no application in its partition table (at 0x8000): SimF needs the whole \
                 flash, the bootloader, the partitions and the program in one file, as the \
                 `.merged.bin` that arduino-cli writes",
            )
        })? as usize;
    let header = flash
        .get(base..base + 24)
        .filter(|h| h[0] == 0xe9)
        .ok_or_else(|| {
            wrong(format!(
                "no program at 0x{base:x}, its application partition"
            ))
        })?;
    // esp_chip_id_t: the ESP32 is 0.
    let chip = u16::from_le_bytes([header[12], header[13]]);
    if chip != 0 {
        return Err(wrong(format!(
            "the program is for another chip of Espressif's (its image names chip {chip}; the \
             ESP32 is 0): compile it for an ESP32 board"
        )));
    }
    let entry = u32::from_le_bytes([header[4], header[5], header[6], header[7]]);
    let mut at = base + 24;
    let mut parts = Vec::new();
    for k in 0..header[1] {
        let cut = || wrong(format!("the program's part {k} goes past the flash's end"));
        let address = word(flash, at).ok_or_else(cut)?;
        let size = word(flash, at + 4).ok_or_else(cut)? as usize;
        at += 8;
        let end = at.checked_add(size).filter(|&e| e <= flash.len());
        let end = end.ok_or_else(cut)?;
        parts.push(Part { address, at, size });
        at = end;
    }
    Ok((entry, parts))
}
