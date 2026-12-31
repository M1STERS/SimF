//! What programs for Espressif's chips need whatever the chip: the image in the flash, the
//! flash itself ([`flash`]), and what several ROM functions compute.

pub mod flash;

/// Where the partition table is in the flash (ESP-IDF's default).
const PARTITIONS: usize = 0x8000;

/// One part of a program's image: where the bootloader puts it, and where it is in the flash.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Part {
    /// Its address in the chip's memory.
    pub address: u32,
    /// Its place in the flash.
    pub at: usize,
    /// Its bytes.
    pub size: usize,
}

fn word(flash: &[u8], at: usize) -> Option<u32> {
    let bytes = flash.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes(bytes.try_into().ok()?))
}

/// The program in a flash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    /// Where it starts.
    pub entry: u32,
    /// Its parts.
    pub parts: Vec<Part>,
}

impl Image {
    /// The program the bootloader starts from this flash: the image of the first application
    /// partition. Its entry point and its parts.
    ///
    /// The partition table has entries of 32 bytes, each with 0x50AA first, then its type (0:
    /// an application), its subtype, its offset and its size (ESP-IDF v5.5, "Partition
    /// Tables"). An image has a header of 24 bytes, then each part's address, size and bytes
    /// ("App Image Format").
    pub fn find(flash: &[u8], chip_id: u16, chip_name: &str) -> Result<Image, String> {
        let base = (0..95)
            .map(|k| PARTITIONS + 32 * k)
            .take_while(|&at| flash.get(at..at + 2) == Some(&[0xaa, 0x50]))
            .find(|&at| flash[at + 2] == 0)
            .and_then(|at| word(flash, at + 4))
            .ok_or_else(|| {
                String::from(
                    "no application in its partition table (at 0x8000): SimF needs the whole \
                     flash, the bootloader, the partitions and the program in one file, as the \
                     `.merged.bin` that arduino-cli writes",
                )
            })? as usize;
        let header = flash
            .get(base..base + 24)
            .filter(|h| h[0] == 0xe9)
            .ok_or_else(|| format!("no program at 0x{base:x}, its application partition"))?;
        // esp_chip_id_t.
        let chip = u16::from_le_bytes([header[12], header[13]]);
        if chip != chip_id {
            return Err(format!(
                "the program is for another chip of Espressif's (its image names chip {chip}; the \
                 {chip_name} is {chip_id}): compile it for an {chip_name} board"
            ));
        }
        let entry = u32::from_le_bytes([header[4], header[5], header[6], header[7]]);
        let mut at = base + 24;
        let mut parts = Vec::new();
        for k in 0..header[1] {
            let cut = || format!("the program's part {k} goes past the flash's end");
            let address = word(flash, at).ok_or_else(cut)?;
            let size = word(flash, at + 4).ok_or_else(cut)? as usize;
            at += 8;
            let end = at.checked_add(size).filter(|&e| e <= flash.len());
            let end = end.ok_or_else(cut)?;
            parts.push(Part { address, at, size });
            at = end;
        }
        Ok(Image { entry, parts })
    }
}

/// `ets_printf`'s text: %d, %i, %u, %x, %X, %p, %c, %s and %%, with a width, 0 and -.
/// The arguments are the call's from its first on, the format's address; bytes of memory
/// come from `byte`. An address without memory is the error.
pub fn printf(arg: impl Fn(u32) -> u32, byte: impl Fn(u32) -> Option<u8>) -> Result<Vec<u8>, u32> {
    let string = |mut at: u32, most: usize| {
        let mut out = Vec::new();
        while out.len() < most {
            match byte(at) {
                Some(0) => break,
                Some(b) => out.push(b),
                None => return Err(at),
            }
            at = at.wrapping_add(1);
        }
        Ok(out)
    };
    let format = string(arg(0), 4096)?;
    let mut out = Vec::new();
    let mut next = 1;
    let mut chars = format.into_iter().peekable();
    while let Some(c) = chars.next() {
        if c != b'%' {
            out.push(c);
            continue;
        }
        let (mut left, mut zero, mut width, mut wide) = (false, false, 0usize, 0);
        let mut precision: Option<usize> = None;
        let done = loop {
            let Some(c) = chars.next() else { break None };
            match c {
                b'-' => left = true,
                b'0' if width == 0 && precision.is_none() => zero = true,
                b'0'..=b'9' => {
                    let digit = usize::from(c - b'0');
                    match &mut precision {
                        // (No line is longer; a program that crashes may ask for more.)
                        Some(p) => *p = (*p * 10 + digit).min(4096),
                        None => width = (width * 10 + digit).min(4096),
                    }
                }
                b'.' => precision = Some(0),
                b'l' => wide += 1,
                b'h' | b'z' | b'+' | b' ' | b'#' => {}
                _ => break Some(c),
            }
        };
        let mut take = || {
            if wide > 1 {
                // A 64-bit argument starts at an even register.
                next += next % 2;
                next += 2;
                u64::from(arg(next - 2)) | u64::from(arg(next - 1)) << 32
            } else {
                next += 1;
                arg(next - 1).into()
            }
        };
        let text = match done {
            Some(b'd' | b'i') => {
                let v = take();
                let v = if wide > 1 {
                    v as i64
                } else {
                    i64::from(v as i32)
                };
                v.to_string().into_bytes()
            }
            Some(b'u') => take().to_string().into_bytes(),
            Some(b'x') => format!("{:x}", take()).into_bytes(),
            Some(b'X') => format!("{:X}", take()).into_bytes(),
            Some(b'p') => format!("0x{:x}", take()).into_bytes(),
            Some(b'c') => vec![take() as u8],
            Some(b's') => string(take() as u32, precision.unwrap_or(4096))?,
            Some(b'%') => vec![b'%'],
            Some(other) => vec![b'%', other],
            None => Vec::new(),
        };
        let pad = width.saturating_sub(text.len());
        if left {
            out.extend(text);
            out.extend(std::iter::repeat_n(b' ', pad));
        } else {
            out.extend(std::iter::repeat_n(if zero { b'0' } else { b' ' }, pad));
            out.extend(text);
        }
    }
    Ok(out)
}

