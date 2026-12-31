//! Espressif's radio libraries in a program, answered by [`simf_radio`]: here the core is
//! brought to them and carries out what they do in the program.
//!
//! - **Finding them**: each function's first instruction is replaced by `c.ebreak` in the
//!   program's copy in memory, so that the fast path leaves it to [`Esp32c3::step`], which
//!   never runs it.
//! - **Calling the program back**: SimF sets the arguments and the return address,
//!   [`BACK`], and goes on when the core arrives there.
//! - **Time**: [`CALL`] cycles a call, [`GO_ON`] each time the program returns to it and
//!   [`INTERRUPT`] an interrupt, all assumed.

use simf_core::{NetworkInput, NetworkOutput};
use simf_mcu::Ticks;
use simf_radio::{Driver, Fault, Functions, Next, Program, Symbol};
use simf_riscv::{Class, Elf, Step, StepKind, SymbolKind};

use crate::chip::Esp32c3;
use crate::error::Esp32c3Error;
use crate::map;
use crate::soc::Soc;

/// Where the program's functions return to SimF: an address in the ROM where Espressif's
/// has no function.
const BACK: u32 = 0x4005_FFF0;

const CALL: u64 = 200;
const GO_ON: u64 = 20;
const INTERRUPT: u64 = 100;

/// `c.ebreak`.
pub(crate) const STOP: [u8; 2] = [0x02, 0x90];

const _: () = assert!(crate::chip::TICK_HZ == simf_radio::TICK_HZ);

/// The libraries' functions in `elf`: none if it has no driver.
pub(crate) fn functions(elf: &Elf) -> Functions {
    Functions::find(elf.symbols.iter().map(|s| Symbol {
        name: &s.name,
        at: s.value,
        runs: s.kind == SymbolKind::Function
            && !s.absolute
            && (map::IROM.contains(s.value) || map::SRAM1_IBUS.contains(s.value)),
        global: s.global,
    }))
}

/// The program's memory, as the libraries see it.
struct Memory<'a> {
    soc: &'a mut Soc,
    now: Ticks,
}

impl Program for Memory<'_> {
    fn read(&self, at: u32, n: u32) -> Option<Vec<u8>> {
        (0..n).map(|k| self.soc.peek(at.wrapping_add(k))).collect()
    }

    fn write(&mut self, at: u32, bytes: &[u8]) -> bool {
        let ram = |a| {
            [map::SRAM1_DBUS, map::SRAM1_IBUS, map::RTC_FAST]
                .iter()
                .any(|r| r.contains(a))
        };
        if !(0..bytes.len() as u32).all(|k| ram(at.wrapping_add(k))) {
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
        self.soc.peripherals.tell(self.now, words);
    }

    fn mac(&self) -> [u8; 6] {
        self.soc.peripherals.mac()
    }
}

fn retired(cycles: u64) -> (Step, u64) {
    let step = Step {
        cycles: cycles as u32,
        kind: StepKind::Retired,
        class: Class::default(),
    };
    (step, cycles)
}

const RA: usize = 1;
const SP: usize = 2;
const A0: usize = 10;

/// The driver of a chip that starts with this program, if it has one.
pub(crate) fn of(functions: &std::sync::Arc<Functions>) -> Option<Box<Driver>> {
    Driver::new(functions, simf_radio::ESP32C3)
}

impl Esp32c3 {
    /// The Wi-Fi network the program's station finds: its name, and its password if it
    /// has one. Without this (`None`, as at the start) there is one of whatever name the
    /// program looks for, which takes any password. It lasts through resets. A network
    /// the station is on already, it stays on.
    pub fn set_wifi_network(&mut self, network: Option<(&str, Option<&str>)>) {
        if let Some(driver) = &mut self.driver {
            driver.set_network(self.now, network);
        }
    }

