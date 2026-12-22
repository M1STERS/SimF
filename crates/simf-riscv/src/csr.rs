//! The machine CSRs the core has, their addresses, and which of their bits are writable.
//!
//! The set is the ESP32-C3's (TRM v1.4 §1.4, "Configuration and Status Registers"): the
//! machine information registers, mstatus, misa, mtvec, mscratch, mepc, mcause, mtval
//! and the PMP registers. It has no mie, mip, counters (mcycle, minstret: the C3 has
//! custom performance counters instead) or supervisor CSRs; a chip adds its own through
//! [`Bus::has_csr`](crate::Bus::has_csr). [`MachineCsrs::Standard`] adds the standard
//! machine CSRs the C3 lacks: mie, mip, mcounteren, mcountinhibit, mhpmevent3–31,
//! mcycle, minstret, mhpmcounter3–31 and the counters' high halves, and mstatus.MPRV
//! with user mode.

use crate::hart::{Hart, MachineCsrs, Mode, TrapVector};

/// `mstatus`
pub const MSTATUS: u16 = 0x300;
/// `misa`
pub const MISA: u16 = 0x301;
/// `mtvec`
pub const MTVEC: u16 = 0x305;
/// `mscratch`
pub const MSCRATCH: u16 = 0x340;
/// `mepc`
pub const MEPC: u16 = 0x341;
/// `mcause`
pub const MCAUSE: u16 = 0x342;
/// `mtval`
pub const MTVAL: u16 = 0x343;
/// `pmpcfg0`; `pmpcfg1` to `pmpcfg3` follow.
pub const PMPCFG0: u16 = 0x3a0;
/// `pmpaddr0`; `pmpaddr1` to `pmpaddr15` follow.
pub const PMPADDR0: u16 = 0x3b0;
/// `mvendorid`
pub const MVENDORID: u16 = 0xf11;
/// `marchid`
pub const MARCHID: u16 = 0xf12;
/// `mimpid`
pub const MIMPID: u16 = 0xf13;
/// `mhartid`
pub const MHARTID: u16 = 0xf14;
/// tselect: which trigger tdata1 and tdata2 show (Debug Support 0.13.2; ESP32-C3 TRM v1.4
/// Register 1.22). The trigger CSRs exist when [`Config::triggers`](crate::Config) is
/// not 0.
pub const TSELECT: u16 = 0x7a0;
/// tdata1: the selected trigger's mcontrol (TRM Register 1.23, 1.26).
pub const TDATA1: u16 = 0x7a1;
/// tdata2: the selected trigger's address, maddress (TRM Register 1.24).
pub const TDATA2: u16 = 0x7a2;
/// tcontrol: mte and mpte (TRM Register 1.25).
pub const TCONTROL: u16 = 0x7a5;

/// `mie` ([`MachineCsrs::Standard`]).
pub const MIE: u16 = 0x304;
/// `mcounteren` ([`MachineCsrs::Standard`], with user mode).
pub const MCOUNTEREN: u16 = 0x306;
/// `mcountinhibit` ([`MachineCsrs::Standard`]).
pub const MCOUNTINHIBIT: u16 = 0x320;
/// `mhpmevent3`; `mhpmevent4` to `mhpmevent31` follow ([`MachineCsrs::Standard`]).
pub const MHPMEVENT3: u16 = 0x323;
/// `mip` ([`MachineCsrs::Standard`]).
pub const MIP: u16 = 0x344;
/// `mcycle` ([`MachineCsrs::Standard`]).
pub const MCYCLE: u16 = 0xb00;
/// `minstret` ([`MachineCsrs::Standard`]).
pub const MINSTRET: u16 = 0xb02;
/// `mhpmcounter3`; `mhpmcounter4` to `mhpmcounter31` follow ([`MachineCsrs::Standard`]).
pub const MHPMCOUNTER3: u16 = 0xb03;
/// `mcycleh` ([`MachineCsrs::Standard`]).
pub const MCYCLEH: u16 = 0xb80;
/// `minstreth` ([`MachineCsrs::Standard`]).
pub const MINSTRETH: u16 = 0xb82;
/// `mhpmcounter3h`; `mhpmcounter4h` to `mhpmcounter31h` follow ([`MachineCsrs::Standard`]).
pub const MHPMCOUNTER3H: u16 = 0xb83;

