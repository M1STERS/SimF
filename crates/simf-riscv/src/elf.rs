//! Programs: 32-bit little-endian executables in ELF, RISC-V's and (for the chips that
//! have them) other machines'.
//!
//! Sources: the System V ABI's "Object Files" chapter (the ELF header, program headers,
//! section headers and the symbol table, all of ELF32's fixed layouts), and the RISC-V
//! ELF psABI (`e_machine` 243, `e_flags`: bit 0 RVC, bits 2:1 the floating-point ABI,
//! bit 3 RVE).

use std::fmt;
use std::path::{Path, PathBuf};

/// An error reading an ELF file: what is wrong, and the file when it was read from one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ElfError {
    /// The file.
    pub path: Option<PathBuf>,
    /// What is wrong.
    pub reason: String,
}

impl fmt::Display for ElfError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.path {
            Some(path) => write!(f, "{}: {}", path.display(), self.reason),
            None => f.write_str(&self.reason),
        }
    }
}

impl std::error::Error for ElfError {}

/// A loadable segment (`PT_LOAD`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment {
    /// Where the program sees it.
    pub vaddr: u32,
    /// Where it is stored (the flash offset, for an ESP32-C3's flash-mapped segments).
    pub paddr: u32,
    /// Its bytes in the file; the rest, to [`Segment::mem_size`], are zero.
    pub data: Vec<u8>,
    /// Its size in memory.
    pub mem_size: u32,
    /// `p_flags`: 1 executable, 2 writable, 4 readable.
    pub flags: u32,
}

impl Segment {
    /// Whether it holds code.
    pub fn executable(&self) -> bool {
        self.flags & 1 != 0
    }
}

/// What a symbol names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SymbolKind {
    /// `STT_FUNC`
    Function,
    /// `STT_OBJECT`
    Object,
    /// Anything else (`STT_NOTYPE`, as linker scripts define addresses).
    Other,
}

/// A symbol of the symbol table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Symbol {
    /// Its name.
    pub name: String,
    /// Its value: an address.
    pub value: u32,
    /// Its size in bytes (0 if unknown).
    pub size: u32,
    /// What it names.
    pub kind: SymbolKind,
    /// An absolute symbol (`SHN_ABS`): an address fixed by a linker script, as the
    /// ESP32-C3's ROM functions are.
    pub absolute: bool,
    /// A global or weak symbol.
    pub global: bool,
}

/// An executable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Elf {
    /// The entry point.
    pub entry: u32,
    /// `e_flags`.
    pub flags: u32,
    /// The loadable segments, in the file's order.
    pub segments: Vec<Segment>,
    /// The symbols of `.symtab` (none if it was stripped), in the file's order.
    pub symbols: Vec<Symbol>,
}

const EM_RISCV: u16 = 243;
const EM_XTENSA: u16 = 94;
const ET_EXEC: u16 = 2;
const PT_LOAD: u32 = 1;
const SHT_SYMTAB: u32 = 2;
const SHN_ABS: u16 = 0xfff1;
const EF_RISCV_FLOAT_ABI: u32 = 6;
const EF_RISCV_RVE: u32 = 8;

fn fail<T>(reason: impl Into<String>) -> Result<T, ElfError> {
    Err(ElfError {
        path: None,
        reason: reason.into(),
    })
}

struct Bytes<'a>(&'a [u8]);

impl Bytes<'_> {
    fn u16(&self, at: usize) -> u16 {
        u16::from_le_bytes([self.0[at], self.0[at + 1]])
    }
    fn u32(&self, at: usize) -> u32 {
        u32::from_le_bytes([self.0[at], self.0[at + 1], self.0[at + 2], self.0[at + 3]])
    }
    /// Whether `count` entries of `size` bytes from `offset` lie inside.
    fn holds(&self, offset: u32, count: u32, size: u32) -> bool {
        u64::from(offset) + u64::from(count) * u64::from(size) <= self.0.len() as u64
    }
}

impl Elf {
    /// Reads an ELF file.
    pub fn read(path: &Path) -> Result<Elf, ElfError> {
        let with_path = |reason: String| ElfError {
            path: Some(path.to_path_buf()),
            reason,
        };
        let bytes = std::fs::read(path).map_err(|e| with_path(e.to_string()))?;
        Elf::parse(&bytes).map_err(|e| with_path(e.reason))
    }

