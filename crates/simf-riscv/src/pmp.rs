//! Physical memory protection (Privileged Architecture, "Physical Memory Protection"):
//! up to 16 entries of 4-byte granularity, OFF, TOR, NA4 and NAPOT regions, the lock bit.
//!
//! The lowest-numbered entry that matches every byte of an access decides it, as the
//! specification says. The ESP32-C3's TRM (v1.4 §1.8) says instead that its PMP has no
//! priority and grants an access "if it matches at least one of enabled PMP entries",
//! and that overlapping regions are "not supported": the two agree whenever regions do
//! not overlap.

use crate::hart::Mode;

/// The permission an access needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Access {
    Read,
    Write,
    Execute,
}

const R: u8 = 1;
const W: u8 = 2;
const X: u8 = 4;
const LOCK: u8 = 0x80;
/// The A field.
const A: u8 = 3 << 3;
const TOR: u8 = 1 << 3;
const NA4: u8 = 2 << 3;
const NAPOT: u8 = 3 << 3;
/// R, W, X, A and L: bits 6:5 are reserved and read zero.
const CFG_MASK: u8 = 0x9f;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Pmp {
    entries: usize,
    cfg: [u8; 16],
    addr: [u32; 16],
}

impl Pmp {
    pub(crate) fn new(entries: usize) -> Self {
        assert!(entries <= 16, "at most 16 PMP entries");
        Self {
            entries,
            cfg: [0; 16],
            addr: [0; 16],
        }
    }

    /// pmpcfg`i` (0 to 3): the configuration bytes of entries 4i to 4i+3.
    pub(crate) fn cfg_word(&self, i: usize) -> u32 {
        u32::from_le_bytes([
            self.cfg[4 * i],
            self.cfg[4 * i + 1],
            self.cfg[4 * i + 2],
            self.cfg[4 * i + 3],
        ])
    }

    pub(crate) fn set_cfg_word(&mut self, i: usize, value: u32) {
        for (k, byte) in value.to_le_bytes().into_iter().enumerate() {
            let n = 4 * i + k;
            if n < self.entries && self.cfg[n] & LOCK == 0 {
                let mut cfg = byte & CFG_MASK;
                // R = 0 with W = 1 is reserved (R, W, X are one WARL field): written as
                // no permission, A and L kept, a legal value; the ESP32-C3's TRM is
                // silent.
                if cfg & (R | W) == W {
                    cfg &= !(R | W | X);
                }
                self.cfg[n] = cfg;
            }
        }
    }

    pub(crate) fn addr(&self, n: usize) -> u32 {
        self.addr[n]
    }

    /// Writes pmpaddr`n`, unless its entry is locked, or the next entry is a locked TOR
    /// region (whose bottom it is).
    pub(crate) fn set_addr(&mut self, n: usize, value: u32) {
        if n >= self.entries || self.cfg[n] & LOCK != 0 {
            return;
        }
        if n + 1 < self.entries && self.cfg[n + 1] & LOCK != 0 && self.cfg[n + 1] & A == TOR {
            return;
        }
        self.addr[n] = value;
    }

    /// The bytes entry `n` covers, `[lo, hi)` in 34-bit physical addresses, if enabled.
    fn range(&self, n: usize) -> Option<(u64, u64)> {
        let a = u64::from(self.addr[n]);
        match self.cfg[n] & A {
            TOR => {
                let lo = if n == 0 {
                    0
                } else {
                    u64::from(self.addr[n - 1]) << 2
                };
                // pmpaddr[i-1] ≥ pmpaddr[i]: the region is empty and matches nothing.
                (lo < a << 2).then_some((lo, a << 2))
            }
            NA4 => Some((a << 2, (a << 2) + 4)),
            NAPOT => {
                // yyyy…y0 followed by t ones: 2^(t+3) bytes.
                let t = self.addr[n].trailing_ones();
                let size = 8u64 << t;
                let base = (a << 2) & !(size - 1);
                Some((base, base + size))
            }
            _ => None,
        }
    }

    /// Whether `mode` may make this access of `len` bytes at `address`.
    pub(crate) fn allows(&self, mode: Mode, address: u32, len: u32, access: Access) -> bool {
        let lo = u64::from(address);
        let hi = lo + u64::from(len);
        for n in 0..self.entries {
            let Some((start, end)) = self.range(n) else {
                continue;
            };
            if hi <= start || lo >= end {
                continue;
            }
            // Some bytes match: unless all do, the access fails.
            if lo < start || hi > end {
                return false;
            }
            let cfg = self.cfg[n];
            if mode == Mode::Machine && cfg & LOCK == 0 {
                return true;
            }
            let need = match access {
                Access::Read => R,
                Access::Write => W,
                Access::Execute => X,
            };
            return cfg & need != 0;
        }
        mode == Mode::Machine || self.entries == 0
    }
}
