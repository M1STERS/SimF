//! The trigger module (RISC-V External Debug Support 0.13.2, "Trigger Module"), as the
//! ESP32-C3 has it (TRM v1.4 §1.7): up to 8 triggers, each an address-match trigger
//! (mcontrol, type 2) on execute, load or store, matching one byte exactly or a NAPOT
//! region, whose action is a breakpoint exception. tcontrol's mte switches them off in
//! machine mode, and a trap saves and clears it, so a trap handler is not re-triggered.

use crate::hart::Mode;

/// The most triggers: tselect is 3 bits wide (TRM Register 1.22).
pub(crate) const MAX: usize = 8;

/// tdata1's read-only part: type 2 (mcontrol) in bits 31:28, and bits 26:21, which read
/// 0x1f (TRM Register 1.23: "data" resets to 0x3e00000, of which only the mcontrol fields
/// below are writable). dmode (bit 27) reads 0: only debug mode could set it.
const FIXED: u32 = 2 << 28 | 0x1f << 21;
const HIT: u32 = 1 << 20;
const MATCH_SHIFT: u32 = 7;
const M: u32 = 1 << 6;
const U: u32 = 1 << 3;
const EXECUTE: u32 = 1 << 2;
const STORE: u32 = 1 << 1;
const LOAD: u32 = 1 << 0;
/// The writable mcontrol bits besides match: hit, m, u, execute, store, load. action
/// (bits 15:12) stays 0, a breakpoint exception: 1 (debug mode) needs dmode, and the TRM
/// sets an invalid value to 0.
const WRITABLE: u32 = HIT | M | U | EXECUTE | STORE | LOAD;

/// tcontrol's bits (TRM Register 1.25).
const MTE: u32 = 1 << 3;
const MPTE: u32 = 1 << 7;

/// What an access does, for the trigger's execute, store and load bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Execute,
    Load,
    Store,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Unit {
    /// mcontrol's writable bits and the match field.
    control: u32,
    /// maddress.
    tdata2: u32,
}

impl Unit {
    /// Whether the bytes `[lo, lo + len)` match maddress: exactly one of them (match 0)
    /// or any of them in the NAPOT region (match 1). In a NAPOT maddress the lowest 0 bit
    /// at index t gives a region of 2^(t+1) bytes (TRM Table 1.7-1).
    fn matches(&self, lo: u32, len: u32) -> bool {
        let lo = u64::from(lo);
        let hi = lo + u64::from(len);
        let (start, end) = if self.control >> MATCH_SHIFT & 0xf == 0 {
            let a = u64::from(self.tdata2);
            (a, a + 1)
        } else {
            // At most 2^31 bytes: maskmax reads 0x1f (TRM v1.4 Table 1.7-1 ends there).
            let size = 2u64 << self.tdata2.trailing_ones().min(30);
            let start = u64::from(self.tdata2) & !(size - 1);
            (start, start + size)
        };
        lo < end && start < hi
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Triggers {
    count: usize,
    select: usize,
    units: [Unit; MAX],
    /// The units that may fire on something are among the first so many.
    armed: usize,
    tcontrol: u32,
}

impl Triggers {
    pub(crate) fn new(count: usize) -> Self {
        assert!(count <= MAX, "at most {MAX} triggers");
        Self {
            count,
            select: 0,
            units: [Unit::default(); MAX],
            armed: 0,
            tcontrol: 0,
        }
    }

    /// Whether the core has the trigger CSRs (tselect, tdata1, tdata2, tcontrol).
    pub(crate) fn present(&self) -> bool {
        self.count > 0
    }

    pub(crate) fn tselect(&self) -> u32 {
        self.select as u32
    }

    /// A larger index than the last trigger's is clipped to it (TRM Register 1.22).
    pub(crate) fn set_tselect(&mut self, v: u32) {
        self.select = (v as usize).min(self.count - 1);
    }

    pub(crate) fn tdata1(&self) -> u32 {
        FIXED | self.units[self.select].control
    }

    /// match above 1 is clipped to 1 (NAPOT), "the largest possible value" (TRM
    /// Register 1.26).
    pub(crate) fn set_tdata1(&mut self, v: u32) {
        let mode = (v >> MATCH_SHIFT & 0xf).min(1);
        self.units[self.select].control = v & WRITABLE | mode << MATCH_SHIFT;
        self.armed = self
            .units
            .iter()
            .rposition(|u| u.control & (EXECUTE | STORE | LOAD) != 0)
            .map_or(0, |last| last + 1);
    }

    pub(crate) fn tdata2(&self) -> u32 {
        self.units[self.select].tdata2
    }

    pub(crate) fn set_tdata2(&mut self, v: u32) {
        self.units[self.select].tdata2 = v;
    }

    pub(crate) fn tcontrol(&self) -> u32 {
        self.tcontrol
    }

    pub(crate) fn set_tcontrol(&mut self, v: u32) {
        self.tcontrol = v & (MTE | MPTE);
    }

    /// A trap into machine mode: mpte gets mte, and mte is cleared (TRM §1.7.3).
    pub(crate) fn enter_trap(&mut self) {
        let mte = self.tcontrol & MTE != 0;
        self.tcontrol = if mte { MPTE } else { 0 };
    }

    /// mret: mte gets mpte; mpte stays (Debug Support 0.13.2, tcontrol).
    pub(crate) fn mret(&mut self) {
        if self.tcontrol & MPTE != 0 {
            self.tcontrol |= MTE;
        } else {
            self.tcontrol &= !MTE;
        }
    }

    /// Whether some trigger could fire on an instruction's address in `mode`.
    pub(crate) fn watch_execution(&self, mode: Mode) -> bool {
        let enabled = match mode {
            Mode::Machine if self.tcontrol & MTE == 0 => return false,
            Mode::Machine => M,
            Mode::User => U,
        };
        self.units[..self.armed]
            .iter()
            .any(|u| u.control & enabled != 0 && u.control & EXECUTE != 0)
    }

    /// Whether an access of `kind` to `[address, address + len)` in `mode` fires a
    /// trigger; the triggers that fire get their hit bit. In machine mode a trigger needs
    /// m and tcontrol.mte, in user mode u.
    #[inline]
    pub(crate) fn fire(&mut self, mode: Mode, kind: Kind, address: u32, len: u32) -> bool {
        let enabled = match mode {
            Mode::Machine if self.tcontrol & MTE == 0 => return false,
            Mode::Machine => M,
            Mode::User => U,
        };
        let bit = match kind {
            Kind::Execute => EXECUTE,
            Kind::Load => LOAD,
            Kind::Store => STORE,
        };
        let mut fired = false;
        for unit in &mut self.units[..self.armed] {
            if unit.control & enabled != 0 && unit.control & bit != 0 && unit.matches(address, len)
            {
                unit.control |= HIT;
                fired = true;
            }
        }
        fired
    }
}