/// The CRC-8 of the eFuses' MAC address: polynomial 0x31, its bits reversed.
pub fn crc8(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0, |crc, b| {
        (0..8).fold(
            crc ^ b,
            |c, _| if c & 1 != 0 { c >> 1 ^ 0x8c } else { c >> 1 },
        )
    })
}

/// The ROM's `crc32_le`: the usual reflected CRC-32, inverted before and after.
pub fn crc32(crc: u32, bytes: &[u8]) -> u32 {
    !bytes.iter().fold(!crc, |crc, b| {
        (0..8).fold(crc ^ u32::from(*b), |c, _| {
            if c & 1 != 0 {
                c >> 1 ^ 0xedb8_8320
            } else {
                c >> 1
            }
        })
    })
}

/// MD5 (RFC 1321), its state as the ROM's MD5Context holds it: the digest so far, the
/// count of bits, the block being filled.
#[derive(Debug, Clone)]
pub struct Md5 {
    state: [u32; 4],
    bits: u64,
    block: [u8; 64],
}

impl Default for Md5 {
    fn default() -> Self {
        Md5 {
            state: [0x6745_2301, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476],
            bits: 0,
            block: [0; 64],
        }
    }
}

impl Md5 {
    /// The state in the 88 bytes of a context.
    pub fn from_bytes(bytes: &[u8; 88]) -> Self {
        let word = |k: usize| u32::from_le_bytes(std::array::from_fn(|n| bytes[4 * k + n]));
        Md5 {
            state: std::array::from_fn(word),
            bits: u64::from(word(4)) | u64::from(word(5)) << 32,
            block: std::array::from_fn(|k| bytes[24 + k]),
        }
    }

    /// Its context's bytes.
    pub fn bytes(&self) -> Vec<u8> {
        let mut out: Vec<u8> = self.state.iter().flat_map(|w| w.to_le_bytes()).collect();
        out.extend(self.bits.to_le_bytes());
        out.extend(self.block);
        out
    }

    /// Takes more of the message.
    pub fn update(&mut self, bytes: &[u8]) {
        for &b in bytes {
            let at = (self.bits / 8 % 64) as usize;
            self.block[at] = b;
            self.bits = self.bits.wrapping_add(8);
            if at == 63 {
                self.compress();
            }
        }
    }

    /// The digest of the message up to here.
    pub fn finish(&mut self) -> [u8; 16] {
        let bits = self.bits;
        self.update(&[0x80]);
        while self.bits / 8 % 64 != 56 {
            self.update(&[0]);
        }
        self.update(&bits.to_le_bytes());
        let mut out = [0; 16];
        for (part, w) in out.chunks_mut(4).zip(self.state) {
            part.copy_from_slice(&w.to_le_bytes());
        }
        out
    }

    fn compress(&mut self) {
        const SHIFTS: [[u32; 4]; 4] = [
            [7, 12, 17, 22],
            [5, 9, 14, 20],
            [4, 11, 16, 23],
            [6, 10, 15, 21],
        ];
        let m: [u32; 16] = std::array::from_fn(|k| {
            u32::from_le_bytes(std::array::from_fn(|n| self.block[4 * k + n]))
        });
        let [mut a, mut b, mut c, mut d] = self.state;
        for k in 0..64usize {
            let (f, g) = match k / 16 {
                0 => (b & c | !b & d, k),
                1 => (d & b | !d & c, (5 * k + 1) % 16),
                2 => (b ^ c ^ d, (3 * k + 5) % 16),
                _ => (c ^ (b | !d), 7 * k % 16),
            };
            // floor(2^32 · |sin(k + 1)|).
            let constant = ((k as f64 + 1.0).sin().abs() * 4_294_967_296.0) as u32;
            let sum = a.wrapping_add(f).wrapping_add(constant).wrapping_add(m[g]);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(sum.rotate_left(SHIFTS[k / 16][k % 4]));
        }
        for (s, v) in self.state.iter_mut().zip([a, b, c, d]) {
            *s = s.wrapping_add(v);
        }
    }
}
