//! Firmware made in memory for the chip's tests: code at the start of IRAM, an app
//! descriptor in DROM, and helpers to step the chip.

#![allow(dead_code)]

pub use simf_riscv::asm;

use simf_esp32c3::{Boot, Esp32c3, Firmware, GPIOS};
use simf_mcu::{Drive, Mcu};
use simf_riscv::{Elf, Segment, Step, StepKind, Symbol, SymbolKind};

/// SRAM1 on the instruction bus and on the data bus (TRM v1.4 Table 3.3-1).
pub const IRAM: u32 = 0x4038_0000;
pub const DRAM: u32 = 0x3FC8_0000;
/// The flash-mapped windows (Table 3.3-2).
pub const IROM: u32 = 0x4200_0000;
pub const DROM: u32 = 0x3C00_0000;
/// RTC FAST memory.
pub const RTC: u32 = 0x5000_0000;
/// Where code is put, and the data the tests use (inside SRAM1, past the code).
pub const CODE: u32 = IRAM;
pub const DATA: u32 = DRAM + 0x1_0000;
/// The trap handler the tests point mtvec at (vectored, mode bit set).
pub const HANDLER: u32 = IRAM + 0x8000;

/// esp_app_desc_t's magic word (ESP-IDF `esp_app_desc.h`, ESP_APP_DESC_MAGIC_WORD).
pub const APP_MAGIC: u32 = 0xABCD_5432;

pub fn segment(vaddr: u32, data: Vec<u8>, mem_size: u32, flags: u32) -> Segment {
    Segment {
        vaddr,
        paddr: vaddr,
        data,
        mem_size,
        flags,
    }
}

/// An app descriptor at DROM + 0x20, where esp-hal's linker script puts it.
pub fn app_descriptor() -> Segment {
    let mut data = APP_MAGIC.to_le_bytes().to_vec();
    data.resize(256, 0);
    segment(DROM + 0x20, data, 256, 4)
}

pub fn words(words: &[u32]) -> Vec<u8> {
    words.iter().flat_map(|w| w.to_le_bytes()).collect()
}

pub fn elf(entry: u32, segments: Vec<Segment>, symbols: Vec<Symbol>) -> Elf {
    Elf {
        entry,
        flags: 0,
        segments,
        symbols,
    }
}

pub fn rom_symbol(name: &str, value: u32) -> Symbol {
    Symbol {
        name: name.to_string(),
        value,
        size: 0,
        kind: SymbolKind::Other,
        absolute: true,
        global: true,
    }
}

/// Firmware of `code` at IRAM's start, with an app descriptor.
pub fn firmware(code: &[u32]) -> Firmware {
    let bytes = words(code);
    let len = bytes.len() as u32;
    Firmware::from_elf(&elf(
        CODE,
        vec![segment(CODE, bytes, len, 5), app_descriptor()],
        vec![],
    ))
    .unwrap()
}

/// A chip running `code` from IRAM, started as `boot` says, mtvec at [`HANDLER`].
pub fn chip(code: &[u32], boot: Boot) -> Esp32c3 {
    let mut chip = Esp32c3::new(&firmware(code), boot).unwrap();
    chip.hart_mut().set_csr(simf_riscv::csr::MTVEC, HANDLER | 1);
    chip
}

/// The next `n` steps' kinds.
pub fn steps(chip: &mut Esp32c3, n: usize) -> Vec<StepKind> {
    (0..n).map(|_| chip.step().unwrap().kind).collect()
}

pub fn step(chip: &mut Esp32c3) -> Step {
    chip.step().unwrap()
}

/// `li rd, v` as two instructions.
pub fn li(rd: u32, v: u32) -> [u32; 2] {
    let lo = ((v & 0xfff) as i32) << 20 >> 20;
    let hi = v.wrapping_sub(lo as u32);
    [asm::lui(rd, hi), asm::addi(rd, rd, lo)]
}

/// Runs `n` instructions that must all retire.
pub fn retire(chip: &mut Esp32c3, n: usize) {
    for k in 0..n {
        let s = step(chip);
        assert_eq!(
            s.kind,
            StepKind::Retired,
            "step {k} at 0x{:x}",
            chip.hart().pc()
        );
    }
}

