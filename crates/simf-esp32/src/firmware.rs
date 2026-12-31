//! A program for the chip: the flash's whole contents, as Espressif's tools merge the
//! bootloader, the partition table and the program, and the names its ELF gives addresses.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use simf_mcu::esp::Image;
use simf_riscv::{Elf, SymbolKind};

use crate::map;

/// The flash of the ESP32-WROOM-32 modules: 4 MB (module datasheet, §1.1).
pub const FLASH_BYTES: usize = 4 << 20;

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

/// A program, ready to load: shared by every chip that runs it.
#[derive(Debug, Clone)]
pub struct Firmware {
    pub(crate) flash: Arc<Vec<u8>>,
    /// The functions and the ROM's names, by address.
    names: Arc<BTreeMap<u32, String>>,
    /// The radio's libraries in it (see [`crate::radio`]).
    pub(crate) radio: Arc<simf_radio::Functions>,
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
        let parts = program(&flash)?.parts;
        let radio = elf.map(crate::radio::functions).unwrap_or_default();
        crate::radio::patch(&mut flash, &parts, &radio);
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
            radio: Arc::new(radio),
        })
    }

    /// The name of the ROM's function at `address`.
    pub(crate) fn rom_name(&self, address: u32) -> Option<&str> {
        self.names.get(&address).map(String::as_str)
    }

    /// Whether its ELF gave names.
    pub(crate) fn has_names(&self) -> bool {
        !self.names.is_empty()
    }

    /// The function at or before `address`, with the distance: `loop+0x12`.
    pub fn symbol(&self, address: u32) -> Option<String> {
        let (at, name) = self.names.range(..=address).next_back()?;
        Some(format!("{name}+0x{:x}", address - at))
    }
}

/// The program the bootloader starts from this flash.
pub(crate) fn program(flash: &[u8]) -> Result<Image, LoadError> {
    // esp_chip_id_t: the ESP32 is 0.
    Image::find(flash, 0, "ESP32").map_err(wrong)
}
