//! The hart: registers, the program counter, the privilege mode, and executing one
//! instruction at a time.

use crate::bus::{Bus, Fault, Width};
use crate::cache::DecodeCache;
use crate::csr::{self, STATUS_MIE, STATUS_MPIE, STATUS_MPP, STATUS_MPRV, STATUS_TW};
use crate::decode::{Alu, Cond, CsrOp, Load, MulDiv, Op, decode, expand};
use crate::pmp::{Access, Pmp};
use crate::trigger::{Kind, Triggers};

/// The privilege mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// User mode.
    User,
    /// Machine mode.
    Machine,
}

/// How mtvec's MODE field behaves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrapVector {
    /// Direct (0) or vectored (1), a 4-byte-aligned base; reset to direct at 0.
    Standard,
    /// Vectored only (MODE reads 1), the base aligned to `align` bytes (a power of two);
    /// reset to base 0. The ESP32-C3's: TRM v1.4 Register 1.7, `align` 256.
    VectoredOnly {
        /// The base's alignment in bytes.
        align: u32,
    },
}

/// What a misaligned load or store does: the specification allows either.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Misaligned {
    /// An address-misaligned exception (causes 4 and 6), mtval the address.
    Trap,
    /// The access is made byte by byte, in address order, the PMP checking each byte on
    /// its own: an access across two regions that both allow it succeeds. A byte the PMP
    /// or the bus refuses is an access fault with mtval that byte's address; a store's
    /// earlier bytes stay written (the Privileged Architecture's "Physical Memory
    /// Protection" allows both, and the ESP32-C3's erratum CPU-863
    /// describes its misaligned accesses as separate transactions, each checked).
    Split,
}

/// The values of the machine information CSRs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Ids {
    /// `mvendorid`
    pub vendor: u32,
    /// `marchid`
    pub arch: u32,
    /// `mimpid`
    pub imp: u32,
    /// `mhartid`
    pub hart: u32,
}

/// Which machine CSRs the core has beyond the ones every configuration has.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MachineCsrs {
    /// The ESP32-C3's set (TRM v1.4 §1.4): no mie, mip, counters or mcounteren. A chip
    /// adds its own interrupt and counter CSRs through the bus.
    #[default]
    Esp32c3,
    /// Also the machine state the Privileged Architecture (20211203) requires and the C3
    /// lacks: mie and mip with no interrupt source wired, so they read zero (§3.1.9);
    /// mcycle and minstret with their high halves, counting each step's cycles and each
    /// retired instruction, and the hardware performance counters and their event
    /// selectors, read-only zero (§3.1.10); mcountinhibit with CY and IR (§3.1.12); and,
    /// when user mode exists, mcounteren, read zero (§3.1.11), and mstatus.MPRV
    /// (§3.1.6.3). As mie reads zero, the
    /// hart takes none of the bus's interrupts, and they do not wake it from WFI: a chip
    /// with interrupts uses [`MachineCsrs::Esp32c3`].
    Standard,
}

/// The cycles each step takes: `instruction` for every instruction, plus the penalties
/// that apply. A trap takes `trap` cycles in place of the instruction's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timing {
    /// Every instruction.
    pub instruction: u32,
    /// A conditional branch that is taken.
    pub taken_branch: u32,
    /// `jal`, `jalr` and their compressed forms.
    pub jump: u32,
    /// An instruction that reads the register the previous instruction loaded.
    pub load_use: u32,
    /// A multiplication.
    pub mul: u32,
    /// A division or remainder.
    pub div: u32,
    /// Entering a trap (an exception or interrupt).
    pub trap: u32,
}

impl Default for Timing {
    /// One cycle for every instruction and trap, no penalties.
    fn default() -> Self {
        Timing {
            instruction: 1,
            taken_branch: 0,
            jump: 0,
            load_use: 0,
            mul: 0,
            div: 0,
            trap: 1,
        }
    }
}

/// The parts of the core a chip chooses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// Whether user mode exists (misa.U, mstatus.MPP and TW).
    pub user_mode: bool,
    /// PMP entries, 0 to 16; the rest of the PMP CSRs read zero.
    pub pmp_entries: usize,
    /// mtvec's modes.
    pub trap_vector: TrapVector,
    /// Misaligned loads and stores.
    pub misaligned: Misaligned,
    /// The machine information CSRs.
    pub ids: Ids,
    /// Cycles.
    pub timing: Timing,
    /// The machine CSRs beyond the common set.
    pub machine_csrs: MachineCsrs,
    /// Triggers of the debug trigger module, 0 to 8 (the ESP32-C3 has 8, TRM v1.4
    /// §1.7); with none, tselect, tdata1, tdata2 and tcontrol do not exist.
    pub triggers: usize,
}