    /// Reads an ELF file for an Xtensa core (`e_machine` 94), with the checks of
    /// [`parse`](Elf::parse) that are not RISC-V's.
    pub fn read_xtensa(path: &Path) -> Result<Elf, ElfError> {
        let with_path = |reason: String| ElfError {
            path: Some(path.to_path_buf()),
            reason,
        };
        let bytes = std::fs::read(path).map_err(|e| with_path(e.to_string()))?;
        Elf::parse_for(&bytes, EM_XTENSA).map_err(|e| with_path(e.reason))
    }

    /// Reads an ELF file's bytes: an executable for a 32-bit little-endian RISC-V core
    /// without floating point, with at least one loadable segment. Refuses anything else,
    /// segments whose bytes lie outside the file or that overlap in memory, and tables
    /// that lie outside the file.
    pub fn parse(bytes: &[u8]) -> Result<Elf, ElfError> {
        Elf::parse_for(bytes, EM_RISCV)
    }

    fn parse_for(bytes: &[u8], wanted: u16) -> Result<Elf, ElfError> {
        let name = if wanted == EM_XTENSA {
            "Xtensa"
        } else {
            "RISC-V"
        };
        let b = Bytes(bytes);
        if bytes.len() < 52 {
            return fail(format!(
                "too short for an ELF header ({} bytes)",
                bytes.len()
            ));
        }
        if &bytes[..4] != b"\x7fELF" {
            return fail("not an ELF file (no \\x7fELF at its start)");
        }
        if bytes[4] != 1 {
            return fail(format!(
                "a 64-bit ELF file; SimF runs 32-bit {name} programs"
            ));
        }
        if bytes[5] != 1 {
            return fail(format!("a big-endian ELF file; {name} is little-endian"));
        }
        let machine = b.u16(18);
        if machine != wanted {
            return fail(format!(
                "built for machine {machine}, not {name} ({wanted})"
            ));
        }
        let kind = b.u16(16);
        if kind != ET_EXEC {
            return fail(format!(
                "not an executable (ELF type {kind}): a relocatable object must be linked first"
            ));
        }
        let flags = b.u32(36);
        if wanted == EM_RISCV && flags & EF_RISCV_FLOAT_ABI != 0 {
            return fail(format!(
                "built for hardware floating point (e_flags 0x{flags:x}); the core has no F or D extension"
            ));
        }
        if wanted == EM_RISCV && flags & EF_RISCV_RVE != 0 {
            return fail(format!(
                "built for RV32E (e_flags 0x{flags:x}); the core is RV32I"
            ));
        }
        let entry = b.u32(24);
        let segments = Self::segments(&b)?;
        let symbols = Self::symbols(&b)?;
        Ok(Elf {
            entry,
            flags,
            segments,
            symbols,
        })
    }

    fn segments(b: &Bytes) -> Result<Vec<Segment>, ElfError> {
        let phoff = b.u32(28);
        let phentsize = u32::from(b.u16(42));
        let phnum = u32::from(b.u16(44));
        if phnum > 0 && phentsize != 32 {
            return fail(format!(
                "program headers of {phentsize} bytes; ELF32's are 32"
            ));
        }
        if !b.holds(phoff, phnum, 32) {
            return fail("the program header table lies past the end of the file");
        }
        let mut segments: Vec<Segment> = Vec::new();
        for k in 0..phnum {
            let at = (phoff + 32 * k) as usize;
            if b.u32(at) != PT_LOAD {
                continue;
            }
            let n = segments.len();
            let (offset, vaddr, paddr) = (b.u32(at + 4), b.u32(at + 8), b.u32(at + 12));
            let (file_size, mem_size, flags) = (b.u32(at + 16), b.u32(at + 20), b.u32(at + 24));
            if file_size > mem_size {
                return fail(format!(
                    "segment {n} at 0x{vaddr:08x} holds {file_size} bytes in the file but only {mem_size} in memory"
                ));
            }
            if !b.holds(offset, file_size, 1) {
                return fail(format!(
                    "segment {n}'s bytes ({file_size} from offset {offset}) lie past the end of the file"
                ));
            }
            if u64::from(vaddr) + u64::from(mem_size) > 1 << 32 {
                return fail(format!(
                    "segment {n} at 0x{vaddr:08x} ({mem_size} bytes) runs past the end of the 32-bit address space"
                ));
            }
            let segment = Segment {
                vaddr,
                paddr,
                data: b.0[offset as usize..(offset + file_size) as usize].to_vec(),
                mem_size,
                flags,
            };
            for (m, other) in segments.iter().enumerate() {
                let overlap = segment.mem_size > 0
                    && other.mem_size > 0
                    && u64::from(segment.vaddr)
                        < u64::from(other.vaddr) + u64::from(other.mem_size)
                    && u64::from(other.vaddr)
                        < u64::from(segment.vaddr) + u64::from(segment.mem_size);
                if overlap {
                    return fail(format!(
                        "segments {m} (0x{:08x}–0x{:08x}) and {n} (0x{:08x}–0x{:08x}) overlap",
                        other.vaddr,
                        other.vaddr + (other.mem_size - 1),
                        segment.vaddr,
                        segment.vaddr + (segment.mem_size - 1)
                    ));
                }
            }
            segments.push(segment);
        }
        if segments.is_empty() {
            return fail("no loadable segments");
        }
        Ok(segments)
    }

