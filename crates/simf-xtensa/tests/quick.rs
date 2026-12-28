//! The quick ways to run code (blocks of it kept ready, and loops that only wait gone through
//! at once) against the plain one, an instruction read, decoded and run at a time: on random
//! programs, with everything a program or the chip around it can see compared.

use simf_xtensa::{
    Bus, Config, Cpu, DecodeCache, Exit, Fault, Look, Op, WaitingLoop, Width, decode, sr,
};

/// The code, which programs also write to, the data, and a device's registers.
const BASE: u32 = 0x4008_0000;
const CODE: u32 = BASE + 0x400;
const DATA: u32 = BASE + 0x1000;
const END: u32 = BASE + 0x2000;
const DEVICE: u32 = 0x3ff4_0000;
/// How many bytes of code are watched together.
const LINE: u32 = 32;

/// xorshift64.
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: u64) -> u64 {
        (self.next() >> 8) % n
    }
}

/// An access to the device: when, where, and what was stored.
type Access = (u64, u32, Option<u32>);

struct World {
    bytes: Vec<u8>,
    /// Whether it gives the core what the quick ways need.
    quick: bool,
    version: u64,
    kept: Vec<bool>,
    /// The device may be reached: by an instruction it let go, or from outside.
    armed: bool,
    /// Its accesses, each with the last cycle it was asked at.
    log: Vec<Access>,
    cycle: u64,
}

impl World {
    fn at(&self, address: u32, n: u32) -> Option<usize> {
        let at = address.checked_sub(BASE)? as usize;
        (at + n as usize <= self.bytes.len()).then_some(at)
    }

    fn get(&self, address: u32, n: u32) -> Option<u32> {
        let at = self.at(address, n)?;
        let bytes = &self.bytes[at..at + n as usize];
        Some(bytes.iter().rev().fold(0, |v, b| v << 8 | u32::from(*b)))
    }

    fn line(address: u32) -> usize {
        ((address - BASE) / LINE) as usize
    }

    fn put(&mut self, address: u32, n: u32, value: u32) -> Option<()> {
        let at = self.at(address, n)?;
        for k in 0..n {
            self.bytes[at + k as usize] = (value >> (8 * k)) as u8;
            if std::mem::take(&mut self.kept[Self::line(address + k)]) {
                self.version += 1;
            }
        }
        Some(())
    }
}

impl Bus for World {
    type Error = String;

    fn code(&self, address: u32) -> Option<u32> {
        self.get(address, 4)
    }

    fn load(&mut self, address: u32, width: Width) -> Result<u32, Fault<String>> {
        if address & !15 == DEVICE {
            if !self.armed {
                return Err(Fault::Later);
            }
            self.log.push((self.cycle, address, None));
            return Ok(self.log.len() as u32 * 0x0101);
        }
        self.get(address, width.bytes()).ok_or(Fault::Prohibited)
    }

    fn store(&mut self, address: u32, width: Width, value: u32) -> Result<(), Fault<String>> {
        if address & !15 == DEVICE {
            if !self.armed {
                return Err(Fault::Later);
            }
            self.log.push((self.cycle, address, Some(value)));
            return Ok(());
        }
        self.put(address, width.bytes(), value)
            .ok_or(Fault::Prohibited)
    }

    fn code_version(&self) -> Option<u64> {
        self.quick.then_some(self.version)
    }

    fn kept_code(&mut self, address: u32) -> Option<u32> {
        // (Not all code is kept.)
        if address % 512 < 16 {
            return None;
        }
        let word = self.get(address, 4)?;
        for address in [address, address + 3] {
            if !std::mem::replace(&mut self.kept[Self::line(address)], true) {
                self.version += 1;
            }
        }
        Some(word)
    }

    fn constant(&self, address: u32) -> Option<u32> {
        let word = self.get(address, 4)?;
        let kept = |a| self.kept[Self::line(a)];
        (kept(address) && kept(address + 3)).then_some(word)
    }

    fn quick_load(&self, address: u32, width: Width) -> Option<u32> {
        let quick = self.quick && address.is_multiple_of(width.bytes());
        (quick && (DATA..END).contains(&address)).then(|| self.get(address, width.bytes()))?
    }

    fn quick_store(&mut self, address: u32, width: Width, value: u32) -> bool {
        self.quick
            && address.is_multiple_of(width.bytes())
            && (DATA..END).contains(&address)
            // (Code in the data is watched too: that is not quick.)
            && !self.kept[Self::line(address)]
            && self.put(address, width.bytes(), value).is_some()
    }

    fn turn(&mut self, cycle: u64) -> bool {
        self.cycle = cycle;
        self.armed = !self.armed && !cycle.is_multiple_of(5);
        self.armed
    }