/// A register operation of [`exec`].
#[derive(Debug, Clone, Copy)]
pub enum Op {
    /// `sw` of a value at an address.
    Write(u32, u32),
    /// `sb` of a value's low byte at an address.
    WriteByte(u32, u32),
    /// `lw` from an address: its value and the time it ran are recorded.
    Read(u32),
    /// So many `nop`s, a cycle each.
    Nop(u32),
    /// `ets_delay_us` of so many microseconds (at the ROM's rate, 20 per µs from reset).
    Delay(u32),
}

/// What [`exec`] gave: the chip after the last operation, and each read's time (the
/// start of its `lw`) and value.
pub struct Exec {
    pub chip: Esp32c3,
    pub reads: Vec<(simf_mcu::Ticks, u32)>,
}

/// Runs `ops` in order on a chip made by `make` from their code.
pub fn exec_on(ops: &[Op], make: impl FnOnce(&Firmware) -> Esp32c3) -> Exec {
    const ETS_DELAY_US: u32 = 0x4000_0050;
    let mut code = Vec::new();
    let mut loads = Vec::new();
    for op in ops {
        match *op {
            Op::Write(a, v) | Op::WriteByte(a, v) => {
                code.extend(li(5, a));
                code.extend(li(6, v));
                code.push(match op {
                    Op::Write(..) => asm::sw(6, 5, 0),
                    _ => asm::sb(6, 5, 0),
                });
            }
            Op::Read(a) => {
                code.extend(li(5, a));
                loads.push(CODE + 4 * code.len() as u32);
                code.push(asm::lw(7, 5, 0));
            }
            Op::Nop(n) => code.extend((0..n).map(|_| asm::addi(0, 0, 0))),
            Op::Delay(us) => {
                code.extend(li(10, us));
                code.extend(li(5, ETS_DELAY_US));
                code.push(asm::jalr(1, 5, 0));
            }
        }
    }
    let end = CODE + 4 * code.len() as u32;
    let mut chip = make(&firmware(&code));
    chip.hart_mut().set_csr(simf_riscv::csr::MTVEC, HANDLER | 1);
    let mut reads = Vec::new();
    while chip.hart().pc() != end {
        let pc = chip.hart().pc();
        let at = chip.now();
        let s = step(&mut chip);
        assert_eq!(s.kind, StepKind::Retired, "at 0x{pc:x}");
        if loads.contains(&pc) {
            reads.push((at, chip.hart().x(7)));
        }
    }
    Exec { chip, reads }
}

/// [`exec_on`] a chip started as `boot` says, with the default options.
pub fn exec(ops: &[Op], boot: Boot) -> Exec {
    exec_on(ops, |f| Esp32c3::new(f, boot).unwrap())
}

/// The warnings the chip gave.
pub fn warnings(chip: &mut Esp32c3) -> Vec<String> {
    let mut out = Vec::new();
    simf_mcu::Mcu::take_warnings(chip, &mut out);
    out.into_iter().map(|(_, w)| w).collect()
}

/// The events the chip gave.
pub fn events(chip: &mut Esp32c3) -> Vec<(simf_mcu::Ticks, String)> {
    let mut out = Vec::new();
    simf_mcu::Mcu::take_events(chip, &mut out);
    out
}

/// How the program of [`run_ops`] ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    /// A jump to itself.
    Spin,
    /// A WFI in a loop.
    Wfi,
}

/// The code of `ops` (writes and nops only), then its end; the pcs of the stores, in
/// order, and the pc of the end.
pub fn ops_code(ops: &[Op], end: End) -> (Vec<u32>, Vec<u32>, u32) {
    let mut code = Vec::new();
    let mut stores = Vec::new();
    for op in ops {
        match *op {
            Op::Write(a, v) => {
                code.extend(li(5, a));
                code.extend(li(6, v));
                stores.push(CODE + 4 * code.len() as u32);
                code.push(asm::sw(6, 5, 0));
            }
            Op::Nop(n) => code.extend((0..n).map(|_| asm::addi(0, 0, 0))),
            _ => unreachable!("writes and nops only"),
        }
    }
    let at = CODE + 4 * code.len() as u32;
    match end {
        End::Spin => code.push(asm::jal(0, 0)),
        End::Wfi => code.extend([asm::WFI, asm::jal(0, -4)]),
    }
    (code, stores, at)
}