impl Default for Config {
    /// User mode, 16 PMP entries, direct and vectored traps, misaligned accesses trapped,
    /// zero IDs, one cycle per instruction, the ESP32-C3's set of machine CSRs, no
    /// triggers.
    fn default() -> Self {
        Config {
            user_mode: true,
            pmp_entries: 16,
            trap_vector: TrapVector::Standard,
            misaligned: Misaligned::Trap,
            ids: Ids::default(),
            timing: Timing::default(),
            machine_csrs: MachineCsrs::Esp32c3,
            triggers: 0,
        }
    }
}

/// A synchronous exception, with what goes in mtval.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exception {
    /// Cause 1: the fetch was refused (PMP or bus); `address` of the parcel refused.
    InstructionAccess {
        /// mtval.
        address: u32,
    },
    /// Cause 2: mtval holds the instruction (16 bits for a compressed one).
    Illegal {
        /// mtval.
        bits: u32,
    },
    /// Cause 3: `ebreak`; mtval 0.
    Breakpoint,
    /// Cause 3: a trigger fired, before the instruction ran; mtval 0 (the ESP32-C3's
    /// TRM calls mtval "not valid" for it).
    Trigger,
    /// Cause 4.
    LoadMisaligned {
        /// mtval.
        address: u32,
    },
    /// Cause 5.
    LoadAccess {
        /// mtval.
        address: u32,
    },
    /// Cause 6.
    StoreMisaligned {
        /// mtval.
        address: u32,
    },
    /// Cause 7.
    StoreAccess {
        /// mtval.
        address: u32,
    },
    /// Cause 8: `ecall` in user mode; mtval 0.
    EcallU,
    /// Cause 11: `ecall` in machine mode; mtval 0.
    EcallM,
}

impl Exception {
    /// Its exception code (mcause).
    pub fn cause(self) -> u32 {
        match self {
            Exception::InstructionAccess { .. } => 1,
            Exception::Illegal { .. } => 2,
            Exception::Breakpoint | Exception::Trigger => 3,
            Exception::LoadMisaligned { .. } => 4,
            Exception::LoadAccess { .. } => 5,
            Exception::StoreMisaligned { .. } => 6,
            Exception::StoreAccess { .. } => 7,
            Exception::EcallU => 8,
            Exception::EcallM => 11,
        }
    }

    /// What goes in mtval. Where the ESP32-C3's TRM calls mtval "not valid" (a breakpoint,
    /// an ecall, an interrupt), SimF writes 0, as the specification allows.
    pub fn tval(self) -> u32 {
        match self {
            Exception::InstructionAccess { address }
            | Exception::LoadMisaligned { address }
            | Exception::LoadAccess { address }
            | Exception::StoreMisaligned { address }
            | Exception::StoreAccess { address } => address,
            Exception::Illegal { bits } => bits,
            Exception::Breakpoint | Exception::Trigger | Exception::EcallU | Exception::EcallM => 0,
        }
    }
}

/// What a step did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepKind {
    /// An instruction ran to its end (WFI included: the hart then waits).
    Retired,
    /// An instruction raised an exception; the hart is at its trap handler.
    Exception(Exception),
    /// The hart took this interrupt; it is at its trap handler.
    Interrupt(u32),
    /// The hart is waiting in WFI for an interrupt: nothing ran.
    Waiting,
}

/// What kind of instruction a step ran, for a chip's performance counters.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Class {
    /// A load.
    pub load: bool,
    /// A store.
    pub store: bool,
    /// A conditional branch.
    pub branch: bool,
    /// A conditional branch that was taken.
    pub taken: bool,
    /// An unconditional jump (`jal`, `jalr`).
    pub jump: bool,
    /// A 16-bit instruction.
    pub compressed: bool,
    /// `fence.i`: a chip that caches decoded instructions drops them.
    pub fence_i: bool,
}

/// One step of the hart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Step {
    /// Cycles it took.
    pub cycles: u32,
    /// What happened.
    pub kind: StepKind,
    /// The instruction's class (all false for a trap or a wait).
    pub class: Class,
}

