//! What can go wrong while loading or running a program.

use std::fmt;

/// An error in an Intel HEX file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HexError {
    /// The line, from 1.
    pub line: usize,
    /// What is wrong.
    pub reason: String,
}

impl fmt::Display for HexError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.reason)
    }
}

impl std::error::Error for HexError {}

/// Why the processor stopped: something the program did that the chip does not define,
/// or that SimF does not model. Each names the program address, in bytes as a
/// disassembler shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AvrError {
    /// An opcode the ATmega328P does not have: unassigned, or an instruction of another
    /// AVR core.
    InvalidOpcode {
        /// The byte address of the instruction.
        address: u32,
        /// Its first word.
        opcode: u16,
        /// What it is, when it is another core's instruction.
        note: &'static str,
    },
    /// An instruction form whose result the Instruction Set Manual leaves undefined, such
    /// as `LD r26, X+`.
    Undefined {
        /// The byte address of the instruction.
        address: u32,
        /// Which form, and why.
        what: String,
    },
    /// A data address beyond the end of SRAM.
    DataAddress {
        /// The byte address of the instruction.
        address: u32,
        /// The data address it reached.
        data: u32,
    },
    /// A write of a value the datasheet reserves, such as a reserved division in CLKPR.
    Reserved {
        /// The byte address of the instruction.
        address: u32,
        /// What it wrote, and where.
        what: String,
    },
    /// Something the chip does that SimF does not model yet.
    NotModeled {
        /// The byte address of the instruction.
        address: u32,
        /// What.
        what: &'static str,
    },
    /// Something the datasheet says must not be done, whose result it leaves open, such
    /// as writing a Timer2 register asynchronously while its busy flag is set.
    Forbidden {
        /// The byte address of the instruction that did it (or was executing when it
        /// happened, for a clock edge from outside).
        address: u32,
        /// What, with the datasheet's section.
        what: String,
    },
    /// Something whose result the datasheet does not give, which SimF will not guess,
    /// such as writing EEDR while an EEPROM write runs: `what` says what the datasheet
    /// leaves open.
    Unspecified {
        /// The byte address of the instruction that did it (or was executing when it
        /// happened, for a reset).
        address: u32,
        /// What, with the datasheet's section.
        what: String,
    },
    /// One of the others, in a chip that is not the ATmega328P: its text has that chip's
    /// name and the end of its SRAM.
    In {
        /// The chip.
        chip: &'static str,
        /// The last address of its SRAM.
        ramend: u16,
        /// What went wrong.
        error: Box<AvrError>,
    },
}

/// `words` without the references in parentheses to the sections and tables of the
/// ATmega328P's datasheet, whose numbers are not another chip's.
pub(crate) fn without_references(words: &str) -> String {
    let mut out = String::new();
    let mut rest = words;
    while let Some(at) = rest.find(" (") {
        let inside = &rest[at + 2..];
        let is_reference = ["§", "Table ", "Tables ", "Figure ", "Fig "]
            .iter()
            .any(|start| inside.starts_with(start));
        let end = inside.find(')').filter(|_| is_reference);
        match end {
            Some(end) => {
                out.push_str(&rest[..at]);
                rest = &inside[end + 1..];
            }
            None => {
                out.push_str(&rest[..at + 2]);
                rest = inside;
            }
        }
    }
    out + rest
}

impl fmt::Display for AvrError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AvrError::In {
                chip,
                ramend,
                error,
            } => match &**error {
                AvrError::DataAddress { address, data } => write!(
                    f,
                    "the instruction at 0x{address:04x} reaches the data address 0x{data:04x}, past the end of SRAM (0x{ramend:04x})"
                ),
                AvrError::InvalidOpcode {
                    address,
                    opcode,
                    note,
                } => {
                    write!(
                        f,
                        "the opcode 0x{opcode:04x} at 0x{address:04x} is not an {chip} instruction"
                    )?;
                    if !note.is_empty() {
                        write!(f, " ({note})")?;
                    }
                    Ok(())
                }
                error => f.write_str(&without_references(&error.to_string())),
            },
            AvrError::InvalidOpcode {
                address,
                opcode,
                note,
            } => {
                write!(
                    f,
                    "the opcode 0x{opcode:04x} at 0x{address:04x} is not an ATmega328P instruction"
                )?;
                if !note.is_empty() {
                    write!(f, " ({note})")?;
                }
                Ok(())
            }
            AvrError::Undefined { address, what } => write!(
                f,
                "the instruction at 0x{address:04x} is {what}, whose result the AVR Instruction Set Manual leaves undefined"
            ),
            AvrError::DataAddress { address, data } => write!(
                f,
                "the instruction at 0x{address:04x} reaches the data address 0x{data:04x}, past the end of SRAM (0x08ff)"
            ),
            AvrError::Reserved { address, what } => write!(
                f,
                "the instruction at 0x{address:04x} writes {what}, which the datasheet reserves"
            ),
            AvrError::NotModeled { address, what } => {
                write!(
                    f,
                    "the instruction at 0x{address:04x}: {what} is not modeled"
                )
            }
            AvrError::Forbidden { address, what } => write!(
                f,
                "at the instruction at 0x{address:04x}: {what}, which the datasheet does not allow"
            ),
            AvrError::Unspecified { address, what } => write!(f, "at 0x{address:04x}: {what}"),
        }
    }
}

impl std::error::Error for AvrError {}
