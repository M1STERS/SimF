//! The IO MUX (TRM v1.4 §5.12, Registers 5.20–5.22): each pad's function, its input
//! enable, its pulls, its drive strength and its input filter.
//!
//! - **After reset** each pad is as Table 5.12-1's "Reset" column says, which SimF puts
//!   in the registers: the TRM's uniform reset value 0x0B00 (IE and WPU on every pad)
//!   contradicts the table, and the table wins (D2). GPIO6 (MTCK) has its pull-up, as
//!   the table's note 1* gives while EFUSE_DIS_PAD_JTAG is 0, which it is in SimF's
//!   blank eFuse.
//! - **FUN_DRV** codes differ by pad (Table 5.12-1's note): on GPIO2–5, 18 and 19, 0, 1,
//!   2, 3 are about 5, 20, 10 and 40 mA; elsewhere 5, 10, 20 and 40 mA. (Register 5.21's
//!   own list of those pads misses GPIO4 and names GPIO18 twice: the table is taken.)
//! - **Function 1 is GPIO** on every pad (§5.5.2); function 0 is GPIOn as well on GPIO0–3,
//!   8–11, 18 and 19, which the TRM does not explain: SimF takes it as function 1, through
//!   the GPIO matrix (an assumption).
//! - The MCU_* fields (the pads in sleep) are kept, not used: no sleep yet (10e2).

/// IO_MUX's base.
pub(crate) const BASE: u32 = 0x6000_9000;
const PIN_CTRL: u32 = 0x00;
/// The pads' registers, 0x04 + 4n.
const GPIO0: u32 = 0x04;
const DATE: u32 = 0xFC;
/// IO_MUX_DATE_REG's value (Register 5.22).
const DATE_VALUE: u32 = 0x0200_6050;
/// IO_MUX_PIN_CTRL_REG's reset (Register 5.20): CLK_OUT1 0xF, CLK_OUT2 0xF, CLK_OUT3 7.
const PIN_CTRL_RESET: u32 = 0x7FF;

const FUN_WPD: u32 = 1 << 7;
const FUN_WPU: u32 = 1 << 8;
const FUN_IE: u32 = 1 << 9;
const FILTER_EN: u32 = 1 << 15;
/// SLP_SEL and the MCU_* fields: the pad in sleep.
const SLEEP: u32 = 0x7F;
/// The register's 16 bits.
const BITS: u32 = 0xFFFF;

use crate::chip::GPIOS;

/// The pads whose FUN_DRV codes 1 and 2 are swapped (20 and 10 mA).
fn swapped_drive(n: usize) -> bool {
    matches!(n, 2..=5 | 18 | 19)
}

/// Table 5.12-1's functions F0, F2 and F3 of pad `n` (F1 is GPIO on every pad), `None`
/// where the table has none.
pub(crate) fn function_name(n: usize, f: u32) -> Option<&'static str> {
    let names: [&str; 3] = match n {
        0 => ["GPIO0", "", ""],
        1 => ["GPIO1", "", ""],
        2 => ["GPIO2", "FSPIQ", ""],
        3 => ["GPIO3", "", ""],
        4 => ["MTMS", "FSPIHD", ""],
        5 => ["MTDI", "FSPIWP", ""],
        6 => ["MTCK", "FSPICLK", ""],
        7 => ["MTDO", "FSPID", ""],
        8 => ["GPIO8", "", ""],
        9 => ["GPIO9", "", ""],
        10 => ["GPIO10", "FSPICS0", ""],
        11 => ["GPIO11", "", ""],
        12 => ["SPIHD", "", ""],
        13 => ["SPIWP", "", ""],
        14 => ["SPICS0", "", ""],
        15 => ["SPICLK", "", ""],
        16 => ["SPID", "", ""],
        17 => ["SPIQ", "", ""],
        18 => ["GPIO18", "", ""],
        19 => ["GPIO19", "", ""],
        20 => ["U0RXD", "", ""],
        21 => ["U0TXD", "", ""],
        _ => return None,
    };
    let name = match f {
        0 => names[0],
        2 => names[1],
        3 => names[2],
        _ => return None,
    };
    (!name.is_empty()).then_some(name)
}

