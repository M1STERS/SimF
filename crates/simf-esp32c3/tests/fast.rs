//! The chip's fast path: plain instructions run back to back while nothing but the CPU
//! can act. It must change nothing but the time a run takes, so each test here runs the
//! same program twice, with it and without it, and compares the two chips as they go:
//! the core's registers and CSRs, memory, clock, pads, warnings, events, serial bytes and
//! errors, and at the end the peripherals' registers.

mod common;

use common::asm::*;
use common::*;
use simf_esp32c3::{Boot, EN, Esp32c3, Firmware, Serial, TICK_HZ, VDD_INPUT};
use simf_mcu::{Change, Mcu, Ticks};
use simf_riscv::{StepKind, csr};

/// 1 ms.
const MS: Ticks = TICK_HZ / 1000;

const SYSTIMER: u32 = 0x6002_3000;
const GPIO: u32 = 0x6000_4000;
const INTMTX: u32 = 0x600C_2000;
/// The routine the random programs patch, on the instruction bus and on the data bus.
const ROUTINE: u32 = IRAM + 0xC000;
const ROUTINE_DATA: u32 = DRAM + 0xC000;

/// A small generator of repeatable random numbers (xorshift64*).
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1)
    }

    /// Below `n`.
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 33) % n
    }

    fn pick<T: Copy>(&mut self, from: &[T]) -> T {
        from[self.below(from.len() as u64) as usize]
    }

    fn one_in(&mut self, n: u64) -> bool {
        self.below(n) == 0
    }
}

/// What a chip showed the scheduler, and the error that stopped it.
#[derive(Debug, Default, PartialEq)]
struct Shown {
    changes: Vec<Change>,
    warnings: Vec<(Ticks, String)>,
    events: Vec<(Ticks, String)>,
    serial: [Vec<u8>; 3],
    error: Option<String>,
}

/// Runs `chip` to `until` as a scheduler does: taking its changes at each stop, giving
/// the ADC's samples `volts`.
fn advance(chip: &mut Esp32c3, until: Ticks, volts: f64) -> Shown {
    let mut shown = Shown::default();
    loop {
        let result = chip.run(until);
        chip.take_changes(&mut shown.changes);
        chip.take_warnings(&mut shown.warnings);
        chip.take_events(&mut shown.events);
        for (port, bytes) in [Serial::Uart0, Serial::Uart1, Serial::UsbSerialJtag]
            .into_iter()
            .zip(&mut shown.serial)
        {
            chip.take_serial(port, bytes);
        }
        if let Err(e) = result {
            shown.error = Some(e.to_string());
            return shown;
        }
        if chip.now() >= until {
            return shown;
        }
        if let Some(at) = chip.sample_needed()
            && at <= chip.now()
        {
            chip.set_sample(at, &[volts, volts, volts, volts, volts, volts, 0.0]);
        }
    }
}

/// The two chips are in the same state (`all`: memory too).
fn same(fast: &Esp32c3, slow: &Esp32c3, all: bool, what: &str) {
    assert_eq!(fast.now(), slow.now(), "{what}: ticks");
    assert_eq!(fast.hart(), slow.hart(), "{what}: the core");
    assert_eq!(fast.cycle_ticks(), slow.cycle_ticks(), "{what}: the clock");
    assert_eq!(fast.next_step(), slow.next_step(), "{what}: the next step");
    assert_eq!(fast.in_reset(), slow.in_reset(), "{what}: in reset");
    if all {
        for a in (DRAM..DRAM + 0x6_0000).chain(RTC..RTC + 0x2000) {
            assert_eq!(fast.peek(a), slow.peek(a), "{what}: address {a:#010x}");
        }
    }
}