/// What [`Hart::run_plain`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Plain<E> {
    /// It ran the instruction, or took its exception: the hart is then at its trap
    /// handler.
    Ran {
        /// Cycles it took.
        cycles: u32,
    },
    /// Nothing: [`Hart::step`] must run this one.
    Other,
    /// The bus stopped the run ([`Fault::Stop`]).
    Stopped(E),
}

/// Why an instruction did not complete.
enum Flow<E> {
    Trap(Exception),
    Stop(E),
}

/// What an instruction did, for the step's cycles and class.
#[derive(Default)]
struct Done {
    next: u32,
    extra: u32,
    class: Class,
    loaded: u8,
}

/// A RISC-V hart: RV32IMC with Zicsr and Zifencei, machine mode and optionally user mode
/// and PMP. A copy is a snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hart {
    pub(crate) config: Config,
    x: [u32; 32],
    pc: u32,
    mode: Mode,
    waiting: bool,
    pub(crate) mstatus: u32,
    pub(crate) mtvec: u32,
    pub(crate) mscratch: u32,
    pub(crate) mepc: u32,
    pub(crate) mcause: u32,
    pub(crate) mtval: u32,
    pub(crate) pmp: Pmp,
    pub(crate) triggers: Triggers,
    /// mcycle and minstret ([`MachineCsrs::Standard`]).
    pub(crate) mcycle: u64,
    pub(crate) minstret: u64,
    /// mcountinhibit: CY (bit 0) and IR (bit 2).
    pub(crate) mcountinhibit: u32,
    /// Set when the current instruction wrote mcycle or minstret (either half): the value
    /// written is what the next instruction sees, so this one is not counted.
    pub(crate) wrote_cycle: bool,
    pub(crate) wrote_instret: bool,
    /// The register the previous instruction loaded (0 if it was not a load).
    last_load: u8,
}

impl Hart {
    /// A hart of this configuration, reset at address 0.
    ///
    /// # Panics
    ///
    /// With more than 16 PMP entries, more than 8 triggers, or a
    /// [`TrapVector::VectoredOnly`] alignment that is not a power of two of at least 4.
    pub fn new(config: Config) -> Self {
        if let TrapVector::VectoredOnly { align } = config.trap_vector {
            assert!(
                align.is_power_of_two() && align >= 4,
                "mtvec's alignment must be a power of two of at least 4, not {align}"
            );
        }
        let mut hart = Hart {
            pmp: Pmp::new(config.pmp_entries),
            triggers: Triggers::new(config.triggers),
            config,
            x: [0; 32],
            pc: 0,
            mode: Mode::Machine,
            waiting: false,
            mstatus: 0,
            mtvec: 0,
            mscratch: 0,
            mepc: 0,
            mcause: 0,
            mtval: 0,
            mcycle: 0,
            minstret: 0,
            mcountinhibit: 0,
            wrote_cycle: false,
            wrote_instret: false,
            last_load: 0,
        };
        hart.reset(0);
        hart
    }

    /// Resets the hart to start at `pc`: machine mode, the CSRs at their reset values
    /// (ESP32-C3 TRM v1.4 §1.4: all zero, mtvec's MODE as its configuration fixes it), the
    /// PMP off and unlocked, the counters (if any) at 0. The integer registers are left as they are: their reset value
    /// is unspecified.
    pub fn reset(&mut self, pc: u32) {
        self.pc = pc & !1;
        self.mode = Mode::Machine;
        self.waiting = false;
        self.mstatus = self.legal_mstatus(0);
        self.mtvec = match self.config.trap_vector {
            TrapVector::Standard => 0,
            TrapVector::VectoredOnly { .. } => 1,
        };
        self.mscratch = 0;
        self.mepc = 0;
        self.mcause = 0;
        self.mtval = 0;
        self.pmp = Pmp::new(self.config.pmp_entries);
        self.triggers = Triggers::new(self.config.triggers);
        self.mcycle = 0;
        self.minstret = 0;
        self.mcountinhibit = 0;
        self.last_load = 0;
    }

    /// Its configuration.
    pub fn config(&self) -> &Config {
        &self.config
    }

    /// The program counter.
    #[inline]
    pub fn pc(&self) -> u32 {
        self.pc
    }

    /// Moves the program counter (bit 0 is dropped, as the ESP32-C3's fetch does) and
    /// ends a wait.
    pub fn set_pc(&mut self, pc: u32) {
        self.pc = pc & !1;
        self.waiting = false;
        self.last_load = 0;
    }