/// mcountinhibit.CY: mcycle stops.
pub const INHIBIT_CY: u32 = 1 << 0;
/// mcountinhibit.IR: minstret stops.
pub const INHIBIT_IR: u32 = 1 << 2;

/// mstatus.MIE: interrupts enabled in machine mode.
pub const STATUS_MIE: u32 = 1 << 3;
/// mstatus.MPIE: MIE before the trap.
pub const STATUS_MPIE: u32 = 1 << 7;
/// mstatus.MPP: the mode before the trap (0 user, 3 machine).
pub const STATUS_MPP: u32 = 3 << 11;
/// mstatus.TW: WFI in user mode is an illegal instruction.
pub const STATUS_TW: u32 = 1 << 21;
/// mstatus.MPRV: machine-mode loads and stores are checked as the mode in MPP
/// ([`MachineCsrs::Standard`] with user mode only: the ESP32-C3's mstatus lacks it).
pub const STATUS_MPRV: u32 = 1 << 17;

/// mcause's bits: the interrupt flag and a 5-bit code (TRM v1.4 Register 1.10).
const MCAUSE_MASK: u32 = 0x8000_001f;

/// Whether a CSR's address marks it read-only (bits 11:10 = 11).
pub(crate) fn read_only(csr: u16) -> bool {
    csr >> 10 == 3
}

/// The lowest mode that may reach a CSR (bits 9:8: 0 user, 3 machine).
pub(crate) fn reachable(csr: u16, mode: Mode) -> bool {
    let level = (csr >> 8) & 3;
    match mode {
        Mode::Machine => true,
        Mode::User => level == 0,
    }
}

impl Hart {
    /// The value of one of the core's CSRs, `None` if it has none of that address.
    pub(crate) fn csr_value(&self, csr: u16) -> Option<u32> {
        let v = match csr {
            MSTATUS => self.mstatus,
            MISA => self.misa(),
            MTVEC => self.mtvec,
            MSCRATCH => self.mscratch,
            MEPC => self.mepc,
            MCAUSE => self.mcause,
            MTVAL => self.mtval,
            0x3a0..=0x3a3 => self.pmp.cfg_word(usize::from(csr - PMPCFG0)),
            0x3b0..=0x3bf => self.pmp.addr(usize::from(csr - PMPADDR0)),
            MVENDORID => self.config.ids.vendor,
            MARCHID => self.config.ids.arch,
            MIMPID => self.config.ids.imp,
            MHARTID => self.config.ids.hart,
            TSELECT | TDATA1 | TDATA2 | TCONTROL if self.triggers.present() => match csr {
                TSELECT => self.triggers.tselect(),
                TDATA1 => self.triggers.tdata1(),
                TDATA2 => self.triggers.tdata2(),
                _ => self.triggers.tcontrol(),
            },
            _ => return self.standard_value(csr),
        };
        Some(v)
    }

    /// The value of one of [`MachineCsrs::Standard`]'s CSRs, `None` if it is not one or
    /// the configuration lacks it.
    fn standard_value(&self, csr: u16) -> Option<u32> {
        if self.config.machine_csrs != MachineCsrs::Standard {
            return None;
        }
        let v = match csr {
            MCYCLE => self.mcycle as u32,
            MCYCLEH => (self.mcycle >> 32) as u32,
            MINSTRET => self.minstret as u32,
            MINSTRETH => (self.minstret >> 32) as u32,
            MCOUNTINHIBIT => self.mcountinhibit,
            // No interrupt source is wired: every bit of mie and mip reads zero.
            MIE | MIP => 0,
            // The counters' user-mode copies (Zicntr, Zihpm) do not exist: all fields 0.
            MCOUNTEREN if self.config.user_mode => 0,
            // Hardware performance counters 3–31 and their events: implemented as
            // read-only zero, as §3.1.10 allows.
            0x323..=0x33f | 0xb03..=0xb1f | 0xb83..=0xb9f => 0,
            _ => return None,
        };
        Some(v)
    }