/// What the program would read now from the registers of the peripherals the programs
/// here use, and from the performance counter: read by a copy of the chip, one step each.
fn registers(chip: &Esp32c3) -> Vec<(u32, StepKind, u32)> {
    // `lw x7, 0(x5)` and `csrr x7, mpccr` where no program is, with nothing to interrupt.
    let place = DRAM + 0x5_0000;
    let mut chip = chip.clone();
    chip.poke(place, &words(&[lw(7, 5, 0), csrrs(7, 0x7E2, 0)]));
    chip.hart_mut().set_csr(csr::MSTATUS, 0);
    chip.hart_mut().set_csr(csr::TCONTROL, 0);
    let modules = [
        (SYSTIMER, 0x74),
        (GPIO, 0x80),
        (0x6000_9000, 0x5C),  // the IO MUX
        (0x6000_0004, 0x7C),  // UART0 but its FIFO, whose reading takes a byte
        (0x6000_8000, 0x130), // RTC_CNTL
        (0x6001_F000, 0x80),  // TIMG0
        (INTMTX, 0x198),
        (0x600C_0000, 0x60), // SYSTEM
    ];
    let mut read = |code: u32, address: u32| {
        chip.hart_mut().set_pc(IRAM + (code - DRAM));
        chip.hart_mut().set_x(5, address);
        let kind = chip.step().map_or(StepKind::Waiting, |s| s.kind);
        (address, kind, chip.hart().x(7))
    };
    let mut out = vec![read(place + 4, 0)];
    for (base, bytes) in modules {
        out.extend((0..bytes / 4).map(|k| read(place, base + 4 * k)));
    }
    out
}

/// How a pair of chips is driven.
struct Drive<'a> {
    until: Ticks,
    /// The longest slice.
    slice: Ticks,
    /// The inputs changed at random, one about every `every` slices.
    inputs: &'a [usize],
    every: u64,
}

/// Runs `chip` with and without the fast path in the same random slices, with the same
/// random inputs, comparing them after each; returns the fast one.
fn compare(chip: &Esp32c3, seed: u64, drive: &Drive<'_>, what: &str) -> Esp32c3 {
    let mut fast = chip.clone();
    fast.set_fast(true);
    let mut slow = chip.clone();
    slow.set_fast(false);
    let mut rng = Rng::new(seed);
    let mut levels = [true; 32];
    let mut slices = 0;
    while fast.now() < drive.until {
        let until = fast.now() + 1 + rng.below(drive.slice);
        let volts = 3.3 * rng.below(1000) as f64 / 1000.0;
        if !drive.inputs.is_empty() && rng.one_in(drive.every) {
            let input = rng.pick(drive.inputs);
            let first = fast.earliest_input();
            let at = first + rng.below(until + 40 - first.min(until));
            levels[input] = !levels[input];
            fast.set_input(input, levels[input], at);
            slow.set_input(input, levels[input], at);
        }
        let f = advance(&mut fast, until, volts);
        let s = advance(&mut slow, until, volts);
        let place = format!("{what}, seed {seed}, slice {slices} to tick {until}");
        assert_eq!(f, s, "{place}");
        same(&fast, &slow, slices % 256 == 255, &place);
        if f.error.is_some() {
            break;
        }
        slices += 1;
    }
    same(&fast, &slow, true, what);
    assert_eq!(registers(&fast), registers(&slow), "{what}, seed {seed}");
    assert_eq!(slow.fast_instructions(), 0);
    fast
}

/// Slices of up to `slice`, no input.
fn quiet(until: Ticks, slice: Ticks) -> Drive<'static> {
    Drive {
        until,
        slice,
        inputs: &[],
        every: 1,
    }
}

/// The test firmware's programs that are built, by name.
fn firmwares() -> Vec<(String, Firmware)> {
    let dir = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/firmware/esp32c3/target/riscv32imc-unknown-none-elf/release"
    );
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_file()
            && path.extension().is_none()
            && let Ok(firmware) = Firmware::read(&path)
        {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            out.push((name, firmware));
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    if out.is_empty() {
        eprintln!("skipped: the test firmware is not built");
    }
    out
}

#[test]
fn every_firmware_runs_the_same() {
    for (k, (name, firmware)) in firmwares().into_iter().enumerate() {
        let mut chip = Esp32c3::new(&firmware, Boot::Bootloader).unwrap();
        chip.sample_from_circuit();
        // GPIO9 is a board's button, GPIO20 UART0's line.
        let inputs = [9, 20];
        for n in inputs {
            chip.set_initial_input(n, true);
        }
        let k = k as u64 + 1;
        compare(&chip, k, &quiet(30 * MS, 100_000), &name);
        let drive = Drive {
            until: 10 * MS,
            slice: 20_000,
            inputs: &inputs,
            every: 4,
        };
        // (Started as it comes, the button is not held at the boot.)
        chip.set_fast(false);
        advance(&mut chip, 2000, 1.0);
        compare(&chip, k + 100, &drive, &name);
    }
}