    fn after(&mut self) -> bool {
        self.armed = false;
        self.cycle.is_multiple_of(3)
    }

    fn hooked(&self, address: u32) -> bool {
        address.is_multiple_of(4)
    }
}

/// A core and its world.
struct Machine {
    cpu: Cpu,
    world: World,
    cache: DecodeCache,
}

impl Machine {
    fn new(quick: bool, bytes: Vec<u8>) -> Self {
        let mut cpu = Cpu::new(Config::esp32(false), CODE);
        cpu.set_special(sr::VECBASE, BASE);
        cpu.set_special(sr::CPENABLE, 1);
        cpu.set_ps(1 << 18 | 1 << 5);
        Machine {
            cpu,
            world: World {
                kept: vec![false; bytes.len() / LINE as usize],
                bytes,
                quick,
                version: 1,
                armed: false,
                log: Vec::new(),
                cycle: 0,
            },
            cache: DecodeCache::default(),
        }
    }

    /// Runs to `until` as a chip does: what must wait for the device's turn gets it, and an
    /// instruction the bus claims is stepped over.
    fn go(&mut self, until: u64) -> Vec<(u64, Exit<String>)> {
        let mut exits = Vec::new();
        loop {
            let exit = self.cpu.run(&mut self.world, &mut self.cache, until);
            let at = self.cpu.cycle();
            match exit {
                Exit::Limit => {}
                Exit::Later => {
                    self.world.armed = true;
                    self.world.cycle = at;
                    let next = self.cpu.run(&mut self.world, &mut self.cache, at + 1);
                    self.world.armed = false;
                    exits.push((at, next));
                }
                Exit::Hook | Exit::NoCode => {
                    self.cpu.set_pc(CODE + at as u32 % 0x800);
                    self.cpu.pass(1);
                }
                Exit::Waiting => self.cpu.pass(1),
                Exit::Stop(_) => unreachable!(),
            }
            if exit != Exit::Limit {
                exits.push((at, exit));
            }
            if self.cpu.cycle() >= until {
                return exits;
            }
        }
    }

    /// All there is to see.
    fn seen(&self) -> (Vec<u32>, u64, &[u8], &[Access]) {
        let cpu = &self.cpu;
        let registers = [cpu.pc(), cpu.ps(), cpu.is_waiting().into()]
            .into_iter()
            .chain((0..64).map(|n| cpu.a(n)))
            .chain((0..16).map(|n| cpu.f(n).to_bits()))
            .chain((0..=255).filter_map(|r| cpu.special(r)))
            .collect();
        (registers, cpu.cycle(), &self.world.bytes, &self.world.log)
    }
}

/// The window handlers, by their offsets from VECBASE: the assembler's code of the ISA manual's
/// (§4.7.1.5; their source is in `control.rs`).
#[rustfmt::skip]
const HANDLERS: [(u32, &str); 6] = [
    (0x000, "00c54910d54920e54930f5490034"),
    (0x040, "00c50910d50920e50930f5090035"),
    (0x080, "00c94900d10910d94920e94930f94940804950904960a04970b0490034"),
    (0x0c0, "00c90910d90920e90970d10930f90940870950970960a70970b7090035"),
    (0x100, "00cd4900d10910dd4920ed4930fd49404049505049606049707049808049909049a0a049b0b0490034"),
    (0x140, "00cd0910dd0920ed09b0d10930fd09404b09505b09606b09707b09808b09909b09a0ab09b0bb090035"),
];
/// Of the interrupts of levels 2 to 7, which turn them off (from 0x180 on), and of the
/// exceptions, which go on 3 bytes further.
//
// .org 0x00
// movi a9, 0
// wsr.intenable a9
// rfi 2
// .org 0x40
// movi a9, 0
// wsr.intenable a9
// rfi 3
// .org 0x80
// movi a9, 0
// wsr.intenable a9
// rfi 4
// .org 0xc0
// movi a9, 0
// wsr.intenable a9
// rfi 5
// .org 0x100
// rfi 6
// .org 0x140
// rfi 7
// .org 0x180
// rsr.exccause a9
// beqi a9, 4, 1f
// rsr.epc1 a8
// addi a8, a8, 3
// wsr.epc1 a8
// rfe
// 1: movi a9, 0
// wsr.intenable a9
// rfe
// .org 0x1c0
// rsr.exccause a9
// beqi a9, 4, 1f
// rsr.epc1 a8
// addi a8, a8, 3
// wsr.epc1 a8
// rfe
// 1: movi a9, 0
// wsr.intenable a9
// rfe
// .org 0x240
// rsr.depc a8
// addi a8, a8, 3
// wsr.epc1 a8
// rfe
#[rustfmt::skip]
const OTHERS: [(u32, &str); 9] = [
    (0x180, "92a00090e4131032"),
    (0x1c0, "92a00090e4131033"),
    (0x200, "92a00090e4131034"),
    (0x240, "92a00090e4131035"),
    (0x280, "1036"),
    (0x2c0, "1037"),
    (0x300, "90e80326490b80b10382c80380b11300300092a00090e4130030"),
    (0x340, "90e80326490b80b10382c80380b11300300092a00090e4130030"),
    (0x3c0, "80c00382c80380b1130030"),
];

