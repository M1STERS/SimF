//! A core with some memory, for tests of its instructions.

#![allow(dead_code)]

use simf_xtensa::{Bus, Config, Cpu, DecodeCache, Exit, Fault, Width, sr};

/// Where the memory is, and the code in it (past the vectors).
pub const BASE: u32 = 0x4008_0000;
pub const CODE: u32 = BASE + 0x400;
/// The memory's size.
const SIZE: usize = 0x4000;

pub struct Memory {
    pub bytes: Vec<u8>,
}

impl Memory {
    fn at(&self, address: u32, n: u32) -> Option<usize> {
        let at = address.checked_sub(BASE)? as usize;
        (at + n as usize <= self.bytes.len()).then_some(at)
    }
}

impl Bus for Memory {
    type Error = String;

    fn code(&self, address: u32) -> Option<u32> {
        let at = self.at(address, 4)?;
        Some(u32::from_le_bytes(
            self.bytes[at..at + 4].try_into().unwrap(),
        ))
    }

    fn load(&mut self, address: u32, width: Width) -> Result<u32, Fault<String>> {
        let n = width.bytes();
        let at = self.at(address, n).ok_or(Fault::Prohibited)?;
        let bytes = &self.bytes[at..at + n as usize];
        Ok(bytes.iter().rev().fold(0, |v, b| v << 8 | u32::from(*b)))
    }

    fn store(&mut self, address: u32, width: Width, value: u32) -> Result<(), Fault<String>> {
        let n = width.bytes();
        let at = self.at(address, n).ok_or(Fault::Prohibited)?;
        for (k, b) in self.bytes[at..at + n as usize].iter_mut().enumerate() {
            *b = (value >> (8 * k)) as u8;
        }
        Ok(())
    }

    /// Every illegal instruction ends a run.
    fn hooked(&self, _: u32) -> bool {
        true
    }
}

pub struct Machine {
    pub cpu: Cpu,
    pub memory: Memory,
    cache: DecodeCache,
}

impl Machine {
    /// A core of the ESP32 at `code` (its bytes in hexadecimal), with its floating-point
    /// unit on, interrupts off and the windows of a C program.
    pub fn new(code: &str) -> Self {
        let mut m = Machine {
            cpu: Cpu::new(Config::esp32(false), CODE),
            memory: Memory {
                bytes: vec![0; SIZE],
            },
            cache: DecodeCache::default(),
        };
        m.put(CODE, code);
        m.cpu.set_special(sr::VECBASE, BASE);
        m.cpu.set_special(sr::CPENABLE, 1);
        // PS.WOE and UM.
        m.cpu.set_ps(1 << 18 | 1 << 5);
        m
    }

    /// Writes code or data, in hexadecimal.
    pub fn put(&mut self, address: u32, hex: &str) {
        let at = (address - BASE) as usize;
        for (k, pair) in hex.as_bytes().chunks(2).enumerate() {
            let pair = std::str::from_utf8(pair).unwrap();
            self.memory.bytes[at + k] = u8::from_str_radix(pair, 16).unwrap();
        }
    }

    pub fn word(&self, address: u32) -> u32 {
        let at = (address - BASE) as usize;
        u32::from_le_bytes(self.memory.bytes[at..at + 4].try_into().unwrap())
    }

    /// FCR's rounding mode: nearest, to zero, up, down.
    pub fn rounding(&mut self, mode: u32) {
        // WUR.FCR a8, then the code's end.
        let at = BASE + 0x3f0;
        self.put(at, "80e8f36df0");
        self.cpu.set_a(8, mode);
        self.cpu.set_pc(at);
        assert_eq!(self.go(10), Exit::Hook);
        self.cpu.set_pc(CODE);
    }

    /// Runs `cycles` at most.
    pub fn go(&mut self, cycles: u64) -> Exit<String> {
        let until = self.cpu.cycle() + cycles;
        self.cpu.run(&mut self.memory, &mut self.cache, until)
    }

    /// Runs the code from its start with these registers, to its end.
    pub fn run(&mut self, registers: &[(u8, u32)]) {
        for &(n, value) in registers {
            self.cpu.set_a(n, value);
        }
        self.cpu.set_pc(CODE);
        assert_eq!(self.go(10_000), Exit::Hook, "at {:#x}", self.cpu.pc());
    }
}