/// An I2C slave whose SDA the program takes from another place: a START, from which its
/// timeout counts, on the tick of the store, however long ago the last event was.
#[test]
fn a_line_routed_low_by_the_program_falls_at_its_store() {
    const I2C: u32 = 0x6001_3000;
    let mut code = Code::default();
    for (a, v) in [
        (INTMTX + 4 * 29, 5),
        (INTMTX + 0x114 + 4 * 5, 1),
        (INTMTX + 0x104, 1 << 5),
        (I2C + 0x28, 1 << 8),
        // TIME_OUT after 2^10 cycles; a slave.
        (I2C + 0x0C, 1 << 5 | 10),
        (I2C + 0x04, 1 << 11 | 3),
    ] {
        code.store(a, v);
    }
    code.all(&[NOP; 300]);
    // SDA_IN from the constant 0 (0x1F).
    code.store(GPIO + 0x154 + 4 * 54, 1 << 6 | 0x1F);
    code.push(WFI);
    let top = code.0.len();
    code.back_to(top);
    let chip = start(&program(CODE, &code.0), Boot::Bootloader);
    let end = compare(&chip, 1, &quiet(20_000, 20_000), "SDA routed low");
    // Out of its WFI by then: 1024 cycles of 12 ticks.
    assert!(!end.hart().waiting());
}

/// `code` at `at`, the traps' handlers, and the routine that a program patches.
fn program(at: u32, code: &[u16]) -> Firmware {
    let mut bytes: Vec<u8> = code.iter().flat_map(|h| h.to_le_bytes()).collect();
    bytes.resize(bytes.len().next_multiple_of(4) + 8, 0);
    // The vectors: exceptions at 0, interrupts after it.
    let mut handlers = vec![jal(0, 32 * 4)];
    handlers.extend((1..32).map(|n| jal(0, (32 + 16 - n) * 4)));
    let exception = [
        // Over the instruction that raised it: 4 bytes if its low bits are 11, else 2.
        csrrs(28, csr::MEPC.into(), 0),
        andi(29, 28, -4),
        lw(29, 29, 0),
        andi(30, 28, 2),
        slli(30, 30, 3),
        srl(29, 29, 30),
        andi(29, 29, 3),
        sltiu(29, 29, 3),
        xori(29, 29, 1),
        slli(29, 29, 1),
        addi(29, 29, 2),
        add(28, 28, 29),
        csrrw(0, csr::MEPC.into(), 28),
        addi(4, 4, 1),
        MRET,
        NOP,
    ];
    handlers.extend(exception);
    // An interrupt: SYSTIMER's alarm 0, cleared and counted.
    handlers.extend([
        lui(31, SYSTIMER),
        addi(30, 0, 1),
        sw(30, 31, 0x6C),
        addi(3, 3, 1),
        MRET,
    ]);
    let handlers = words(&handlers);
    let routine = words(&[addi(9, 9, 1), jalr(0, 1, 0)]);
    let whole = |a, b: Vec<u8>| {
        let n = b.len() as u32;
        segment(a, b, n, 5)
    };
    Firmware::from_elf(&elf(
        at,
        vec![
            whole(at, bytes),
            whole(HANDLER, handlers),
            whole(ROUTINE, routine),
            app_descriptor(),
        ],
        vec![],
    ))
    .unwrap()
}

fn start(firmware: &Firmware, boot: Boot) -> Esp32c3 {
    let mut chip = Esp32c3::new(firmware, boot).unwrap();
    chip.hart_mut().set_csr(csr::MTVEC, HANDLER | 1);
    chip
}

/// Instructions of either length, as halfwords.
#[derive(Default)]
struct Code(Vec<u16>);

impl Code {
    fn push(&mut self, word: u32) {
        self.0.extend([word as u16, (word >> 16) as u16]);
    }

    fn short(&mut self, half: u16) {
        self.0.push(half);
    }

    fn all(&mut self, words: &[u32]) {
        for &w in words {
            self.push(w);
        }
    }

