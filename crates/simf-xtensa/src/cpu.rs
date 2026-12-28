//! The core: registers, instructions, exceptions and interrupts (the Xtensa ISA Summary,
//! chapters 4, 5 and 8), as the ESP32 has it.

use crate::bus::{Bus, Fault, Width};
use crate::cache::{Block, DecodeCache};
use crate::decode::{B4CONST, B4CONSTU, Insn, Op};
use crate::float;

/// The special registers' numbers (ISA Tables 5-127 on).
#[allow(missing_docs)]
pub mod sr {
    pub const LBEG: u8 = 0;
    pub const LEND: u8 = 1;
    pub const LCOUNT: u8 = 2;
    pub const SAR: u8 = 3;
    pub const BR: u8 = 4;
    pub const SCOMPARE1: u8 = 12;
    pub const ACCLO: u8 = 16;
    pub const ACCHI: u8 = 17;
    pub const M0: u8 = 32;
    pub const WINDOWBASE: u8 = 72;
    pub const WINDOWSTART: u8 = 73;
    pub const IBREAKENABLE: u8 = 96;
    pub const MEMCTL: u8 = 97;
    pub const ATOMCTL: u8 = 99;
    pub const IBREAKA0: u8 = 128;
    pub const DBREAKA0: u8 = 144;
    pub const DBREAKC0: u8 = 160;
    pub const CONFIGID0: u8 = 176;
    pub const EPC1: u8 = 177;
    pub const DEPC: u8 = 192;
    pub const EPS2: u8 = 194;
    pub const CONFIGID1: u8 = 208;
    pub const EXCSAVE1: u8 = 209;
    pub const CPENABLE: u8 = 224;
    pub const INTERRUPT: u8 = 226;
    pub const INTCLEAR: u8 = 227;
    pub const INTENABLE: u8 = 228;
    pub const PS: u8 = 230;
    pub const VECBASE: u8 = 231;
    pub const EXCCAUSE: u8 = 232;
    pub const DEBUGCAUSE: u8 = 233;
    pub const CCOUNT: u8 = 234;
    pub const PRID: u8 = 235;
    pub const ICOUNT: u8 = 236;
    pub const ICOUNTLEVEL: u8 = 237;
    pub const EXCVADDR: u8 = 238;
    pub const CCOMPARE0: u8 = 240;
    pub const MISC0: u8 = 244;
}

/// The user registers' numbers.
const THREADPTR: i32 = 231;
const FCR: i32 = 232;
const FSR: i32 = 233;
/// The state of the ESP32's double-precision accelerator, F64R_LO, F64R_HI and F64S, whose
/// instructions the ISA does not document (they are illegal here): kept, as task switches
/// save it.
const F64: [i32; 3] = [234, 235, 236];

// PS's fields.
const INTLEVEL: u32 = 0xf;
const EXCM: u32 = 1 << 4;
const UM: u32 = 1 << 5;
const OWB: u32 = 0xf << 8;
const CALLINC: u32 = 3 << 16;
const WOE: u32 = 1 << 18;
/// PS's bits that exist (Figure 4-8; its ring bits only with an MMU).
const PS_BITS: u32 = 0x0007_0f3f;

// EXCCAUSE's values.
const ILLEGAL_INSTRUCTION: u32 = 0;
const SYSCALL: u32 = 1;
/// InstructionFetchErrorCause and its kind are the bus's; this is a fetch from an address
/// with no code.
pub const FETCH_PROHIBITED: u32 = 20;
const LOAD_STORE_ERROR: u32 = 3;
const LEVEL1_INTERRUPT: u32 = 4;
const ALLOCA: u32 = 5;
const DIVIDE_BY_ZERO: u32 = 6;
const LOAD_PROHIBITED: u32 = 28;
const STORE_PROHIBITED: u32 = 29;
const COPROCESSOR0_DISABLED: u32 = 32;

/// What sets one core of a chip apart (its configuration, from the vendor's published
/// `core-isa.h`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// PRID.
    pub prid: u32,
    /// CONFIGID0 and CONFIGID1.
    pub config_id: [u32; 2],
    /// The interrupts of each level, 1 to 7.
    pub levels: [u32; 7],
    /// The interrupts the program sets and clears itself.
    pub software: u32,
    /// The interrupts taken on a rising edge and kept until INTCLEAR; the NMI is one.
    pub edge: u32,
    /// The interrupts of CCOMPARE0 to 2.
    pub timers: [u32; 3],
    /// PS.EXCM masks the interrupts up to this level.
    pub excm_level: u8,
    /// VECBASE after a reset.
    pub vecbase: u32,
}

impl Config {
    /// An ESP32's core: `app` for the second, APP_CPU.
    pub fn esp32(app: bool) -> Self {
        Config {
            prid: if app { 0xabab } else { 0xcdcd },
            config_id: [0xc2bc_fffe, 0x1cc5_fe96],
            levels: [
                0x0006_37ff,
                0x0038_0000,
                0x28c0_8800,
                0x5300_0000,
                0x8401_0000,
                0,
                0x0000_4000,
            ],
            software: 0x2000_0080,
            edge: 0x5040_0400 | 0x4000,
            timers: [1 << 6, 1 << 15, 1 << 16],
            excm_level: 3,
            vecbase: 0x4000_0000,
        }
    }
}

/// The vectors' offsets from VECBASE.
mod vector {
    pub const OVERFLOW: [u32; 3] = [0x000, 0x080, 0x100];
    pub const UNDERFLOW: [u32; 3] = [0x040, 0x0c0, 0x140];
    /// Of the interrupt levels 2 to 7.
    pub const LEVEL: [u32; 6] = [0x180, 0x1c0, 0x200, 0x240, 0x280, 0x2c0];
    pub const KERNEL: u32 = 0x300;
    pub const USER: u32 = 0x340;
    pub const DOUBLE: u32 = 0x3c0;
    /// The debug exception's level.
    pub const DEBUG_LEVEL: usize = 6;
}

/// Why [`Cpu::run`] stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Exit<E> {
    /// It reached the cycle asked for.
    Limit,
    /// The next instruction's access must wait for the rest of the chip
    /// ([`Fault::Later`]).
    Later,
    /// It executed WAITI, or still waits.
    Waiting,
    /// The program counter is at an illegal instruction the bus claims ([`Bus::hooked`]).
    Hook,
    /// The program counter is where the bus gives no code.
    NoCode,
    /// The bus stopped it.
    Stop(E),
}

/// What an instruction did instead of ending normally.
enum Trap<E> {
    /// A general exception with this cause and, if it has one, EXCVADDR.
    Exception(u32, Option<u32>),
    /// Registers of the window that it uses belong to another frame.
    Overflow,
    Exit(Exit<E>),
}

/// A core. A copy is a snapshot.
#[derive(Debug, Clone)]
pub struct Cpu {
    ar: [u32; 64],
    /// The window's first register: 4 · WINDOWBASE.
    base: u32,
    window_start: u16,
    /// How many groups of four registers past the first an instruction may use without an
    /// overflow, 0 to 3.
    free: u8,
    pc: u32,
    ps: u32,
    sar: u32,
    /// The loop registers; `loop_end` is LEND while a loop runs that PS.EXCM does not
    /// stop, and an address never reached otherwise.
    lbeg: u32,
    lend: u32,
    lcount: u32,
    loop_end: u32,
    br: u16,
    scompare1: u32,
    acc: i64,
    mr: [u32; 4],
    threadptr: u32,
    fr: [f32; 16],
    fcr: u32,
    fsr: u32,
    f64_state: [u32; 3],
    cpenable: u32,
    epc: [u32; 7],
    eps: [u32; 7],
    excsave: [u32; 7],
    depc: u32,
    exccause: u32,
    excvaddr: u32,
    debugcause: u32,
    vecbase: u32,
    misc: [u32; 4],
    /// Registers that only keep what is written: the debug ones, MEMCTL, ATOMCTL, ICOUNT.
    kept: [u32; 16],
    intenable: u32,
    /// The requests kept: software, edge and timer interrupts.
    latched: u32,
    /// The levels of the interrupt lines.
    lines: u32,
    /// The highest level of an interrupt to take now, or 0.
    due: u8,
    waiting: bool,
    /// The cycles it has run (and waited), CCOUNT's distance from them, and CCOMPARE0 to 2
    /// with the cycle each next equals CCOUNT at.
    cycle: u64,
    ccount_offset: u32,
    ccompare: [u32; 3],
    match_at: [u64; 3],
    next_match: u64,
    /// Where [`run`](Self::run) stops to look again: a CCOMPARE set nearer moves it.
    stop_at: u64,
    /// Set when the program reads CCOUNT.
    pub(crate) count_read: bool,
    config: Config,
}

/// An address no instruction ends at, for a loop that does not run.
const NOWHERE: u32 = 0;

