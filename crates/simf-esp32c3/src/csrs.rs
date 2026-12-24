//! The ESP32-C3's own CSRs (TRM v1.4 §1.4, Registers 1.12–1.17), which the chip adds to
//! the core through [`Bus::has_csr`](simf_riscv::Bus::has_csr): the performance counter
//! and the CPU GPIO registers.
//!
//! **The counter** (mpcer selects events, mpcmr enables it and chooses whether it halts
//! or wraps at its maximum, mpccr is the count) adds at most 1 a cycle, whatever number
//! of the selected events happen in that cycle (Register 1.12's note). SimF counts from
//! each step: a cycle event (CYCLE, or IDLE while waiting in WFI) counts every cycle of
//! the step; otherwise an instruction event (INST, LOAD, STORE, JMP_UNCOND, BRANCH,
//! BRANCH_TAKEN, INST_COMP) counts 1 for the step's instruction. The hazard events never
//! count: SimF's C3 timing has no hazard penalties (the TRM gives none). A ROM function
//! counts as one instruction with its cycles. The instruction that writes one of the
//! counter's CSRs does not count (the next instruction sees what it wrote).
//!
//! The same three registers also answer at 0x800–0x802, where user mode reaches them. The
//! TRM does not list these; the ROM writes and reads them there (Espressif's ROM ELF for
//! the chip's revision 3), and esp-hal 1.2.3 reads the count there in user mode
//! (`src/rng/ll.rs`). The TRM resets the counter to counting nothing; the ROM's reset
//! code then writes 1 to 0x800 and 1 to 0x801, so every program a board starts finds it
//! counting cycles and wrapping. esp-hal's `Rng` waits by it.
//!
//! **The CPU GPIO registers** keep their 8 bits: the GPIO matrix's signals 28–35
//! (`cpu_gpio_out0–7` with their enables `cpu_gpio_oen0–7`, and `cpu_gpio_in0–7`, which
//! the chip reads from the matrix: see [`Soc`](crate::soc::Soc)'s CSR reads).

use simf_riscv::{Step, StepKind};

/// `mpcer`: the events the counter counts.
pub(crate) const MPCER: u16 = 0x7E0;
/// `mpcmr`: COUNT_EN (bit 0) and COUNT_SAT (bit 1).
pub(crate) const MPCMR: u16 = 0x7E1;
/// `mpccr`: the count.
pub(crate) const MPCCR: u16 = 0x7E2;
/// The user-mode copies of the three, in the same order.
const USER_MPCER: u16 = 0x800;
const USER_MPCCR: u16 = 0x802;
/// `cpu_gpio_oen`: the CPU GPIO outputs' enables.
pub(crate) const CPU_GPIO_OEN: u16 = 0x803;
/// `cpu_gpio_in`: the CPU GPIO inputs (read-only).
pub(crate) const CPU_GPIO_IN: u16 = 0x804;
/// `cpu_gpio_out`: the CPU GPIO outputs.
pub(crate) const CPU_GPIO_OUT: u16 = 0x805;

const CYCLE: u32 = 1 << 0;
const INST: u32 = 1 << 1;
const IDLE: u32 = 1 << 4;
const LOAD: u32 = 1 << 5;
const STORE: u32 = 1 << 6;
const JMP_UNCOND: u32 = 1 << 7;
const BRANCH: u32 = 1 << 8;
const BRANCH_TAKEN: u32 = 1 << 9;
const INST_COMP: u32 = 1 << 10;
const EVENTS: u32 = 0x7ff;

const COUNT_EN: u32 = 1 << 0;
const COUNT_SAT: u32 = 1 << 1;

/// The chip's CSRs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Csrs {
    mpcer: u32,
    mpcmr: u32,
    mpccr: u32,
    gpio_oen: u32,
    gpio_out: u32,
    /// The step running now wrote one of the counter's CSRs.
    wrote_counter: bool,
}

impl Default for Csrs {
    fn default() -> Self {
        Csrs {
            mpcer: 0,
            mpcmr: COUNT_EN | COUNT_SAT,
            mpccr: 0,
            gpio_oen: 0,
            gpio_out: 0,
            wrote_counter: false,
        }
    }
}