    fn store(&mut self, address: u32, value: u32) {
        self.all(&li(5, address));
        self.all(&li(6, value));
        self.push(sw(6, 5, 0));
    }

    /// The jump that ends the loop which started at halfword `top`.
    fn back_to(&mut self, top: usize) {
        self.push(jal(0, 2 * (top as i32 - self.0.len() as i32)));
    }
}

/// The assembler's functions by their shapes (Rust 1.88 does not find a common type for
/// several in a list by itself).
type Two = fn(u32, u32) -> u32;
type Three = fn(u32, u32, u32) -> u32;
type WithOffset = fn(u32, u32, i32) -> u32;
type Short = fn(u32, u32) -> u16;

/// Registers the random programs keep: x18 data, x19 SYSTIMER, x20 GPIO, x21 DROM, x22
/// the routine, x23 the routine on the data bus, x24 UPDATE's bit, x25 UART0; x3 and x4
/// count interrupts and exceptions; x26 pads' bits; x28–x31 the handlers'.
fn random_instruction(rng: &mut Rng, code: &mut Code) {
    let r = |rng: &mut Rng| 8 + rng.below(8) as u32;
    let (d, a, b) = (r(rng), r(rng), r(rng));
    let imm = rng.below(4096) as i32 - 2048;
    let offset = rng.below(2000) as i32;
    let alu: [Three; 18] = [
        add, sub, sll, slt, sltu, xor, srl, sra, or, and, mul, mulh, mulhsu, mulhu, div, divu, rem,
        remu,
    ];
    match rng.below(40) {
        0..=6 => code.push(rng.pick(&alu)(d, a, b)),
        7..=9 => code.push(rng
            .pick::<WithOffset>(&[addi, slti, sltiu, xori, ori, andi])(
            d, a, imm
        )),
        10 => code.push(rng.pick::<Three>(&[slli, srli, srai])(
            d,
            a,
            rng.below(32) as u32,
        )),
        11 => code.push(rng.pick::<Two>(&[lui, auipc])(
            d,
            (rng.below(1 << 20) as u32) << 12,
        )),
        12 => code.short(c_addi(d, rng.pick(&[1, -3, 17]))),
        13 => code.short(rng.pick::<Short>(&[c_sub, c_xor, c_or, c_and, c_mv, c_add])(d, b)),
        14 | 15 => code.push(rng.pick::<WithOffset>(&[lb, lh, lw, lbu, lhu])(
            d, 18, offset,
        )),
        16 | 17 => code.push(rng.pick::<WithOffset>(&[sb, sh, sw])(b, 18, offset)),
        // A load whose value the next instruction uses.
        18 => code.all(&[lw(d, 18, offset & !3), add(d, d, a)]),
        19 => code.push(rng.pick::<WithOffset>(&[lbu, lw])(
            d,
            21,
            0x20 + (offset & 0x7c),
        )),
        // SYSTIMER's count, as esp-hal reads it.
        20..=22 => code.all(&[
            sw(24, 19, 4),
            lw(d, 19, 4),
            lw(a, 19, 0x44),
            lw(b, 19, 0x40),
        ]),
        23 => code.push(lw(d, 19, rng.pick(&[0x00, 0x68, 0x70, 0x48, 0xFC]))),
        24 => code.push(rng.pick::<WithOffset>(&[sb, sw])(
            24,
            19,
            rng.pick(&[4, 7, 8]) & !3,
        )),
        25 => code.push(sw(26, 20, rng.pick(&[0x08, 0x0C]))),
        26 => code.push(lw(d, 20, rng.pick(&[0x04, 0x3C]))),
        27..=29 => {
            // Forward over one or two instructions.
            let branch = rng.pick::<WithOffset>(&[beq, bne, blt, bge, bltu, bgeu]);
            code.push(branch(a, b, 8));
            code.push(addi(d, d, 1));
        }
        30 => code.all(&[jal(d, 8), addi(d, d, 1)]),
        // The routine, patched or not.
        31 => {
            if rng.one_in(2) {
                code.all(&li(6, addi(9, 9, imm)));
                code.push(sw(6, 23, 0));
            }
            code.push(jalr(1, 22, 0));
        }
        32 => code.push(rng.pick::<Three>(&[csrrsi, csrrsi, csrrci])(
            0,
            csr::MSTATUS.into(),
            8,
        )),
        // The performance counter, on and off.
        // (Bit 0 counts cycles, which the fast path does too; bit 1 instructions.)
        33 => code.push(csrrwi(d, 0x7E0, rng.pick(&[0, 0, 1, 1, 2, 3]))),
        34 => code.push(csrrs(d, rng.pick(&[0x7E2, 0x802]), 0)),
        35 => match rng.below(5) {
            0 => code.push(ECALL),
            1 => code.push(EBREAK),
            2 => code.short(0),
            3 => code.push(lw(d, 0, 0)),
            _ => code.push(sw(d, 21, 0x20)),
        },
        36 => code.push(rng.pick(&[FENCE, FENCE_I])),
        37 if rng.one_in(3) => code.push(WFI),
        38 if rng.one_in(2) => code.push(sb(a, 25, 0)),
        39 if rng.one_in(2) => {
            code.all(&[addi(10, 0, rng.below(4) as i32), lui(1, 0x4000_0000)]);
            code.push(jalr(1, 1, 0x50)); // ets_delay_us
        }
        _ => code.push(NOP),
    }
}