fn kept_index(register: u8) -> Option<usize> {
    Some(match register {
        sr::IBREAKENABLE => 0,
        sr::MEMCTL => 1,
        sr::ATOMCTL => 2,
        sr::IBREAKA0 => 3,
        129 => 4,
        sr::DBREAKA0 => 5,
        145 => 6,
        sr::DBREAKC0 => 7,
        161 => 8,
        sr::ICOUNT => 9,
        sr::ICOUNTLEVEL => 10,
        // MMID, DDR and PREFCTL.
        89 => 11,
        104 => 12,
        40 => 13,
        _ => return None,
    })
}

impl Cpu {
    /// A core after a reset (ISA Table 4-107 on: PS = 0x1f, WINDOWBASE 0, WINDOWSTART 1),
    /// at `pc`.
    pub fn new(config: Config, pc: u32) -> Self {
        let mut cpu = Cpu {
            ar: [0; 64],
            base: 0,
            window_start: 1,
            free: 3,
            pc,
            ps: 0x1f,
            sar: 0,
            lbeg: 0,
            lend: 0,
            lcount: 0,
            loop_end: NOWHERE,
            br: 0,
            scompare1: 0,
            acc: 0,
            mr: [0; 4],
            threadptr: 0,
            fr: [0.0; 16],
            fcr: 0,
            fsr: 0,
            f64_state: [0; 3],
            cpenable: 0,
            epc: [0; 7],
            eps: [0; 7],
            excsave: [0; 7],
            depc: 0,
            exccause: 0,
            excvaddr: 0,
            debugcause: 0,
            vecbase: config.vecbase,
            misc: [0; 4],
            kept: [0; 16],
            intenable: 0,
            latched: 0,
            lines: 0,
            due: 0,
            waiting: false,
            cycle: 0,
            ccount_offset: 0,
            ccompare: [0; 3],
            match_at: [u64::MAX; 3],
            next_match: u64::MAX,
            count_read: false,
            stop_at: 0,
            config,
        };
        for k in 0..3 {
            cpu.schedule(k);
        }
        cpu.ps_changed();
        cpu
    }

    /// The program counter.
    pub fn pc(&self) -> u32 {
        self.pc
    }

    /// Sets it.
    pub fn set_pc(&mut self, pc: u32) {
        self.pc = pc;
    }

    /// Register `an` of the window (`n` past 15 reaches the windows after it).
    #[inline(always)]
    pub fn a(&self, n: u8) -> u32 {
        self.ar[(self.base + u32::from(n)) as usize & 63]
    }

    /// Writes it.
    #[inline(always)]
    pub fn set_a(&mut self, n: u8, value: u32) {
        self.ar[(self.base + u32::from(n)) as usize & 63] = value;
    }

    /// Floating-point register `fn`.
    pub fn f(&self, n: u8) -> f32 {
        self.fr[usize::from(n & 15)]
    }

    /// Writes it.
    pub fn set_f(&mut self, n: u8, value: f32) {
        self.fr[usize::from(n & 15)] = value;
    }

    /// PS.
    pub fn ps(&self) -> u32 {
        self.ps
    }

    /// Writes PS.
    pub fn set_ps(&mut self, ps: u32) {
        self.ps = ps & PS_BITS;
        self.ps_changed();
    }

    /// PS.CALLINC: which window the last windowed call goes to, 0 for `call0`'s.
    pub fn callinc(&self) -> u8 {
        (self.ps >> 16 & 3) as u8
    }

    /// The cycles it has run and waited.
    pub fn cycle(&self) -> u64 {
        self.cycle
    }

    /// Lets `cycles` pass without an instruction: asleep, or for a function the chip ran
    /// in the core's place.
    pub fn pass(&mut self, cycles: u64) {
        self.cycle += cycles;
        if self.cycle >= self.next_match {
            self.timers();
        }
    }

    /// Makes it wait for an interrupt, as WAITI does.
    pub fn wait(&mut self) {
        self.waiting = true;
    }

    /// Whether it waits for an interrupt (WAITI).
    pub fn is_waiting(&self) -> bool {
        self.waiting && self.due == 0
    }

    /// The cycle its next CCOMPARE match comes at, if its interrupt is enabled.
    pub fn next_timer(&self) -> Option<u64> {
        (0..3)
            .filter(|&k| self.intenable & self.config.timers[k] != 0)
            .map(|k| self.match_at[k])
            .min()
    }

    /// Gives it the levels of its interrupt lines, a bit an interrupt.
    pub fn set_lines(&mut self, lines: u32) {
        if lines != self.lines {
            self.latched |= lines & !self.lines & self.config.edge;
            self.lines = lines;
            self.refresh();
        }
    }

    /// Reads a special register, as RSR does; `None` for one it does not have.
    pub fn special(&self, register: u8) -> Option<u32> {
        Some(match register {
            sr::LBEG => self.lbeg,
            sr::LEND => self.lend,
            sr::LCOUNT => self.lcount,
            sr::SAR => self.sar,
            sr::BR => self.br.into(),
            sr::SCOMPARE1 => self.scompare1,
            sr::ACCLO => self.acc as u32,
            sr::ACCHI => (self.acc >> 32) as u32,
            32..=35 => self.mr[usize::from(register - sr::M0)],
            sr::WINDOWBASE => self.base / 4,
            sr::WINDOWSTART => self.window_start.into(),
            sr::CONFIGID0 => self.config.config_id[0],
            sr::CONFIGID1 => self.config.config_id[1],
            177..=183 => self.epc[usize::from(register - sr::EPC1)],
            sr::DEPC => self.depc,
            194..=199 => self.eps[usize::from(register - sr::EPS2) + 1],
            209..=215 => self.excsave[usize::from(register - sr::EXCSAVE1)],
            sr::CPENABLE => self.cpenable,
            sr::INTERRUPT => self.requests(),
            sr::INTENABLE => self.intenable,
            sr::PS => self.ps,
            sr::VECBASE => self.vecbase,
            sr::EXCCAUSE => self.exccause,
            sr::DEBUGCAUSE => self.debugcause,
            sr::CCOUNT => (self.cycle as u32).wrapping_add(self.ccount_offset),
            sr::PRID => self.config.prid,
            sr::EXCVADDR => self.excvaddr,
            240..=242 => self.ccompare[usize::from(register - sr::CCOMPARE0)],
            244..=247 => self.misc[usize::from(register - sr::MISC0)],
            _ => self.kept[kept_index(register)?],
        })
    }

    /// Writes a special register, as WSR does; false for one it does not have.
    pub fn set_special(&mut self, register: u8, value: u32) -> bool {
        match register {
            sr::LBEG => self.lbeg = value,
            sr::LEND => {
                self.lend = value;
                self.loop_changed();
            }
            sr::LCOUNT => {
                self.lcount = value;
                self.loop_changed();
            }
            sr::SAR => self.sar = value & 63,
            sr::BR => self.br = value as u16,
            sr::SCOMPARE1 => self.scompare1 = value,
            sr::ACCLO => self.acc = self.acc >> 32 << 32 | i64::from(value),
            sr::ACCHI => {
                self.acc = i64::from(value as i8) << 32 | self.acc & 0xffff_ffff;
            }
            32..=35 => self.mr[usize::from(register - sr::M0)] = value,
            sr::WINDOWBASE => {
                self.base = 4 * (value & 15);
                self.window_changed();
            }
            sr::WINDOWSTART => {
                self.window_start = value as u16;
                self.window_changed();
            }
            177..=183 => self.epc[usize::from(register - sr::EPC1)] = value,
            sr::DEPC => self.depc = value,
            194..=199 => self.eps[usize::from(register - sr::EPS2) + 1] = value & PS_BITS,
            209..=215 => self.excsave[usize::from(register - sr::EXCSAVE1)] = value,
            sr::CPENABLE => self.cpenable = value & 0xff,
            // INTSET.
            sr::INTERRUPT => {
                self.latched |= value & self.config.software;
                self.refresh();
            }
            sr::INTCLEAR => {
                self.latched &= !(value & (self.config.software | self.config.edge));
                self.refresh();
            }
            sr::INTENABLE => {
                self.intenable = value;
                self.refresh();
            }
            sr::PS => self.set_ps(value),
            sr::VECBASE => self.vecbase = value & !0x3ff,
            sr::EXCCAUSE => self.exccause = value & 63,
            sr::CCOUNT => {
                self.ccount_offset = value.wrapping_sub(self.cycle as u32);
                for k in 0..3 {
                    self.schedule(k);
                }
            }
            sr::EXCVADDR => self.excvaddr = value,
            240..=242 => {
                let k = usize::from(register - sr::CCOMPARE0);
                self.ccompare[k] = value;
                // Writing CCOMPAREn clears its request.
                self.latched &= !self.config.timers[k];
                self.schedule(k);
                self.refresh();
            }
            244..=247 => self.misc[usize::from(register - sr::MISC0)] = value,
            // Read-only: the write does nothing.
            sr::CONFIGID0 | sr::CONFIGID1 | sr::PRID | sr::DEBUGCAUSE => {}
            _ => match kept_index(register) {
                Some(k) => self.kept[k] = value,
                None => return false,
            },
        }
        true
    }