/// A random program: mostly instructions a compiler gives, some data, and any bits.
fn program(r: &mut Random) -> Vec<u8> {
    let mut bytes = vec![0; (END - BASE) as usize];
    for b in &mut bytes[(DATA - BASE) as usize..] {
        *b = r.next() as u8;
    }
    let mut at = (CODE - BASE) as usize;
    while at < (DATA - BASE) as usize {
        // (A LOOP, LOOPNEZ or LOOPGTZ with a near end now and then: chance gives few.)
        let word = if r.below(40) == 0 {
            let (kind, s) = (0x80 + 0x10 * r.below(3), r.below(16));
            (0x76 | (kind | s) << 8 | r.below(24) << 16) as u32
        } else {
            r.next() as u32 & 0xff_ffff
        };
        let Some(insn) = decode(word) else {
            continue;
        };
        use Op::*;
        // How often in 64 one drawn is kept.
        let often = match insn.op {
            Ill | Syscall | Break | Rfde | Waiti => 1,
            Rfe | Rfi | Rfwo | Rfwu | Rotw | Wsr | Xsr => 4,
            Cache | Tlb | Rer | Wer | Mac16 => 4,
            L32r | J | Call0 | Call4 | Call8 | Call12 => 8,
            _ => 64,
        };
        // (What leaves the code's memory at once shows little.)
        let to = (BASE + at as u32).wrapping_add(insn.imm as u32);
        let far =
            matches!(insn.op, J | Call0 | Call4 | Call8 | Call12) && !(CODE..DATA).contains(&to);
        if r.below(64) >= often || far && r.below(16) != 0 {
            continue;
        }
        let end = (at + usize::from(insn.len)).min((DATA - BASE) as usize);
        bytes[at..end].copy_from_slice(&word.to_le_bytes()[..end - at]);
        at = end;
    }
    for (offset, code) in HANDLERS.into_iter().chain(OTHERS) {
        for (k, pair) in code.as_bytes().chunks(2).enumerate() {
            let pair = std::str::from_utf8(pair).unwrap();
            bytes[offset as usize + k] = u8::from_str_radix(pair, 16).unwrap();
        }
    }
    bytes
}