/// A random program: SYSTIMER's alarm 0 interrupts it every few microseconds.
fn random_program(rng: &mut Rng) -> Firmware {
    let mut code = Code::default();
    for (address, value) in [
        (INTMTX + 4 * 37, 1),
        (INTMTX + 0x114 + 4, 1),
        (INTMTX + 0x104, 1 << 1),
        (SYSTIMER + 0x34, 1 << 30 | (40 + rng.below(400) as u32)),
        (SYSTIMER + 0x50, 1),
        (SYSTIMER + 0x64, 1),
        (SYSTIMER, 0x4600_0000 | 1 << 24),
        (0x6000_9000 + 0x04 + 4 * 4, 1 << 12 | 2 << 10), // GPIO4's IO MUX: GPIO
        (GPIO + 0x24, 0x10),                             // its output on
    ] {
        code.store(address, value);
    }
    for (register, value) in [
        (18, DATA),
        (19, SYSTIMER),
        (20, GPIO),
        (21, DROM),
        (22, ROUTINE),
        (23, ROUTINE_DATA),
        (24, 1 << 30),
        (25, 0x6000_0000),
        (26, 0x10),
    ] {
        code.all(&li(register, value));
    }
    let top = code.0.len();
    for _ in 0..rng.below(120) + 10 {
        random_instruction(rng, &mut code);
    }
    code.all(&[NOP, NOP]);
    code.back_to(top);
    program(rng.pick(&[IRAM, IROM, IROM]), &code.0)
}

#[test]
fn random_programs_run_the_same() {
    let (mut fast, mut cycles) = (0, 0);
    let (mut interrupts, mut exceptions) = (0, 0);
    for seed in 1..=300 {
        let firmware = random_program(&mut Rng::new(seed));
        let ran = compare(
            &start(&firmware, Boot::Bootloader),
            seed,
            &Drive {
                until: 120_000,
                slice: if seed % 3 == 0 { 40 } else { 5000 },
                inputs: if seed % 2 == 0 { &[4, 5, 20] } else { &[] },
                every: 3,
            },
            "random program",
        );
        cycles += ran.now() / ran.cycle_ticks();
        // (Its registers were really read.)
        assert!(registers(&ran).iter().all(|r| r.1 == StepKind::Retired));
        fast += ran.fast_instructions();
        interrupts += ran.hart().x(3);
        exceptions += ran.hart().x(4);
    }
    // (Else they compare nothing.)
    assert!(cycles > 300 * 19_000, "only {cycles} cycles ran");
    assert!(fast * 4 > cycles, "{fast} of {cycles} cycles were fast");
    assert!(interrupts > 3000, "{interrupts} interrupts");
    assert!(exceptions > 3000, "{exceptions} exceptions");
}