    /// The cycle at which CCOUNT next equals CCOMPARE`k`, after the current one.
    fn schedule(&mut self, k: usize) {
        let ccount = (self.cycle as u32).wrapping_add(self.ccount_offset);
        let ahead = self.ccompare[k].wrapping_sub(ccount);
        let ahead = if ahead == 0 { 1 << 32 } else { ahead.into() };
        self.match_at[k] = self.cycle + ahead;
        self.next_match = self.match_at.into_iter().min().unwrap_or(u64::MAX);
        self.stop_at = self.stop_at.min(self.next_match);
    }

    /// The CCOMPARE matches up to the current cycle.
    #[cold]
    fn timers(&mut self) {
        for k in 0..3 {
            while self.match_at[k] <= self.cycle {
                self.latched |= self.config.timers[k];
                self.match_at[k] += 1 << 32;
            }
        }
        self.next_match = self.match_at.into_iter().min().unwrap_or(u64::MAX);
        self.refresh();
    }

    fn requests(&self) -> u32 {
        self.latched | self.lines & !self.config.edge
    }

    /// PS.INTLEVEL as PS.EXCM raises it.
    fn current_level(&self) -> u8 {
        let level = (self.ps & INTLEVEL) as u8;
        if self.ps & EXCM != 0 {
            level.max(self.config.excm_level)
        } else {
            level
        }
    }

    /// Looks again for an interrupt to take.
    fn refresh(&mut self) {
        let active = self.requests() & self.intenable;
        self.due = if active == 0 {
            0
        } else {
            let above = usize::from(self.current_level());
            // Level 7 is the NMI: PS.INTLEVEL does not mask it (INTENABLE does not either,
            // but its line is only connected when the program wants it).
            (above.min(6)..7)
                .rev()
                .find(|&k| active & self.config.levels[k] != 0)
                .map_or(0, |k| k as u8 + 1)
        };
    }

    fn ps_changed(&mut self) {
        self.window_changed();
        self.loop_changed();
        self.refresh();
    }

    fn window_changed(&mut self) {
        self.free = if self.ps & (WOE | EXCM) == WOE {
            let after = self.window_start.rotate_right(self.base / 4) >> 1;
            (after | 1 << 3).trailing_zeros() as u8
        } else {
            3
        };
    }

    fn loop_changed(&mut self) {
        self.loop_end = if self.lcount != 0 && self.ps & EXCM == 0 {
            self.lend
        } else {
            NOWHERE
        };
    }

    /// Goes to a vector as a general exception with this cause.
    pub fn raise(&mut self, cause: u32, address: Option<u32>) {
        self.exccause = cause;
        if let Some(address) = address {
            self.excvaddr = address;
        }
        let offset = if self.ps & EXCM != 0 {
            self.depc = self.pc;
            vector::DOUBLE
        } else {
            self.epc[0] = self.pc;
            if self.ps & UM != 0 {
                vector::USER
            } else {
                vector::KERNEL
            }
        };
        self.ps |= EXCM;
        self.pc = self.vecbase + offset;
        self.ps_changed();
    }

    /// Goes to the vector of level `level` (2 to 7).
    fn raise_level(&mut self, level: usize) {
        self.epc[level - 1] = self.pc;
        self.eps[level - 1] = self.ps;
        self.ps = self.ps & !INTLEVEL | level as u32 | EXCM;
        self.pc = self.vecbase + vector::LEVEL[level - 2];
        self.ps_changed();
    }

    #[cold]
    fn take_interrupt(&mut self) {
        self.waiting = false;
        match self.due {
            1 => self.raise(LEVEL1_INTERRUPT, None),
            level => {
                if level == 7 {
                    // Its line's edge is taken once.
                    self.latched &= !self.config.levels[6];
                }
                self.raise_level(level.into());
            }
        }
    }

    /// The window exception for an instruction that uses the registers of group `used`
    /// (ISA §4.7.1.4, WindowCheck).
    #[cold]
    fn overflow(&mut self) {
        let from = self.base / 4;
        let started = |k: u32| self.window_start >> ((from + k) & 15) & 1 != 0;
        // The first group used that starts another frame, and that frame's size.
        let n = u32::from(self.free) + 1;
        let size = if started(n + 1) {
            0
        } else if started(n + 2) {
            1
        } else {
            2
        };
        self.epc[0] = self.pc;
        self.ps = self.ps & !OWB | from << 8 | EXCM;
        self.base = 4 * ((from + n) & 15);
        self.pc = self.vecbase + vector::OVERFLOW[size];
        self.ps_changed();
    }

    /// Runs instructions until the cycle `until`, or for the first other reason of
    /// [`Exit`]. An instruction starts only before `until`; the program counter is always
    /// between instructions.
    pub fn run<B: Bus>(
        &mut self,
        bus: &mut B,
        cache: &mut DecodeCache,
        until: u64,
    ) -> Exit<B::Error> {
        loop {
            if self.cycle >= self.next_match {
                self.timers();
            }
            if self.due != 0 {
                self.take_interrupt();
            } else if self.waiting {
                return Exit::Waiting;
            }
            self.stop_at = until.min(self.next_match);
            if self.cycle >= until {
                return Exit::Limit;
            }
            while self.cycle < self.stop_at {
                let exit = match bus.code_version() {
                    Some(version) => self.ready(bus, cache, version),
                    None => self.alone(bus, cache),
                };
                if exit.is_some() {
                    return exit.unwrap_or(Exit::Limit);
                }
                if self.due != 0 || self.waiting {
                    break;
                }
            }
        }
    }

    /// Runs the block at the program counter, or at the vector of an interrupt to take, before
    /// the cycle `until` and the next timer, and says why the run stops there, if it does.
    /// `None` if it is there, or waits.
    #[inline]
    pub(crate) fn next_block<B: Bus>(
        &mut self,
        bus: &mut B,
        cache: &mut DecodeCache,
        until: u64,
    ) -> Option<Option<Exit<B::Error>>> {
        self.stop_at = until.min(self.next_match);
        if self.cycle >= self.stop_at {
            return None;
        }
        if self.due != 0 {
            self.take_interrupt();
        } else if self.waiting {
            return None;
        }
        let version = bus.code_version()?;
        Some(self.ready(bus, cache, version))
    }

    /// The cycle of the next match of a CCOMPARE.
    pub fn next_match(&self) -> u64 {
        self.next_match
    }

    /// Goes through a loop of `round` cycles `rounds` times more, which changes nothing else.
    pub(crate) fn pass_rounds(&mut self, rounds: u64, round: u64) {
        self.cycle += rounds * round;
    }

    /// Whether everything but the time is as in `other`.
    pub(crate) fn is_as(&self, other: &Cpu) -> bool {
        // (Every field is named, so that a new one cannot be forgotten.)
        let Cpu {
            ar,
            base,
            window_start,
            free,
            pc,
            ps,
            sar,
            lbeg,
            lend,
            lcount,
            loop_end,
            br,
            scompare1,
            acc,
            mr,
            threadptr,
            fr,
            fcr,
            fsr,
            f64_state,
            cpenable,
            epc,
            eps,
            excsave,
            depc,
            exccause,
            excvaddr,
            debugcause,
            vecbase,
            misc,
            kept,
            intenable,
            latched,
            lines,
            due,
            waiting,
            cycle: _,
            ccount_offset,
            ccompare,
            match_at,
            next_match,
            stop_at: _,
            count_read: _,
            config,
        } = other;
        let bits = |f: &[f32; 16]| f.map(f32::to_bits);
        self.ar == *ar
            && (self.base, self.window_start, self.free) == (*base, *window_start, *free)
            && (self.pc, self.ps, self.sar) == (*pc, *ps, *sar)
            && (self.lbeg, self.lend, self.lcount) == (*lbeg, *lend, *lcount)
            && (self.loop_end, self.br, self.scompare1) == (*loop_end, *br, *scompare1)
            && (self.acc, self.mr, self.threadptr) == (*acc, *mr, *threadptr)
            && (bits(&self.fr), self.fcr, self.fsr) == (bits(fr), *fcr, *fsr)
            && (self.f64_state, self.cpenable) == (*f64_state, *cpenable)
            && (self.epc, self.eps, self.excsave) == (*epc, *eps, *excsave)
            && (self.depc, self.exccause, self.excvaddr) == (*depc, *exccause, *excvaddr)
            && (self.debugcause, self.vecbase) == (*debugcause, *vecbase)
            && (self.misc, self.kept, self.intenable) == (*misc, *kept, *intenable)
            && (self.latched, self.lines) == (*latched, *lines)
            && (self.due, self.waiting) == (*due, *waiting)
            && (self.ccount_offset, self.ccompare) == (*ccount_offset, *ccompare)
            && (self.match_at, self.next_match) == (*match_at, *next_match)
            && self.config == *config
    }

