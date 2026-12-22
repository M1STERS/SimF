//! The chip's resets (TRM v1.4 §6.1, Table 6.1-1): what starts one, its cause code and
//! its level.
//!
//! - **CPU reset**: the CPU core only; the peripherals go on as they were.
//! - **Core reset**: every digital part but the RTC domain (RTC_CNTL, its watchdogs and
//!   registers), which goes on.
//! - **System reset**: the RTC domain too.
//! - **Chip reset**: the whole chip (§6.1.3), from power-on, EN or the brown-out
//!   detector (Table 6.1-1's footnote 1); the memory is lost ("All reset types ...
//!   (except Chip Reset) maintain the data stored in internal memory", §6.1.1) and the
//!   strapping pins are latched again.
//!
//! The on-chip memory keeps what it held at every other level (§6.1.1). The chip restarts as it
//! starts: the core at the program's entry, the program's segments loaded again and,
//! after [`Boot::Bootloader`](crate::Boot::Bootloader), the state the ROM and the
//! bootloader leave applied again, taking no time (Phase 10c2 Q1/Q2). The cause is kept
//! in RTC_CNTL_RESET_STATE_REG and returned by the ROM's `rtc_get_reset_reason`.

/// How much a reset resets (§6.1), from the least.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Level {
    Cpu,
    Core,
    System,
    Chip,
}

/// A reset, by its cause code (Table 6.1-1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Reset(pub(crate) u8);

impl Reset {
    /// RTC_CNTL_SW_SYS_RST, or the ROM's `software_reset`.
    pub(crate) const SOFTWARE_SYSTEM: Reset = Reset(0x03);
    /// A chip reset: power-on, EN, or the brown-out detector set to reset the chip
    /// (Table 6.1-1's 0x01 and its footnote 1).
    pub(crate) const CHIP: Reset = Reset(0x01);
    /// The brown-out detector set to reset the system (Table 6.1-1's 0x0F).
    pub(crate) const BROWN_OUT_SYSTEM: Reset = Reset(0x0F);
    /// RTC_CNTL_SW_PROCPU_RST, or the ROM's `software_reset_cpu`.
    pub(crate) const SOFTWARE_CPU: Reset = Reset(0x0C);
    /// The RTC watchdog's actions 2, 3 and 4.
    pub(crate) const RWDT_CPU: Reset = Reset(0x0D);
    pub(crate) const RWDT_CORE: Reset = Reset(0x09);
    pub(crate) const RWDT_SYSTEM: Reset = Reset(0x10);

    /// A timer group's watchdog's CPU reset (action 2) or core reset (action 3).
    pub(crate) fn mwdt(group: usize, core: bool) -> Reset {
        match (group, core) {
            (0, true) => Reset(0x07),
            (_, true) => Reset(0x08),
            (0, false) => Reset(0x0B),
            (_, false) => Reset(0x11),
        }
    }

    pub(crate) fn cause(self) -> u8 {
        self.0
    }

    pub(crate) fn level(self) -> Level {
        match self.0 {
            0x0B | 0x0C | 0x0D | 0x11 => Level::Cpu,
            0x0F | 0x10 => Level::System,
            0x01 => Level::Chip,
            _ => Level::Core,
        }
    }

    /// Its name as Table 6.1-1 gives it.
    pub(crate) fn name(self) -> &'static str {
        match self.0 {
            0x01 => "chip reset",
            0x03 => "software system reset",
            0x07 => "MWDT0 core reset",
            0x08 => "MWDT1 core reset",
            0x09 => "RTC watchdog core reset",
            0x0B => "MWDT0 CPU reset",
            0x0C => "software CPU reset",
            0x0D => "RTC watchdog CPU reset",
            0x0F => "brown-out system reset",
            0x10 => "RTC watchdog system reset",
            0x11 => "MWDT1 CPU reset",
            _ => "reset",
        }
    }

    /// The event that tells of it.
    pub(crate) fn event(self) -> String {
        format!("reset: {} (cause 0x{:02x})", self.name(), self.0)
    }
}