#[test]
fn a_snapshot_taken_anywhere_goes_on_the_same() {
    for seed in 1..=40 {
        let mut rng = Rng::new(seed);
        let firmware = random_program(&mut rng);
        let mut run = start(&firmware, Boot::Bootloader);
        let mut reference = run.clone();
        reference.set_fast(false);
        advance(&mut reference, 80_000, 1.0);
        for _ in 0..20 {
            // A copy goes ahead, is dropped, and the original goes on.
            let mut copy = run.clone();
            advance(&mut copy, run.now() + 1 + rng.below(8000), 1.0);
            let to = (run.now() + 1 + rng.below(6000)).min(80_000);
            advance(&mut run, to, 1.0);
        }
        advance(&mut run, 80_000, 1.0);
        same(&run, &reference, true, &format!("snapshots, seed {seed}"));
    }
}

#[test]
fn code_written_to_sram_is_seen_at_once() {
    // The routine is called, patched in its next instruction but one, and called again.
    let mut code = Code::default();
    code.all(&li(22, ROUTINE));
    code.all(&li(23, ROUTINE_DATA));
    code.all(&li(6, addi(9, 9, 100)));
    code.all(&li(7, addi(9, 9, 1)));
    let top = code.0.len();
    code.all(&[jalr(1, 22, 0), jalr(1, 22, 0), sw(6, 23, 0), jalr(1, 22, 0)]);
    code.push(sw(7, 23, 0));
    code.push(addi(10, 10, 1));
    code.back_to(top);
    for at in [IRAM, IROM] {
        let chip = start(&program(at, &code.0), Boot::Bare);
        let ran = compare(&chip, 1, &quiet(100_000, 3000), "patched code");
        let (rounds, sum) = (ran.hart().x(10), ran.hart().x(9));
        assert!(rounds > 100, "{rounds} rounds");
        assert!((102 * rounds..=102 * rounds + 102).contains(&sum));
        assert!(ran.fast_instructions() > 5 * u64::from(rounds));
    }
}

/// tdata1's m, execute, store and load bits, and tcontrol's mte.
const TRIGGER_M: u32 = 1 << 6;
const MTE: u32 = 1 << 3;

#[test]
fn a_watchpoint_fires_on_the_same_store() {
    // A pointer walks up the data; a trigger waits for a store at one address, for a load
    // at it, or for the store's own instruction.
    let mut code = Code::default();
    code.all(&li(18, DATA));
    let top = code.0.len();
    code.all(&[lw(8, 18, 64), addi(9, 9, 1)]);
    let store = CODE + 2 * code.0.len() as u32;
    code.all(&[sw(9, 18, 0), addi(18, 18, 4)]);
    code.back_to(top);
    let firmware = program(CODE, &code.0);
    for (kind, address) in [(2, DATA + 400), (1, DATA + 400), (4, store)] {
        let mut chip = start(&firmware, Boot::Bare);
        let hart = chip.hart_mut();
        hart.set_csr(csr::TSELECT, 3);
        hart.set_csr(csr::TDATA1, TRIGGER_M | kind);
        hart.set_csr(csr::TDATA2, address);
        hart.set_csr(csr::TCONTROL, MTE);
        let ran = compare(&chip, 1, &quiet(40_000, 3000), "watchpoint");
        assert_eq!(ran.hart().csr(csr::MCAUSE), Some(3), "it fired");
        // (A watched instruction stops the program at each round, the others once.)
        assert_eq!(faults(&ran) > 20, kind == 4);
        assert!(ran.fast_instructions() > 100);
    }
}

/// The interrupted word and its handlers' way out: over the faulting instruction.
fn faults(chip: &Esp32c3) -> u32 {
    chip.hart().x(4)
}

#[test]
fn a_pmp_change_is_obeyed_at_once() {
    // Entry 0 covers 4 KB of data, locked: no access, then reads (it cannot change
    // again), after the same loads and stores went through.
    let napot = (DATA >> 2) | 0x1ff;
    let mut code = Code::default();
    code.all(&li(18, DATA));
    code.all(&li(6, napot));
    code.push(csrrw(0, csr::PMPADDR0.into(), 6));
    code.all(&li(7, 0x80 | 3 << 3 | 1));
    for _ in 0..20 {
        code.all(&[sw(8, 18, 4), lw(9, 18, 4)]);
    }
    code.push(csrrw(0, csr::PMPCFG0.into(), 7));
    let top = code.0.len();
    code.all(&[sw(8, 18, 4), lw(9, 18, 4), addi(10, 10, 1)]);
    code.back_to(top);
    let chip = start(&program(CODE, &code.0), Boot::Bare);
    let ran = compare(&chip, 1, &quiet(100_000, 3000), "PMP");
    let rounds = ran.hart().x(10);
    assert!(rounds > 50 && (rounds..=rounds + 1).contains(&faults(&ran)));
    assert_eq!(ran.hart().csr(csr::MCAUSE), Some(7), "the store");
    assert!(ran.fast_instructions() > 40);
}