/// Runs `ops` once on a chip started as `boot` says, then the chip on to `until`: the
/// chip, and each store's time (the start of its step) in the first run of the program.
pub fn run_ops(
    ops: &[Op],
    boot: Boot,
    end: End,
    until: simf_mcu::Ticks,
) -> (Esp32c3, Vec<simf_mcu::Ticks>) {
    let (code, stores, at) = ops_code(ops, end);
    let mut chip = chip(&code, boot);
    let mut times = Vec::new();
    let mut steps = 0;
    while chip.hart().pc() != at {
        if stores.contains(&chip.hart().pc()) {
            times.push(chip.now());
        }
        step(&mut chip);
        steps += 1;
        assert!(
            steps < 1_000_000,
            "the program never reached its end (a reset?)"
        );
    }
    simf_mcu::Mcu::run(&mut chip, until).unwrap();
    (chip, times)
}

/// The resets the chip told of: their times and events.
pub fn resets(chip: &mut Esp32c3) -> Vec<(simf_mcu::Ticks, String)> {
    events(chip)
        .into_iter()
        .filter(|(_, e)| e.starts_with("reset"))
        .collect()
}

/// What [`run_program`] gave: the chip, each read's time and value, and each store's
/// time (the start of its instruction), in order.
pub struct Program {
    pub chip: Esp32c3,
    pub reads: Vec<(simf_mcu::Ticks, u32)>,
    pub stores: Vec<simf_mcu::Ticks>,
}

/// Runs `ops` (writes, reads and nops) on a bare chip whose pins read low from before
/// the start but GPIO20 (high, an idle line), then `inputs` (pin, level, from tick); the
/// program then spins, and the chip runs on to `until`.
pub fn run_program(
    ops: &[Op],
    inputs: &[(usize, bool, simf_mcu::Ticks)],
    end: End,
    until: simf_mcu::Ticks,
) -> Program {
    let mut code = Vec::new();
    let mut loads = Vec::new();
    let mut store_pcs = Vec::new();
    for op in ops {
        match *op {
            Op::Write(a, v) | Op::WriteByte(a, v) => {
                code.extend(li(5, a));
                code.extend(li(6, v));
                store_pcs.push(CODE + 4 * code.len() as u32);
                code.push(match op {
                    Op::Write(..) => asm::sw(6, 5, 0),
                    _ => asm::sb(6, 5, 0),
                });
            }
            Op::Read(a) => {
                code.extend(li(5, a));
                loads.push(CODE + 4 * code.len() as u32);
                code.push(asm::lw(7, 5, 0));
            }
            Op::Nop(n) => code.extend((0..n).map(|_| asm::addi(0, 0, 0))),
            Op::Delay(_) => unreachable!("no ROM calls here"),
        }
    }
    let at = CODE + 4 * code.len() as u32;
    match end {
        End::Spin => code.push(asm::jal(0, 0)),
        End::Wfi => code.extend([asm::WFI, asm::jal(0, -4)]),
    }
    let mut chip = Esp32c3::new(&firmware(&code), Boot::Bare).unwrap();
    chip.hart_mut().set_csr(simf_riscv::csr::MTVEC, HANDLER | 1);
    for p in 0..GPIOS {
        chip.set_initial_input(p, p == 20);
    }
    for &(p, high, t) in inputs {
        chip.set_input(p, high, t);
    }
    let (mut reads, mut stores) = (Vec::new(), Vec::new());
    while chip.hart().pc() != at {
        let pc = chip.hart().pc();
        let t = chip.now();
        step(&mut chip);
        if loads.contains(&pc) {
            reads.push((t, chip.hart().x(7)));
        }
        if store_pcs.contains(&pc) {
            stores.push(t);
        }
    }
    // A run stops at each change of a pin.
    while chip.now() < until {
        chip.run(until).unwrap();
    }
    Program {
        chip,
        reads,
        stores,
    }
}

/// Pin `n`'s output levels as they changed: (tick, level), `None` for a pin that drives
/// nothing.
pub fn outs(chip: &mut Esp32c3, n: usize) -> Vec<(simf_mcu::Ticks, Option<bool>)> {
    let mut changes = Vec::new();
    chip.take_changes(&mut changes);
    changes
        .into_iter()
        .filter(|c| c.pin == n)
        .map(|c| match c.drive {
            Drive::Pad { out, .. } => (c.ticks, out),
            d => panic!("{d:?}"),
        })
        .collect()
}
