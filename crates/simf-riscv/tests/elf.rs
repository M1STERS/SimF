//! The ELF32 reader: segments, the entry point and symbols (ROM functions are absolute
//! symbols), and errors that say what is wrong (the System V ABI's ELF chapter, and the
//! RISC-V ELF psABI for `e_machine` 243 and the `e_flags` bits).

use simf_riscv::{Elf, SymbolKind};

/// Builds ELF32 files for the tests.
#[derive(Clone)]
struct Builder {
    class: u8,
    data: u8,
    etype: u16,
    machine: u16,
    flags: u32,
    entry: u32,
    /// vaddr, paddr, bytes, memsz, flags
    segments: Vec<(u32, u32, Vec<u8>, u32, u32)>,
    /// name, value, size, info, shndx
    symbols: Vec<(&'static str, u32, u32, u8, u16)>,
}

const SHN_ABS: u16 = 0xfff1;
const STT_FUNC: u8 = 2;
const STT_OBJECT: u8 = 1;
const STB_GLOBAL: u8 = 1 << 4;

impl Builder {
    fn new() -> Self {
        Builder {
            class: 1,
            data: 1,
            etype: 2,
            machine: 243,
            flags: 1, // EF_RISCV_RVC
            entry: 0x4200_0020,
            segments: vec![
                (
                    0x4200_0000,
                    0x0000_0000,
                    vec![0x13, 0, 0, 0, 0x73, 0, 0x10, 0],
                    8,
                    5,
                ),
                (0x3fc8_0000, 0x0000_1000, vec![1, 2, 3, 4], 16, 6),
            ],
            symbols: vec![
                ("main", 0x4200_0020, 8, STB_GLOBAL | STT_FUNC, 1),
                ("ets_delay_us", 0x4000_0050, 0, STB_GLOBAL, SHN_ABS),
                ("COUNTER", 0x3fc8_0004, 4, STT_OBJECT, 2),
            ],
        }
    }