#[test]
fn user_mode_is_checked_as_user_mode() {
    // Machine mode may do anything; user mode may run IRAM and read the data, not write
    // it. The program stores and loads in machine mode, then in user mode.
    let mut code = Code::default();
    code.all(&li(18, DATA));
    for (n, address) in [(0, IRAM >> 2 | 0xffff), (1, DATA >> 2 | 0x1ff)] {
        code.all(&li(6, address));
        code.push(csrrw(0, u32::from(csr::PMPADDR0) + n, 6));
    }
    code.all(&li(7, (3 << 3 | 1) << 8 | (3 << 3 | 5)));
    code.push(csrrw(0, csr::PMPCFG0.into(), 7));
    for _ in 0..10 {
        code.all(&[sw(8, 18, 4), lw(9, 18, 4)]);
    }
    code.all(&[auipc(6, 0), addi(6, 6, 16)]);
    code.all(&[csrrw(0, csr::MEPC.into(), 6), MRET]);
    let top = code.0.len();
    code.all(&[sw(8, 18, 4), lw(9, 18, 4), addi(10, 10, 1)]);
    code.back_to(top);
    let chip = start(&program(CODE, &code.0), Boot::Bare);
    let ran = compare(&chip, 1, &quiet(100_000, 3000), "user mode");
    let rounds = ran.hart().x(10);
    assert!(rounds > 50 && (rounds..=rounds + 1).contains(&faults(&ran)));
    assert!(ran.fast_instructions() > u64::from(rounds));
}

/// A program that only computes.
fn computing() -> Code {
    let mut code = Code::default();
    code.all(&li(18, DATA));
    let top = code.0.len();
    code.all(&[
        addi(8, 8, 1),
        sw(8, 18, 0),
        lw(9, 18, 0),
        mul(9, 9, 8),
        xor(10, 10, 9),
    ]);
    code.back_to(top);
    code
}

#[test]
fn en_vdd_and_the_watchdogs_reset_at_the_same_tick() {
    let firmware = program(CODE, &computing().0);
    for seed in 1..=6 {
        // After the bootloader, the RTC watchdog runs too. (Without a brown-out reset, a
        // supply that falls is told of.)
        let boot = if seed % 2 == 0 {
            Boot::Bare
        } else {
            Boot::Bootloader
        };
        let mut chip = start(&firmware, boot);
        for (input, high, at) in [
            (EN, false, 100_003),
            (EN, true, 100_403), // shorter than tRST
            (EN, false, 200_001 + seed),
            (EN, true, 260_000),
            (VDD_INPUT, false, 400_007 + seed),
            (VDD_INPUT, true, 420_000),
        ] {
            chip.set_input(input, high, at);
        }
        let ran = compare(&chip, seed, &quiet(600_000, 9000), "resets");
        assert!(ran.fast_instructions() > 10_000);
    }
    for (name, firmware) in firmwares() {
        if ["watchdog", "rwdt", "rwdt_boot"].contains(&name.as_str()) {
            let chip = Esp32c3::new(&firmware, Boot::Bootloader).unwrap();
            compare(&chip, 9, &quiet(150 * MS, 400_000), &name);
        }
    }
}

