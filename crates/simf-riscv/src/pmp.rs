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
    seen: Seen,
}

/// The bytes `[start, end)` where every access of one kind in one mode is allowed.
#[derive(Debug, Clone, Copy)]
struct Allowed {
    mode: Mode,
    start: u64,
    end: u64,
}

/// The last two such regions found, for reads, writes and fetches: a program's accesses
/// go to few regions, and walking the entries costs more than the access. It follows
/// from the entries, so it is no part of the state compared.
#[derive(Debug, Clone, Copy)]
struct Seen([[Allowed; 2]; 3]);

impl Default for Seen {
    fn default() -> Self {
        let none = Allowed {
            mode: Mode::User,
            start: 0,
            end: 0,
        };
        Seen([[none; 2]; 3])
    }
}

impl PartialEq for Seen {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for Seen {}

impl Pmp {
    pub(crate) fn new(entries: usize) -> Self {
        assert!(entries <= 16, "at most 16 PMP entries");
        Self {
            entries,
            cfg: [0; 16],
            addr: [0; 16],
            seen: Seen::default(),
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
        self.seen = Seen::default();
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
        self.seen = Seen::default();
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
    #[inline(always)]
    pub(crate) fn allows(&mut self, mode: Mode, address: u32, len: u32, access: Access) -> bool {
        let lo = u64::from(address);
        let hi = lo + u64::from(len);
        let seen = &self.seen.0[access as usize];
        if seen
            .iter()
            .any(|s| s.start <= lo && hi <= s.end && s.mode == mode)
        {
            return true;
        }
        self.look(mode, address, len, access)
    }

    /// [`Pmp::allows`] from the entries; an access allowed is remembered with the bytes
    /// around it that the same entry decides.
    #[cold]
    fn look(&mut self, mode: Mode, address: u32, len: u32, access: Access) -> bool {
        if !self.decide(mode, address, len, access) {
            return false;
        }
        let lo = u64::from(address);
        let hi = lo + u64::from(len);
        let (mut start, mut end) = (0, u64::MAX);
        for n in 0..self.entries {
            let Some((a, b)) = self.range(n) else {
                continue;
            };
            if a <= lo && hi <= b {
                // The entry that decides, up to where an earlier one does.
                (start, end) = (start.max(a), end.min(b));
                break;
            }
            if b <= lo {
                start = start.max(b);
            } else {
                end = end.min(a);
            }
        }
        let seen = &mut self.seen.0[access as usize];
        *seen = [Allowed { mode, start, end }, seen[0]];
        true
    }

    /// [`Pmp::allows`], from the entries alone.
    pub(crate) fn decide(&self, mode: Mode, address: u32, len: u32, access: Access) -> bool {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_remembered_agrees_with_the_entries() {
        // Random entries over 256 bytes, many of them overlapping, changed as it goes.
        let mut x = 0x9E37_79B9_7F4A_7C15u64;
        let mut random = |n: u64| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 20) % n
        };
        let mut allowed = 0;
        for _ in 0..200 {
            let mut pmp = Pmp::new(16);
            for _ in 0..2000 {
                match random(40) {
                    0 => {
                        // Locked now and then: it stays for this PMP's life.
                        let lock = if random(20) == 0 { 0x80 } else { 0 };
                        let byte = random(32) as u32 | lock;
                        let k = random(4) as u32;
                        let i = random(4) as usize;
                        let old = pmp.cfg_word(i) & !(0xff << (8 * k));
                        pmp.set_cfg_word(i, old | byte << (8 * k));
                    }
                    1 => pmp.set_addr(random(16) as usize, random(64) as u32),
                    _ => {}
                }
                let mode = if random(2) == 0 {
                    Mode::Machine
                } else {
                    Mode::User
                };
                let access = [Access::Read, Access::Write, Access::Execute][random(3) as usize];
                let len = [1, 2, 4][random(3) as usize];
                let address = random(260) as u32;
                let got = pmp.allows(mode, address, len, access);
                assert_eq!(got, pmp.decide(mode, address, len, access));
                allowed += u32::from(got);
            }
        }
        assert!((100_000..350_000).contains(&allowed), "{allowed} allowed");
    }
}