    /// Register `r` (x0 is 0).
    pub fn x(&self, r: usize) -> u32 {
        self.x[r]
    }

    /// Sets register `r`; x0 stays 0.
    pub fn set_x(&mut self, r: usize, value: u32) {
        if r != 0 {
            self.x[r] = value;
        }
    }

    /// The privilege mode.
    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// Whether the hart waits in WFI for an interrupt.
    pub fn waiting(&self) -> bool {
        self.waiting
    }

    /// One of the core's CSRs, as an instruction would read it; `None` for an address it
    /// has no CSR at (a chip's custom CSRs are the chip's).
    pub fn csr(&self, csr: u16) -> Option<u32> {
        self.csr_value(csr)
    }

    /// Writes one of the core's CSRs as a machine-mode instruction would, its read-only
    /// bits kept; for a chip setting the state a bootloader leaves, and for tests. `false`
    /// if the core has no such CSR or it is read-only.
    pub fn set_csr(&mut self, csr: u16, value: u32) -> bool {
        !csr::read_only(csr) && self.write_csr_value(csr, value)
    }

    /// Whether the PMP lets a load (`write` false) or a store of `len` bytes at `address`
    /// through, in the mode loads and stores are checked in now: for a chip that makes
    /// accesses on the program's behalf, such as SimF's versions of an ESP32-C3's ROM
    /// functions.
    pub fn data_allowed(&self, address: u32, len: u32, write: bool) -> bool {
        let access = if write { Access::Write } else { Access::Read };
        u64::from(address) + u64::from(len) <= 1 << 32
            && self.pmp.decide(self.data_mode(), address, len, access)
    }

    /// Runs one step: takes a pending interrupt if it is enabled, otherwise runs the
    /// instruction at the program counter (or waits, after WFI). Returns the bus's error
    /// when the chip stops the run; the hart is then as it was before the step, except
    /// for what the bus itself did.
    pub fn step<B: Bus>(&mut self, bus: &mut B) -> Result<Step, B::Error> {
        // A counter written before this step (by an instruction or `set_csr`) counts
        // again from here.
        self.wrote_cycle = false;
        self.wrote_instret = false;
        // Under MachineCsrs::Standard mie and mip read zero: no interrupt is ever pending
        // or enabled (§3.1.9), so the bus's interrupts are not looked at. Interrupts are
        // therefore taken only under Esp32c3, which has no counters to count them in.
        let interrupt = match self.config.machine_csrs {
            MachineCsrs::Esp32c3 => bus.interrupt(),
            MachineCsrs::Standard => None,
        };
        if let Some(n) = interrupt {
            debug_assert!(n < 32, "interrupt cause {n} does not fit mcause's 5 bits");
            self.waiting = false;
            if self.mode == Mode::User || self.mstatus & STATUS_MIE != 0 {
                self.enter_trap(1 << 31 | n, 0, Some(n));
                return Ok(Step {
                    cycles: self.config.timing.trap,
                    kind: StepKind::Interrupt(n),
                    class: Class::default(),
                });
            }
        }
        if self.waiting {
            return Ok(Step {
                cycles: 0,
                kind: StepKind::Waiting,
                class: Class::default(),
            });
        }
        let ran = self.execute(bus);
        self.finish(ran)
    }

    /// Whether [`Hart::run_plain`] may be called: the hart does not wait, no trigger
    /// watches the instructions fetched in its mode, and it counts no cycles
    /// ([`MachineCsrs::Standard`]). It holds until
    /// [`Hart::step`] runs an instruction: an exception turns machine mode's triggers off.
    pub fn runs_plain(&self) -> bool {
        !self.waiting
            && self.config.machine_csrs == MachineCsrs::Esp32c3
            && !self.triggers.watch_execution(self.mode)
    }

    /// Runs the instruction at the program counter as [`Hart::step`] does, but only a
    /// plain one, which touches nothing but the registers and, by a load or a store, the
    /// bus, from memory whose words the bus gives ([`Bus::code`]). [`Plain::Other`], with
    /// nothing done, for any other: `step` runs it. The caller knows that the bus presents no
    /// interrupt, and that [`Hart::runs_plain`].
    #[inline(always)]
    pub fn run_plain<B: Bus>(&mut self, bus: &mut B, cache: &mut DecodeCache) -> Plain<B::Error> {
        debug_assert!(self.runs_plain());
        let pc = self.pc;
        let Some(word) = bus.code(pc) else {
            return Plain::Other;
        };
        let (bits, len) = if word & 3 == 3 {
            (word, 4)
        } else {
            (word & 0xffff, 2)
        };
        // (A 4-byte instruction across two regions: `step` checks each half.)
        if !self.pmp.allows(self.mode, pc, len, Access::Execute) {
            return Plain::Other;
        }
        let Some(op) = cache.get(pc, bits) else {
            return Plain::Other;
        };
        match self.run_op(bus, op, len, bits) {
            Ok((done, hazard)) => Plain::Ran {
                cycles: self.retire(&done, hazard),
            },
            Err(flow) => self.leave_plain(flow),
        }
    }

