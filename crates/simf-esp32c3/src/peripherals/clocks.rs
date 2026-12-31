//! The CPU's clock, as SYSTEM's registers select it (TRM v1.4 §6.2, Table 6.2-2):
//! SYSTEM_SYSCLK_CONF_REG's SOC_CLK_SEL and PRE_DIV_CNT (Register 16.10), and
//! SYSTEM_CPU_PER_CONF_REG's PLL_FREQ_SEL and CPUPERIOD_SEL (Register 16.8).
//!
//! - XTAL_CLK, 40 MHz, divided by PRE_DIV_CNT + 1: 12 × (n) ticks a cycle, exactly.
//! - PLL_CLK, 480 or 320 MHz: 80 MHz (CPUPERIOD_SEL 0) or 160 MHz (1) from either, 6 or
//!   3 ticks. CPUPERIOD_SEL 2 and 3 are not in the table: the clock is kept, warned.
//! - RC_FAST_CLK, 17.5 MHz (§6.2.3), divided by PRE_DIV_CNT + 1: not a whole number of
//!   ticks, so run at the nearest, warned.
//! - SOC_CLK_SEL 3 is not in the table: the clock is kept, warned.
//!
//! The PLL's analog setting (the regi2c registers, through the ROM) does not change the
//! rate: these registers do.
//!
//! SYSTEM's PERIP_RST_EN0 and PERIP_RST_EN1 (Registers 16.5, 16.6) are kept here too: a
//! peripheral whose bit is 1 is held in reset, for the peripherals named by the
//! constants below; the other bits read back and do nothing.
//!
//! PERIP_CLK_EN0 and PERIP_CLK_EN1 (Registers 16.3, 16.4) read back what was written and
//! stop no clock. ESP-IDF's start-up after a software reset holds in reset every
//! peripheral whose clock they show off, so their resets matter.

pub(crate) const BASE: u32 = 0x600C_0000;
const CPU_PER_CONF: u32 = 0x08;
const SYSCLK_CONF: u32 = 0x58;
const PERIP_CLK_EN0: u32 = 0x10;
const PERIP_CLK_EN1: u32 = 0x14;
pub(crate) const PERIP_RST_EN0: u32 = 0x18;
pub(crate) const PERIP_RST_EN1: u32 = 0x1C;
/// A peripheral's reset bit: in PERIP_RST_EN0 or 1, and which.
pub(crate) type ResetBit = (usize, u32);
pub(crate) const SPI2_RST: ResetBit = (0, 1 << 6);
pub(crate) const I2C_RST: ResetBit = (0, 1 << 7);
pub(crate) const RMT_RST: ResetBit = (0, 1 << 9);
pub(crate) const SARADC_RST: ResetBit = (0, 1 << 28);
/// Set from reset, as the cryptographic accelerators' are.
pub(crate) const DMA_RST: ResetBit = (1, 1 << 6);
/// PERIP_RST_EN1's reset, and its bits: the cryptographic accelerators, the GDMA and
/// the temperature sensor.
const PERIP_RST_EN1_RESET: u32 = 0x1FE;
const PERIP_RST_EN1_BITS: u32 = 0x5FE;
/// The clocks on from reset: the timers, SPI0 and 1, both UARTs, the watchdog, SPI2, both
/// timer groups, the eFuses, SPI3 and the DMAs, the USB, the UARTs' memory, the SAR ADCs
/// with their arbiter, the system timer and SPI4 (the defaults of ESP-IDF v5.5's
/// system_reg.h); of the second register, none.
const PERIP_CLK_EN_RESET: [u32; 2] = [0xF9C1_E06F, 0];

/// The registers' resets: CPUPERIOD_SEL 0, PLL_FREQ_SEL 1 (480 MHz), WAIT_MODE_FORCE_ON
/// 1; PRE_DIV_CNT 1, SOC_CLK_SEL 0 (XTAL_CLK), CLK_XTAL_FREQ 0 as the TRM shows it.
const CPU_PER_CONF_RESET: u32 = 0xC;
const SYSCLK_CONF_RESET: u32 = 0x1;
/// The bits a program writes: CPU_PER_CONF's 7:0; SYSCLK_CONF's 11:0 (CLK_XTAL_FREQ,
/// 18:12, and CLK_DIV_EN, 19, are read only).
const CPU_PER_CONF_BITS: u32 = 0xFF;
const SYSCLK_CONF_BITS: u32 = 0xFFF;
/// CLK_XTAL_FREQ and CLK_DIV_EN, read only (bit 19 from esp32c3's PAC 0.33: the TRM
/// shows it reserved, but the bootloader leaves it set).
const READ_ONLY_BITS: u32 = 0xFF << 12;

/// Ticks of 480 MHz an XTAL_CLK cycle.
const XTAL_TICKS: u64 = 12;
/// Ticks an APB_CLK cycle at 80 MHz, as it is with the CPU on PLL_CLK.
const PLL_APB_TICKS: u64 = 6;

/// The CPU's rate the registers select.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Rate {
    /// A whole number of ticks a cycle.
    Exact(u64),
    /// Not a whole number of ticks: the nearest, and what the clock is.
    Near { ticks: u64, what: String },
    /// A selection the TRM does not have.
    Reserved(String),
}