    fn bytes(&self) -> Vec<u8> {
        let mut out = vec![0u8; 52];
        let phoff = 52u32;
        let phnum = self.segments.len() as u32;
        let mut data_at = phoff + 32 * phnum;
        let mut ph = Vec::new();
        let mut blobs = Vec::new();
        for (vaddr, paddr, bytes, memsz, flags) in &self.segments {
            for v in [
                1u32,
                data_at,
                *vaddr,
                *paddr,
                bytes.len() as u32,
                *memsz,
                *flags,
                4,
            ] {
                ph.extend_from_slice(&v.to_le_bytes());
            }
            blobs.extend_from_slice(bytes);
            data_at += bytes.len() as u32;
        }
        // .strtab, .symtab, .shstrtab
        let mut strtab = vec![0u8];
        let mut symtab = vec![0u8; 16];
        for (name, value, size, info, shndx) in &self.symbols {
            let at = strtab.len() as u32;
            strtab.extend_from_slice(name.as_bytes());
            strtab.push(0);
            symtab.extend_from_slice(&at.to_le_bytes());
            symtab.extend_from_slice(&value.to_le_bytes());
            symtab.extend_from_slice(&size.to_le_bytes());
            symtab.push(*info);
            symtab.push(0);
            symtab.extend_from_slice(&shndx.to_le_bytes());
        }
        let shstrtab = b"\0.symtab\0.strtab\0.shstrtab\0".to_vec();
        let symtab_at = data_at;
        let strtab_at = symtab_at + symtab.len() as u32;
        let shstrtab_at = strtab_at + strtab.len() as u32;
        let shoff = shstrtab_at + shstrtab.len() as u32;
        let mut sh = vec![0u8; 40];
        // name, type, flags, addr, offset, size, link, info, align, entsize
        let section = |name: u32, kind: u32, off: u32, size: u32, link: u32, entsize: u32| {
            let mut s = Vec::new();
            for v in [name, kind, 0, 0, off, size, link, 1, 4, entsize] {
                s.extend_from_slice(&v.to_le_bytes());
            }
            s
        };
        sh.extend(section(1, 2, symtab_at, symtab.len() as u32, 2, 16));
        sh.extend(section(9, 3, strtab_at, strtab.len() as u32, 0, 0));
        sh.extend(section(17, 3, shstrtab_at, shstrtab.len() as u32, 0, 0));

        out[0..4].copy_from_slice(b"\x7fELF");
        out[4] = self.class;
        out[5] = self.data;
        out[6] = 1;
        out[16..18].copy_from_slice(&self.etype.to_le_bytes());
        out[18..20].copy_from_slice(&self.machine.to_le_bytes());
        out[20..24].copy_from_slice(&1u32.to_le_bytes());
        out[24..28].copy_from_slice(&self.entry.to_le_bytes());
        out[28..32].copy_from_slice(&phoff.to_le_bytes());
        out[32..36].copy_from_slice(&shoff.to_le_bytes());
        out[36..40].copy_from_slice(&self.flags.to_le_bytes());
        out[40..42].copy_from_slice(&52u16.to_le_bytes());
        out[42..44].copy_from_slice(&32u16.to_le_bytes());
        out[44..46].copy_from_slice(&(phnum as u16).to_le_bytes());
        out[46..48].copy_from_slice(&40u16.to_le_bytes());
        out[48..50].copy_from_slice(&4u16.to_le_bytes());
        out[50..52].copy_from_slice(&3u16.to_le_bytes());
        out.extend(ph);
        out.extend(blobs);
        out.extend(symtab);
        out.extend(strtab);
        out.extend(shstrtab);
        out.extend(sh);
        out
    }
}

fn error(bytes: &[u8]) -> String {
    Elf::parse(bytes).unwrap_err().to_string()
}

#[test]
fn reads_the_entry_segments_and_symbols() {
    let elf = Elf::parse(&Builder::new().bytes()).unwrap();
    assert_eq!(elf.entry, 0x4200_0020);
    assert_eq!(elf.segments.len(), 2);
    let text = &elf.segments[0];
    assert_eq!((text.vaddr, text.paddr, text.mem_size), (0x4200_0000, 0, 8));
    assert_eq!(text.data, vec![0x13, 0, 0, 0, 0x73, 0, 0x10, 0]);
    assert!(text.executable());
    let data = &elf.segments[1];
    assert_eq!(
        (data.vaddr, data.paddr, data.mem_size),
        (0x3fc8_0000, 0x1000, 16)
    );
    assert_eq!(
        data.data,
        vec![1, 2, 3, 4],
        "the rest (to 16) is zero-filled by the loader"
    );
    assert!(!data.executable());

    let main = elf.symbol("main").unwrap();
    assert_eq!(
        (main.value, main.size, main.kind),
        (0x4200_0020, 8, SymbolKind::Function)
    );
    assert!(main.global && !main.absolute);
    let rom = elf.symbol("ets_delay_us").unwrap();
    assert!(rom.absolute);
    assert_eq!(rom.value, 0x4000_0050);
    assert_eq!(elf.symbol("COUNTER").unwrap().kind, SymbolKind::Object);
    assert!(elf.symbol("nothing").is_none());
    assert_eq!(elf.symbol_at(0x4000_0050).unwrap().name, "ets_delay_us");
    assert!(elf.symbol_at(0x4000_0054).is_none());
}

#[test]
fn a_file_without_symbols_is_fine() {
    let mut b = Builder::new();
    b.symbols.clear();
    let elf = Elf::parse(&b.bytes()).unwrap();
    assert!(elf.symbols.is_empty());
    // No section headers at all.
    let mut bytes = Builder::new().bytes();
    bytes[32..36].copy_from_slice(&0u32.to_le_bytes());
    bytes[48..50].copy_from_slice(&0u16.to_le_bytes());
    let elf = Elf::parse(&bytes).unwrap();
    assert!(elf.symbols.is_empty());
}

#[test]
fn refuses_what_it_cannot_run_and_says_why() {
    assert_eq!(error(b"\x7fEL"), "too short for an ELF header (3 bytes)");
    assert_eq!(
        error(&[0u8; 64]),
        "not an ELF file (no \\x7fELF at its start)"
    );
    let mut b = Builder::new();
    b.class = 2;
    assert_eq!(
        error(&b.bytes()),
        "a 64-bit ELF file; SimF runs 32-bit RISC-V programs"
    );
    let mut b = Builder::new();
    b.data = 2;
    assert_eq!(
        error(&b.bytes()),
        "a big-endian ELF file; RISC-V is little-endian"
    );
    let mut b = Builder::new();
    b.machine = 40;
    assert_eq!(error(&b.bytes()), "built for machine 40, not RISC-V (243)");
    let mut b = Builder::new();
    b.etype = 1;
    assert_eq!(
        error(&b.bytes()),
        "not an executable (ELF type 1): a relocatable object must be linked first"
    );
    let mut b = Builder::new();
    b.flags = 1 | 2;
    assert_eq!(
        error(&b.bytes()),
        "built for hardware floating point (e_flags 0x3); the core has no F or D extension"
    );
    let mut b = Builder::new();
    b.flags = 1 | 8;
    assert_eq!(
        error(&b.bytes()),
        "built for RV32E (e_flags 0x9); the core is RV32I"
    );
}

#[test]
fn refuses_broken_segments() {
    let mut b = Builder::new();
    b.segments[1].3 = 2;
    assert_eq!(
        error(&b.bytes()),
        "segment 1 at 0x3fc80000 holds 4 bytes in the file but only 2 in memory"
    );
    let mut b = Builder::new();
    b.segments[1].0 = 0x4200_0004;
    assert_eq!(
        error(&b.bytes()),
        "segments 0 (0x42000000–0x42000007) and 1 (0x42000004–0x42000013) overlap"
    );
    let mut b = Builder::new();
    b.segments.clear();
    assert_eq!(error(&b.bytes()), "no loadable segments");
    // A segment whose bytes lie past the end of the file.
    let mut bytes = Builder::new().bytes();
    let filesz_at = 52 + 32 + 16;
    bytes[filesz_at..filesz_at + 4].copy_from_slice(&0x10_0000u32.to_le_bytes());
    bytes[filesz_at + 4..filesz_at + 8].copy_from_slice(&0x10_0000u32.to_le_bytes());
    let e = error(&bytes);
    assert!(
        e.starts_with("segment 1's bytes (1048576 from offset "),
        "{e}"
    );
    assert!(e.ends_with(") lie past the end of the file"), "{e}");
    // A segment that runs past the 32-bit address space.
    let mut b = Builder::new();
    b.segments[1].0 = 0xffff_fff8;
    assert_eq!(
        error(&b.bytes()),
        "segment 1 at 0xfffffff8 (16 bytes) runs past the end of the 32-bit address space"
    );
}

#[test]
fn refuses_broken_tables() {
    let mut bytes = Builder::new().bytes();
    bytes[42..44].copy_from_slice(&40u16.to_le_bytes());
    assert_eq!(error(&bytes), "program headers of 40 bytes; ELF32's are 32");
    let mut bytes = Builder::new().bytes();
    bytes[28..32].copy_from_slice(&0xffff_0000u32.to_le_bytes());
    assert_eq!(
        error(&bytes),
        "the program header table lies past the end of the file"
    );
    let mut bytes = Builder::new().bytes();
    let len = bytes.len() as u32;
    bytes[32..36].copy_from_slice(&(len - 10).to_le_bytes());
    assert_eq!(
        error(&bytes),
        "the section header table lies past the end of the file"
    );
}

#[test]
fn read_names_the_file() {
    let dir = std::env::temp_dir().join(format!("simf-riscv-elf-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let bad = dir.join("bad.elf");
    std::fs::write(
        &bad,
        b"not an elf at all, but long enough to hold a header......",
    )
    .unwrap();
    let e = Elf::read(&bad).unwrap_err().to_string();
    assert!(e.starts_with(&bad.display().to_string()), "{e}");
    assert!(
        e.ends_with(": not an ELF file (no \\x7fELF at its start)"),
        "{e}"
    );
    let missing = dir.join("missing.elf");
    let e = Elf::read(&missing).unwrap_err().to_string();
    assert!(e.starts_with(&missing.display().to_string()), "{e}");
    let good = dir.join("good.elf");
    std::fs::write(&good, Builder::new().bytes()).unwrap();
    assert_eq!(Elf::read(&good).unwrap().entry, 0x4200_0020);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn overlapping_segments_at_the_top_of_memory_are_refused_without_overflow() {
    let mut b = Builder::new();
    b.segments[0].0 = 0xffff_f000;
    b.segments[0].3 = 0x1000;
    b.segments[1].0 = 0xffff_f800;
    assert_eq!(
        error(&b.bytes()),
        "segments 0 (0xfffff000–0xffffffff) and 1 (0xfffff800–0xfffff80f) overlap"
    );
}

/// The offset of the symbol table's section header (section 1) in `bytes`.
fn symtab_header(bytes: &[u8]) -> usize {
    u32::from_le_bytes(bytes[32..36].try_into().unwrap()) as usize + 40
}

#[test]
fn refuses_a_broken_symbol_table() {
    let good = Builder::new().bytes();
    let at = symtab_header(&good);
    let set = |field: usize, v: u32| {
        let mut bytes = good.clone();
        bytes[at + field..at + field + 4].copy_from_slice(&v.to_le_bytes());
        error(&bytes)
    };
    assert_eq!(
        set(16, 0xffff_0000),
        "the symbol table lies past the end of the file"
    );
    assert_eq!(
        set(20, 17),
        "the symbol table's size (17 bytes) is not a whole number of 16-byte entries"
    );
    assert_eq!(
        set(24, 9),
        "the symbol table names its strings in section 9, which does not exist"
    );
    // The string table (section 2): past the end, and cut short so the last name does not
    // end.
    let strtab = at + 40;
    let mut bytes = good.clone();
    bytes[strtab + 16..strtab + 20].copy_from_slice(&0xffff_0000u32.to_le_bytes());
    assert_eq!(
        error(&bytes),
        "the symbol names lie past the end of the file"
    );
    let mut bytes = good.clone();
    let size = u32::from_le_bytes(bytes[strtab + 20..strtab + 24].try_into().unwrap());
    bytes[strtab + 20..strtab + 24].copy_from_slice(&(size - 1).to_le_bytes());
    assert_eq!(error(&bytes), "symbol 3's name does not end");
    let mut bytes = good.clone();
    bytes[strtab + 20..strtab + 24].copy_from_slice(&0u32.to_le_bytes());
    assert_eq!(
        error(&bytes),
        "symbol 1's name lies outside the symbol names"
    );
}

/// The ESP32's programs: the same reader for machine 94 (EM_XTENSA), whose `e_flags` say
/// nothing about RISC-V's floating point; and each reader refuses the other's files.
#[test]
fn reads_an_xtensa_program_from_its_file() {
    let folder = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"));
    let path = folder.join("xtensa.elf");
    let mut b = Builder::new();
    b.machine = 94;
    b.flags = 0x300;
    std::fs::write(&path, b.bytes()).unwrap();
    let elf = Elf::read_xtensa(&path).unwrap();
    assert_eq!((elf.entry, elf.segments.len()), (0x4200_0020, 2));
    assert_eq!(elf.symbol("main").unwrap().value, 0x4200_0020);
    assert_eq!(error(&b.bytes()), "built for machine 94, not RISC-V (243)");

    std::fs::write(&path, Builder::new().bytes()).unwrap();
    let e = Elf::read_xtensa(&path).unwrap_err().to_string();
    assert!(e.contains("xtensa.elf"), "{e}");
    assert!(e.contains("built for machine 243, not Xtensa (94)"), "{e}");
    std::fs::remove_file(&path).unwrap();
}