    /// The end of a plain instruction that did not run to its end.
    #[cold]
    fn leave_plain<E>(&mut self, flow: Flow<E>) -> Plain<E> {
        match self.finish(Err(flow)) {
            Ok(step) => Plain::Ran {
                cycles: step.cycles,
            },
            Err(e) => Plain::Stopped(e),
        }
    }

    /// An instruction ran to its end: its cycles.
    #[inline(always)]
    fn retire(&mut self, done: &Done, hazard: bool) -> u32 {
        let t = &self.config.timing;
        let cycles = t.instruction + done.extra + if hazard { t.load_use } else { 0 };
        self.pc = done.next;
        self.last_load = done.loaded;
        self.count(cycles, true);
        cycles
    }

    /// The end of an instruction that ran, or its trap.
    #[inline(always)]
    fn finish<E>(&mut self, ran: Result<(Done, bool), Flow<E>>) -> Result<Step, E> {
        match ran {
            Ok((done, hazard)) => {
                let cycles = self.retire(&done, hazard);
                Ok(Step {
                    cycles,
                    kind: StepKind::Retired,
                    class: done.class,
                })
            }
            Err(Flow::Trap(e)) => {
                self.enter_trap(e.cause(), e.tval(), None);
                self.count(self.config.timing.trap, false);
                Ok(Step {
                    cycles: self.config.timing.trap,
                    kind: StepKind::Exception(e),
                    class: Class::default(),
                })
            }
            Err(Flow::Stop(e)) => Err(e),
        }
    }

    /// Advances mcycle by `cycles` and, for a retired instruction, minstret by one, unless
    /// mcountinhibit stops them or the step wrote them. Nothing without
    /// [`MachineCsrs::Standard`].
    #[inline]
    fn count(&mut self, cycles: u32, retired: bool) {
        if self.config.machine_csrs != MachineCsrs::Standard {
            return;
        }
        if self.mcountinhibit & csr::INHIBIT_CY == 0 && !self.wrote_cycle {
            self.mcycle = self.mcycle.wrapping_add(u64::from(cycles));
        }
        if retired && self.mcountinhibit & csr::INHIBIT_IR == 0 && !self.wrote_instret {
            self.minstret = self.minstret.wrapping_add(1);
        }
    }

    /// Enters machine mode at the trap handler: mepc the current pc, mcause, mtval, MPIE
    /// from MIE, MIE cleared, MPP the mode it came from. In vectored mode interrupt `n`
    /// goes to base + 4n, everything else to the base.
    fn enter_trap(&mut self, cause: u32, tval: u32, interrupt: Option<u32>) {
        self.mepc = self.pc;
        self.mcause = cause & 0x8000_001f;
        self.mtval = tval;
        let mpie = if self.mstatus & STATUS_MIE != 0 {
            STATUS_MPIE
        } else {
            0
        };
        let mpp = match self.mode {
            Mode::Machine => STATUS_MPP,
            Mode::User => 0,
        };
        self.mstatus = (self.mstatus & !(STATUS_MIE | STATUS_MPIE | STATUS_MPP)) | mpie | mpp;
        self.mode = Mode::Machine;
        self.triggers.enter_trap();
        let base = self.mtvec & !3;
        self.pc = match interrupt {
            Some(n) if self.mtvec & 3 == 1 => base.wrapping_add(4 * n),
            _ => base,
        };
        self.waiting = false;
        self.last_load = 0;
    }

    fn fetch_parcel<B: Bus>(&mut self, bus: &mut B, address: u32) -> Result<u16, Flow<B::Error>> {
        let refused = Flow::Trap(Exception::InstructionAccess { address });
        if !self.pmp.allows(self.mode, address, 2, Access::Execute) {
            return Err(refused);
        }
        bus.fetch(address).map_err(|f| match f {
            Fault::Access => refused,
            Fault::Stop(e) => Flow::Stop(e),
        })
    }