    /// Runs the instruction at the program counter; why the run stops there, if it does.
    #[inline(always)]
    fn alone<B: Bus>(&mut self, bus: &mut B, cache: &mut DecodeCache) -> Option<Exit<B::Error>> {
        let Some(word) = bus.code(self.pc) else {
            return Some(Exit::NoCode);
        };
        let insn = cache.get(self.pc, word);
        self.one(bus, insn)
    }

    /// Runs `insn`, at the program counter.
    #[inline(always)]
    fn one<B: Bus>(&mut self, bus: &mut B, insn: Insn) -> Option<Exit<B::Error>> {
        let trap = if insn.window > self.free {
            Err(Trap::Overflow)
        } else {
            self.execute(bus, insn)
        };
        match trap {
            Ok(()) => self.cycle += 1,
            Err(Trap::Exit(Exit::Later)) if bus.turn(self.cycle) => {
                match self.again(bus, insn) {
                    Ok(()) => self.cycle += 1,
                    Err(trap) => {
                        if let Some(exit) = self.trap(bus, trap) {
                            return Some(exit);
                        }
                    }
                }
                if bus.after() {
                    return Some(Exit::Limit);
                }
            }
            Err(trap) => return self.trap(bus, trap),
        }
        None
    }

    /// The same, for an instruction inside a block.
    #[inline(never)]
    fn one_aside<B: Bus>(&mut self, bus: &mut B, insn: Insn) -> Option<Exit<B::Error>> {
        self.one(bus, insn)
    }

    #[cold]
    fn alone_aside<B: Bus>(
        &mut self,
        bus: &mut B,
        cache: &mut DecodeCache,
    ) -> Option<Exit<B::Error>> {
        self.alone(bus, cache)
    }

    /// Runs the block at the program counter, whose instructions nothing can come between, as
    /// far as the cycle `stop_at`.
    #[inline(always)]
    fn ready<B: Bus>(
        &mut self,
        bus: &mut B,
        cache: &mut DecodeCache,
        version: u64,
    ) -> Option<Exit<B::Error>> {
        if !cache.prepare(bus, version, self.pc, self.loop_end) {
            return self.alone_aside(bus, cache);
        }
        let block = cache.block(self.pc);
        let left = self.stop_at - self.cycle;
        let mut count = left.min(block.len.into()) as usize;
        if block.window > self.free {
            count = count.min(cache.fits(block, self.free));
        }
        // (What a loop's last instruction does if it goes to the loop's end is `execute`'s.)
        if block.leaves && block.end == self.loop_end {
            count = count.min(block.len as usize - 1);
        }
        if count == 0 {
            return self.alone_aside(bus, cache);
        }
        self.block(bus, cache, block, count)
    }

    /// Runs the first `count` instructions of `block`, as [`execute`](Self::execute) does each.
    #[inline(always)]
    fn block<B: Bus>(
        &mut self,
        bus: &mut B,
        cache: &DecodeCache,
        block: &Block,
        count: usize,
    ) -> Option<Exit<B::Error>> {
        let start = self.cycle;
        let base = self.base;
        macro_rules! a {
            ($n:expr) => {
                self.ar[(base + u32::from($n)) as usize & 63]
            };
        }
        let mut steps = cache.steps(block, count).iter();
        while let Some(step) = steps.next() {
            // Which of the block's steps this is. (Worked out where it is asked for: a count
            // kept at each step would cost as much as the step.)
            macro_rules! k {
                () => {
                    count - 1 - steps.len()
                };
            }
            let (op, r, s, t, imm) = (step.op, step.r, step.s, step.t, step.imm);
            // What this instruction does alone: all of it, or what its quick form leaves.
            macro_rules! alone {
                () => {{
                    let place = cache.place(block, k!());
                    self.pc = place.pc;
                    self.cycle = start + k!() as u64;
                    let version = bus.code_version();
                    let exit = self.one_aside(bus, place.insn);
                    let next = place.pc.wrapping_add(place.insn.len.into());
                    if exit.is_some()
                        || steps.len() == 0
                        || self.pc != next
                        || self.due != 0
                        || self.waiting
                        || bus.code_version() != version
                    {
                        return exit;
                    }
                    continue;
                }};
            }
            macro_rules! load {
                ($width:expr, $address:expr) => {
                    match bus.quick_load($address, $width) {
                        Some(v) => v,
                        None => alone!(),
                    }
                };
            }
            macro_rules! store {
                ($width:expr) => {
                    if !bus.quick_store(a!(s).wrapping_add(imm), $width, a!(t)) {
                        alone!()
                    }
                };
            }
            macro_rules! go {
                ($to:expr) => {{
                    self.pc = $to;
                    self.cycle = start + k!() as u64 + 1;
                    return None;
                }};
            }
            macro_rules! branch {
                ($taken:expr) => {
                    if $taken {
                        go!(imm)
                    }
                };
            }
            use Op::*;
            match op {
                L32i => a!(t) = load!(Width::Word, a!(s).wrapping_add(imm)),
                L32r => a!(t) = load!(Width::Word, imm),
                L8ui => a!(t) = load!(Width::Byte, a!(s).wrapping_add(imm)),
                L16ui => a!(t) = load!(Width::Half, a!(s).wrapping_add(imm)),
                L16si => a!(t) = load!(Width::Half, a!(s).wrapping_add(imm)) as i16 as u32,
                S32i => store!(Width::Word),
                S8i => store!(Width::Byte),
                S16i => store!(Width::Half),
                Movi => a!(t) = imm,
                Mov => a!(t) = a!(s),
                Addi => a!(t) = a!(s).wrapping_add(imm),
                Add => a!(r) = a!(s).wrapping_add(a!(t)),
                Addx2 => a!(r) = (a!(s) << 1).wrapping_add(a!(t)),
                Addx4 => a!(r) = (a!(s) << 2).wrapping_add(a!(t)),
                Addx8 => a!(r) = (a!(s) << 3).wrapping_add(a!(t)),
                Sub => a!(r) = a!(s).wrapping_sub(a!(t)),
                Subx2 => a!(r) = (a!(s) << 1).wrapping_sub(a!(t)),
                Subx4 => a!(r) = (a!(s) << 2).wrapping_sub(a!(t)),
                Subx8 => a!(r) = (a!(s) << 3).wrapping_sub(a!(t)),
                And => a!(r) = a!(s) & a!(t),
                Or => a!(r) = a!(s) | a!(t),
                Xor => a!(r) = a!(s) ^ a!(t),
                Neg => a!(r) = a!(t).wrapping_neg(),
                Abs => a!(r) = (a!(t) as i32).unsigned_abs(),
                Extui => a!(r) = a!(t) >> (imm & 31) & ((1u32 << (s & 31)) - 1),
                Slli => a!(r) = a!(s) << (imm & 31),
                Srli => a!(r) = a!(t) >> (imm & 31),
                Srai => a!(r) = (a!(t) as i32 >> (imm & 31)) as u32,
                Beqz => branch!(a!(s) == 0),
                Bnez => branch!(a!(s) != 0),
                Bltz => branch!((a!(s) as i32) < 0),
                Bgez => branch!((a!(s) as i32) >= 0),
                Beqi => branch!(a!(s) as i32 == B4CONST[usize::from(r & 15)]),
                Bnei => branch!(a!(s) as i32 != B4CONST[usize::from(r & 15)]),
                Blti => branch!((a!(s) as i32) < B4CONST[usize::from(r & 15)]),
                Bgei => branch!((a!(s) as i32) >= B4CONST[usize::from(r & 15)]),
                Bltui => branch!(a!(s) < B4CONSTU[usize::from(r & 15)] as u32),
                Bgeui => branch!(a!(s) >= B4CONSTU[usize::from(r & 15)] as u32),
                Beq => branch!(a!(s) == a!(t)),
                Bne => branch!(a!(s) != a!(t)),
                Blt => branch!((a!(s) as i32) < a!(t) as i32),
                Bge => branch!((a!(s) as i32) >= a!(t) as i32),
                Bltu => branch!(a!(s) < a!(t)),
                Bgeu => branch!(a!(s) >= a!(t)),
                Bany => branch!(a!(s) & a!(t) != 0),
                Bnone => branch!(a!(s) & a!(t) == 0),
                Ball => branch!(!a!(s) & a!(t) == 0),
                Bnall => branch!(!a!(s) & a!(t) != 0),
                Bbc => branch!(a!(s) >> (a!(t) & 31) & 1 == 0),
                Bbs => branch!(a!(s) >> (a!(t) & 31) & 1 != 0),
                Bbci => branch!(a!(s) >> (t & 31) & 1 == 0),
                Bbsi => branch!(a!(s) >> (t & 31) & 1 != 0),
                Bf => branch!(self.br >> (s & 15) & 1 == 0),
                Bt => branch!(self.br >> (s & 15) & 1 != 0),
                J => go!(imm),
                Jx => go!(a!(s)),
                Call0 => {
                    a!(0u8) = block.end;
                    go!(imm)
                }
                Callx0 => {
                    let to = a!(s);
                    a!(0u8) = block.end;
                    go!(to)
                }
                Call4 => {
                    self.call(t, block.end);
                    go!(imm)
                }
                Callx4 => {
                    let to = a!(s);
                    self.call(t, block.end);
                    go!(to)
                }
                Entry => {
                    if !self.entry(s, imm) {
                        alone!()
                    }
                    go!(block.end)
                }
                Retw => {
                    // (It leaves the program counter where it is if it cannot return.)
                    self.pc = cache.place(block, k!()).pc;
                    if self.retw::<()>().is_err() {
                        alone!()
                    }
                    self.cycle = start + k!() as u64 + 1;
                    return None;
                }
                Loop => {
                    self.lcount = a!(s).wrapping_sub(1);
                    self.lbeg = block.end;
                    self.lend = imm;
                    self.loop_changed();
                    go!(block.end)
                }
                Srl => a!(r) = funnel(0, a!(t), self.sar),
                Sll => a!(r) = funnel(a!(s), 0, self.sar),
                Sra => a!(r) = funnel((a!(t) as i32 >> 31) as u32, a!(t), self.sar),
                Src => a!(r) = funnel(a!(s), a!(t), self.sar),
                Ssr => self.sar = a!(s) & 31,
                Ssl => self.sar = 32 - (a!(s) & 31),
                Ssa8l => self.sar = (a!(s) & 3) * 8,
                Ssai => self.sar = imm,
                Mull => a!(r) = a!(s).wrapping_mul(a!(t)),
                Moveqz => {
                    if a!(t) == 0 {
                        a!(r) = a!(s);
                    }
                }
                Movnez => {
                    if a!(t) != 0 {
                        a!(r) = a!(s);
                    }
                }
                Movltz => {
                    if (a!(t) as i32) < 0 {
                        a!(r) = a!(s);
                    }
                }
                Movgez => {
                    if (a!(t) as i32) >= 0 {
                        a!(r) = a!(s);
                    }
                }
                Nop => {}
                Rsr => {
                    // (CCOUNT is as of this instruction.)
                    self.cycle = start + k!() as u64;
                    self.count_read |= imm == u32::from(sr::CCOUNT);
                    match self.special(imm as u8) {
                        Some(v) => a!(t) = v,
                        None => alone!(),
                    }
                }
                Wsr => {
                    self.cycle = start + k!() as u64;
                    if !self.set_special(imm as u8, a!(t)) {
                        alone!()
                    }
                    go!(block.end)
                }
                Rsil => {
                    let old = self.ps;
                    a!(t) = old;
                    self.set_ps(old & !INTLEVEL | imm);
                    go!(block.end)
                }
                S32c1i => {
                    let address = a!(s).wrapping_add(imm);
                    let old = load!(Width::Word, address);
                    if old == self.scompare1 && !bus.quick_store(address, Width::Word, a!(t)) {
                        alone!()
                    }
                    a!(t) = old;
                }
                Rfwo | Rfwu => {
                    let to = self.epc[0];
                    self.return_from_window(op == Rfwo);
                    go!(to)
                }
                Rfe => {
                    let to = self.epc[0];
                    self.set_ps(self.ps & !EXCM);
                    go!(to)
                }
                Rfi if (1..=7).contains(&imm) => {
                    let to = self.epc[imm as usize - 1];
                    self.set_ps(self.eps[imm as usize - 1]);
                    go!(to)
                }
                Nsau => a!(t) = a!(s).leading_zeros(),
                Min => a!(r) = (a!(s) as i32).min(a!(t) as i32) as u32,
                Max => a!(r) = (a!(s) as i32).max(a!(t) as i32) as u32,
                Minu => a!(r) = a!(s).min(a!(t)),
                Maxu => a!(r) = a!(s).max(a!(t)),
                Sext => {
                    let up = (31 - imm) & 31;
                    a!(r) = ((a!(s) << up) as i32 >> up) as u32;
                }
                Mul16u => a!(r) = (a!(s) & 0xffff) * (a!(t) & 0xffff),
                Mul16s => {
                    a!(r) = (i32::from(a!(s) as i16) * i32::from(a!(t) as i16)) as u32;
                }
                Muluh => a!(r) = ((u64::from(a!(s)) * u64::from(a!(t))) >> 32) as u32,
                Quou if a!(t) != 0 => a!(r) = a!(s) / a!(t),
                Remu if a!(t) != 0 => a!(r) = a!(s) % a!(t),
                Quos if a!(t) != 0 => {
                    a!(r) = (a!(s) as i32).wrapping_div(a!(t) as i32) as u32;
                }
                Rems if a!(t) != 0 => {
                    a!(r) = (a!(s) as i32).wrapping_rem(a!(t) as i32) as u32;
                }
                Movf => {
                    if self.br >> (t & 15) & 1 == 0 {
                        a!(r) = a!(s);
                    }
                }
                Movt => {
                    if self.br >> (t & 15) & 1 != 0 {
                        a!(r) = a!(s);
                    }
                }
                _ => alone!(),
            }
        }
        self.cycle = start + count as u64;
        if count < block.len as usize {
            self.pc = cache.place(block, count).pc;
        } else if block.end == self.loop_end {
            // Round the hardware loop again.
            self.lcount -= 1;
            self.pc = self.lbeg;
            self.loop_changed();
        } else {
            self.pc = block.end;
        }
        None
    }

