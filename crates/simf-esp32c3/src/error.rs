//! Why the chip stops a run.

use std::fmt;

/// Something the program did that the ESP32-C3 does not define, or that SimF does not
/// model. `pc` is the instruction's address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Esp32c3Error {
    /// A call into the ROM where SimF has no function: SimF does not run Espressif's ROM,
    /// only its own versions of the functions programs call. `name` is the ELF's name for
    /// that address, if it has one.
    RomFunction {
        /// Where it jumped to.
        pc: u32,
        /// The function's name.
        name: Option<String>,
    },
    /// One of SimF's ROM functions met an access fault: on a board the ROM's code would
    /// trap there.
    RomFault {
        /// The function.
        function: &'static str,
        /// The address it could not access.
        address: u32,
        /// A store (else a load).
        write: bool,
    },
    /// A store through the instruction bus narrower than an aligned word, or such a load
    /// from the flash image: the TRM (v1.4 §3.3.1) allows "only 4-byte aligned" accesses
    /// there and does not say what others do.
    InstructionBus {
        /// The instruction.
        pc: u32,
        /// The address accessed.
        address: u32,
        /// Bytes accessed (1 or 2).
        bytes: u32,
        /// A store (else a load).
        write: bool,
    },
    /// A load from the ROM, whose contents SimF does not have.
    RomData {
        /// The instruction.
        pc: u32,
        /// The address read.
        address: u32,
    },
    /// After [`Boot::Bootloader`](crate::Boot::Bootloader), the core took an interrupt
    /// while mtvec still held its reset value: on a board the ROM's and the bootloader's
    /// trap vector would take it until the program sets its own, and SimF has neither.
    /// It comes after a CPU reset, which keeps the interrupt matrix and SYSTEM's
    /// FROM_CPU registers while the restart sets mstatus.MIE as the bootloader leaves
    /// it: a source enabled before the reset interrupts at once.
    InterruptWithoutVector {
        /// The instruction it interrupted (mepc).
        pc: u32,
        /// The CPU interrupt (1–31).
        interrupt: u32,
        /// The sources routed to it that were high, or, if none was (an edge interrupt
        /// whose source fell), all the sources routed to it.
        sources: Vec<u32>,
    },
    /// A call to a function of Espressif's radio libraries that SimF does not answer: it
    /// models the Wi-Fi driver at its functions, and has only those programs commonly
    /// call.
    DriverFunction {
        /// The function's address.
        pc: u32,
        /// Its name.
        name: String,
    },
    /// The program's Wi-Fi driver is of a version SimF does not know: `found` is the
    /// version of the table of functions it was given, if it could be read; the version
    /// SimF knows, if the table is not laid out as that one's is.
    DriverVersion {
        /// The version.
        found: Option<u32>,
    },
    /// The Bluetooth controller's table of functions is of a version SimF does not know.
    BluetoothVersion {
        /// The version.
        found: u32,
    },
    /// A jump into the ROM by a program whose ELF has no symbols: SimF finds the ROM's
    /// functions by address, but the radio's driver by name.
    NoSymbols {
        /// Where it jumped to.
        pc: u32,
    },
}

impl fmt::Display for Esp32c3Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Esp32c3Error::RomFunction {
                pc,
                name: Some(name),
            } => write!(
                f,
                "the program called the ROM function `{name}` (0x{pc:08x}), which SimF does not have"
            ),
            Esp32c3Error::RomFunction { pc, name: None } => write!(
                f,
                "the program jumped into the ROM at 0x{pc:08x}, where SimF has no function"
            ),
            Esp32c3Error::RomFault {
                function,
                address,
                write,
            } => write!(
                f,
                "the ROM function `{function}` could not {} 0x{address:08x} (an access fault)",
                if *write { "write" } else { "read" }
            ),
            Esp32c3Error::InstructionBus {
                pc,
                address,
                bytes,
                write,
            } => write!(
                f,
                "the instruction at 0x{pc:08x} {} {bytes} byte{} at 0x{address:08x} through the \
                 instruction bus, which takes only aligned words (ESP32-C3 TRM §3.3.1)",
                if *write { "stored" } else { "loaded" },
                if *bytes == 1 { "" } else { "s" }
            ),
            Esp32c3Error::RomData { pc, address } => write!(
                f,
                "the instruction at 0x{pc:08x} read the ROM at 0x{address:08x}, whose contents \
                 SimF does not have"
            ),
            Esp32c3Error::DriverFunction { pc, name } => write!(
                f,
                "the program called `{name}` (0x{pc:08x}) of Espressif's radio \
                 libraries, which SimF does not answer: it models what programs commonly use of \
                 Wi-Fi, ESP-NOW and Bluetooth LE, not every function"
            ),
            Esp32c3Error::DriverVersion { found } => {
                f.write_str("SimF does not know the program's version of the Wi-Fi driver")?;
                match found {
                    Some(version @ (8 | 9)) => write!(
                        f,
                        " (its table of functions says {version}, but is of another kind of \
                         program's or not laid out so)"
                    )?,
                    Some(version) => {
                        write!(f, " (its table of functions is version {version})")?;
                    }
                    None => {}
                }
                f.write_str(
                    ": it knows version 9, that of esp-radio 1.0.0-beta.1, and version 8, that of \
                     Espressif's core for Arduino 3.3 (ESP-IDF v5.5)",
                )
            }
            Esp32c3Error::BluetoothVersion { found } => write!(
                f,
                "SimF does not know the program's version of the Bluetooth controller (its \
                 table of functions is version 0x{found:x}): it knows that of esp-radio \
                 1.0.0-beta.1 and of Espressif's core for Arduino 3.3 (ESP-IDF v5.5)"
            ),
            Esp32c3Error::NoSymbols { pc } => write!(
                f,
                "the program jumped into the ROM at 0x{pc:08x}, where SimF has no function. \
                 Its ELF has no symbols, by which SimF names functions and finds the Wi-Fi \
                 driver: build it without `strip`"
            ),
            Esp32c3Error::InterruptWithoutVector {
                pc,
                interrupt,
                sources,
            } => {
                let from = if sources.is_empty() {
                    "no source".to_string()
                } else {
                    sources
                        .iter()
                        .map(|&s| crate::peripherals::describe_source(s))
                        .collect::<Vec<_>>()
                        .join(", ")
                };
                write!(
                    f,
                    "CPU interrupt {interrupt} (from {from}) came at 0x{pc:08x} while mtvec \
                     still held its reset value: on a board the ROM's and the bootloader's \
                     trap vector would take it until the program sets its own, and SimF has \
                     neither. A CPU reset keeps the interrupt matrix, so a source enabled \
                     before one interrupts at once after it: disable it before the reset"
                )
            }
        }
    }
}

impl std::error::Error for Esp32c3Error {}