    /// Fetches, decodes and runs one instruction; also whether it waited on a load.
    fn execute<B: Bus>(&mut self, bus: &mut B) -> Result<(Done, bool), Flow<B::Error>> {
        let pc = self.pc;
        // A trigger on an instruction's address fires before it is fetched; a 4-byte
        // instruction matches on either half.
        if self.triggers.fire(self.mode, Kind::Execute, pc, 2) {
            return Err(Flow::Trap(Exception::Trigger));
        }
        let low = self.fetch_parcel(bus, pc)?;
        let (op, len, bits) = if low & 3 == 3 {
            if self
                .triggers
                .fire(self.mode, Kind::Execute, pc.wrapping_add(2), 2)
            {
                return Err(Flow::Trap(Exception::Trigger));
            }
            let high = self.fetch_parcel(bus, pc.wrapping_add(2))?;
            let bits = u32::from(low) | u32::from(high) << 16;
            (decode(bits), 4, bits)
        } else {
            (expand(low), 2, u32::from(low))
        };
        let op = op.ok_or(Flow::Trap(Exception::Illegal { bits }))?;
        self.run_op(bus, op, len, bits)
    }

    /// Runs the decoded instruction `op` of `len` bytes at the program counter; also
    /// whether it waited on a load.
    #[inline(always)]
    fn run_op<B: Bus>(
        &mut self,
        bus: &mut B,
        op: Op,
        len: u32,
        bits: u32,
    ) -> Result<(Done, bool), Flow<B::Error>> {
        let pc = self.pc;
        let breakpoint = Flow::Trap(Exception::Trigger);
        let illegal = Flow::Trap(Exception::Illegal { bits });
        let hazard =
            self.config.timing.load_use != 0 && self.last_load != 0 && op.reads(self.last_load);
        let next = pc.wrapping_add(len);
        let t = self.config.timing;
        let mut done = Done {
            next,
            class: Class {
                compressed: len == 2,
                ..Class::default()
            },
            ..Done::default()
        };
        match op {
            Op::Lui { rd, imm } => self.set_x(rd.into(), imm),
            Op::Auipc { rd, imm } => self.set_x(rd.into(), pc.wrapping_add(imm)),
            Op::Jal { rd, offset } => {
                done.next = pc.wrapping_add(offset as u32);
                done.extra = t.jump;
                done.class.jump = true;
                self.set_x(rd.into(), next);
            }
            Op::Jalr { rd, rs1, offset } => {
                done.next = self.x[usize::from(rs1)].wrapping_add(offset as u32) & !1;
                done.extra = t.jump;
                done.class.jump = true;
                self.set_x(rd.into(), next);
            }
            Op::Branch {
                cond,
                rs1,
                rs2,
                offset,
            } => {
                let (a, b) = (self.x[usize::from(rs1)], self.x[usize::from(rs2)]);
                let taken = match cond {
                    Cond::Eq => a == b,
                    Cond::Ne => a != b,
                    Cond::Lt => (a as i32) < (b as i32),
                    Cond::Ge => (a as i32) >= (b as i32),
                    Cond::Ltu => a < b,
                    Cond::Geu => a >= b,
                };
                done.class.branch = true;
                if taken {
                    done.next = pc.wrapping_add(offset as u32);
                    done.extra = t.taken_branch;
                    done.class.taken = true;
                }
            }
            Op::Load {
                kind,
                rd,
                rs1,
                offset,
            } => {
                let address = self.x[usize::from(rs1)].wrapping_add(offset as u32);
                // Before the access and its other exceptions (Privileged spec §3.7.1,
                // exception priority).
                if self
                    .triggers
                    .fire(self.mode, Kind::Load, address, kind.width().bytes())
                {
                    return Err(breakpoint);
                }
                let raw = self.load(bus, address, kind.width())?;
                let v = match kind {
                    Load::Byte => raw as u8 as i8 as u32,
                    Load::Half => raw as u16 as i16 as u32,
                    Load::Word => raw,
                    Load::ByteU => raw & 0xff,
                    Load::HalfU => raw & 0xffff,
                };
                self.set_x(rd.into(), v);
                done.class.load = true;
                done.loaded = rd;
            }
            Op::Store {
                width,
                rs1,
                rs2,
                offset,
            } => {
                let address = self.x[usize::from(rs1)].wrapping_add(offset as u32);
                if self
                    .triggers
                    .fire(self.mode, Kind::Store, address, width.bytes())
                {
                    return Err(breakpoint);
                }
                self.store(bus, address, width, self.x[usize::from(rs2)])?;
                done.class.store = true;
            }
            Op::Imm { op, rd, rs1, imm } => {
                let v = alu(op, self.x[usize::from(rs1)], imm as u32);
                self.set_x(rd.into(), v);
            }
            Op::Reg { op, rd, rs1, rs2 } => {
                let v = alu(op, self.x[usize::from(rs1)], self.x[usize::from(rs2)]);
                self.set_x(rd.into(), v);
            }
            Op::MulDiv { op, rd, rs1, rs2 } => {
                let (v, division) = muldiv(op, self.x[usize::from(rs1)], self.x[usize::from(rs2)]);
                done.extra = if division { t.div } else { t.mul };
                self.set_x(rd.into(), v);
            }
            Op::Fence => {}
            Op::FenceI => done.class.fence_i = true,
            Op::Ecall => {
                return Err(Flow::Trap(match self.mode {
                    Mode::User => Exception::EcallU,
                    Mode::Machine => Exception::EcallM,
                }));
            }
            Op::Ebreak => return Err(Flow::Trap(Exception::Breakpoint)),
            Op::Mret => {
                if self.mode != Mode::Machine {
                    return Err(illegal);
                }
                done.next = self.mepc;
                self.triggers.mret();
                self.mode = if self.mstatus & STATUS_MPP == STATUS_MPP {
                    Mode::Machine
                } else {
                    Mode::User
                };
                // MIE from MPIE, MPIE set, MPP the least-privileged mode.
                let mie = if self.mstatus & STATUS_MPIE != 0 {
                    STATUS_MIE
                } else {
                    0
                };
                let mut status = (self.mstatus & !(STATUS_MIE | STATUS_MPP)) | mie | STATUS_MPIE;
                // A return to a less-privileged mode clears MPRV (§3.1.6.3).
                if self.mode != Mode::Machine {
                    status &= !STATUS_MPRV;
                }
                self.mstatus = self.legal_mstatus(status);
            }
            Op::Wfi => {
                if self.mode == Mode::User && self.mstatus & STATUS_TW != 0 {
                    return Err(illegal);
                }
                self.waiting = true;
            }
            Op::Csr {
                op,
                rd,
                src,
                imm,
                csr: id,
            } => {
                let operand = if imm {
                    u32::from(src)
                } else {
                    self.x[usize::from(src)]
                };
                let writes = op == CsrOp::Write || src != 0;
                if !csr::reachable(id, self.mode) || (writes && csr::read_only(id)) {
                    return Err(illegal);
                }
                let new = |old: u32| match op {
                    CsrOp::Write => operand,
                    CsrOp::Set => old | operand,
                    CsrOp::Clear => old & !operand,
                };
                let old = if let Some(old) = self.csr_value(id) {
                    if writes {
                        self.write_csr_value(id, new(old));
                    }
                    old
                } else if bus.has_csr(id) {
                    // CSRRW with rd = x0 does not read (a read may have side effects).
                    let old = if rd != 0 || op != CsrOp::Write {
                        bus.csr_read(id)
                    } else {
                        0
                    };
                    if writes && !bus.csr_write(id, new(old)) {
                        return Err(illegal);
                    }
                    old
                } else {
                    return Err(illegal);
                };
                self.set_x(rd.into(), old);
            }
        }
        Ok((done, hazard))
    }