    /// ENTRY with register `s` and a frame of `size` bytes; false, with nothing changed, if it
    /// raises an exception.
    #[inline(always)]
    fn entry(&mut self, s: u8, size: u32) -> bool {
        let callinc = self.callinc();
        if s > 3 || self.ps & (WOE | EXCM) != WOE || callinc > self.free {
            return false;
        }
        let sp = self.a(s).wrapping_sub(size);
        self.set_a(callinc << 2 | s, sp);
        self.base = (self.base + 4 * u32::from(callinc)) & 63;
        self.window_start |= 1 << (self.base / 4);
        self.window_changed();
        true
    }

    /// What RFWO (after an overflow) and RFWU do, all but the jump to EPC1.
    fn return_from_window(&mut self, overflow: bool) {
        let bit = 1 << (self.base / 4);
        if overflow {
            self.window_start &= !bit;
        } else {
            self.window_start |= bit;
        }
        self.base = 4 * (self.ps >> 8 & 15);
        self.set_ps(self.ps & !EXCM);
    }

    /// [`execute`](Self::execute), for an access to a peripheral.
    #[inline(never)]
    fn again<B: Bus>(&mut self, bus: &mut B, insn: Insn) -> Result<(), Trap<B::Error>> {
        self.execute(bus, insn)
    }

    #[cold]
    fn trap<B: Bus>(&mut self, bus: &mut B, trap: Trap<B::Error>) -> Option<Exit<B::Error>> {
        match trap {
            Trap::Overflow => self.overflow(),
            Trap::Exception(ILLEGAL_INSTRUCTION, _) if bus.hooked(self.pc) => {
                return Some(Exit::Hook);
            }
            Trap::Exception(cause, address) => self.raise(cause, address),
            Trap::Exit(exit) => return Some(exit),
        }
        self.cycle += 1;
        None
    }

    fn data<B: Bus>(fault: Fault<B::Error>, address: u32, write: bool) -> Trap<B::Error> {
        match fault {
            Fault::Prohibited => Trap::Exception(
                if write {
                    STORE_PROHIBITED
                } else {
                    LOAD_PROHIBITED
                },
                Some(address),
            ),
            Fault::Refused => Trap::Exception(LOAD_STORE_ERROR, Some(address)),
            Fault::Later => Trap::Exit(Exit::Later),
            Fault::Stop(e) => Trap::Exit(Exit::Stop(e)),
        }
    }

