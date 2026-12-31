//! SPI1, the controller a program reaches its flash with, and the flash on it: a 4 MB NOR
//! flash. A command is done at once.

use std::sync::Arc;

/// The JEDEC identifier: 4 MB (the last byte is the size's logarithm).
pub const ID: [u8; 3] = [0xef, 0x40, 0x16];

/// Where a chip's SPI1 has its registers, in words; CMD and SPI_ADDR are its first two.
#[derive(Debug, PartialEq, Eq)]
pub struct Layout {
    user: usize,
    user2: usize,
    mosi_dlen: usize,
    miso_dlen: usize,
    rd_status: usize,
    w0: usize,
    /// How far up its register the address of a command described in SPI_USER starts.
    shift: u32,
    /// The register that says the state machine is idle, 0.
    idle: usize,
}

/// The ESP32's (TRM v5.3, chapter 7).
pub const ESP32: Layout = Layout {
    user: 7,
    user2: 9,
    mosi_dlen: 10,
    miso_dlen: 11,
    rd_status: 4,
    w0: 32,
    shift: 8,
    idle: 62,
};

/// The ESP32-C3's, which its TRM leaves out: ESP-IDF v5.5's `spi_mem_reg.h` and
/// `spimem_flash_ll.h` have it.
pub const ESP32C3: Layout = Layout {
    user: 6,
    user2: 8,
    mosi_dlen: 9,
    miso_dlen: 10,
    rd_status: 11,
    w0: 22,
    shift: 0,
    idle: 21,
};

/// A controller and its flash.
#[derive(Debug, Clone)]
pub struct Flash {
    layout: &'static Layout,
    registers: [u32; 64],
    status: u16,
}

impl Flash {
    /// The flash of a chip with this controller.
    pub fn new(layout: &'static Layout) -> Self {
        Flash {
            layout,
            registers: [0; 64],
            // Quad enable set.
            status: 0x0200,
        }
    }
}

/// The status register's write enable latch: programming and erasing need it, and clear it.
const WEL: u16 = 1 << 1;

const CMD: usize = 0;
const ADDR: usize = 1;

impl Flash {
    /// A register's value.
    pub fn load(&self, offset: u32) -> u32 {
        match offset / 4 {
            0 => 0,
            k if k as usize == self.layout.idle => 0,
            k => self.registers.get(k as usize).copied().unwrap_or(0),
        }
    }

    /// Writes a register: CMD's bits do commands to `flash`, the contents.
    pub fn store(&mut self, offset: u32, value: u32, flash: &mut Arc<Vec<u8>>) {
        if offset / 4 == CMD as u32 {
            self.command(value, flash);
        } else if let Some(r) = self.registers.get_mut(offset as usize / 4) {
            *r = value;
        }
    }

    fn data(&self, count: usize) -> Vec<u8> {
        let words = &self.registers[self.layout.w0..self.layout.w0 + 16];
        let bytes = words.iter().flat_map(|w| w.to_le_bytes());
        bytes.take(count).collect()
    }

    fn answer(&mut self, bytes: &[u8]) {
        for (k, part) in bytes.chunks(4).take(16).enumerate() {
            let mut word = [0; 4];
            word[..part.len()].copy_from_slice(part);
            self.registers[self.layout.w0 + k] = u32::from_le_bytes(word);
        }
    }

    fn erase(flash: &mut Arc<Vec<u8>>, at: usize, size: usize) {
        let at = at / size * size;
        let end = (at + size).min(flash.len());
        if at < end {
            Arc::make_mut(flash)[at..end].fill(0xff);
        }
    }

    fn program(flash: &mut Arc<Vec<u8>>, at: usize, data: &[u8]) {
        // Within its page of 256 bytes, and only from 1 to 0.
        let flash = Arc::make_mut(flash);
        for (k, b) in data.iter().enumerate() {
            let at = at / 256 * 256 + (at + k) % 256;
            if let Some(byte) = flash.get_mut(at) {
                *byte &= b;
            }
        }
    }