/// The machine-mode address of a counter's register given by its user-mode one; any other
/// as it is.
fn machine(csr: u16) -> u16 {
    match csr {
        USER_MPCER..=USER_MPCCR => csr - USER_MPCER + MPCER,
        _ => csr,
    }
}

impl Csrs {
    /// As the ROM's reset code leaves them.
    pub(crate) fn after_rom() -> Self {
        Csrs {
            mpcer: CYCLE,
            mpcmr: COUNT_EN,
            ..Csrs::default()
        }
    }

    pub(crate) fn has(csr: u16) -> bool {
        matches!(
            csr,
            MPCER..=MPCCR | USER_MPCER..=USER_MPCCR | CPU_GPIO_OEN | CPU_GPIO_IN | CPU_GPIO_OUT
        )
    }

    pub(crate) fn read(&self, csr: u16) -> u32 {
        match machine(csr) {
            MPCER => self.mpcer,
            MPCMR => self.mpcmr,
            MPCCR => self.mpccr,
            CPU_GPIO_OEN => self.gpio_oen,
            CPU_GPIO_OUT => self.gpio_out,
            _ => 0, // cpu_gpio_in: read from the matrix by the chip
        }
    }

    /// Whether what the counter counts depends on each instruction: it counts some event
    /// and not every cycle.
    pub(crate) fn needs_each_step(&self) -> bool {
        self.mpcer != 0 && self.mpcer & CYCLE == 0
    }

    /// `cpu_gpio_out` and `cpu_gpio_oen`.
    pub(crate) fn gpio(&self) -> (u32, u32) {
        (self.gpio_out, self.gpio_oen)
    }

    /// Writes a CSR; `false` for the read-only input register, which the core turns into
    /// an illegal instruction (TRM v1.4 §1.4).
    pub(crate) fn write(&mut self, csr: u16, v: u32) -> bool {
        let csr = machine(csr);
        match csr {
            MPCER => self.mpcer = v & EVENTS,
            MPCMR => self.mpcmr = v & (COUNT_EN | COUNT_SAT),
            MPCCR => self.mpccr = v,
            CPU_GPIO_OEN => self.gpio_oen = v & 0xff,
            CPU_GPIO_OUT => self.gpio_out = v & 0xff,
            _ => return false,
        }
        if matches!(csr, MPCER..=MPCCR) {
            self.wrote_counter = true;
        }
        true
    }

    /// Counts a step of `cycles` cycles.
    pub(crate) fn count_step(&mut self, step: &Step, cycles: u64) {
        if std::mem::take(&mut self.wrote_counter) {
            return;
        }
        let e = self.mpcer;
        let n = match step.kind {
            StepKind::Waiting => 0,
            _ if e & CYCLE != 0 => cycles,
            StepKind::Retired => {
                let c = step.class;
                let hit = e & INST != 0
                    || (e & LOAD != 0 && c.load)
                    || (e & STORE != 0 && c.store)
                    || (e & JMP_UNCOND != 0 && c.jump)
                    || (e & BRANCH != 0 && c.branch)
                    || (e & BRANCH_TAKEN != 0 && c.taken)
                    || (e & INST_COMP != 0 && c.compressed);
                u64::from(hit)
            }
            StepKind::Exception(_) | StepKind::Interrupt(_) => 0,
        };
        self.add(n);
    }

    /// Counts `cycles` cycles of instructions of which none wrote the counter's CSRs,
    /// while [`needs_each_step`](Self::needs_each_step) is false.
    pub(crate) fn count_cycles(&mut self, cycles: u64) {
        if self.mpcer & CYCLE != 0 {
            self.add(cycles);
        }
    }

    /// Counts `cycles` cycles spent waiting in WFI.
    pub(crate) fn count_idle(&mut self, cycles: u64) {
        if self.mpcer & IDLE != 0 {
            self.add(cycles);
        }
    }

    fn add(&mut self, n: u64) {
        if self.mpcmr & COUNT_EN == 0 || n == 0 {
            return;
        }
        let sum = u64::from(self.mpccr) + n;
        self.mpccr = if self.mpcmr & COUNT_SAT != 0 {
            sum.min(u64::from(u32::MAX)) as u32
        } else {
            sum as u32
        };
    }
}
