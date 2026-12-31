//! Espressif's radio libraries in a program, answered by [`simf_radio`]: here the cores are
//! brought to them and carry out what they do in the program.
//!
//! - **Finding them**: each function's first instruction is replaced by an illegal one in
//!   SimF's copy of the flash ([`patch`]), where a core stops ([`Bus::hooked`]). It goes on
//!   in a small program of SimF's own, [`STUB`], which takes a stack frame as the function
//!   would and stops again: there SimF answers.
//! - **Calling the program back**: `STUB` calls the function SimF put in a8, and stops again.
//!   The libraries' interrupt handler and task are copies of it.
//! - **In whose turn**: as the ROM's functions, a call reaches the radio in its core's turn.
//! - **Time**: [`CALL`] cycles a call, [`GO_ON`] each time the program returns to it and
//!   [`INTERRUPT`] an interrupt, all assumed: the ESP32-C3's.
//!
//! [`Bus::hooked`]: simf_xtensa::Bus::hooked

use std::sync::Arc;

use simf_core::{NetworkInput, NetworkOutput};
use simf_mcu::Ticks;
use simf_mcu::esp::Part;
use simf_radio::{Driver, Fault, Functions, Next, Program, Symbol};
use simf_riscv::{Elf, SymbolKind};

use crate::chip::Esp32;
use crate::error::Esp32Error;
use crate::map;
use crate::soc::Soc;

const CALL: u64 = 200;
const GO_ON: u64 = 20;
const INTERRUPT: u64 = 100;

const _: () = assert!(crate::chip::TICK_HZ == simf_radio::TICK_HZ);

/// The program a function's call goes on in:
///
/// ```text
///         entry   a1, 320
/// stop:   ill                 (SimF)
/// call:   callx8  a8
///         j       stop
/// back:   retw.n
/// ```
const STUB: [u8; 16] = [
    0x36, 0x81, 0x02, 0x00, 0x00, 0x00, 0xe0, 0x08, 0x00, 0x86, 0xfd, 0xff, 0x1d, 0xf0, 0, 0,
];
const STOP: u32 = 3;
const GO: u32 = 6;
const BACK: u32 = 12;
/// Its frame: two words of arguments past the sixth at its bottom, and, from [`DATA`] on,
/// what SimF puts there; the window's spills are above.
const DATA: u32 = 32;

/// Where it is for the libraries' functions, their interrupt and their task: addresses the
/// ROM does not use.
const FUNCTION: u32 = 0x4006_9080;
const HANDLER: u32 = simf_radio::ESP32.handler;
const TASK: u32 = simf_radio::ESP32.task;
const BLUETOOTH: [u32; 2] = simf_radio::ESP32.bluetooth();

/// The copy of [`STUB`] `address` is in.
fn stub(address: u32) -> Option<u32> {
    [HANDLER, TASK, FUNCTION, BLUETOOTH[0], BLUETOOTH[1]]
        .into_iter()
        .find(|at| address.wrapping_sub(*at) < STUB.len() as u32)
}

/// Four bytes of those programs.
pub(crate) fn code(address: u32) -> Option<u32> {
    let at = (address - stub(address)?) as usize;
    let byte = |k: usize| STUB.get(at + k).copied().unwrap_or(0);
    Some(u32::from_le_bytes([byte(0), byte(1), byte(2), byte(3)]))
}

/// Whether a core stops at `address` for SimF.
pub(crate) fn hooked(functions: &Functions, address: u32) -> bool {
    functions.has(address) || stub(address).is_some_and(|at| address == at + STOP)
}

/// The libraries' functions in `elf`: none if it has no driver.
pub(crate) fn functions(elf: &Elf) -> Functions {
    Functions::find(elf.symbols.iter().map(|s| Symbol {
        name: &s.name,
        at: s.value,
        runs: s.kind == SymbolKind::Function
            && !s.absolute
            && (map::IROM.contains(s.value) || map::SRAM0.contains(s.value)),
        global: s.global,
    }))
}

/// Puts an illegal instruction (`ill`) at the start of each of them in the program's
/// image.
pub(crate) fn patch(flash: &mut [u8], parts: &[Part], functions: &Functions) {
    for address in functions.addresses() {
        for part in parts {
            let offset = address.wrapping_sub(part.address) as usize;
            if offset < part.size
                && let Some(first) = flash.get_mut(part.at + offset..part.at + offset + 3)
            {
                first.fill(0);
            }
        }
    }
}

/// The program's memory, as the libraries see it.
struct Memory<'a> {
    soc: &'a mut Soc,
    now: Ticks,
    mac: [u8; 6],
}

impl Program for Memory<'_> {
    fn read(&self, at: u32, n: u32) -> Option<Vec<u8>> {
        (0..n).map(|k| self.soc.peek(at.wrapping_add(k))).collect()
    }

    fn write(&mut self, at: u32, bytes: &[u8]) -> bool {
        let last = at.wrapping_add((bytes.len() as u32).max(1) - 1);
        if !map::DRAM.contains(at) || !map::DRAM.contains(last) {
            return false;
        }
        for (k, b) in bytes.iter().enumerate() {
            self.soc.poke(at + k as u32, *b);
        }
        true
    }

    fn log(&mut self, words: String) {
        self.soc.peripherals.events.push((self.now, words));
    }

    fn warn(&mut self, words: String) {
        self.soc.peripherals.tell(words);
    }

    fn mac(&self) -> [u8; 6] {
        self.mac
    }
}

