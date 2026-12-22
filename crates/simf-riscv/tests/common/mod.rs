//! A small machine for the core's tests: RAM from address 0, a program at 0, and a bus
//! that can raise interrupts and hold custom CSRs.

#![allow(dead_code)]

pub use simf_riscv::asm;

use std::collections::BTreeMap;

use simf_riscv::{Bus, Config, Fault, Hart, Ram, Step, StepKind, Width};

/// RAM size of the test machine.
pub const RAM: usize = 0x1_0000;

/// A program: 32-bit and 16-bit instructions in order.
#[derive(Default)]
pub struct Prog {
    pub bytes: Vec<u8>,
}

impl Prog {
    pub fn new() -> Self {
        Self::default()
    }
    /// A 32-bit instruction.
    pub fn i(mut self, word: u32) -> Self {
        self.bytes.extend_from_slice(&word.to_le_bytes());
        self
    }
    /// Several 32-bit instructions.
    pub fn all(mut self, words: &[u32]) -> Self {
        for w in words {
            self = self.i(*w);
        }
        self
    }
    /// A 16-bit (compressed) instruction.
    pub fn c(mut self, half: u16) -> Self {
        self.bytes.extend_from_slice(&half.to_le_bytes());
        self
    }
    /// The address of the next instruction.
    pub fn here(&self) -> u32 {
        self.bytes.len() as u32
    }
}

/// RAM plus a pending interrupt and custom CSRs, with counts of what the core asked.
pub struct TestBus {
    pub ram: Ram,
    /// The interrupt the bus reports as pending.
    pub interrupt: Option<u32>,
    /// Custom CSRs: value, and whether writes are refused.
    pub csrs: BTreeMap<u16, (u32, bool)>,
    /// Reads of custom CSRs.
    pub csr_reads: usize,
    /// Writes of custom CSRs.
    pub csr_writes: usize,
}

impl Bus for TestBus {
    type Error = std::convert::Infallible;
    fn fetch(&mut self, address: u32) -> Result<u16, Fault<Self::Error>> {
        self.ram.fetch(address)
    }
    fn load(&mut self, address: u32, width: Width) -> Result<u32, Fault<Self::Error>> {
        self.ram.load(address, width)
    }
    fn store(&mut self, address: u32, width: Width, value: u32) -> Result<(), Fault<Self::Error>> {
        self.ram.store(address, width, value)
    }
    fn has_csr(&self, csr: u16) -> bool {
        self.csrs.contains_key(&csr)
    }
    fn csr_read(&mut self, csr: u16) -> u32 {
        self.csr_reads += 1;
        self.csrs[&csr].0
    }
    fn csr_write(&mut self, csr: u16, value: u32) -> bool {
        self.csr_writes += 1;
        let entry = self.csrs.get_mut(&csr).unwrap();
        if entry.1 {
            return false;
        }
        entry.0 = value;
        true
    }
    fn interrupt(&mut self) -> Option<u32> {
        self.interrupt
    }
}

/// A hart of this configuration, with the program loaded at 0 and pc at 0.
pub fn machine_with(config: Config, prog: &Prog) -> (Hart, TestBus) {
    let mut ram = Ram::new(0, RAM);
    ram.write(0, &prog.bytes);
    let bus = TestBus {
        ram,
        interrupt: None,
        csrs: BTreeMap::new(),
        csr_reads: 0,
        csr_writes: 0,
    };
    (Hart::new(config), bus)
}

/// A hart of the default configuration with the program at 0.
pub fn machine(prog: &Prog) -> (Hart, TestBus) {
    machine_with(Config::default(), prog)
}

/// Runs `n` steps, returning them.
pub fn run(hart: &mut Hart, bus: &mut TestBus, n: usize) -> Vec<Step> {
    (0..n).map(|_| hart.step(bus).unwrap()).collect()
}

/// Runs the whole program's straight-line instructions, one step each, and checks every
/// step retired.
pub fn run_all(hart: &mut Hart, bus: &mut TestBus, n: usize) {
    for k in 0..n {
        let step = hart.step(bus).unwrap();
        assert_eq!(
            step.kind,
            StepKind::Retired,
            "step {k} at pc 0x{:x}",
            hart.pc()
        );
    }
}

/// A program of these instructions, run to its end; the hart afterwards.
pub fn exec(words: &[u32]) -> Hart {
    let (mut hart, mut bus) = machine(&Prog::new().all(words));
    run_all(&mut hart, &mut bus, words.len());
    hart
}

/// Places one instruction's bytes at `at`, sets these registers, runs it from there and
/// returns the hart after that one step.
pub fn one_at(at: u32, bytes: &[u8], regs: &[(usize, u32)]) -> (Hart, TestBus) {
    let (mut hart, mut bus) = machine(&Prog::new());
    bus.ram.write(at, bytes);
    for (r, v) in regs {
        hart.set_x(*r, *v);
    }
    hart.set_pc(at);
    let step = hart.step(&mut bus).unwrap();
    assert_eq!(step.kind, StepKind::Retired, "at 0x{at:x}");
    (hart, bus)
}

/// Loads the full 32-bit value `v` into `rd` (lui + addi).
pub fn li(rd: u32, v: u32) -> [u32; 2] {
    let lo = ((v & 0xfff) as i32) << 20 >> 20;
    let hi = v.wrapping_sub(lo as u32);
    [asm::lui(rd, hi), asm::addi(rd, rd, lo)]
}
