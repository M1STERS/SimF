//! A plain RAM bus: for the core's tests.

use std::convert::Infallible;

use crate::bus::{Bus, Fault, Width};

/// Bytes of RAM from a base address; anything outside them is an access fault.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ram {
    base: u32,
    bytes: Vec<u8>,
}

impl Ram {
    /// `size` bytes of zeros at `base`.
    pub fn new(base: u32, size: usize) -> Self {
        assert!(
            u64::from(base) + size as u64 <= 1 << 32,
            "RAM past the 32-bit address space"
        );
        Self {
            base,
            bytes: vec![0; size],
        }
    }

    /// The first address.
    pub fn base(&self) -> u32 {
        self.base
    }

    /// All its bytes, from [`Ram::base`].
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// All its bytes, from [`Ram::base`], to change.
    pub fn bytes_mut(&mut self) -> &mut [u8] {
        &mut self.bytes
    }

    /// Copies `data` to `address`.
    ///
    /// # Panics
    ///
    /// If `data` does not fit inside the RAM there.
    pub fn write(&mut self, address: u32, data: &[u8]) {
        let at = self.offset(address, data.len() as u32).unwrap_or_else(|| {
            panic!(
                "{} bytes at 0x{address:08x} lie outside the RAM",
                data.len()
            )
        });
        self.bytes[at..at + data.len()].copy_from_slice(data);
    }

    /// The offset of `len` bytes at `address`, if they all lie inside.
    fn offset(&self, address: u32, len: u32) -> Option<usize> {
        let at = u64::from(address).checked_sub(u64::from(self.base))?;
        (at + u64::from(len) <= self.bytes.len() as u64).then_some(at as usize)
    }

    fn read(&self, address: u32, len: u32) -> Option<u32> {
        let at = self.offset(address, len)?;
        Some(
            self.bytes[at..at + len as usize]
                .iter()
                .rev()
                .fold(0, |v, b| v << 8 | u32::from(*b)),
        )
    }
}

impl Bus for Ram {
    type Error = Infallible;

    fn fetch(&mut self, address: u32) -> Result<u16, Fault<Infallible>> {
        self.read(address, 2).map(|v| v as u16).ok_or(Fault::Access)
    }

    fn load(&mut self, address: u32, width: Width) -> Result<u32, Fault<Infallible>> {
        self.read(address, width.bytes()).ok_or(Fault::Access)
    }

    fn store(&mut self, address: u32, width: Width, value: u32) -> Result<(), Fault<Infallible>> {
        let len = width.bytes();
        let at = self.offset(address, len).ok_or(Fault::Access)?;
        self.bytes[at..at + len as usize].copy_from_slice(&value.to_le_bytes()[..len as usize]);
        Ok(())
    }
}