/// The driver of a chip that starts with this program, if it has one.
pub(crate) fn of(functions: &Arc<Functions>) -> Option<Box<Driver>> {
    Driver::new(functions, simf_radio::ESP32)
}

impl Esp32 {
    /// The Wi-Fi network the program's station finds: its name, and its password if it
    /// has one. Without this (`None`, as at the start) there is one of whatever name the
    /// program looks for, which takes any password. It lasts through resets. A network
    /// the station is on already, it stays on.
    pub fn set_wifi_network(&mut self, network: Option<(&str, Option<&str>)>) {
        let now = self.soc.peripherals.now;
        if let Some(driver) = &mut self.driver {
            driver.set_network(now, network);
        }
    }

    /// Whether the program can use a network, and why not.
    pub(crate) fn has_radio(&self) -> Result<(), String> {
        match &self.driver {
            Some(_) => Ok(()),
            None if !self.firmware.has_names() => Err(
                "its program came without its ELF, by whose names SimF finds the radio's \
                 driver in it"
                    .into(),
            ),
            None => Err("its program has no Wi-Fi or Bluetooth driver".into()),
        }
    }

    /// The network outside does `input` now, at `at`.
    pub(crate) fn hear(&mut self, input: NetworkInput, at: Ticks) {
        if let Some(driver) = &mut self.driver {
            driver.receive(at, input);
            self.soc.peripherals.set_radio(driver.next());
        }
    }

    pub(crate) fn network_output(&mut self, now: Ticks, out: &mut Vec<(Ticks, NetworkOutput)>) {
        if let Some(driver) = &mut self.driver {
            driver.take(now, out);
        }
    }

    /// The radio stops at `now`, by a reset.
    pub(crate) fn radio_off(&mut self, now: Ticks) {
        if let Some(driver) = &mut self.driver {
            driver.off(now);
        }
        self.radio_calls.clear();
        self.soc.peripherals.set_radio([None; 2]);
    }

    /// Whether core `core` stopped at something of the radio's.
    pub(crate) fn at_radio(&self, core: usize) -> bool {
        let pc = self.cpus[core].pc();
        self.driver.is_some() && hooked(&self.firmware.radio, pc)
    }

    /// Does what core `core` stopped for at `now`: its cycles.
    pub(crate) fn radio_call(&mut self, core: usize, now: Ticks) -> Result<u64, Box<Esp32Error>> {
        let cpu = &mut self.cpus[core];
        let pc = cpu.pc();
        let Some(stub) = stub(pc) else {
            // A call of a function: it goes on in the stub, whose frame tells which it was.
            let frame = cpu.a(1).wrapping_sub(320);
            cpu.set_pc(FUNCTION);
            self.radio_calls.insert(frame, pc);
            return Ok(1);
        };
        let Some(driver) = &mut self.driver else {
            return Ok(1);
        };
        let sp = cpu.a(1);
        let frame = sp + DATA;
        let mut memory = Memory {
            soc: &mut self.soc,
            now,
            mac: self.mac,
        };
        let mut cycles = CALL;
        let called = self.radio_calls.remove(&sp);
        let next = if let (None, true) = (called, driver.called(frame)) {
            cycles = GO_ON;
            driver.back(&mut memory, now, cpu.a(10), frame)
        } else {
            let at = if stub == FUNCTION {
                called.unwrap_or(0)
            } else {
                stub
            };
            if stub == HANDLER || stub == BLUETOOTH[0] {
                cycles = INTERRUPT;
            }
            // a2 to a7, then the caller's stack.
            let args = std::array::from_fn(|k| match k {
                0..=5 => cpu.a(2 + k as u8),
                _ => memory
                    .soc
                    .peek_word(sp + 320 + 4 * (k as u32 - 6))
                    .unwrap_or(0),
            });
            match driver.enter(&mut memory, now, at, args, frame) {
                Some(Ok(next)) => Some(next),
                Some(Err(fault)) => return Err(Box::new(explain(fault, at))),
                None => None,
            }
        };
        // (Nothing it knows of, as in a handler left from before a deinit: back.)
        match next.unwrap_or(Next::Return(0)) {
            Next::Return(result) => {
                cpu.set_a(2, result);
                cpu.set_pc(stub + BACK);
            }
            Next::Call { function, args } => {
                cpu.set_a(8, function);
                for (k, v) in args.into_iter().enumerate() {
                    match k {
                        0..=5 => cpu.set_a(10 + k as u8, v),
                        _ => {
                            memory.soc.poke_word(sp + 4 * (k as u32 - 6), v);
                        }
                    }
                }
                cpu.set_pc(stub + GO);
            }
        }
        self.soc.peripherals.set_radio(driver.next());
        Ok(cycles)
    }
}

fn explain(fault: Fault, pc: u32) -> Esp32Error {
    match fault {
        Fault::Function(name) => Esp32Error::DriverFunction { pc, name },
        Fault::Version(found) => Esp32Error::DriverVersion { found },
        Fault::BluetoothVersion(found) => Esp32Error::BluetoothVersion { found },
        Fault::Stack(address) => Esp32Error::RomArgument { address },
    }
}
