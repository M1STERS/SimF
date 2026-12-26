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
            Esp32Error::RomArgument { address } => write!(
                f,
                "the program gave a ROM function the address 0x{address:08x}, where there is no \
                 memory it can use"
            ),
        }
    }
}

impl std::error::Error for Esp32Error {}