/// Whether pad `n`'s function `f` is the GPIO matrix's (function 1, or a function 0
/// named GPIOn).
pub(crate) fn is_gpio(n: usize, f: u32) -> bool {
    f == 1 || (f == 0 && function_name(n, 0).is_some_and(|s| s.starts_with("GPIO")))
}

/// Pad `n`'s register after reset (Table 5.12-1): FUN_DRV code 2 (3 on the USB pads);
/// reset code 0 none, 1 IE, 3 IE and WPU, 4 WPU (U0TXD drives it).
fn reset(n: usize) -> u32 {
    let drv: u32 = if matches!(n, 18 | 19) { 3 } else { 2 };
    let pulls = match n {
        0 | 1 | 11 | 18 | 19 => 0,
        2..=5 | 7 | 8 | 10 => FUN_IE,
        6 | 9 | 12..=17 | 20 => FUN_IE | FUN_WPU,
        _ => FUN_WPU, // 21
    };
    drv << 10 | pulls
}

#[derive(Debug, Clone)]
pub(crate) struct IoMux {
    pin_ctrl: u32,
    gpio: [u32; GPIOS],
}

impl Default for IoMux {
    fn default() -> Self {
        IoMux {
            pin_ctrl: PIN_CTRL_RESET,
            gpio: std::array::from_fn(reset),
        }
    }
}

impl IoMux {
    pub(crate) fn read(&self, offset: u32) -> Option<u32> {
        match offset {
            PIN_CTRL => Some(self.pin_ctrl),
            DATE => Some(DATE_VALUE),
            o => pad(o).map(|n| self.gpio[n]),
        }
    }

    /// A write; the pad it was to, if it was to one and changed more than how the pad is
    /// in sleep (the MCU_* fields), which ESP-IDF's start-up sets on every pad.
    pub(crate) fn write(&mut self, offset: u32, value: u32) -> Option<usize> {
        match offset {
            PIN_CTRL => {
                self.pin_ctrl = value & 0xFFF;
                None
            }
            o => {
                let n = pad(o)?;
                let old = std::mem::replace(&mut self.gpio[n], value & BITS);
                let changed = (old ^ value) & BITS;
                (changed & !SLEEP != 0).then_some(n)
            }
        }
    }

    /// The pads with FUN_IE set.
    pub(crate) fn inputs(&self) -> u32 {
        self.pads_with(FUN_IE)
    }

    /// The pads with FILTER_EN set.
    pub(crate) fn filters(&self) -> u32 {
        self.pads_with(FILTER_EN)
    }

    fn pads_with(&self, bit: u32) -> u32 {
        (0..GPIOS).fold(0, |pads, n| pads | u32::from(self.gpio[n] & bit != 0) << n)
    }

    pub(crate) fn pull_up(&self, n: usize) -> bool {
        self.gpio[n] & FUN_WPU != 0
    }

    pub(crate) fn pull_down(&self, n: usize) -> bool {
        self.gpio[n] & FUN_WPD != 0
    }

    /// MCU_SEL: the pad's function.
    pub(crate) fn function(&self, n: usize) -> u32 {
        self.gpio[n] >> 12 & 7
    }

    /// The drive strength as [`Drive::Pad`](simf_mcu::Drive::Pad) counts it: 0 to 3 for
    /// about 5, 10, 20 and 40 mA.
    pub(crate) fn strength(&self, n: usize) -> u8 {
        let code = (self.gpio[n] >> 10 & 3) as u8;
        match code {
            1 | 2 if swapped_drive(n) => 3 - code,
            c => c,
        }
    }
}

/// The pad of register offset `o`, if it is one.
fn pad(o: u32) -> Option<usize> {
    (GPIO0..GPIO0 + 4 * GPIOS as u32)
        .contains(&o)
        .then(|| ((o - GPIO0) / 4) as usize)
}