    /// Whether the program can use a network, and why not.
    pub(crate) fn has_radio(&self) -> Result<(), String> {
        match &self.driver {
            Some(driver) if driver.has_wifi() || driver.has_bluetooth() => Ok(()),
            _ if !self.firmware().has_symbols() => Err(
                "its program has no symbols, by which SimF finds the radio's driver in it: \
                 build it without `strip`"
                    .into(),
            ),
            _ => Err("its program has no Wi-Fi or Bluetooth driver".into()),
        }
    }

    /// The network outside does `input` at `at`.
    pub(crate) fn network_input(&mut self, input: NetworkInput, at: Ticks) {
        if let Some(driver) = &mut self.driver {
            driver.receive(at, input);
            for (which, next) in driver.next().into_iter().enumerate() {
                if let Some(next) = next {
                    self.soc.peripherals.expect_radio(which, next.max(at));
                }
            }
        }
    }

    pub(crate) fn network_output(&mut self, out: &mut Vec<(Ticks, NetworkOutput)>) {
        if let Some(driver) = &mut self.driver {
            driver.take(self.now, out);
        }
    }

    /// The radio stops now, by a reset.
    pub(crate) fn radio_off(&mut self) {
        if let Some(driver) = &mut self.driver {
            driver.off(self.now);
            self.driver_returns.clear();
            self.soc.peripherals.set_radio(self.now, [None; 2]);
        }
    }

    /// Whether the core, about to run the instruction at `pc`, calls the driver there.
    /// (Asked at every step outside the fast path.)
    #[inline]
    pub(crate) fn at_driver(&self, pc: u32) -> bool {
        match &self.driver {
            Some(driver) => driver.at(pc) && !self.hart.waiting(),
            None => false,
        }
    }

    /// If the core is at one of the libraries' functions, or at an address of SimF's own
    /// for them: what running it gives.
    pub(crate) fn driver_step(&mut self, pc: u32) -> Option<Result<(Step, u64), Esp32c3Error>> {
        let driver = self.driver.as_mut()?;
        let now = self.now;
        let sp = self.hart.x(SP);
        let mut memory = Memory {
            soc: &mut self.soc,
            now,
        };
        let (next, frame, back, cycles) = if pc == BACK {
            let next = driver.back(&mut memory, now, self.hart.x(A0), sp)?;
            let back = self.driver_returns.remove(&sp).unwrap_or(0);
            (next, sp, back, GO_ON)
        } else {
            let frame = sp.wrapping_sub(driver.frame());
            let args = std::array::from_fn(|k| self.hart.x(A0 + k));
            let cycles = if driver.is_handler(pc) {
                INTERRUPT
            } else {
                CALL
            };
            match driver.enter(&mut memory, now, pc, args, frame)? {
                Ok(next) => (next, frame, self.hart.x(RA), cycles),
                Err(fault) => return Some(Err(explain(fault, pc))),
            }
        };
        let size = driver.frame();
        self.soc.peripherals.set_radio(now, driver.next());
        match next {
            Next::Return(result) => {
                self.hart.set_x(SP, frame.wrapping_add(size));
                self.hart.set_x(A0, result);
                self.hart.set_pc(back);
            }
            Next::Call { function, args } => {
                for (k, v) in args.into_iter().enumerate() {
                    self.hart.set_x(A0 + k, v);
                }
                self.hart.set_x(SP, frame);
                self.hart.set_x(RA, BACK);
                self.hart.set_pc(function);
                self.driver_returns.insert(frame, back);
            }
        }
        Some(Ok(retired(cycles)))
    }
}

fn explain(fault: Fault, pc: u32) -> Esp32c3Error {
    match fault {
        Fault::Function(name) => Esp32c3Error::DriverFunction { pc, name },
        Fault::Version(found) => Esp32c3Error::DriverVersion { found },
        Fault::BluetoothVersion(found) => Esp32c3Error::BluetoothVersion { found },
        Fault::Stack(address) => Esp32c3Error::RomFault {
            function: "Wi-Fi driver",
            address,
            write: true,
        },
    }
}
