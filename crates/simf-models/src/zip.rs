//! Reading ZIP archives: as much of the format as vendors' downloads use (files stored or
//! deflated), from the published specification (PKWARE's APPNOTE.TXT 6.3.10, sections 4.3
//! and 4.4). Everything is checked against the archive's bounds, since it may be damaged or
//! made to harm.

use std::io::Read;

use flate2::Crc;
use flate2::read::DeflateDecoder;

/// Why an archive cannot be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ZipError {
    /// It is cut short or its tables make no sense: what is wrong.
    Damaged(&'static str),
    /// It uses the format for very large archives, or several disks.
    Zip64,
    /// The file `.0` of it needs a password.
    Encrypted(String),
    /// The file `.0` of it is packed in a way SimF does not know, `.1`.
    Method(String, u16),
    /// The file `.0` of it does not have the contents it was packed with.
    Checksum(String),
    /// The file `.0` of it unpacks to more than the limit.
    TooLarge(String),
}

/// A file of an archive.
#[derive(Debug, Clone)]
pub(crate) struct Entry {
    /// As the archive names it, with its folders: only to be shown.
    pub name: String,
    flags: u16,
    method: u16,
    crc: u32,
    packed: usize,
    /// Its size, unpacked.
    pub size: u64,
    /// Where its local header is.
    at: usize,
}

const END: &[u8] = b"PK\x05\x06";
const END_SIZE: usize = 22;
const CENTRAL: &[u8] = b"PK\x01\x02";
const CENTRAL_SIZE: usize = 46;
const LOCAL: &[u8] = b"PK\x03\x04";
const LOCAL_SIZE: usize = 30;
const LOCATOR_64: &[u8] = b"PK\x06\x07";
const LOCATOR_64_SIZE: usize = 20;

/// Whether `bytes` begin as an archive does.
pub(crate) fn is_zip(bytes: &[u8]) -> bool {
    bytes.starts_with(LOCAL) || bytes.starts_with(END)
}

fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

/// The `size` bytes of `bytes` at `at`.
fn slice(bytes: &[u8], at: usize, size: usize) -> Option<&[u8]> {
    bytes.get(at..at.checked_add(size)?)
}

/// The files of the archive `bytes`, without its folders.
pub(crate) fn entries(bytes: &[u8]) -> Result<Vec<Entry>, ZipError> {
    // The end record is last, before a comment of up to 65535 bytes.
    let last = bytes
        .len()
        .checked_sub(END_SIZE)
        .ok_or(ZipError::Damaged("it is cut short"))?;
    let end = (last.saturating_sub(0xFFFF)..=last)
        .rev()
        .find(|&at| {
            bytes[at..].starts_with(END)
                && at + END_SIZE + usize::from(u16_at(bytes, at + 20)) == bytes.len()
        })
        .ok_or(ZipError::Damaged("it is cut short, or is not whole"))?;
    let large = end
        .checked_sub(LOCATOR_64_SIZE)
        .is_some_and(|at| bytes[at..].starts_with(LOCATOR_64));
    let count = u16_at(bytes, end + 10);
    let size = u32_at(bytes, end + 12);
    let start = u32_at(bytes, end + 16);
    if large || count == u16::MAX || size == u32::MAX || start == u32::MAX {
        return Err(ZipError::Zip64);
    }
    // Which disk this is, the one the list starts on, and the files of it on this one.
    if u16_at(bytes, end + 4) != 0 || u16_at(bytes, end + 6) != 0 || u16_at(bytes, end + 8) != count
    {
        return Err(ZipError::Damaged("it is one part of several"));
    }
    let list = slice(bytes, start as usize, size as usize)
        .filter(|_| start as usize + size as usize <= end)
        .ok_or(ZipError::Damaged("its list of files is outside it"))?;

    let mut found = Vec::new();
    let mut at = 0;
    for _ in 0..count {
        let header = slice(list, at, CENTRAL_SIZE)
            .filter(|h| h.starts_with(CENTRAL))
            .ok_or(ZipError::Damaged("its list of files is not whole"))?;
        let lengths = [28, 30, 32].map(|k| usize::from(u16_at(header, k)));
        let name = slice(list, at + CENTRAL_SIZE, lengths[0])
            .ok_or(ZipError::Damaged("its list of files is not whole"))?;
        at += CENTRAL_SIZE + lengths.iter().sum::<usize>();
        let (packed, size, start) = (u32_at(header, 20), u32_at(header, 24), u32_at(header, 42));
        if [packed, size, start].contains(&u32::MAX) {
            return Err(ZipError::Zip64);
        }
        let name = String::from_utf8_lossy(name).into_owned();
        if name.ends_with(['/', '\\']) {
            continue;
        }
        found.push(Entry {
            name,
            flags: u16_at(header, 8),
            method: u16_at(header, 10),
            crc: u32_at(header, 16),
            packed: packed as usize,
            size: u64::from(size),
            at: start as usize,
        });
    }
    Ok(found)
}

/// The contents of the file `entry` of the archive `bytes`, of at most `limit` bytes.
pub(crate) fn unpack(bytes: &[u8], entry: &Entry, limit: u64) -> Result<Vec<u8>, ZipError> {
    if entry.flags & 1 != 0 {
        return Err(ZipError::Encrypted(entry.name.clone()));
    }
    if entry.size > limit {
        return Err(ZipError::TooLarge(entry.name.clone()));
    }
    let header = slice(bytes, entry.at, LOCAL_SIZE)
        .filter(|h| h.starts_with(LOCAL))
        .ok_or(ZipError::Damaged("a file is not where its list says"))?;
    let skipped = usize::from(u16_at(header, 26)) + usize::from(u16_at(header, 28));
    let packed = slice(bytes, entry.at + LOCAL_SIZE + skipped, entry.packed)
        .ok_or(ZipError::Damaged("a file of it is cut short"))?;
    let contents = match entry.method {
        0 => packed.to_vec(),
        8 => {
            // One byte more than it says it has is enough to know that it lied.
            let mut contents = Vec::new();
            DeflateDecoder::new(packed)
                .take(entry.size + 1)
                .read_to_end(&mut contents)
                .map_err(|_| ZipError::Damaged("a file of it does not unpack"))?;
            contents
        }
        other => return Err(ZipError::Method(entry.name.clone(), other)),
    };
    if contents.len() as u64 != entry.size {
        return Err(ZipError::Damaged(
            "a file of it has another size than its list says",
        ));
    }
    let mut crc = Crc::new();
    crc.update(&contents);
    if crc.sum() != entry.crc {
        return Err(ZipError::Checksum(entry.name.clone()));
    }
    Ok(contents)
}