#[test]
fn a_clock_change_takes_effect_at_the_same_instruction() {
    // SYSTEM's SYSCLK_CONF (0x058) and CPU_PER_CONF (0x008): the crystal by 1, 2 and 4,
    // the PLL's 80 and 160 MHz, in turn, SYSTIMER read after each.
    let mut code = Code::default();
    code.all(&li(19, SYSTIMER));
    code.all(&li(24, 1 << 30));
    code.all(&li(18, DATA));
    let top = code.0.len();
    for (address, value) in [
        (0x600C_0058, 0),
        (0x600C_0058, 3),
        (0x600C_0008, 0),
        (0x600C_0058, 1 << 10),
        (0x600C_0008, 1),
        (0x600C_0058, 1),
    ] {
        code.store(address, value);
        code.all(&[NOP, sw(24, 19, 4), lw(8, 19, 0x44), sw(8, 18, 0)]);
        code.push(addi(18, 18, 4));
        code.all(&[addi(9, 0, 40), addi(9, 9, -1), bne(9, 0, -4)]);
    }
    code.all(&li(18, DATA));
    code.back_to(top);
    let firmware = program(CODE, &code.0);
    for seed in 1..=4 {
        let chip = start(&firmware, Boot::Bootloader);
        let ran = compare(&chip, seed, &quiet(400_000, 3000), "clocks");
        assert!(ran.fast_instructions() > 1000);
    }
}

#[test]
fn an_error_stops_it_at_the_same_instruction() {
    // A halfword load from the flash's instruction window, and a call to an address of
    // the ROM where no function starts.
    for last in [
        [lui(5, IROM), lhu(6, 5, 0)],
        [lui(5, 0x4000_0000), lw(6, 5, 0)],
    ] {
        let mut code = Code::default();
        code.push(addi(9, 0, 100));
        code.all(&[addi(9, 9, -1), bne(9, 0, -4)]);
        code.all(&last);
        let chip = start(&program(IROM, &code.0), Boot::Bare);
        let mut fast = chip.clone();
        assert!(advance(&mut fast, 100_000, 0.0).error.is_some());
        assert!(fast.fast_instructions() > 100);
        compare(&chip, 1, &quiet(100_000, 90_000), "an error");
    }
}

#[test]
fn a_delay_is_mostly_fast() {
    // As esp-hal's `Delay`: SYSTIMER latched and read until enough counts have passed.
    let mut code = Code::default();
    code.all(&li(19, SYSTIMER));
    code.all(&li(24, 1 << 30));
    code.all(&li(18, DATA));
    let top = code.0.len();
    code.all(&[
        sw(24, 19, 4),
        lw(8, 19, 4),
        slli(8, 8, 2),
        bge(8, 0, -8),
        lw(9, 19, 0x40),
        lw(10, 19, 0x44),
        sw(10, 18, 0),
        sltu(11, 10, 9),
    ]);
    code.back_to(top);
    let mut chip = start(&program(IROM, &code.0), Boot::Bootloader);
    advance(&mut chip, 10 * MS, 0.0);
    let all = chip.now() / chip.cycle_ticks();
    let fast = chip.fast_instructions();
    assert!(
        fast as f64 > 0.95 * all as f64,
        "{fast} of {all} instructions were fast"
    );
}

#[test]
fn the_cycle_counter_runs_in_the_fast_path() {
    // After the bootloader it counts cycles, wrapping: here from just below its maximum,
    // past it, or halting there.
    for mode in [1, 3] {
        let mut code = Code::default();
        code.all(&[csrrwi(0, 0x7E1, mode), addi(5, 0, -500)]);
        code.push(csrrw(0, 0x7E2, 5));
        code.all(&li(18, DATA));
        let top = code.0.len();
        code.all(&[addi(8, 8, 1), sw(8, 18, 0), lw(9, 18, 0)]);
        code.back_to(top);
        let chip = start(&program(CODE, &code.0), Boot::Bootloader);
        let ran = compare(&chip, 1, &quiet(100_000, 3000), "the cycle counter");
        assert!(ran.fast_instructions() > 10_000, "mode {mode}");
        let count = registers(&ran)[0].2;
        if mode == 3 {
            assert_eq!(count, u32::MAX);
        } else {
            // The write that sets the count and the two instructions before it are not in
            // it.
            let cycles = ran.now() / ran.cycle_ticks() - 3;
            assert_eq!(u64::from(count), cycles - 500);
        }
    }
}

#[test]
fn a_step_runs_one_instruction() {
    let mut chip = start(&program(CODE, &computing().0), Boot::Bare);
    for _ in 0..50 {
        let before = chip.now();
        assert_eq!(chip.step().unwrap().kind, StepKind::Retired);
        assert_eq!(chip.now(), before + chip.cycle_ticks());
    }
}