    /// The mode loads and stores are checked in: MPP's in machine mode with mstatus.MPRV
    /// set (the bit exists only with [`MachineCsrs::Standard`] and user mode), otherwise
    /// the current mode. Fetches always use the current mode.
    #[inline]
    fn data_mode(&self) -> Mode {
        if self.mode == Mode::Machine
            && self.mstatus & STATUS_MPRV != 0
            && self.mstatus & STATUS_MPP == 0
        {
            Mode::User
        } else {
            self.mode
        }
    }

    #[inline]
    fn load<B: Bus>(
        &mut self,
        bus: &mut B,
        address: u32,
        width: Width,
    ) -> Result<u32, Flow<B::Error>> {
        let len = width.bytes();
        let fault = Flow::Trap(Exception::LoadAccess { address });
        if !address.is_multiple_of(len) && self.config.misaligned == Misaligned::Trap {
            return Err(Flow::Trap(Exception::LoadMisaligned { address }));
        }
        if u64::from(address) + u64::from(len) > 1 << 32 {
            return Err(fault);
        }
        // mtval is "the portion of the access that caused the fault".
        let map = |at: u32| {
            move |f: Fault<B::Error>| match f {
                Fault::Access => Flow::Trap(Exception::LoadAccess { address: at }),
                Fault::Stop(e) => Flow::Stop(e),
            }
        };
        let mode = self.data_mode();
        if address.is_multiple_of(len) {
            if !self.pmp.allows(mode, address, len, Access::Read) {
                return Err(fault);
            }
            return bus.load(address, width).map_err(map(address));
        }
        // A split access: each part is checked on its own (see `Misaligned::Split`).
        let mut bytes = [0; 4];
        for k in 0..len {
            let at = address + k;
            if !self.pmp.allows(mode, at, 1, Access::Read) {
                return Err(Flow::Trap(Exception::LoadAccess { address: at }));
            }
            bytes[k as usize] = bus.load(at, Width::Byte).map_err(map(at))? as u8;
        }
        let v = u32::from_le_bytes(bytes);
        Ok(v)
    }