#[derive(Debug, Clone)]
pub(crate) struct Clocks {
    cpu_per_conf: u32,
    sysclk_conf: u32,
    perip_rst: [u32; 2],
    perip_clk: [u32; 2],
    /// Ticks a CPU cycle, as last applied.
    cycle: u64,
    /// Ticks an APB_CLK cycle, as last applied.
    apb: u64,
}

impl Clocks {
    /// From reset: XTAL_CLK / 2, 20 MHz (§6.2.4.1).
    pub(crate) fn reset() -> Self {
        Clocks {
            cpu_per_conf: CPU_PER_CONF_RESET,
            sysclk_conf: SYSCLK_CONF_RESET,
            perip_rst: [0, PERIP_RST_EN1_RESET],
            perip_clk: PERIP_CLK_EN_RESET,
            cycle: 2 * XTAL_TICKS,
            apb: 2 * XTAL_TICKS,
        }
    }

    /// As ESP-IDF's second-stage bootloader leaves them, 80 MHz from PLL_CLK: SYSCLK_CONF
    /// with SOC_CLK_SEL 1, PRE_DIV_CNT 1 and CLK_XTAL_FREQ 40; CPU_PER_CONF keeps its
    /// reset, PLL 480 MHz / 6, as the bootloader's 480 MHz PLL gives.
    pub(crate) fn bootloader() -> Self {
        Clocks {
            cpu_per_conf: CPU_PER_CONF_RESET,
            sysclk_conf: 0x000A_8401,
            perip_rst: [0, PERIP_RST_EN1_RESET],
            perip_clk: PERIP_CLK_EN_RESET,
            cycle: 6,
            apb: PLL_APB_TICKS,
        }
    }

    /// The clocks after a CPU reset and the bootloader; the peripherals' clock and reset
    /// bits stay as they were, as the peripherals do.
    pub(crate) fn booted_again(&self) -> Self {
        Clocks {
            perip_rst: self.perip_rst,
            perip_clk: self.perip_clk,
            ..Clocks::bootloader()
        }
    }

    /// Ticks a CPU cycle.
    pub(crate) fn cycle(&self) -> u64 {
        self.cycle
    }

    /// Ticks an APB_CLK cycle: 80 MHz with the CPU on PLL_CLK, otherwise the CPU's clock
    /// (Table 6.2-4).
    pub(crate) fn apb(&self) -> u64 {
        self.apb
    }

    /// Applies a new CPU cycle the registers select, and APB_CLK's with it.
    pub(crate) fn set_cycle(&mut self, ticks: u64) {
        self.cycle = ticks;
        self.apb = if self.sysclk_conf >> 10 & 3 == 1 {
            PLL_APB_TICKS
        } else {
            ticks
        };
    }

    /// Whether a peripheral's bit holds it in reset.
    pub(crate) fn in_reset(&self, (register, bit): ResetBit) -> bool {
        self.perip_rst[register] & bit != 0
    }

    pub(crate) fn read(&self, offset: u32) -> Option<u32> {
        match offset {
            CPU_PER_CONF => Some(self.cpu_per_conf),
            SYSCLK_CONF => Some(self.sysclk_conf),
            PERIP_CLK_EN0 => Some(self.perip_clk[0]),
            PERIP_CLK_EN1 => Some(self.perip_clk[1]),
            PERIP_RST_EN0 => Some(self.perip_rst[0]),
            PERIP_RST_EN1 => Some(self.perip_rst[1]),
            _ => None,
        }
    }

    /// A write; true if it was to one of the clock registers.
    pub(crate) fn write(&mut self, offset: u32, value: u32) -> bool {
        match offset {
            CPU_PER_CONF => self.cpu_per_conf = value & CPU_PER_CONF_BITS,
            SYSCLK_CONF => {
                self.sysclk_conf = self.sysclk_conf & READ_ONLY_BITS | value & SYSCLK_CONF_BITS;
            }
            PERIP_CLK_EN0 | PERIP_CLK_EN1 => {
                self.perip_clk[(offset == PERIP_CLK_EN1) as usize] = value;
                return false;
            }
            PERIP_RST_EN0 => {
                self.perip_rst[0] = value;
                return false;
            }
            PERIP_RST_EN1 => {
                self.perip_rst[1] = value & PERIP_RST_EN1_BITS;
                return false;
            }
            _ => return false,
        }
        true
    }

    /// The rate the registers select (Table 6.2-2).
    pub(crate) fn rate(&self) -> Rate {
        let n = u64::from(self.sysclk_conf & 0x3ff) + 1;
        match self.sysclk_conf >> 10 & 3 {
            0 => Rate::Exact(XTAL_TICKS * n),
            1 => match self.cpu_per_conf & 3 {
                // 480 / 6 or 320 / 4; 480 / 3 or 320 / 2 (PLL_FREQ_SEL).
                0 => Rate::Exact(6),
                1 => Rate::Exact(3),
                p => Rate::Reserved(format!("CPUPERIOD_SEL {p}")),
            },
            2 => {
                // 480 MHz / (17.5 MHz / n) = 960n / 35 ticks, rounded to the nearest
                // (960n / 35 + 1/2 = (1920n + 35) / 70).
                let ticks = (1920 * n + 35) / 70;
                Rate::Near {
                    ticks,
                    what: format!("RC_FAST_CLK / {n}, {} MHz", 17.5 / n as f64),
                }
            }
            _ => Rate::Reserved("SOC_CLK_SEL 3".into()),
        }
    }
}