    /// Executes `insn`, at the program counter: what it changes, the program counter
    /// included, or what stopped it, with nothing changed.
    #[inline(always)]
    fn execute<B: Bus>(&mut self, bus: &mut B, insn: Insn) -> Result<(), Trap<B::Error>> {
        use Op::*;
        let Insn { op, r, s, t, .. } = insn;
        let mut next = self.pc.wrapping_add(insn.len.into());
        // The hardware loop: the instruction that ends at LEND goes back to LBEG.
        if next == self.loop_end {
            // (An instruction that stops before its end is run again: LCOUNT is changed
            // only once nothing can stop it, below.)
            return self.at_loop_end(bus, insn);
        }
        macro_rules! load {
            ($width:expr, $address:expr) => {{
                let address: u32 = $address;
                match bus.load(address, $width) {
                    Ok(v) => v,
                    Err(fault) => return Err(Self::data::<B>(fault, address, false)),
                }
            }};
        }
        macro_rules! store {
            ($width:expr, $address:expr, $value:expr) => {{
                let address: u32 = $address;
                if let Err(fault) = bus.store(address, $width, $value) {
                    return Err(Self::data::<B>(fault, address, true));
                }
            }};
        }
        let offset = |cpu: &Self| cpu.a(s).wrapping_add(insn.imm as u32);
        macro_rules! branch {
            ($taken:expr) => {
                if $taken {
                    next = self.pc.wrapping_add(insn.imm as u32);
                }
            };
        }
        match op {
            L32i | L32ai => {
                let v = load!(Width::Word, offset(self));
                self.set_a(t, v);
            }
            L32r => {
                let v = load!(Width::Word, insn.target(self.pc));
                self.set_a(t, v);
            }
            L8ui => {
                let v = load!(Width::Byte, offset(self));
                self.set_a(t, v);
            }
            L16ui => {
                let v = load!(Width::Half, offset(self));
                self.set_a(t, v);
            }
            L16si => {
                let v = load!(Width::Half, offset(self));
                self.set_a(t, v as i16 as u32);
            }
            S32i | S32ri => store!(Width::Word, offset(self), self.a(t)),
            S8i => store!(Width::Byte, offset(self), self.a(t)),
            S16i => store!(Width::Half, offset(self), self.a(t)),
            Movi => self.set_a(t, insn.imm as u32),
            Mov => self.set_a(t, self.a(s)),
            Addi | Addmi => self.set_a(t, offset(self)),
            Add => self.set_a(r, self.a(s).wrapping_add(self.a(t))),
            Addx2 => self.set_a(r, (self.a(s) << 1).wrapping_add(self.a(t))),
            Addx4 => self.set_a(r, (self.a(s) << 2).wrapping_add(self.a(t))),
            Addx8 => self.set_a(r, (self.a(s) << 3).wrapping_add(self.a(t))),
            Sub => self.set_a(r, self.a(s).wrapping_sub(self.a(t))),
            Subx2 => self.set_a(r, (self.a(s) << 1).wrapping_sub(self.a(t))),
            Subx4 => self.set_a(r, (self.a(s) << 2).wrapping_sub(self.a(t))),
            Subx8 => self.set_a(r, (self.a(s) << 3).wrapping_sub(self.a(t))),
            And => self.set_a(r, self.a(s) & self.a(t)),
            Or => self.set_a(r, self.a(s) | self.a(t)),
            Xor => self.set_a(r, self.a(s) ^ self.a(t)),
            Neg => self.set_a(r, self.a(t).wrapping_neg()),
            Abs => self.set_a(r, (self.a(t) as i32).unsigned_abs()),
            Extui => {
                let mask = (1u32 << s) - 1;
                self.set_a(r, self.a(t) >> insn.imm & mask);
            }
            Slli => self.set_a(r, shl(self.a(s), insn.imm as u32)),
            Srli => self.set_a(r, self.a(t) >> insn.imm),
            Srai => self.set_a(r, (self.a(t) as i32 >> insn.imm) as u32),
            Beqz => branch!(self.a(s) == 0),
            Bnez => branch!(self.a(s) != 0),
            Bltz => branch!((self.a(s) as i32) < 0),
            Bgez => branch!((self.a(s) as i32) >= 0),
            Beqi => branch!(self.a(s) as i32 == insn.compared()),
            Bnei => branch!(self.a(s) as i32 != insn.compared()),
            Blti => branch!((self.a(s) as i32) < insn.compared()),
            Bgei => branch!((self.a(s) as i32) >= insn.compared()),
            Bltui => branch!(self.a(s) < insn.compared() as u32),
            Bgeui => branch!(self.a(s) >= insn.compared() as u32),
            Beq => branch!(self.a(s) == self.a(t)),
            Bne => branch!(self.a(s) != self.a(t)),
            Blt => branch!((self.a(s) as i32) < self.a(t) as i32),
            Bge => branch!((self.a(s) as i32) >= self.a(t) as i32),
            Bltu => branch!(self.a(s) < self.a(t)),
            Bgeu => branch!(self.a(s) >= self.a(t)),
            Bany => branch!(self.a(s) & self.a(t) != 0),
            Bnone => branch!(self.a(s) & self.a(t) == 0),
            Ball => branch!(!self.a(s) & self.a(t) == 0),
            Bnall => branch!(!self.a(s) & self.a(t) != 0),
            Bbc => branch!(self.a(s) >> (self.a(t) & 31) & 1 == 0),
            Bbs => branch!(self.a(s) >> (self.a(t) & 31) & 1 != 0),
            Bbci => branch!(self.a(s) >> t & 1 == 0),
            Bbsi => branch!(self.a(s) >> t & 1 != 0),
            Bf => branch!(self.br >> s & 1 == 0),
            Bt => branch!(self.br >> s & 1 != 0),
            J => next = self.pc.wrapping_add(insn.imm as u32),
            Jx => next = self.a(s),
            Call0 => {
                self.set_a(0, next);
                next = insn.target(self.pc);
            }
            Callx0 => {
                let to = self.a(s);
                self.set_a(0, next);
                next = to;
            }
            Ret => next = self.a(0),
            Call4 | Call8 | Call12 => {
                self.call(insn.window, next);
                next = insn.target(self.pc);
            }
            Callx4 | Callx8 | Callx12 => {
                let to = self.a(s);
                let n = 1 + (op as u8 - Callx4 as u8);
                self.call(n, next);
                next = to;
            }
            Entry => {
                if s > 3 || self.ps & (WOE | EXCM) != WOE {
                    return Err(Trap::Exception(ILLEGAL_INSTRUCTION, None));
                }
                if !self.entry(s, insn.imm as u32) {
                    return Err(Trap::Overflow);
                }
            }
            Retw => return self.retw(),
            Srl => self.set_a(r, funnel(0, self.a(t), self.sar)),
            Sll => self.set_a(r, funnel(self.a(s), 0, self.sar)),
            Sra => self.set_a(
                r,
                funnel((self.a(t) as i32 >> 31) as u32, self.a(t), self.sar),
            ),
            Src => self.set_a(r, funnel(self.a(s), self.a(t), self.sar)),
            Ssr => self.sar = self.a(s) & 31,
            Ssl => self.sar = 32 - (self.a(s) & 31),
            Ssa8l => self.sar = (self.a(s) & 3) * 8,
            Ssa8b => self.sar = 32 - (self.a(s) & 3) * 8,
            Ssai => self.sar = insn.imm as u32,
            Mull => self.set_a(r, self.a(s).wrapping_mul(self.a(t))),
            Moveqz if self.a(t) == 0 => self.set_a(r, self.a(s)),
            Movnez if self.a(t) != 0 => self.set_a(r, self.a(s)),
            Movltz if (self.a(t) as i32) < 0 => self.set_a(r, self.a(s)),
            Movgez if (self.a(t) as i32) >= 0 => self.set_a(r, self.a(s)),
            Moveqz | Movnez | Movltz | Movgez | Nop | Memw | Isync | Sync => {}
            Loop | Loopnez | Loopgtz => {
                let count = self.a(s);
                self.lcount = count.wrapping_sub(1);
                self.lbeg = next;
                self.lend = insn.target(self.pc);
                self.loop_changed();
                if op == Loopnez && count == 0 || op == Loopgtz && count as i32 <= 0 {
                    next = self.lend;
                }
            }
            _ => return self.rare(bus, insn, next),
        }
        self.pc = next;
        Ok(())
    }

    /// The last instruction of a hardware loop: executed with the loop put aside, then
    /// back to LBEG unless it went elsewhere.
    #[inline(never)]
    fn at_loop_end<B: Bus>(&mut self, bus: &mut B, insn: Insn) -> Result<(), Trap<B::Error>> {
        let end = std::mem::replace(&mut self.loop_end, NOWHERE);
        let (lcount, ps) = (self.lcount, self.ps);
        // A branch taken to LEND itself leaves the loop: only going on to it loops back.
        // (Its target is moved by 1 here to tell the two apart.)
        let mut moved = insn;
        let leaves = insn.op.branches() && self.pc.wrapping_add(insn.imm as u32) == end;
        moved.imm += i32::from(leaves);
        let result = self.execute(bus, moved);
        if result.is_err() {
            self.loop_end = end;
            return result;
        }
        if leaves && self.pc == end.wrapping_add(1) {
            self.pc = end;
        } else if self.pc == end && self.lcount == lcount && self.ps & EXCM == 0 && ps & EXCM == 0 {
            self.lcount = lcount - 1;
            self.pc = self.lbeg;
        }
        self.loop_changed();
        Ok(())
    }