    #[inline]
    fn store<B: Bus>(
        &mut self,
        bus: &mut B,
        address: u32,
        width: Width,
        value: u32,
    ) -> Result<(), Flow<B::Error>> {
        let len = width.bytes();
        if !address.is_multiple_of(len) && self.config.misaligned == Misaligned::Trap {
            return Err(Flow::Trap(Exception::StoreMisaligned { address }));
        }
        let fault = |at: u32| Flow::Trap(Exception::StoreAccess { address: at });
        if u64::from(address) + u64::from(len) > 1 << 32 {
            return Err(fault(address));
        }
        let map = |at: u32| {
            move |f: Fault<B::Error>| match f {
                Fault::Access => fault(at),
                Fault::Stop(e) => Flow::Stop(e),
            }
        };
        let mode = self.data_mode();
        if address.is_multiple_of(len) {
            if !self.pmp.allows(mode, address, len, Access::Write) {
                return Err(fault(address));
            }
            return bus.store(address, width, value).map_err(map(address));
        }
        // A split access: each part is checked on its own, and the parts before a
        // refused one stay written.
        for k in 0..len {
            let at = address + k;
            if !self.pmp.allows(mode, at, 1, Access::Write) {
                return Err(fault(at));
            }
            bus.store(at, Width::Byte, value >> (8 * k))
                .map_err(map(at))?;
        }
        Ok(())
    }
}

/// An OP or OP-IMM result; shifts use the low five bits of `b`.
#[inline]
fn alu(op: Alu, a: u32, b: u32) -> u32 {
    match op {
        Alu::Add => a.wrapping_add(b),
        Alu::Sub => a.wrapping_sub(b),
        Alu::Sll => a << (b & 31),
        Alu::Slt => u32::from((a as i32) < (b as i32)),
        Alu::Sltu => u32::from(a < b),
        Alu::Xor => a ^ b,
        Alu::Srl => a >> (b & 31),
        Alu::Sra => ((a as i32) >> (b & 31)) as u32,
        Alu::Or => a | b,
        Alu::And => a & b,
    }
}

/// An M result, and whether it was a division; division by zero and overflow as the M
/// chapter's table gives them.
#[inline]
fn muldiv(op: MulDiv, a: u32, b: u32) -> (u32, bool) {
    let (sa, sb) = (i64::from(a as i32), i64::from(b as i32));
    let (ua, ub) = (u64::from(a), u64::from(b));
    match op {
        MulDiv::Mul => (a.wrapping_mul(b), false),
        MulDiv::Mulh => (((sa * sb) >> 32) as u32, false),
        MulDiv::Mulhsu => (((sa * ub as i64) >> 32) as u32, false),
        MulDiv::Mulhu => (((ua * ub) >> 32) as u32, false),
        MulDiv::Div => {
            let v = if b == 0 {
                u32::MAX
            } else {
                (a as i32).wrapping_div(b as i32) as u32
            };
            (v, true)
        }
        MulDiv::Divu => (a.checked_div(b).unwrap_or(u32::MAX), true),
        MulDiv::Rem => {
            let v = if b == 0 {
                a
            } else {
                (a as i32).wrapping_rem(b as i32) as u32
            };
            (v, true)
        }
        MulDiv::Remu => (a.checked_rem(b).unwrap_or(a), true),
    }
}