    /// Writes one of the core's writable CSRs through its mask of writable bits; `false`
    /// if it has none of that address (read-only ones are refused before this).
    pub(crate) fn write_csr_value(&mut self, csr: u16, v: u32) -> bool {
        match csr {
            MSTATUS => self.mstatus = self.legal_mstatus(v),
            MISA => {} // every field fixed: writes are ignored
            MTVEC => self.mtvec = self.legal_mtvec(v),
            MSCRATCH => self.mscratch = v,
            // IALIGN is 16 (C is always on): bit 0 is zero.
            MEPC => self.mepc = v & !1,
            MCAUSE => self.mcause = v & MCAUSE_MASK,
            MTVAL => self.mtval = v,
            0x3a0..=0x3a3 => self.pmp.set_cfg_word(usize::from(csr - PMPCFG0), v),
            0x3b0..=0x3bf => self.pmp.set_addr(usize::from(csr - PMPADDR0), v),
            TSELECT if self.triggers.present() => self.triggers.set_tselect(v),
            TDATA1 if self.triggers.present() => self.triggers.set_tdata1(v),
            TDATA2 if self.triggers.present() => self.triggers.set_tdata2(v),
            TCONTROL if self.triggers.present() => self.triggers.set_tcontrol(v),
            _ => return self.write_standard(csr, v),
        }
        true
    }

    /// Writes one of [`MachineCsrs::Standard`]'s CSRs; `false` if it is not one or the
    /// configuration lacks it. A write to a counter marks it written, so the writing
    /// instruction does not count (the next instruction sees the value written).
    fn write_standard(&mut self, csr: u16, v: u32) -> bool {
        if self.standard_value(csr).is_none() {
            return false;
        }
        let low = |c: u64| (c & !0xffff_ffff) | u64::from(v);
        let high = |c: u64| (c & 0xffff_ffff) | u64::from(v) << 32;
        match csr {
            MCYCLE => self.mcycle = low(self.mcycle),
            MCYCLEH => self.mcycle = high(self.mcycle),
            MINSTRET => self.minstret = low(self.minstret),
            MINSTRETH => self.minstret = high(self.minstret),
            MCOUNTINHIBIT => self.mcountinhibit = v & (INHIBIT_CY | INHIBIT_IR),
            _ => {} // the read-only-zero ones: writes are ignored
        }
        match csr {
            MCYCLE | MCYCLEH => self.wrote_cycle = true,
            MINSTRET | MINSTRETH => self.wrote_instret = true,
            _ => {}
        }
        true
    }

    /// misa: RV32 (MXL 1) with I, M, C, and U when user mode is on.
    fn misa(&self) -> u32 {
        let letter = |c: u8| 1 << (c - b'A');
        let mut v = 1 << 30 | letter(b'I') | letter(b'M') | letter(b'C');
        if self.config.user_mode {
            v |= letter(b'U');
        }
        v
    }

    /// mstatus keeps MIE, MPIE, MPP and TW. MPP holds only user (0) or machine (3): its
    /// high bit follows the low one, as the ESP32-C3's does (TRM v1.4 Register 1.5); with
    /// no user mode it is always machine, and TW does not exist. MPRV is kept too with
    /// user mode and [`MachineCsrs::Standard`].
    pub(crate) fn legal_mstatus(&self, v: u32) -> u32 {
        if self.config.user_mode {
            let mpp = if v & 1 << 11 != 0 { STATUS_MPP } else { 0 };
            let mut keep = STATUS_MIE | STATUS_MPIE | STATUS_TW;
            if self.config.machine_csrs == MachineCsrs::Standard {
                keep |= STATUS_MPRV;
            }
            (v & keep) | mpp
        } else {
            (v & (STATUS_MIE | STATUS_MPIE)) | STATUS_MPP
        }
    }

    fn legal_mtvec(&self, v: u32) -> u32 {
        match self.config.trap_vector {
            // MODE 0 (direct) or 1 (vectored); the reserved modes 2 and 3 select direct.
            TrapVector::Standard => {
                let mode = if v & 3 == 1 { 1 } else { 0 };
                (v & !3) | mode
            }
            TrapVector::VectoredOnly { align } => (v & !(align - 1)) | 1,
        }
    }
}