    #[inline(always)]
    fn call(&mut self, n: u8, back: u32) {
        self.ps = self.ps & !CALLINC | u32::from(n) << 16;
        self.set_a(n << 2, u32::from(n) << 30 | back & 0x3fff_ffff);
    }

    /// RETW (ISA §8.3.279).
    #[inline(always)]
    fn retw<E>(&mut self) -> Result<(), Trap<E>> {
        let a0 = self.a(0);
        let n = a0 >> 30;
        let from = self.base / 4;
        // The frame the caller's window should start, and how far before this one it does.
        let before = self.window_start.rotate_right(from) >> 13;
        let m = if before & 4 != 0 {
            1
        } else if before & 2 != 0 {
            2
        } else if before & 1 != 0 {
            3
        } else {
            0
        };
        if n == 0 || m != 0 && m != n || self.ps & (WOE | EXCM) != WOE {
            return Err(Trap::Exception(ILLEGAL_INSTRUCTION, None));
        }
        let to = from.wrapping_sub(n) & 15;
        self.base = 4 * to;
        if self.window_start >> to & 1 != 0 {
            self.window_start &= !(1 << from);
            self.pc = self.pc & 0xc000_0000 | a0 & 0x3fff_ffff;
            self.window_changed();
        } else {
            // Underflow: the handler loads the caller's registers and returns to run this
            // again.
            self.epc[0] = self.pc;
            self.ps = self.ps & !OWB | from << 8 | EXCM;
            self.pc = self.vecbase + vector::UNDERFLOW[n as usize - 1];
            self.ps_changed();
        }
        Ok(())
    }

    fn privileged<E>(&self) -> Result<(), Trap<E>> {
        // (The ESP32's cores have no rings: the program is always privileged.)
        Ok(())
    }

    #[inline(never)]
    fn rare<B: Bus>(
        &mut self,
        bus: &mut B,
        insn: Insn,
        mut next: u32,
    ) -> Result<(), Trap<B::Error>> {
        use Op::*;
        let Insn { op, r, s, t, .. } = insn;
        let illegal = Err(Trap::Exception(ILLEGAL_INSTRUCTION, None));
        let word = |cpu: &mut Self, bus: &mut B, address: u32| {
            let _ = &cpu;
            bus.load(address, Width::Word)
                .map_err(|fault| Self::data::<B>(fault, address, false))
        };
        let (a, b) = (self.a(s), self.a(t));
        match op {
            Movsp => {
                // The caller's registers must be in the window (AllocaCause).
                if self.window_start.rotate_right(self.base / 4) >> 13 == 0 {
                    return Err(Trap::Exception(ALLOCA, None));
                }
                self.set_a(t, a);
            }
            Movf | Movt => {
                if (self.br >> t & 1 != 0) == (op == Movt) {
                    self.set_a(r, a);
                }
            }
            Sext => {
                let up = 31 - insn.imm;
                self.set_a(r, ((a << up) as i32 >> up) as u32);
            }
            Clamps => {
                let top = (1i32 << insn.imm) - 1;
                self.set_a(r, (a as i32).clamp(-top - 1, top) as u32);
            }
            Min => self.set_a(r, (a as i32).min(b as i32) as u32),
            Max => self.set_a(r, (a as i32).max(b as i32) as u32),
            Minu => self.set_a(r, a.min(b)),
            Maxu => self.set_a(r, a.max(b)),
            Nsau => self.set_a(t, a.leading_zeros()),
            Nsa => self.set_a(t, (a ^ (a as i32 >> 31) as u32).leading_zeros().max(1) - 1),
            Mul16u => self.set_a(r, (a & 0xffff) * (b & 0xffff)),
            Mul16s => self.set_a(r, (i32::from(a as i16) * i32::from(b as i16)) as u32),
            Muluh => self.set_a(r, ((u64::from(a) * u64::from(b)) >> 32) as u32),
            Mulsh => {
                let product = i64::from(a as i32) * i64::from(b as i32);
                self.set_a(r, (product >> 32) as u32);
            }
            Quou | Quos | Remu | Rems if b == 0 => {
                return Err(Trap::Exception(DIVIDE_BY_ZERO, None));
            }
            Quou => self.set_a(r, a / b),
            Quos => self.set_a(r, (a as i32).wrapping_div(b as i32) as u32),
            Remu => self.set_a(r, a % b),
            Rems => self.set_a(r, (a as i32).wrapping_rem(b as i32) as u32),
            Andb | Andbc | Orb | Orbc | Xorb => {
                let (x, y) = (self.br >> s & 1 != 0, self.br >> t & 1 != 0);
                let v = match op {
                    Andb => x & y,
                    Andbc => x & !y,
                    Orb => x | y,
                    Orbc => x | !y,
                    _ => x ^ y,
                };
                self.set_b(r, v);
            }
            Any4 | All4 | Any8 | All8 => {
                let of = if matches!(op, Any4 | All4) { 15 } else { 255 };
                let bits = self.br >> s & of;
                let v = if matches!(op, Any4 | Any8) {
                    bits != 0
                } else {
                    bits == of
                };
                self.set_b(t, v);
            }
            L32e => {
                let v = word(self, bus, a.wrapping_add(insn.imm as u32))?;
                self.set_a(t, v);
            }
            S32e | S32nb => {
                let address = a.wrapping_add(insn.imm as u32);
                bus.store(address, Width::Word, b)
                    .map_err(|fault| Self::data::<B>(fault, address, true))?;
            }
            S32c1i => {
                let address = a.wrapping_add(insn.imm as u32);
                let old = word(self, bus, address)?;
                if old == self.scompare1 {
                    bus.store(address, Width::Word, b)
                        .map_err(|fault| Self::data::<B>(fault, address, true))?;
                }
                self.set_a(t, old);
            }
            Rsr => {
                self.count_read |= insn.imm == i32::from(sr::CCOUNT);
                match self.special(insn.imm as u8) {
                    Some(v) => self.set_a(t, v),
                    None => return illegal,
                }
            }
            Wsr => {
                self.privileged()?;
                if !self.set_special(insn.imm as u8, b) {
                    return illegal;
                }
            }
            Xsr => {
                self.count_read |= insn.imm == i32::from(sr::CCOUNT);
                let Some(old) = self.special(insn.imm as u8) else {
                    return illegal;
                };
                self.set_special(insn.imm as u8, b);
                // (After a write of WINDOWBASE the result's register is not defined.)
                self.set_a(t, old);
            }
            Rur => {
                let v = match insn.imm {
                    THREADPTR => self.threadptr,
                    FCR => self.fcr,
                    FSR => self.fsr,
                    n if F64.contains(&n) => self.f64_state[(n - F64[0]) as usize],
                    _ => return illegal,
                };
                self.set_a(r, v);
            }
            Wur => match insn.imm {
                THREADPTR => self.threadptr = b,
                FCR => self.fcr = b & 0x7f,
                FSR => self.fsr = b & 0xf80,
                n if F64.contains(&n) => self.f64_state[(n - F64[0]) as usize] = b,
                _ => return illegal,
            },
            Rsil => {
                let old = self.ps;
                self.set_a(t, old);
                self.set_ps(old & !INTLEVEL | insn.imm as u32);
            }
            Waiti => {
                self.set_ps(self.ps & !INTLEVEL | insn.imm as u32);
                self.waiting = true;
            }
            Rfe => {
                next = self.epc[0];
                self.set_ps(self.ps & !EXCM);
            }
            Rfde => next = self.depc,
            Rfi => {
                let level = insn.imm as usize;
                if !(1..=7).contains(&level) {
                    return illegal;
                }
                next = self.epc[level - 1];
                self.set_ps(self.eps[level - 1]);
            }
            Rfwo | Rfwu => {
                next = self.epc[0];
                self.return_from_window(op == Rfwo);
            }
            Rotw => {
                self.base = self.base.wrapping_add((4 * insn.imm) as u32) & 63;
                self.window_changed();
            }
            Syscall => return Err(Trap::Exception(SYSCALL, None)),
            Break => {
                self.debugcause = if insn.len == 2 { 1 << 4 } else { 1 << 3 };
                if usize::from(self.current_level()) < vector::DEBUG_LEVEL {
                    self.raise_level(vector::DEBUG_LEVEL);
                    return Ok(());
                }
                // At the debug level or above, a BREAK does nothing.
            }
            // External registers: nothing is modeled there; they read 0.
            Rer => self.set_a(t, 0),
            Wer => {}
            // Caches and TLBs belong to the bus; a prefetch or a write-back changes nothing
            // the program can read.
            Cache | Tlb => {}
            Mac16 => return self.mac16(bus, insn, next),
            Ill => return illegal,
            _ => return self.floating(bus, insn, next),
        }
        self.pc = next;
        Ok(())
    }

