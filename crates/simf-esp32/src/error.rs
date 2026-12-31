//! Why the chip stops a run.

use std::fmt;

/// Something the program did that SimF has no answer for. Addresses are the program's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Esp32Error {
    /// A call into the ROM where SimF has no function: SimF does not run Espressif's ROM,
    /// only its own versions of the functions programs call.
    RomFunction {
        /// Where it jumped to.
        pc: u32,
        /// The function's name in the program's ELF, if there is one.
        name: Option<String>,
        /// Where it was called from (the return address).
        from: u32,
        /// The program's function there, by the ELF.
        caller: Option<String>,
    },
    /// A load from the ROM, whose contents SimF does not have.
    RomData {
        /// The address read.
        address: u32,
    },
    /// A call to a function of Espressif's radio libraries that SimF does not answer.
    DriverFunction {
        /// The function's address.
        pc: u32,
        /// Its name.
        name: String,
    },
    /// The radio library's table of functions is of a version SimF does not know, or could
    /// not be read (`None`).
    DriverVersion {
        /// The version.
        found: Option<u32>,
    },
    /// The Bluetooth controller's table of functions is of a version SimF does not know.
    BluetoothVersion {
        /// The version.
        found: u32,
    },
    /// One of SimF's ROM functions was given an address with no memory.
    RomArgument {
        /// The address.
        address: u32,
    },
}

impl fmt::Display for Esp32Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Esp32Error::RomFunction {
                pc,
                name,
                from,
                caller,
            } => {
                let name = name.as_deref().unwrap_or("with no name in the program");
                write!(f, "the program called the ROM function {name} (0x{pc:08x})")?;
                match caller {
                    Some(caller) => write!(f, " from {caller}")?,
                    None => write!(f, " from 0x{from:08x}")?,
                }
                f.write_str(
                    ", which SimF does not have: it has its own versions of the ROM functions \
                     programs commonly call, not Espressif's ROM",
                )
            }
            Esp32Error::RomData { address } => write!(
                f,
                "the program read the ROM at 0x{address:08x}: SimF does not have Espressif's ROM"
            ),
            Esp32Error::DriverFunction { pc, name } => write!(
                f,
                "the program called `{name}` (0x{pc:08x}) of Espressif's radio libraries, which \
                 SimF does not answer: it models what programs commonly use of Wi-Fi, ESP-NOW \
                 and Bluetooth, not every function"
            ),
            Esp32Error::DriverVersion { found } => {
                f.write_str("SimF does not know the program's version of the radio's driver")?;
                if let Some(version) = found {
                    write!(f, " (its table of functions is version {version})")?;
                }
                f.write_str(
                    ": it knows version 8, that of Espressif's core for Arduino 3.3 (ESP-IDF \
                     v5.5). Use that version of the core",
                )
            }
            Esp32Error::BluetoothVersion { found } => write!(
                f,
                "SimF does not know the program's version of the Bluetooth controller (its \
                 table of functions is version 0x{found:x}): it knows that of Espressif's core \
                 for Arduino 3.3 (ESP-IDF v5.5). Use that version of the core"
            ),
            Esp32Error::RomArgument { address } => write!(
                f,
                "the program gave a ROM function the address 0x{address:08x}, where there is no \
                 memory it can use"
            ),
        }
    }
}

impl std::error::Error for Esp32Error {}