#[test]
fn the_quick_ways_do_what_the_plain_one_does() {
    let mut rounds = 0;
    let mut ran = 0;
    for seed in 1..=1000u64 {
        let mut r = Random(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let bytes = program(&mut r);
        let mut plain = Machine::new(false, bytes.clone());
        let mut quick = Machine::new(true, bytes);
        for part in 0..60 {
            // What the chip and other programs would do: pointers, interrupts, timers.
            let doing = r.below(6);
            let (n, line, timer) = (r.below(16) as u8, r.next(), r.below(2000) as u32);
            let to = match r.below(4) {
                0 => DEVICE + 4 * r.below(4) as u32,
                1 => CODE + r.below(0x800) as u32,
                _ => DATA + 0x100 + r.below(0xe00) as u32,
            };
            for m in [&mut plain, &mut quick] {
                match doing {
                    0..=2 => m.cpu.set_a(n, to),
                    3 => m.cpu.set_lines(line as u32 & (line >> 32) as u32),
                    4 => {
                        let count = m.cpu.special(sr::CCOUNT).unwrap();
                        let k = sr::CCOMPARE0 + n % 3;
                        m.cpu.set_special(k, count.wrapping_add(timer));
                        m.cpu.set_special(sr::INTENABLE, line as u32);
                    }
                    _ => {
                        m.cpu.set_ps(1 << 18 | 1 << 5 | ((line as u32 & 15) % 6));
                        m.cpu.set_pc(CODE + timer);
                    }
                }
            }
            let long = 1 << r.below(12);
            let until = plain.cpu.cycle() + 1 + r.below(long);
            // The quick one looks for a waiting loop now and then.
            if r.below(3) == 0 {
                let most = 1 << r.below(14);
                let mut search = WaitingLoop::new(&quick.cpu, most);
                let Machine { cpu, world, cache } = &mut quick;
                if let Look::Round(round) = search.look(cpu, world, cache, until) {
                    assert!(round > 0 && cpu.cycle() <= until);
                    rounds += 1;
                }
            }
            let (a, b) = (plain.go(until), quick.go(until));
            assert_eq!(a, b, "seed {seed}, part {part}: the exits");
            let ((a, at, bytes, log), (b, at_b, bytes_b, log_b)) = (plain.seen(), quick.seen());
            assert_eq!(at, at_b, "seed {seed}, part {part}: the cycle");
            assert_eq!(a, b, "seed {seed}, part {part}: the registers at {at}");
            assert_eq!(log, log_b, "seed {seed}, part {part}: the device by {at}");
            assert!(bytes == bytes_b, "seed {seed}, part {part}: memory at {at}");
        }
        ran += plain.cpu.cycle();
    }
    assert!(ran > 1_000_000 && rounds > 100, "{ran} cycles, {rounds}");
}

/// A machine with `code` that has run it for a while, quick or not.
fn run(code: &[u8], quick: bool, registers: &[(u8, u32)], until: u64) -> (Machine, Option<u64>) {
    let mut bytes = vec![0; (END - BASE) as usize];
    // (Past what the bus never keeps.)
    let start = CODE + 0x20;
    let at = (start - BASE) as usize;
    bytes[at..at + code.len()].copy_from_slice(code);
    let mut m = Machine::new(quick, bytes);
    m.cpu.set_pc(start);
    for &(n, value) in registers {
        m.cpu.set_a(n, value);
    }
    let mut round = None;
    if quick {
        let mut search = WaitingLoop::new(&m.cpu, 10_000);
        let Machine { cpu, world, cache } = &mut m;
        if let Look::Round(cycles) = search.look(cpu, world, cache, until) {
            round = Some(cycles);
        }
    }
    m.go(until);
    (m, round)
}

// 1: l32i.n a3, a2, 0
// addi.n a3, a3, 1
// s32i.n a3, a2, 0
// addi.n a3, a3, -1
// s32i.n a3, a2, 0
// j 1b
const TAKES_AND_GIVES: &[u8] = &[
    0x38, 0x02, 0x1b, 0x33, 0x39, 0x02, 0x0b, 0x33, 0x39, 0x02, 0x86, 0xfc, 0xff,
];

// rsr.ccount a4
// 1: rsr.ccount a3
// sub a3, a3, a4
// bltu a5, a3, 2f
// movi.n a3, 0
// j 1b
// 2: addi a6, a6, 1
// j 2b
const WAITS_BY_THE_COUNTER: &[u8] = &[
    0x40, 0xea, 0x03, 0x30, 0xea, 0x03, 0x40, 0x33, 0xc0, 0x37, 0x35, 0x04, 0x0c, 0x03, 0x46, 0xfc,
    0xff, 0x62, 0xc6, 0x01, 0x46, 0xfe, 0xff,
];

// 1: l32i.n a3, a2, 0
// addi.n a3, a3, 1
// s32i.n a3, a2, 0
// movi.n a3, 0
// j 1b
const COUNTS_IN_MEMORY: &[u8] = &[
    0x38, 0x02, 0x1b, 0x33, 0x39, 0x02, 0x0c, 0x03, 0x06, 0xfd, 0xff,
];

// 1: l32i.n a3, a2, 0
// movi.n a4, 0
// s32i.n a4, a2, 0
// movi.n a4, 1
// sub a3, a4, a3
// s32i.n a3, a2, 0
// movi.n a3, 0
// j 1b
const TURNS_A_WORD_OVER: &[u8] = &[
    0x38, 0x02, 0x0c, 0x04, 0x49, 0x02, 0x0c, 0x14, 0x30, 0x34, 0xc0, 0x39, 0x02, 0x0c, 0x03, 0x46,
    0xfb, 0xff,
];

/// A loop that changes a word and puts it back only waits; one that watches the cycle
/// counter, counts in memory, or needs two rounds to put a word back comes to the same
/// registers and yet does not.
#[test]
fn only_loops_that_change_nothing_are_gone_through_at_once() {
    let at = DATA + 0x100;
    for (code, registers, waits) in [
        (TAKES_AND_GIVES, [(2, at), (5, 0)], Some(6)),
        (WAITS_BY_THE_COUNTER, [(5, 5000), (6, 0)], None),
        (COUNTS_IN_MEMORY, [(2, at), (5, 0)], None),
        (TURNS_A_WORD_OVER, [(2, at), (5, 0)], Some(16)),
    ] {
        let (quick, round) = run(code, true, &registers, 100_003);
        assert_eq!(round, waits);
        let (plain, _) = run(code, false, &registers, 100_003);
        assert_eq!(quick.seen(), plain.seen());
    }
}