    fn set_b(&mut self, n: u8, value: bool) {
        self.br = self.br & !(1 << n) | u16::from(value) << n;
    }

    /// The MAC16 Option's instructions (ISA Tables 7-237 to 7-248).
    fn mac16<B: Bus>(&mut self, bus: &mut B, insn: Insn, next: u32) -> Result<(), Trap<B::Error>> {
        let (op1, op2) = (insn.imm & 15, insn.imm >> 4);
        // MACI and MACC: LDINC and LDDEC alone; MACID.. with a multiplication too.
        let step: u32 = match op2 {
            0 | 4 | 8 => 4,
            1 | 5 | 9 => 4u32.wrapping_neg(),
            _ => 0,
        };
        let loaded = if step != 0 {
            let address = self.a(insn.s).wrapping_add(step);
            let v = bus
                .load(address, Width::Word)
                .map_err(|fault| Self::data::<B>(fault, address, false))?;
            Some((address, v))
        } else {
            None
        };
        if op2 < 8 {
            let x = match op2 {
                0..=2 | 4..=6 => self.mr[usize::from(insn.r >> 2 & 1)],
                _ => self.a(insn.s),
            };
            let y = match op2 {
                0..=3 => self.mr[2 + usize::from(insn.t >> 2 & 1)],
                _ => self.a(insn.t),
            };
            let half = |v: u32, high: bool| if high { v >> 16 } else { v & 0xffff };
            let (x, y) = (half(x, op1 & 1 != 0), half(y, op1 & 2 != 0));
            if op1 < 4 {
                // UMUL.
                self.acc = i64::from(x * y);
            } else {
                let product = i64::from(x as i16) * i64::from(y as i16);
                let sum = match op1 >> 2 {
                    1 => product,
                    2 => self.acc + product,
                    _ => self.acc - product,
                };
                self.acc = sum << 24 >> 24;
            }
        }
        if let Some((address, v)) = loaded {
            self.set_a(insn.s, address);
            self.mr[usize::from(insn.r & 3)] = v;
        }
        self.pc = next;
        Ok(())
    }

    /// A floating-point result, and its flags.
    fn set_flagged(&mut self, r: u8, (bits, flags): float::Flagged) {
        self.fsr |= flags;
        self.set_f(r, f32::from_bits(bits));
    }

    fn floating<B: Bus>(
        &mut self,
        bus: &mut B,
        insn: Insn,
        next: u32,
    ) -> Result<(), Trap<B::Error>> {
        use Op::*;
        if self.cpenable & 1 == 0 {
            return Err(Trap::Exception(COPROCESSOR0_DISABLED, None));
        }
        let Insn { op, r, s, t, .. } = insn;
        let (x, y) = (self.f(s), self.f(t));
        let (p, q) = (x.to_bits(), y.to_bits());
        let mode = self.fcr & 3;
        match op {
            Lsi | Lsip | Lsx | Lsxp | Ssi | Ssip | Ssx | Ssxp => {
                let index = match op {
                    Lsi | Lsip | Ssi | Ssip => insn.imm as u32,
                    _ => self.a(t),
                };
                let base = self.a(s);
                let moved = base.wrapping_add(index);
                // The post-increment forms use the address before it.
                let post = matches!(op, Lsip | Ssip | Lsxp | Ssxp);
                let address = if post { base } else { moved };
                let register = if matches!(op, Lsi | Lsip | Ssi | Ssip) {
                    t
                } else {
                    r
                };
                if matches!(op, Lsi | Lsip | Lsx | Lsxp) {
                    let v = bus
                        .load(address, Width::Word)
                        .map_err(|fault| Self::data::<B>(fault, address, false))?;
                    self.set_f(register, f32::from_bits(v));
                } else {
                    bus.store(address, Width::Word, self.f(register).to_bits())
                        .map_err(|fault| Self::data::<B>(fault, address, true))?;
                }
                if post {
                    self.set_a(s, moved);
                }
            }
            AddS | SubS | MulS => {
                let native = match op {
                    AddS => x + y,
                    SubS => x - y,
                    _ => x * y,
                };
                if mode == 0 && float::plain(native, self.fsr) {
                    self.set_f(r, native);
                } else {
                    let v = match op {
                        AddS => float::add(p, q, mode),
                        SubS => float::sub(p, q, mode),
                        _ => float::mul(p, q, mode),
                    };
                    self.set_flagged(r, v);
                }
            }
            MaddS => self.set_flagged(r, float::madd(self.f(r).to_bits(), p, q, false, mode)),
            MsubS => self.set_flagged(r, float::madd(self.f(r).to_bits(), p, q, true, mode)),
            // To nearest whatever the mode is, and without flags.
            MaddnS => {
                let (bits, _) = float::madd(self.f(r).to_bits(), p, q, false, 0);
                self.set_f(r, f32::from_bits(bits));
            }
            DivnS => self.set_flagged(r, float::divn(self.f(r).to_bits(), p, q, mode)),
            RoundS | TruncS | FloorS | CeilS | UtruncS => {
                let scale = t.into();
                let (bits, flags) = match op {
                    RoundS => float::to_signed(p, scale, f64::round_ties_even),
                    TruncS => float::to_signed(p, scale, f64::trunc),
                    FloorS => float::to_signed(p, scale, f64::floor),
                    CeilS => float::to_signed(p, scale, f64::ceil),
                    _ => float::to_unsigned(p, scale),
                };
                self.fsr |= flags;
                self.set_a(r, bits);
            }
            FloatS => {
                let v = (self.a(s) as i32).into();
                self.set_flagged(r, float::from_integer(v, t.into(), mode));
            }
            UfloatS => {
                let v = self.a(s).into();
                self.set_flagged(r, float::from_integer(v, t.into(), mode));
            }
            MovS => self.set_f(r, x),
            AbsS => self.set_f(r, f32::from_bits(x.to_bits() & 0x7fff_ffff)),
            NegS => self.set_f(r, f32::from_bits(x.to_bits() ^ 0x8000_0000)),
            ConstS => match s {
                0 => self.set_f(r, 0.0),
                1 => self.set_f(r, 1.0),
                2 => self.set_f(r, 2.0),
                3 => self.set_f(r, 0.5),
                _ => return Err(Trap::Exception(ILLEGAL_INSTRUCTION, None)),
            },
            Rfr => self.set_a(r, x.to_bits()),
            Wfr => self.set_f(r, f32::from_bits(self.a(s))),
            Div0S => self.set_flagged(r, (float::div0(p), 0)),
            Recip0S => self.set_flagged(r, float::recip0(p)),
            Sqrt0S => self.set_flagged(r, (float::sqrt0(p), 0)),
            Rsqrt0S => self.set_flagged(r, float::rsqrt0(p)),
            Nexp01S => self.set_flagged(r, (float::nexp01(p), 0)),
            MkdadjS => self.set_flagged(r, float::mkdadj(self.f(r).to_bits(), p)),
            MksadjS => self.set_flagged(r, float::mksadj(p)),
            AddexpS => self.set_flagged(r, (float::addexp(self.f(r).to_bits(), p), 0)),
            AddexpmS => self.set_flagged(r, (float::addexpm(self.f(r).to_bits(), p), 0)),
            UnS | OeqS | UeqS | OltS | UltS | OleS | UleS => {
                let unordered = x.is_nan() || y.is_nan();
                if unordered {
                    self.fsr |= float::comparison_flags(p, q, matches!(op, OltS | OleS));
                }
                let holds = match op {
                    UnS => unordered,
                    OeqS => x == y,
                    UeqS => x == y || unordered,
                    OltS => x < y,
                    UltS => x < y || unordered,
                    OleS => x <= y,
                    _ => x <= y || unordered,
                };
                self.set_b(r, holds);
            }
            MoveqzS | MovnezS | MovltzS | MovgezS => {
                let v = self.a(t) as i32;
                let moves = match op {
                    MoveqzS => v == 0,
                    MovnezS => v != 0,
                    MovltzS => v < 0,
                    _ => v >= 0,
                };
                if moves {
                    self.set_f(r, x);
                }
            }
            MovfS | MovtS => {
                if (self.br >> t & 1 != 0) == (op == MovtS) {
                    self.set_f(r, x);
                }
            }
            _ => unreachable!("{op:?} is executed elsewhere"),
        }
        self.pc = next;
        Ok(())
    }
}

#[inline(always)]
fn shl(value: u32, by: u32) -> u32 {
    if by > 31 { 0 } else { value << by }
}

/// The 64 bits `high:low` shifted right by 0 to 63 places: what every shift by SAR is. (The ISA
/// leaves SRL, SLL and SRA undefined over 32; an ESP32 answers this.)
#[inline(always)]
fn funnel(high: u32, low: u32, by: u32) -> u32 {
    ((u64::from(high) << 32 | u64::from(low)) >> by) as u32
}
