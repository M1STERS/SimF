//! Programs: the flash image, read from an Intel HEX file.

use crate::HexError;

/// The ATmega328P's flash, in bytes (16K words).
pub const FLASH_BYTES: usize = 32 * 1024;

/// The flash image a program fills: as long as the chip's flash ([`FLASH_BYTES`] for the
/// ATmega328P), erased (0xff) where the program writes nothing, as a programmer leaves a
/// chip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program {
    bytes: Vec<u8>,
}

/// The ATmega2560's flash and EEPROM, in bytes (DS40002211A §8).
pub const FLASH_BYTES_2560: usize = 256 * 1024;
/// See [`FLASH_BYTES_2560`].
pub const EEPROM_BYTES_2560: usize = 4096;

impl Program {
    /// A program of these words from address 0, the rest erased, in an ATmega328P's flash.
    pub fn from_words(words: &[u16]) -> Self {
        Self::from_words_in(words, FLASH_BYTES)
    }

    /// As [`Program::from_words`], in a flash of `flash` bytes.
    pub fn from_words_in(words: &[u16], flash: usize) -> Self {
        let mut bytes = vec![0xff; flash];
        for (k, w) in words.iter().take(flash / 2).enumerate() {
            bytes[2 * k] = *w as u8;
            bytes[2 * k + 1] = (w >> 8) as u8;
        }
        Self { bytes }
    }

    /// Reads an Intel HEX file: data records (00), end of file (01), extended segment and
    /// linear addresses (02, 04); start addresses (03, 05) are ignored. Refuses a bad
    /// checksum, a malformed line, data past the end of an ATmega328P's flash, an address
    /// written twice, anything after the end-of-file record, and a file without one.
    pub fn from_hex(text: &str) -> Result<Self, HexError> {
        Self::from_hex_in(text, FLASH_BYTES)
    }

    /// As [`Program::from_hex`], into a flash of `flash` bytes.
    pub fn from_hex_in(text: &str, flash: usize) -> Result<Self, HexError> {
        let bytes = read_hex(text, flash, "flash")?;
        Ok(Self { bytes })
    }

    /// The flash, byte by byte.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// The word at word address `k` (little-endian, as the AVR stores them).
    pub fn word(&self, k: usize) -> u16 {
        u16::from(self.bytes[2 * k]) | u16::from(self.bytes[2 * k + 1]) << 8
    }
}

/// The ATmega328P's EEPROM, in bytes (§8.4: "1Kbytes").
pub const EEPROM_BYTES: usize = 1024;

/// Reads an EEPROM image from an Intel HEX file (a `.eep`, as avr-objcopy writes the
/// EEPROM's section, from address 0): the ATmega328P's [`EEPROM_BYTES`] bytes, erased
/// (0xff) where the file writes nothing. Refuses what [`Program::from_hex`] refuses, and
/// data past the EEPROM's end.
pub fn eeprom_from_hex(text: &str) -> Result<Vec<u8>, HexError> {
    eeprom_from_hex_in(text, EEPROM_BYTES)
}

/// As [`eeprom_from_hex`], for an EEPROM of `size` bytes.
pub fn eeprom_from_hex_in(text: &str, size: usize) -> Result<Vec<u8>, HexError> {
    read_hex(text, size, "the EEPROM")
}

/// Reads an Intel HEX file into `size` bytes, erased where it writes nothing; `memory`
/// names them in the error for data past their end.
fn read_hex(text: &str, size: usize, memory: &str) -> Result<Vec<u8>, HexError> {
    let mut bytes = vec![0xff; size];
    let mut written = vec![false; size];
    let mut base: u32 = 0;
    let mut ended = false;
    let mut last = 0;
    for (k, raw) in text.lines().enumerate() {
        let line = k + 1;
        let fail = |reason: String| HexError { line, reason };
        let raw = raw.trim();
        if raw.is_empty() {
            continue;
        }
        last = line;
        if ended {
            return Err(fail(
                "a record after the end-of-file record (type 01)".to_string(),
            ));
        }
        let Some(digits) = raw.strip_prefix(':') else {
            return Err(fail("a record must start with `:`".to_string()));
        };
        if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(fail(format!("`{raw}` is not hexadecimal")));
        }
        if digits.len() % 2 != 0 {
            return Err(fail(
                "a record must have an even number of hexadecimal digits".to_string(),
            ));
        }
        let record = (0..digits.len() / 2)
            .map(|i| u8::from_str_radix(&digits[2 * i..2 * i + 2], 16))
            .collect::<Result<Vec<u8>, _>>()
            .map_err(|_| fail(format!("`{raw}` is not hexadecimal")))?;
        if record.len() < 5 {
            return Err(fail("a record is at least 5 bytes long".to_string()));
        }
        let count = record[0] as usize;
        if record.len() != count + 5 {
            return Err(fail(format!(
                "the record says it has {count} data bytes, but it has {}",
                record.len() - 5
            )));
        }
        if record.iter().fold(0u8, |s, &b| s.wrapping_add(b)) != 0 {
            let given = record[record.len() - 1];
            let expected = record[..record.len() - 1]
                .iter()
                .fold(0u8, |s, &b| s.wrapping_add(b))
                .wrapping_neg();
            return Err(fail(format!(
                "the checksum is 0x{given:02x}, but the record's bytes need 0x{expected:02x}"
            )));
        }
        let address = u32::from(record[1]) << 8 | u32::from(record[2]);
        let data = &record[4..4 + count];
        match record[3] {
            0 => {
                for (i, &b) in data.iter().enumerate() {
                    let at = base + address + i as u32;
                    let slot = at as usize;
                    if slot >= size {
                        return Err(fail(format!(
                            "data at 0x{at:04x}, past the end of {memory} (0x{:04x}, {} KB)",
                            size - 1,
                            size / 1024
                        )));
                    }
                    if written[slot] {
                        return Err(fail(format!("the address 0x{at:04x} is written twice")));
                    }
                    written[slot] = true;
                    bytes[slot] = b;
                }
            }
            1 => ended = true,
            2 | 4 if count != 2 => {
                return Err(fail(format!(
                    "an extended-address record (type {:02}) has 2 data bytes",
                    record[3]
                )));
            }
            2 => base = (u32::from(data[0]) << 8 | u32::from(data[1])) << 4,
            4 => base = (u32::from(data[0]) << 8 | u32::from(data[1])) << 16,
            3 | 5 => {}
            kind => return Err(fail(format!("unknown record type {kind:02x}"))),
        }
    }
    if !ended {
        return Err(HexError {
            line: last.max(1),
            reason: "the file has no end-of-file record (`:00000001FF`)".to_string(),
        });
    }
    Ok(bytes)
}