    fn command(&mut self, value: u32, flash: &mut Arc<Vec<u8>>) {
        let address = self.registers[ADDR];
        let at = (address & 0x00ff_ffff) as usize;
        let bit = |n: u32| value & 1 << n != 0;
        let changes = bit(25) || bit(24) || bit(23) || bit(22);
        if changes && self.status & WEL == 0 {
            return;
        }
        if bit(18) {
            self.user(flash);
        } else if bit(28) {
            // RDID.
            self.answer(&ID);
        } else if bit(30) {
            self.status |= WEL;
        } else if bit(29) {
            self.status &= !WEL;
        } else if bit(27) {
            // RDSR.
            self.registers[self.layout.rd_status] = u32::from(self.status) & 0xff;
        } else if bit(25) {
            // PP: the count is in the address's high byte.
            let data = self.data((address >> 24) as usize);
            Self::program(flash, at, &data);
        } else if bit(24) {
            Self::erase(flash, at, 0x1000);
        } else if bit(23) {
            Self::erase(flash, at, 0x1_0000);
        } else if bit(22) {
            let size = flash.len();
            Self::erase(flash, 0, size);
        } else if bit(31) {
            let count = (address >> 24) as usize;
            self.read(flash, at, count);
        }
        if changes {
            self.status &= !WEL;
        }
    }

    fn read(&mut self, flash: &Arc<Vec<u8>>, at: usize, count: usize) {
        let bytes: Vec<u8> = (at..at + count)
            .map(|k| flash.get(k).copied().unwrap_or(0xff))
            .collect();
        self.answer(&bytes);
    }

    /// A command the program describes in SPI_USER's registers.
    fn user(&mut self, flash: &mut Arc<Vec<u8>>) {
        let user = self.registers[self.layout.user];
        let command = if user >> 31 != 0 {
            self.registers[self.layout.user2] as u8
        } else {
            0
        };
        // The address goes out from the register's highest bit: 24 bits, then in the reads of
        // two and four lines the mode's (which this flash ignores).
        let at = if user & 1 << 30 != 0 {
            (self.registers[ADDR] >> self.layout.shift & 0x00ff_ffff) as usize
        } else {
            0
        };
        let changes = matches!(
            command,
            0x01 | 0x31 | 0x02 | 0x20 | 0x52 | 0xd8 | 0x60 | 0xc7
        );
        if changes && self.status & WEL == 0 {
            return;
        }
        // (W0 to W15 hold 64 bytes, whatever the length asked for.)
        let bytes = |register: usize| (self.registers[register] as usize / 8 + 1).min(64);
        let (answers, sends) = (bytes(self.layout.miso_dlen), bytes(self.layout.mosi_dlen));
        match command {
            0x03 | 0x0b | 0x3b | 0x6b | 0xbb | 0xeb => self.read(flash, at, answers),
            0x9f => self.answer(&ID),
            0x05 => self.answer(&[self.status as u8]),
            0x35 => self.answer(&[(self.status >> 8) as u8]),
            0x15 => self.answer(&[0]),
            0x01 => {
                let data = self.data(sends);
                self.status = u16::from(data.first().copied().unwrap_or(0))
                    | u16::from(data.get(1).copied().unwrap_or((self.status >> 8) as u8)) << 8;
            }
            0x31 => {
                let data = self.data(1);
                self.status = self.status & 0xff | u16::from(data[0]) << 8;
            }
            0x02 => {
                let data = self.data(sends);
                Self::program(flash, at, &data);
            }
            0x20 => Self::erase(flash, at, 0x1000),
            0x52 => Self::erase(flash, at, 0x8000),
            0xd8 => Self::erase(flash, at, 0x1_0000),
            0x60 | 0xc7 => {
                let size = flash.len();
                Self::erase(flash, 0, size);
            }
            0x06 => self.status |= WEL,
            0x04 => self.status &= !WEL,
            // Reset, sleep, wake: nothing to do. Others answer ones.
            0x66 | 0x99 | 0xab | 0xb9 => {}
            _ => self.answer(&vec![0xff; answers]),
        }
        if changes {
            self.status &= !WEL;
        }
    }
}

impl Flash {
    /// The identifier as the ROM keeps it.
    pub fn id() -> u32 {
        u32::from(ID[0]) << 16 | u32::from(ID[1]) << 8 | u32::from(ID[2])
    }
}