    fn symbols(b: &Bytes) -> Result<Vec<Symbol>, ElfError> {
        let shoff = b.u32(32);
        let shentsize = u32::from(b.u16(46));
        let shnum = u32::from(b.u16(48));
        if shoff == 0 || shnum == 0 {
            return Ok(Vec::new());
        }
        if shentsize != 40 {
            return fail(format!(
                "section headers of {shentsize} bytes; ELF32's are 40"
            ));
        }
        if !b.holds(shoff, shnum, 40) {
            return fail("the section header table lies past the end of the file");
        }
        let section = |k: u32| (shoff + 40 * k) as usize;
        let Some(symtab) = (0..shnum)
            .map(section)
            .find(|at| b.u32(at + 4) == SHT_SYMTAB)
        else {
            return Ok(Vec::new());
        };
        let (offset, size, link) = (b.u32(symtab + 16), b.u32(symtab + 20), b.u32(symtab + 24));
        if !b.holds(offset, size, 1) {
            return fail("the symbol table lies past the end of the file");
        }
        if size % 16 != 0 {
            return fail(format!(
                "the symbol table's size ({size} bytes) is not a whole number of 16-byte entries"
            ));
        }
        if link >= shnum {
            return fail(format!(
                "the symbol table names its strings in section {link}, which does not exist"
            ));
        }
        let strings = section(link);
        let (str_offset, str_size) = (b.u32(strings + 16), b.u32(strings + 20));
        if !b.holds(str_offset, str_size, 1) {
            return fail("the symbol names lie past the end of the file");
        }
        let names = &b.0[str_offset as usize..(str_offset + str_size) as usize];
        let mut symbols = Vec::new();
        // Entry 0 is the undefined symbol.
        for k in 1..size / 16 {
            let at = (offset + 16 * k) as usize;
            let name_at = b.u32(at) as usize;
            let Some(tail) = names.get(name_at..) else {
                return fail(format!("symbol {k}'s name lies outside the symbol names"));
            };
            let Some(end) = tail.iter().position(|c| *c == 0) else {
                return fail(format!("symbol {k}'s name does not end"));
            };
            let info = b.0[at + 12];
            let shndx = b.u16(at + 14);
            symbols.push(Symbol {
                name: String::from_utf8_lossy(&tail[..end]).into_owned(),
                value: b.u32(at + 4),
                size: b.u32(at + 8),
                kind: match info & 0xf {
                    1 => SymbolKind::Object,
                    2 => SymbolKind::Function,
                    _ => SymbolKind::Other,
                },
                absolute: shndx == SHN_ABS,
                global: matches!(info >> 4, 1 | 2),
            });
        }
        Ok(symbols)
    }

    /// The first symbol of this name.
    pub fn symbol(&self, name: &str) -> Option<&Symbol> {
        self.symbols.iter().find(|s| s.name == name)
    }

    /// A named symbol whose value is this address, a function or untyped one first (a
    /// ROM function is untyped).
    pub fn symbol_at(&self, address: u32) -> Option<&Symbol> {
        let at = |s: &&Symbol| s.value == address && !s.name.is_empty();
        self.symbols
            .iter()
            .filter(at)
            .find(|s| s.kind != SymbolKind::Object)
            .or_else(|| self.symbols.iter().find(at))
    }
}
